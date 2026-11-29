//! Immutable video frames shared between the capture, analysis and render threads.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::geometry::Size;

/// Packed 8-bit pixel layouts used inside the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PixelFormat {
    /// 3 bytes per pixel, R G B. Canonical format for decoding and export.
    Rgb8,
    /// 4 bytes per pixel, R G B A.
    Rgba8,
    /// 4 bytes per pixel, B G R A. Native layout of macOS capture and GPU texture sharing.
    Bgra8,
}

impl PixelFormat {
    pub const fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Rgb8 => 3,
            Self::Rgba8 | Self::Bgra8 => 4,
        }
    }

    /// Byte offsets of the red, green and blue components inside one pixel.
    pub const fn rgb_offsets(self) -> (usize, usize, usize) {
        match self {
            Self::Rgb8 | Self::Rgba8 => (0, 1, 2),
            Self::Bgra8 => (2, 1, 0),
        }
    }

    /// The matching FFmpeg `-pix_fmt` name.
    pub const fn ffmpeg_name(self) -> &'static str {
        match self {
            Self::Rgb8 => "rgb24",
            Self::Rgba8 => "rgba",
            Self::Bgra8 => "bgra",
        }
    }
}

/// Errors raised when constructing frames.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum FrameError {
    #[error("frame dimensions must be non-zero, got {width}×{height}")]
    EmptyDimensions { width: u32, height: u32 },
    #[error("frame buffer holds {actual} bytes but {width}×{height} {format:?} needs {expected}")]
    BufferSize {
        width: u32,
        height: u32,
        format: PixelFormat,
        expected: usize,
        actual: usize,
    },
}

/// A tightly packed video frame. Cloning is cheap: the pixel buffer is reference counted.
#[derive(Clone)]
pub struct Frame {
    width: u32,
    height: u32,
    format: PixelFormat,
    data: Arc<[u8]>,
    pts: Duration,
    seq: u64,
}

impl fmt::Debug for Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Frame")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("format", &self.format)
            .field("pts", &self.pts)
            .field("seq", &self.seq)
            .finish_non_exhaustive()
    }
}

/// Number of bytes a packed frame of this size and format occupies.
pub fn frame_len(width: u32, height: u32, format: PixelFormat) -> usize {
    width as usize * height as usize * format.bytes_per_pixel()
}

impl Frame {
    /// Wraps a packed pixel buffer, validating its length.
    pub fn new(
        width: u32,
        height: u32,
        format: PixelFormat,
        data: impl Into<Arc<[u8]>>,
        pts: Duration,
    ) -> Result<Self, FrameError> {
        if width == 0 || height == 0 {
            return Err(FrameError::EmptyDimensions { width, height });
        }
        let data = data.into();
        let expected = frame_len(width, height, format);
        if data.len() != expected {
            return Err(FrameError::BufferSize {
                width,
                height,
                format,
                expected,
                actual: data.len(),
            });
        }
        Ok(Self {
            width,
            height,
            format,
            data,
            pts,
            seq: 0,
        })
    }

    /// A frame filled with one colour (e.g. a "no signal" slate).
    pub fn solid(
        width: u32,
        height: u32,
        format: PixelFormat,
        rgb: [u8; 3],
        pts: Duration,
    ) -> Result<Self, FrameError> {
        if width == 0 || height == 0 {
            return Err(FrameError::EmptyDimensions { width, height });
        }
        let (r, g, b) = format.rgb_offsets();
        let bpp = format.bytes_per_pixel();
        let mut pixel = [255u8; 4];
        pixel[r] = rgb[0];
        pixel[g] = rgb[1];
        pixel[b] = rgb[2];
        let mut data = Vec::with_capacity(frame_len(width, height, format));
        for _ in 0..(width as usize * height as usize) {
            data.extend_from_slice(&pixel[..bpp]);
        }
        Self::new(width, height, format, data, pts)
    }

    /// Tags the frame with a monotonically increasing sequence number.
    #[must_use]
    pub fn with_seq(mut self, seq: u64) -> Self {
        self.seq = seq;
        self
    }

    /// Replaces the presentation timestamp.
    #[must_use]
    pub fn with_pts(mut self, pts: Duration) -> Self {
        self.pts = pts;
        self
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn size(&self) -> Size {
        Size::new(self.width, self.height)
    }

    pub fn format(&self) -> PixelFormat {
        self.format
    }

    /// Raw packed pixel bytes.
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Shared handle to the pixel bytes (no copy).
    pub fn shared_data(&self) -> Arc<[u8]> {
        Arc::clone(&self.data)
    }

    /// Presentation timestamp relative to the start of the source.
    pub fn pts(&self) -> Duration {
        self.pts
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// Bytes per row.
    pub fn stride(&self) -> usize {
        self.width as usize * self.format.bytes_per_pixel()
    }

    /// The pixel at `(x, y)` as `[r, g, b]`, or `None` outside the frame.
    pub fn rgb_at(&self, x: u32, y: u32) -> Option<[u8; 3]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let bpp = self.format.bytes_per_pixel();
        let offset = y as usize * self.stride() + x as usize * bpp;
        let pixel = self.data.get(offset..offset + bpp)?;
        let (r, g, b) = self.format.rgb_offsets();
        Some([pixel[r], pixel[g], pixel[b]])
    }

    /// One row of packed pixels.
    pub fn row(&self, y: u32) -> Option<&[u8]> {
        if y >= self.height {
            return None;
        }
        let start = y as usize * self.stride();
        self.data.get(start..start + self.stride())
    }

    /// Copies the frame into another packed format (no-op clone when already in `format`).
    pub fn to_format(&self, format: PixelFormat) -> Self {
        if format == self.format {
            return self.clone();
        }
        let (sr, sg, sb) = self.format.rgb_offsets();
        let (dr, dg, db) = format.rgb_offsets();
        let src_bpp = self.format.bytes_per_pixel();
        let dst_bpp = format.bytes_per_pixel();
        let mut out = vec![255u8; frame_len(self.width, self.height, format)];
        for (src, dst) in self
            .data
            .chunks_exact(src_bpp)
            .zip(out.chunks_exact_mut(dst_bpp))
        {
            dst[dr] = src[sr];
            dst[dg] = src[sg];
            dst[db] = src[sb];
        }
        Self {
            width: self.width,
            height: self.height,
            format,
            data: out.into(),
            pts: self.pts,
            seq: self.seq,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_wrong_buffer_sizes() {
        let err = Frame::new(4, 2, PixelFormat::Rgb8, vec![0u8; 23], Duration::ZERO).unwrap_err();
        assert!(matches!(
            err,
            FrameError::BufferSize {
                expected: 24,
                actual: 23,
                ..
            }
        ));
        let err = Frame::new(0, 2, PixelFormat::Rgb8, Vec::new(), Duration::ZERO).unwrap_err();
        assert!(matches!(err, FrameError::EmptyDimensions { .. }));
    }

    #[test]
    fn reads_pixels_in_every_format() {
        for format in [PixelFormat::Rgb8, PixelFormat::Rgba8, PixelFormat::Bgra8] {
            let frame = Frame::solid(3, 2, format, [10, 20, 30], Duration::ZERO).unwrap();
            assert_eq!(frame.rgb_at(2, 1), Some([10, 20, 30]), "{format:?}");
            assert_eq!(frame.rgb_at(3, 0), None);
            assert_eq!(
                frame.row(1).map(<[u8]>::len),
                Some(3 * format.bytes_per_pixel())
            );
        }
    }

    #[test]
    fn converts_between_formats() {
        let rgb = Frame::solid(2, 2, PixelFormat::Rgb8, [1, 2, 3], Duration::from_millis(5))
            .unwrap()
            .with_seq(7);
        let bgra = rgb.to_format(PixelFormat::Bgra8);
        assert_eq!(&bgra.data()[..4], &[3, 2, 1, 255]);
        assert_eq!(bgra.seq(), 7);
        assert_eq!(bgra.pts(), Duration::from_millis(5));
        assert_eq!(bgra.to_format(PixelFormat::Rgb8).data(), rgb.data());
    }

    #[test]
    fn clones_share_the_pixel_buffer() {
        let frame = Frame::solid(64, 64, PixelFormat::Rgb8, [0, 0, 0], Duration::ZERO).unwrap();
        let copy = frame.clone();
        assert!(Arc::ptr_eq(&frame.shared_data(), &copy.shared_data()));
    }
}
