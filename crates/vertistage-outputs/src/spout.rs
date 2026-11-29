//! Spout2 sender (Windows): shares the vertical output as a DirectX 11 texture that OBS (with
//! the Spout2 plugin), Resolume or TouchDesigner receive without copies.
//!
//! A native implementation of the Spout 2.007 sender protocol:
//! * a shared BGRA texture created with `D3D11_RESOURCE_MISC_SHARED`,
//! * the sender name registered in the `SpoutSenderNames` shared-memory list (256-byte slots)
//!   and announced through `ActiveSenderName`,
//! * a per-sender `SharedTextureInfo` map (share handle, size, DXGI format),
//! * the `<name>_SpoutAccessMutex` named mutex held while the texture is written.

use std::ffi::CString;

use thiserror::Error;
use vertistage_core::frame::{Frame, PixelFormat};
use vertistage_core::live::{FrameSink, SinkError};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HMODULE, INVALID_HANDLE_VALUE};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_RESOURCE_MISC_SHARED, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{IDXGIAdapter, IDXGIResource};
use windows::Win32::System::Memory::{
    CreateFileMappingA, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    PAGE_READWRITE, UnmapViewOfFile,
};
use windows::Win32::System::Threading::{CreateMutexA, ReleaseMutex, WaitForSingleObject};
use windows::core::{Interface, PCSTR};

/// Default sender name shown in OBS.
pub const DEFAULT_SENDER_NAME: &str = "VertiStage Live";
const NAME_LEN: usize = 256;
const MAX_SENDERS: usize = 64;
const SENDER_LIST: &str = "SpoutSenderNames";
const ACTIVE_SENDER: &str = "ActiveSenderName";
/// `DXGI_FORMAT_B8G8R8A8_UNORM`.
const DXGI_BGRA: u32 = 87;
const INFO_SIZE: usize = 280;
const LOCK_TIMEOUT_MS: u32 = 67;

#[derive(Debug, Error)]
pub enum SpoutError {
    #[error("sender name must be 1–255 ASCII characters")]
    InvalidName,
    #[error("Direct3D 11 error: {0}")]
    Direct3d(String),
    #[error("shared memory error: {0}")]
    SharedMemory(String),
}

impl From<windows::core::Error> for SpoutError {
    fn from(err: windows::core::Error) -> Self {
        Self::Direct3d(err.message())
    }
}

/// A named page-file mapping plus its `<name>_mutex`, as Spout's `spoutSharedMemory` uses.
struct NamedMap {
    handle: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    size: usize,
    mutex: HANDLE,
}

impl NamedMap {
    fn open(name: &str, size: usize) -> Result<Self, SpoutError> {
        let c_name = CString::new(name).map_err(|_| SpoutError::InvalidName)?;
        let mutex_name =
            CString::new(format!("{name}_mutex")).map_err(|_| SpoutError::InvalidName)?;
        // SAFETY: page-file backed mapping with a valid NUL-terminated name; handles are closed
        // in `Drop`.
        let handle = unsafe {
            CreateFileMappingA(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                size as u32,
                PCSTR(c_name.as_ptr().cast()),
            )
        }
        .map_err(|e| SpoutError::SharedMemory(e.message()))?;
        // SAFETY: `handle` is a valid mapping of at least `size` bytes.
        let view = unsafe { MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, size) };
        if view.Value.is_null() {
            // SAFETY: closing the handle we own.
            let _ = unsafe { CloseHandle(handle) };
            return Err(SpoutError::SharedMemory(format!("cannot map {name}")));
        }
        // SAFETY: creates or opens a named mutex; the handle is closed in `Drop`.
        let mutex = unsafe { CreateMutexA(None, false, PCSTR(mutex_name.as_ptr().cast())) }
            .map_err(|e| SpoutError::SharedMemory(e.message()))?;
        Ok(Self {
            handle,
            view,
            size,
            mutex,
        })
    }

    fn bytes(&mut self) -> &mut [u8] {
        // SAFETY: the view maps `size` bytes for the lifetime of `self`; access is serialized by
        // the named mutex held around every use.
        unsafe { std::slice::from_raw_parts_mut(self.view.Value.cast::<u8>(), self.size) }
    }

    fn with_lock<T>(&mut self, f: impl FnOnce(&mut [u8]) -> T) -> T {
        // SAFETY: waiting on a mutex handle we own; a timeout still proceeds (Spout does the
        // same) rather than stalling the live output.
        let waited = unsafe { WaitForSingleObject(self.mutex, LOCK_TIMEOUT_MS) };
        let result = f(self.bytes());
        if waited.0 == 0 || waited.0 == 0x80 {
            // SAFETY: we acquired (or abandoned-acquired) the mutex above.
            let _ = unsafe { ReleaseMutex(self.mutex) };
        }
        result
    }
}

impl Drop for NamedMap {
    fn drop(&mut self) {
        // SAFETY: unmapping our own view and closing our own handles exactly once.
        unsafe {
            let _ = UnmapViewOfFile(self.view);
            let _ = CloseHandle(self.handle);
            let _ = CloseHandle(self.mutex);
        }
    }
}

fn read_names(list: &[u8]) -> Vec<String> {
    list.as_chunks::<NAME_LEN>()
        .0
        .iter()
        .map(|slot| {
            let end = slot.iter().position(|b| *b == 0).unwrap_or(slot.len());
            String::from_utf8_lossy(&slot[..end]).into_owned()
        })
        .take_while(|name| !name.is_empty())
        .collect()
}

fn write_names(list: &mut [u8], names: &[String]) {
    list.fill(0);
    for (slot, name) in list.as_chunks_mut::<NAME_LEN>().0.iter_mut().zip(names) {
        let bytes = name.as_bytes();
        let len = bytes.len().min(NAME_LEN - 1);
        slot[..len].copy_from_slice(&bytes[..len]);
    }
}

/// A registered Spout2 sender.
pub struct SpoutSink {
    /// The Spout sender name OBS lists.
    sender: String,
    label: String,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    texture: Option<(ID3D11Texture2D, u32, u32)>,
    senders: NamedMap,
    active: NamedMap,
    info: NamedMap,
    access: HANDLE,
    scratch: Vec<u8>,
}

// SAFETY: D3D11 devices are free-threaded; the immediate context and the named-memory views are
// only used by the single thread that currently owns the sink.
unsafe impl Send for SpoutSink {}

impl SpoutSink {
    pub fn new(name: &str) -> Result<Self, SpoutError> {
        if name.is_empty() || name.len() >= NAME_LEN || !name.is_ascii() {
            return Err(SpoutError::InvalidName);
        }
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        // SAFETY: standard hardware device creation with valid out-pointers.
        unsafe {
            D3D11CreateDevice(
                None::<&IDXGIAdapter>,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
        }
        let device = device.ok_or_else(|| SpoutError::Direct3d(String::from("no device")))?;
        let context = context.ok_or_else(|| SpoutError::Direct3d(String::from("no context")))?;
        let access_name = CString::new(format!("{name}_SpoutAccessMutex"))
            .map_err(|_| SpoutError::InvalidName)?;
        // SAFETY: creates or opens the named texture-access mutex; closed in `Drop`.
        let access = unsafe { CreateMutexA(None, false, PCSTR(access_name.as_ptr().cast())) }
            .map_err(|e| SpoutError::SharedMemory(e.message()))?;
        let mut sink = Self {
            sender: name.to_owned(),
            label: format!("Spout2 \"{name}\""),
            device,
            context,
            texture: None,
            senders: NamedMap::open(SENDER_LIST, MAX_SENDERS * NAME_LEN)?,
            active: NamedMap::open(ACTIVE_SENDER, NAME_LEN)?,
            info: NamedMap::open(name, INFO_SIZE)?,
            access,
            scratch: Vec::new(),
        };
        let own = sink.sender.clone();
        sink.senders.with_lock(|list| {
            let mut names = read_names(list);
            if !names.contains(&own) && names.len() < MAX_SENDERS {
                names.push(own.clone());
                write_names(list, &names);
            }
        });
        sink.active
            .with_lock(|slot| write_names(slot, std::slice::from_ref(&own)));
        tracing::info!(name, "Spout2 sender registered");
        Ok(sink)
    }

    fn ensure_texture(&mut self, width: u32, height: u32) -> Result<(), SpoutError> {
        if self
            .texture
            .as_ref()
            .is_some_and(|(_, w, h)| *w == width && *h == height)
        {
            return Ok(());
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: D3D11_RESOURCE_MISC_SHARED.0 as u32,
        };
        let mut texture: Option<ID3D11Texture2D> = None;
        // SAFETY: valid descriptor and out-pointer.
        unsafe {
            self.device
                .CreateTexture2D(&desc, None, Some(&mut texture))?
        };
        let texture =
            texture.ok_or_else(|| SpoutError::Direct3d(String::from("texture creation failed")))?;
        let resource: IDXGIResource = texture.cast()?;
        // SAFETY: the texture was created with D3D11_RESOURCE_MISC_SHARED.
        let share = unsafe { resource.GetSharedHandle()? };
        // Spout stores the legacy 32-bit share handle.
        let handle_value = share.0 as usize as u32;
        self.info.with_lock(|info| {
            info.fill(0);
            info[0..4].copy_from_slice(&handle_value.to_le_bytes());
            info[4..8].copy_from_slice(&width.to_le_bytes());
            info[8..12].copy_from_slice(&height.to_le_bytes());
            info[12..16].copy_from_slice(&DXGI_BGRA.to_le_bytes());
        });
        self.texture = Some((texture, width, height));
        Ok(())
    }
}

impl FrameSink for SpoutSink {
    fn name(&self) -> &str {
        &self.label
    }

    fn send(&mut self, frame: &Frame) -> Result<(), SinkError> {
        let (width, height) = (frame.width(), frame.height());
        self.ensure_texture(width, height)
            .map_err(|e| SinkError::Failed(e.to_string()))?;
        let pixels: &[u8] = if frame.format() == PixelFormat::Bgra8 {
            frame.data()
        } else {
            let (r, g, b) = frame.format().rgb_offsets();
            let bpp = frame.format().bytes_per_pixel();
            self.scratch.clear();
            for px in frame.data().chunks_exact(bpp) {
                self.scratch.extend_from_slice(&[px[b], px[g], px[r], 255]);
            }
            &self.scratch
        };
        let Some((texture, _, _)) = self.texture.as_ref() else {
            return Err(SinkError::Failed(String::from("no texture")));
        };
        // SAFETY: waiting on our own mutex handle.
        let waited = unsafe { WaitForSingleObject(self.access, LOCK_TIMEOUT_MS) };
        // SAFETY: `pixels` holds width × height BGRA bytes matching the texture; the copy is
        // synchronous with respect to the source buffer.
        unsafe {
            self.context
                .UpdateSubresource(texture, 0, None, pixels.as_ptr().cast(), width * 4, 0);
            self.context.Flush();
        }
        if waited.0 == 0 || waited.0 == 0x80 {
            // SAFETY: we acquired the mutex above.
            let _ = unsafe { ReleaseMutex(self.access) };
        }
        Ok(())
    }

    fn close(&mut self) {
        let own = self.sender.clone();
        self.senders.with_lock(|list| {
            let names: Vec<String> = read_names(list).into_iter().filter(|n| *n != own).collect();
            write_names(list, &names);
        });
        self.active.with_lock(|slot| {
            if read_names(slot).first() == Some(&own) {
                slot.fill(0);
            }
        });
    }
}

impl Drop for SpoutSink {
    fn drop(&mut self) {
        self.close();
        // SAFETY: closing our own mutex handle once.
        let _ = unsafe { CloseHandle(self.access) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sender_list_round_trip() {
        let mut list = vec![0u8; 4 * NAME_LEN];
        write_names(
            &mut list,
            &[String::from("A"), String::from("VertiStage Live")],
        );
        assert_eq!(read_names(&list), ["A", "VertiStage Live"]);
        write_names(&mut list, &[]);
        assert!(read_names(&list).is_empty());
    }
}
