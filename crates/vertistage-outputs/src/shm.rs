//! Cross-process shared-memory frame ring, read by the VertiStage OBS source plugin
//! (`obs-plugin/`) and the macOS "VertiStage Camera" extension.
//!
//! Layout (little-endian, see `obs-plugin/include/vertistage_shm.h`): a 128-byte header followed
//! by three BGRA slots. Each slot is guarded by a sequence lock — odd while being written — so
//! readers copy a slot and retry if its sequence changed. The writer always fills the slot after
//! the latest one, giving readers two frame periods to copy.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use vertistage_core::frame::{Frame, PixelFormat};
use vertistage_core::live::{FrameSink, SinkError};

/// `"VSTG"`.
pub const SHM_MAGIC: u32 = 0x4754_5356;
pub const SHM_VERSION: u32 = 1;
pub const HEADER_SIZE: usize = 128;
pub const SLOT_COUNT: usize = 3;
/// Pixel format code for BGRA8.
pub const FORMAT_BGRA8: u32 = 1;
/// Default segment name (POSIX `/vertistage-live`, Windows `Local\vertistage-live`).
pub const DEFAULT_NAME: &str = "vertistage-live";

/// The shared header. All fields are written by the single writer; readers only load.
#[repr(C)]
struct Header {
    magic: AtomicU32,
    version: u32,
    header_size: u32,
    slot_count: u32,
    width: u32,
    height: u32,
    stride: u32,
    format: u32,
    slot_size: u64,
    /// Sequence number of the newest complete frame (0 = none yet).
    frame_seq: AtomicU64,
    latest_slot: AtomicU32,
    /// 1 when the writer has closed this segment (size change or shutdown): reopen.
    closed: AtomicU32,
    /// Per-slot sequence lock: `2 × seq + 1` while writing, `2 × seq` when complete.
    slot_seq: [AtomicU64; SLOT_COUNT],
    /// Presentation timestamp of each slot, in nanoseconds.
    slot_pts_ns: [AtomicU64; SLOT_COUNT],
    writer_pid: u32,
    _reserved: [u32; 5],
}

const _: () = assert!(std::mem::size_of::<Header>() == HEADER_SIZE);

#[derive(Debug, thiserror::Error)]
pub enum ShmError {
    #[error("invalid shared memory name {0:?}")]
    InvalidName(String),
    #[error("shared memory error: {0}")]
    Os(#[from] std::io::Error),
    #[error("shared memory segment is not a VertiStage frame ring")]
    BadHeader,
    /// Windows only: a reader still holds the previous segment, so its name is taken.
    #[error("shared memory segment is still held by a reader")]
    Busy,
}

/// Minimal, mapped shared-memory region.
struct Region {
    ptr: *mut u8,
    len: usize,
    os: sys::Handle,
}

// SAFETY: the region is plain memory; all cross-thread / cross-process access goes through the
// atomics in `Header` and the per-slot sequence locks.
unsafe impl Send for Region {}

impl Region {
    fn header(&self) -> &Header {
        // SAFETY: every region is at least HEADER_SIZE bytes, page-aligned (mmap /
        // MapViewOfFile), and `Header` is `repr(C)` with only integer and atomic fields, valid
        // for any bit pattern.
        unsafe { &*self.ptr.cast::<Header>() }
    }

    fn header_mut(&mut self) -> &mut Header {
        // SAFETY: as above; `&mut self` guarantees no other reference from this process.
        unsafe { &mut *self.ptr.cast::<Header>() }
    }

    fn slot_ptr(&self, slot: usize, slot_size: usize) -> *mut u8 {
        // SAFETY: callers only pass `slot < SLOT_COUNT`, and the region was sized as
        // HEADER_SIZE + SLOT_COUNT * slot_size, so the offset stays in bounds.
        unsafe { self.ptr.add(HEADER_SIZE + slot * slot_size) }
    }
}

impl Drop for Region {
    fn drop(&mut self) {
        sys::unmap(self.ptr, self.len, &self.os);
    }
}

fn validate_name(name: &str) -> Result<(), ShmError> {
    // POSIX limits names to 31 bytes including the leading '/'. Dots and slashes allow sandboxed
    // app-group names such as "ABCDE12345.com.vertistage/vcam".
    let ok = !name.is_empty()
        && name.len() <= 30
        && !name.starts_with(['/', '.'])
        && !name.contains("..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'));
    if ok {
        Ok(())
    } else {
        Err(ShmError::InvalidName(name.to_owned()))
    }
}

/// Writes frames into the ring (one writer per name).
pub struct SharedFrameWriter {
    name: String,
    region: Option<Region>,
    seq: u64,
    scratch: Vec<u8>,
}

impl SharedFrameWriter {
    pub fn new(name: &str) -> Result<Self, ShmError> {
        validate_name(name)?;
        Ok(Self {
            name: name.to_owned(),
            region: None,
            seq: 0,
            scratch: Vec::new(),
        })
    }

    /// Publishes one frame (converted to BGRA). The segment is (re)created on the first frame
    /// and whenever the size changes.
    pub fn write(&mut self, frame: &Frame) -> Result<(), ShmError> {
        let (width, height) = (frame.width(), frame.height());
        let stride = width as usize * 4;
        let slot_size = stride * height as usize;
        let needs_new = self
            .region
            .as_ref()
            .is_none_or(|r| r.header().width != width || r.header().height != height);
        if needs_new {
            self.close_segment();
            let len = HEADER_SIZE + SLOT_COUNT * slot_size;
            let os = match sys::create(&self.name, len) {
                Ok(os) => os,
                // A reader still maps the old segment (Windows keeps the name until its last
                // handle closes). Readers drop it once they see it closed; retry next frame.
                Err(ShmError::Busy) => {
                    tracing::debug!(name = %self.name, "shared memory busy; frame dropped");
                    return Ok(());
                }
                Err(err) => return Err(err),
            };
            let mut region = Region {
                ptr: os.ptr,
                len,
                os: os.handle,
            };
            let header = region.header_mut();
            header.version = SHM_VERSION;
            header.header_size = HEADER_SIZE as u32;
            header.slot_count = SLOT_COUNT as u32;
            header.width = width;
            header.height = height;
            header.stride = stride as u32;
            header.format = FORMAT_BGRA8;
            header.slot_size = slot_size as u64;
            header.writer_pid = std::process::id();
            header.closed.store(0, Ordering::Release);
            header.magic.store(SHM_MAGIC, Ordering::Release);
            self.region = Some(region);
        }
        let Some(region) = self.region.as_ref() else {
            return Err(ShmError::BadHeader);
        };
        let header = region.header();
        let slot = (header.latest_slot.load(Ordering::Acquire) as usize + 1) % SLOT_COUNT;
        self.seq += 1;
        header.slot_seq[slot].store(self.seq * 2 + 1, Ordering::Release);
        let pixels = bgra_pixels(frame, &mut self.scratch);
        // SAFETY: the slot spans `slot_size` bytes inside the mapping and `pixels` holds exactly
        // `slot_size` bytes (BGRA, tightly packed); the regions cannot overlap.
        unsafe {
            std::ptr::copy_nonoverlapping(
                pixels.as_ptr(),
                region.slot_ptr(slot, slot_size),
                slot_size,
            )
        };
        header.slot_pts_ns[slot].store(frame.pts().as_nanos() as u64, Ordering::Relaxed);
        header.slot_seq[slot].store(self.seq * 2, Ordering::Release);
        header.latest_slot.store(slot as u32, Ordering::Release);
        header.frame_seq.store(self.seq, Ordering::Release);
        Ok(())
    }

    fn close_segment(&mut self) {
        if let Some(region) = self.region.take() {
            region.header().closed.store(1, Ordering::Release);
            drop(region);
            sys::unlink(&self.name);
        }
    }
}

impl Drop for SharedFrameWriter {
    fn drop(&mut self) {
        self.close_segment();
    }
}

fn bgra_pixels<'a>(frame: &'a Frame, scratch: &'a mut Vec<u8>) -> &'a [u8] {
    if frame.format() == PixelFormat::Bgra8 {
        return frame.data();
    }
    let (r, g, b) = frame.format().rgb_offsets();
    let bpp = frame.format().bytes_per_pixel();
    scratch.clear();
    scratch.reserve(frame.width() as usize * frame.height() as usize * 4);
    for px in frame.data().chunks_exact(bpp) {
        scratch.extend_from_slice(&[px[b], px[g], px[r], 255]);
    }
    scratch
}

/// Reads frames from the ring (used by tests and diagnostics; the OBS plugin and the camera
/// extension implement the same protocol in C++ / Swift).
pub struct SharedFrameReader {
    name: String,
    region: Region,
    last_seq: u64,
}

impl SharedFrameReader {
    pub fn open(name: &str) -> Result<Self, ShmError> {
        validate_name(name)?;
        let os = sys::open(name)?;
        let region = Region {
            ptr: os.ptr,
            len: os.len,
            os: os.handle,
        };
        let header = region.header();
        if header.magic.load(Ordering::Acquire) != SHM_MAGIC
            || header.version != SHM_VERSION
            || header.header_size as usize != HEADER_SIZE
        {
            return Err(ShmError::BadHeader);
        }
        let needed = HEADER_SIZE as u64 + SLOT_COUNT as u64 * header.slot_size;
        if (region.len as u64) < needed {
            return Err(ShmError::BadHeader);
        }
        Ok(Self {
            name: name.to_owned(),
            region,
            last_seq: 0,
        })
    }

    /// Whether the writer closed this segment (reopen to follow a size change).
    pub fn is_closed(&self) -> bool {
        self.region.header().closed.load(Ordering::Acquire) != 0
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The newest frame if it is newer than the last one read.
    pub fn read_new(&mut self) -> Option<Frame> {
        let header = self.region.header();
        for _ in 0..8 {
            let seq = header.frame_seq.load(Ordering::Acquire);
            if seq == 0 || seq == self.last_seq {
                return None;
            }
            let slot = header.latest_slot.load(Ordering::Acquire) as usize % SLOT_COUNT;
            let before = header.slot_seq[slot].load(Ordering::Acquire);
            if before % 2 == 1 {
                continue;
            }
            let slot_size = header.slot_size as usize;
            let mut data = vec![0u8; slot_size];
            // SAFETY: `slot < SLOT_COUNT`, the mapping was validated to hold all slots, and
            // `data` has exactly `slot_size` bytes.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    self.region.slot_ptr(slot, slot_size),
                    data.as_mut_ptr(),
                    slot_size,
                )
            };
            let after = header.slot_seq[slot].load(Ordering::Acquire);
            if before != after {
                continue;
            }
            self.last_seq = before / 2;
            let pts = Duration::from_nanos(header.slot_pts_ns[slot].load(Ordering::Relaxed));
            return Frame::new(header.width, header.height, PixelFormat::Bgra8, data, pts)
                .ok()
                .map(|f| f.with_seq(self.last_seq));
        }
        None
    }
}

/// [`FrameSink`] publishing into the ring.
pub struct SharedMemorySink {
    writer: SharedFrameWriter,
    label: String,
}

impl SharedMemorySink {
    pub fn new(name: &str) -> Result<Self, ShmError> {
        Ok(Self {
            writer: SharedFrameWriter::new(name)?,
            label: format!("shared memory {name}"),
        })
    }
}

impl FrameSink for SharedMemorySink {
    fn name(&self) -> &str {
        &self.label
    }

    fn send(&mut self, frame: &Frame) -> Result<(), SinkError> {
        self.writer
            .write(frame)
            .map_err(|err| SinkError::Failed(err.to_string()))
    }

    fn close(&mut self) {
        self.writer.close_segment();
    }
}

struct Mapping {
    ptr: *mut u8,
    len: usize,
    handle: sys::Handle,
}

#[cfg(unix)]
mod sys {
    use std::ffi::CString;
    use std::io;

    use super::{Mapping, ShmError};

    /// The open descriptor (kept for the mapping's lifetime).
    pub struct Handle(libc::c_int);

    fn c_name(name: &str) -> Result<CString, ShmError> {
        CString::new(format!("/{name}")).map_err(|_| ShmError::InvalidName(name.to_owned()))
    }

    fn map(fd: libc::c_int, len: usize) -> Result<*mut u8, ShmError> {
        // SAFETY: `fd` is a valid shared-memory descriptor of at least `len` bytes; we request a
        // fresh shared read/write mapping and check for MAP_FAILED.
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                0,
            )
        };
        if ptr == libc::MAP_FAILED {
            return Err(io::Error::last_os_error().into());
        }
        Ok(ptr.cast())
    }

    pub fn create(name: &str, len: usize) -> Result<Mapping, ShmError> {
        let path = c_name(name)?;
        // A stale segment from a crashed writer is replaced.
        // SAFETY: `path` is a valid NUL-terminated string.
        unsafe { libc::shm_unlink(path.as_ptr()) };
        // SAFETY: `path` is valid; flags create a new owner-only read/write object.
        let fd = unsafe {
            libc::shm_open(
                path.as_ptr(),
                libc::O_CREAT | libc::O_EXCL | libc::O_RDWR,
                0o600 as libc::c_uint,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error().into());
        }
        let size =
            libc::off_t::try_from(len).map_err(|_| ShmError::InvalidName(name.to_owned()))?;
        // SAFETY: `fd` was just opened read/write.
        if unsafe { libc::ftruncate(fd, size) } != 0 {
            let err = io::Error::last_os_error();
            // SAFETY: closing the descriptor we own.
            unsafe { libc::close(fd) };
            return Err(err.into());
        }
        match map(fd, len) {
            Ok(ptr) => Ok(Mapping {
                ptr,
                len,
                handle: Handle(fd),
            }),
            Err(err) => {
                // SAFETY: closing the descriptor we own.
                unsafe { libc::close(fd) };
                Err(err)
            }
        }
    }

    pub fn open(name: &str) -> Result<Mapping, ShmError> {
        let path = c_name(name)?;
        // SAFETY: `path` is valid; we open an existing object read/write.
        let fd = unsafe { libc::shm_open(path.as_ptr(), libc::O_RDWR, 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error().into());
        }
        // SAFETY: `stat` is plain old data and `fstat` fills it for a valid descriptor.
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: as above.
        if unsafe { libc::fstat(fd, &mut stat) } != 0 {
            let err = io::Error::last_os_error();
            // SAFETY: closing the descriptor we own.
            unsafe { libc::close(fd) };
            return Err(err.into());
        }
        let len = usize::try_from(stat.st_size).unwrap_or(0);
        if len < super::HEADER_SIZE {
            // SAFETY: closing the descriptor we own.
            unsafe { libc::close(fd) };
            return Err(ShmError::BadHeader);
        }
        match map(fd, len) {
            Ok(ptr) => Ok(Mapping {
                ptr,
                len,
                handle: Handle(fd),
            }),
            Err(err) => {
                // SAFETY: closing the descriptor we own.
                unsafe { libc::close(fd) };
                Err(err)
            }
        }
    }

    pub fn unmap(ptr: *mut u8, len: usize, handle: &Handle) {
        // SAFETY: `ptr`/`len` describe a mapping created by `map`, unmapped exactly once (from
        // `Region::drop`); the descriptor is owned by this handle.
        unsafe {
            libc::munmap(ptr.cast(), len);
            libc::close(handle.0);
        }
    }

    pub fn unlink(name: &str) {
        if let Ok(path) = c_name(name) {
            // SAFETY: `path` is a valid NUL-terminated string.
            unsafe { libc::shm_unlink(path.as_ptr()) };
        }
    }
}

#[cfg(windows)]
mod sys {
    use windows::Win32::Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows::Win32::System::Memory::{
        CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_BASIC_INFORMATION,
        MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, OpenFileMappingW, PAGE_READWRITE,
        UnmapViewOfFile, VirtualQuery,
    };
    use windows::core::HSTRING;

    use super::{Mapping, ShmError};

    pub struct Handle(HANDLE);

    fn w_name(name: &str) -> HSTRING {
        HSTRING::from(format!("Local\\{name}"))
    }

    fn view(handle: HANDLE, len: usize) -> Result<*mut u8, ShmError> {
        // SAFETY: `handle` is a valid file-mapping handle; we map the whole object read/write.
        let view = unsafe { MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, len) };
        if view.Value.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(view.Value.cast())
    }

    pub fn create(name: &str, len: usize) -> Result<Mapping, ShmError> {
        let size = len as u64;
        // SAFETY: page-file backed mapping with a valid name; the handle is closed in `unmap`.
        let handle = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                (size >> 32) as u32,
                size as u32,
                &w_name(name),
            )
        }
        .map_err(|e| ShmError::Os(std::io::Error::other(e)))?;
        // SAFETY: reads the calling thread's last-error value right after the call above.
        let last_error = unsafe { GetLastError() };
        if last_error == ERROR_ALREADY_EXISTS {
            // The name still refers to a previous segment that a reader holds open; it would
            // come back with its old size. Report it so the writer retries later.
            // SAFETY: closing the handle we own.
            let _ = unsafe { CloseHandle(handle) };
            return Err(ShmError::Busy);
        }
        match view(handle, len) {
            Ok(ptr) => Ok(Mapping {
                ptr,
                len,
                handle: Handle(handle),
            }),
            Err(err) => {
                // SAFETY: closing the handle we own.
                let _ = unsafe { CloseHandle(handle) };
                Err(err)
            }
        }
    }

    pub fn open(name: &str) -> Result<Mapping, ShmError> {
        // SAFETY: opens an existing named mapping read/write.
        let handle = unsafe { OpenFileMappingW(FILE_MAP_ALL_ACCESS.0, false, &w_name(name)) }
            .map_err(|e| ShmError::Os(std::io::Error::other(e)))?;
        let ptr = match view(handle, 0) {
            Ok(ptr) => ptr,
            Err(err) => {
                // SAFETY: closing the handle we own.
                let _ = unsafe { CloseHandle(handle) };
                return Err(err);
            }
        };
        let mut info = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: `ptr` is the base of a view we just mapped; `info` is a valid out-pointer.
        let filled = unsafe {
            VirtualQuery(
                Some(ptr.cast_const().cast()),
                &mut info,
                std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        let len = if filled == 0 { 0 } else { info.RegionSize };
        Ok(Mapping {
            ptr,
            len,
            handle: Handle(handle),
        })
    }

    pub fn unmap(ptr: *mut u8, _len: usize, handle: &Handle) {
        // SAFETY: `ptr` is the base of a view mapped by `view`, unmapped exactly once; the
        // handle is owned by us.
        unsafe {
            let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: ptr.cast() });
            let _ = CloseHandle(handle.0);
        }
    }

    /// Named mappings disappear with their last handle.
    pub fn unlink(_name: &str) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique(name: &str) -> String {
        format!("vs-test-{}-{name}", std::process::id() % 100_000)
    }

    #[test]
    fn writer_and_reader_exchange_frames() {
        let name = unique("rt");
        let mut writer = SharedFrameWriter::new(&name).unwrap();
        let red = Frame::solid(
            64,
            48,
            PixelFormat::Rgb8,
            [250, 10, 20],
            Duration::from_millis(5),
        )
        .unwrap();
        writer.write(&red).unwrap();
        let mut reader = SharedFrameReader::open(&name).unwrap();
        let got = reader.read_new().unwrap();
        assert_eq!(
            (got.width(), got.height(), got.format()),
            (64, 48, PixelFormat::Bgra8)
        );
        assert_eq!(got.rgb_at(10, 10), Some([250, 10, 20]));
        assert_eq!(got.pts(), Duration::from_millis(5));
        assert!(reader.read_new().is_none(), "no new frame yet");
        for i in 0..5u8 {
            writer
                .write(&Frame::solid(64, 48, PixelFormat::Rgb8, [i, i, i], Duration::ZERO).unwrap())
                .unwrap();
        }
        assert_eq!(
            reader.read_new().unwrap().rgb_at(0, 0),
            Some([4, 4, 4]),
            "always the newest frame"
        );
    }

    #[test]
    fn size_changes_close_the_old_segment() {
        let name = unique("resize");
        let mut writer = SharedFrameWriter::new(&name).unwrap();
        writer
            .write(&Frame::solid(32, 32, PixelFormat::Bgra8, [1, 2, 3], Duration::ZERO).unwrap())
            .unwrap();
        let reader = SharedFrameReader::open(&name).unwrap();
        writer
            .write(&Frame::solid(64, 64, PixelFormat::Bgra8, [1, 2, 3], Duration::ZERO).unwrap())
            .unwrap();
        assert!(reader.is_closed());
        // Windows keeps a segment's name until its last handle closes: once the reader lets
        // go, the writer's next frame creates the new segment.
        drop(reader);
        writer
            .write(&Frame::solid(64, 64, PixelFormat::Bgra8, [1, 2, 3], Duration::ZERO).unwrap())
            .unwrap();
        let mut reopened = SharedFrameReader::open(&name).unwrap();
        assert_eq!(reopened.read_new().unwrap().width(), 64);
    }

    #[test]
    fn rejects_bad_names_and_missing_segments() {
        assert!(SharedFrameWriter::new("../evil").is_err());
        assert!(SharedFrameWriter::new("/abs").is_err());
        assert!(SharedFrameWriter::new("ABCDE12345.com.vertistage/vcam").is_ok());
        assert!(SharedFrameWriter::new("").is_err());
        assert!(SharedFrameReader::open(&unique("missing")).is_err());
    }

    #[test]
    fn sink_publishes_frames() {
        let name = unique("sink");
        let mut sink = SharedMemorySink::new(&name).unwrap();
        sink.send(&Frame::solid(16, 16, PixelFormat::Rgb8, [9, 8, 7], Duration::ZERO).unwrap())
            .unwrap();
        let mut reader = SharedFrameReader::open(&name).unwrap();
        assert_eq!(reader.read_new().unwrap().rgb_at(1, 1), Some([9, 8, 7]));
        sink.close();
        // On Windows a segment lives until its last handle (here the reader's) closes.
        drop(reader);
        assert!(
            SharedFrameReader::open(&name).is_err(),
            "segment removed on close"
        );
    }
}
