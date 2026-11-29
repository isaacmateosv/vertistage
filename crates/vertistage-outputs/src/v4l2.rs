//! v4l2loopback output (Linux): writes the vertical frames to a virtual V4L2 device that OBS
//! ("Video Capture Device (V4L2)"), browsers and PipeWire-based apps open like a webcam.
//!
//! Create the device once with
//! `sudo modprobe v4l2loopback devices=1 video_nr=10 card_label="VertiStage Camera" exclusive_caps=1`.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

use thiserror::Error;
use vertistage_core::frame::Frame;
use vertistage_core::live::{FrameSink, SinkError};

use crate::yuv::{i420_len, to_i420};

const V4L2_BUF_TYPE_VIDEO_OUTPUT: u32 = 2;
const V4L2_FIELD_NONE: u32 = 1;
const V4L2_COLORSPACE_REC709: u32 = 3;
const V4L2_PIX_FMT_YUV420: u32 = u32::from_le_bytes(*b"YU12");

/// `struct v4l2_pix_format`.
#[repr(C)]
#[derive(Clone, Copy)]
struct PixFormat {
    width: u32,
    height: u32,
    pixelformat: u32,
    field: u32,
    bytesperline: u32,
    sizeimage: u32,
    colorspace: u32,
    private: u32,
    flags: u32,
    ycbcr_enc: u32,
    quantization: u32,
    xfer_func: u32,
}

/// The `fmt` union of `struct v4l2_format`: 200 bytes, pointer-aligned like the kernel's.
#[repr(C)]
union FormatUnion {
    pix: PixFormat,
    raw: [u8; 200],
    _align: *mut libc::c_void,
}

/// `struct v4l2_format`.
#[repr(C)]
struct V4l2Format {
    kind: u32,
    fmt: FormatUnion,
}

/// `_IOWR('V', 5, struct v4l2_format)`.
const fn vidioc_s_fmt() -> libc::c_ulong {
    let size = std::mem::size_of::<V4l2Format>() as libc::c_ulong;
    (3 << 30) | (size << 16) | ((b'V' as libc::c_ulong) << 8) | 5
}

#[derive(Debug, Error)]
pub enum V4l2Error {
    #[error("cannot open {}: {source} (is v4l2loopback loaded?)", .path.display())]
    Open {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("device rejected the {width}×{height} YUV420 format: {source}")]
    Format {
        width: u32,
        height: u32,
        source: std::io::Error,
    },
}

/// Writes frames to a v4l2loopback device.
pub struct V4l2LoopbackSink {
    path: PathBuf,
    label: String,
    file: Option<(File, u32, u32)>,
    buffer: Vec<u8>,
}

impl V4l2LoopbackSink {
    pub fn new(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            label: format!("v4l2loopback {}", path.display()),
            file: None,
            buffer: Vec::new(),
        }
    }

    fn open(&self, width: u32, height: u32) -> Result<File, V4l2Error> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&self.path)
            .map_err(|source| V4l2Error::Open {
                path: self.path.clone(),
                source,
            })?;
        let size = i420_len(width, height) as u32;
        let pix = PixFormat {
            width,
            height,
            pixelformat: V4L2_PIX_FMT_YUV420,
            field: V4L2_FIELD_NONE,
            bytesperline: width,
            sizeimage: size,
            colorspace: V4L2_COLORSPACE_REC709,
            private: 0,
            flags: 0,
            ycbcr_enc: 0,
            quantization: 0,
            xfer_func: 0,
        };
        let mut format = V4l2Format {
            kind: V4L2_BUF_TYPE_VIDEO_OUTPUT,
            fmt: FormatUnion { raw: [0; 200] },
        };
        format.fmt.pix = pix;
        // SAFETY: VIDIOC_S_FMT takes a pointer to a `struct v4l2_format`, which `V4l2Format`
        // mirrors (size and alignment included); the descriptor is open for the call.
        let rc = unsafe {
            libc::ioctl(
                file.as_raw_fd(),
                vidioc_s_fmt() as _,
                &mut format as *mut V4l2Format,
            )
        };
        if rc < 0 {
            return Err(V4l2Error::Format {
                width,
                height,
                source: std::io::Error::last_os_error(),
            });
        }
        Ok(file)
    }
}

impl FrameSink for V4l2LoopbackSink {
    fn name(&self) -> &str {
        &self.label
    }

    fn send(&mut self, frame: &Frame) -> Result<(), SinkError> {
        let (width, height) = (frame.width() & !1, frame.height() & !1);
        if self
            .file
            .as_ref()
            .is_none_or(|(_, w, h)| *w != width || *h != height)
        {
            self.file = None;
            let file = self
                .open(width, height)
                .map_err(|e| SinkError::Disconnected(e.to_string()))?;
            self.file = Some((file, width, height));
        }
        to_i420(frame, &mut self.buffer);
        match self.file.as_mut() {
            Some((file, _, _)) => file
                .write_all(&self.buffer)
                .map_err(|e| SinkError::Failed(e.to_string())),
            None => Err(SinkError::Failed(String::from("device not open"))),
        }
    }

    fn close(&mut self) {
        self.file = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ioctl_layout_matches_the_kernel_abi() {
        assert_eq!(std::mem::size_of::<PixFormat>(), 48);
        let expected = if cfg!(target_pointer_width = "64") {
            208
        } else {
            204
        };
        assert_eq!(std::mem::size_of::<V4l2Format>(), expected);
        if cfg!(target_pointer_width = "64") {
            assert_eq!(vidioc_s_fmt(), 0xC0D0_5605);
        }
    }

    #[test]
    fn missing_devices_are_reported() {
        let mut sink = V4l2LoopbackSink::new(Path::new("/dev/definitely-not-a-video-device"));
        let frame = Frame::solid(
            16,
            16,
            vertistage_core::frame::PixelFormat::Rgb8,
            [0, 0, 0],
            std::time::Duration::ZERO,
        )
        .unwrap();
        assert!(matches!(sink.send(&frame), Err(SinkError::Disconnected(_))));
    }
}
