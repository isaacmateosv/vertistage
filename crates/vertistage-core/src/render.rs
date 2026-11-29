//! Crops the Green viewport out of a frame (with sub-pixel precision) and scales it to the
//! output resolution.

use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::frame::{Frame, FrameError, PixelFormat, frame_len};
use crate::geometry::{RectF, Size};

/// Scaling filter used for the vertical output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ScaleQuality {
    /// Bilinear: lowest CPU cost, for previews and weak machines.
    Fast,
    /// Catmull-Rom bicubic: sharp, a good default for live output.
    #[default]
    Balanced,
    /// Lanczos3: best quality, used for offline export.
    Best,
}

impl ScaleQuality {
    fn algorithm(self) -> ResizeAlg {
        match self {
            Self::Fast => ResizeAlg::Convolution(FilterType::Bilinear),
            Self::Balanced => ResizeAlg::Convolution(FilterType::CatmullRom),
            Self::Best => ResizeAlg::Convolution(FilterType::Lanczos3),
        }
    }
}

#[derive(Debug, Error)]
pub enum RenderError {
    #[error("output size must be non-zero, got {0:?}")]
    EmptyOutput(Size),
    #[error("viewport {0:?} does not overlap the source frame")]
    EmptyViewport(RectF),
    #[error("image buffer rejected: {0}")]
    Buffer(String),
    #[error("resize failed: {0}")]
    Resize(String),
    #[error(transparent)]
    Frame(#[from] FrameError),
}

/// Reusable crop-and-scale stage (keeps the resizer's internal buffers between frames).
pub struct ViewportRenderer {
    resizer: Resizer,
    quality: ScaleQuality,
}

impl std::fmt::Debug for ViewportRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ViewportRenderer")
            .field("quality", &self.quality)
            .finish_non_exhaustive()
    }
}

impl ViewportRenderer {
    pub fn new(quality: ScaleQuality) -> Self {
        Self {
            resizer: Resizer::new(),
            quality,
        }
    }

    pub fn quality(&self) -> ScaleQuality {
        self.quality
    }

    pub fn set_quality(&mut self, quality: ScaleQuality) {
        self.quality = quality;
    }

    /// Crops `viewport` out of `src`, scales it to `out` and returns a new frame carrying the
    /// source timestamp and sequence number.
    pub fn render(
        &mut self,
        src: &Frame,
        viewport: RectF,
        out: Size,
    ) -> Result<Frame, RenderError> {
        let mut buffer = Vec::new();
        self.render_into(src, viewport, out, &mut buffer)?;
        Ok(Frame::new(out.width, out.height, src.format(), buffer, src.pts())?.with_seq(src.seq()))
    }

    /// Like [`render`](Self::render) but writes into a caller-owned buffer (resized as needed),
    /// so the 60 FPS render loop does not allocate per frame.
    pub fn render_into(
        &mut self,
        src: &Frame,
        viewport: RectF,
        out: Size,
        buffer: &mut Vec<u8>,
    ) -> Result<(), RenderError> {
        if out.width == 0 || out.height == 0 {
            return Err(RenderError::EmptyOutput(out));
        }
        let crop =
            clip_to_frame(viewport, src.size()).ok_or(RenderError::EmptyViewport(viewport))?;
        let pixel_type = pixel_type(src.format());
        let src_image = ImageRef::new(src.width(), src.height(), src.data(), pixel_type)
            .map_err(|err| RenderError::Buffer(err.to_string()))?;

        buffer.resize(frame_len(out.width, out.height, src.format()), 0);
        let mut dst_image = Image::from_slice_u8(out.width, out.height, buffer, pixel_type)
            .map_err(|err| RenderError::Buffer(err.to_string()))?;

        let options = ResizeOptions::new()
            .resize_alg(self.quality.algorithm())
            .crop(crop.x, crop.y, crop.w, crop.h)
            // Camera alpha is opaque; skipping premultiplication saves two passes per frame.
            .use_alpha(false);
        self.resizer
            .resize(&src_image, &mut dst_image, &options)
            .map_err(|err| RenderError::Resize(err.to_string()))
    }
}

fn pixel_type(format: PixelFormat) -> PixelType {
    match format {
        PixelFormat::Rgb8 => PixelType::U8x3,
        PixelFormat::Rgba8 | PixelFormat::Bgra8 => PixelType::U8x4,
    }
}

/// Intersects a viewport with the frame bounds; `None` when nothing remains or any coordinate is
/// non-finite (`f64::max`/`min` would otherwise silently turn NaN into a full-frame crop).
fn clip_to_frame(viewport: RectF, size: Size) -> Option<RectF> {
    let RectF { x, y, w, h } = viewport;
    if ![x, y, w, h].iter().all(|v| v.is_finite()) {
        return None;
    }
    let (fw, fh) = (f64::from(size.width), f64::from(size.height));
    let x0 = viewport.x.max(0.0);
    let y0 = viewport.y.max(0.0);
    let x1 = viewport.right().min(fw);
    let y1 = viewport.bottom().min(fh);
    let (w, h) = (x1 - x0, y1 - y0);
    (w.is_finite() && h.is_finite() && w >= 1.0 && h >= 1.0).then(|| RectF::new(x0, y0, w, h))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// Left half red, right half blue.
    fn split_frame(format: PixelFormat) -> Frame {
        let (w, h) = (64u32, 36u32);
        let (r, g, b) = format.rgb_offsets();
        let bpp = format.bytes_per_pixel();
        let mut data = vec![255u8; frame_len(w, h, format)];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) as usize * bpp;
                let rgb = if x < w / 2 { [255, 0, 0] } else { [0, 0, 255] };
                data[i + r] = rgb[0];
                data[i + g] = rgb[1];
                data[i + b] = rgb[2];
            }
        }
        Frame::new(w, h, format, data, Duration::from_millis(40))
            .unwrap()
            .with_seq(3)
    }

    #[test]
    fn crops_the_requested_region() {
        for format in [PixelFormat::Rgb8, PixelFormat::Bgra8] {
            let src = split_frame(format);
            let mut renderer = ViewportRenderer::new(ScaleQuality::Best);
            let left = renderer
                .render(&src, RectF::new(2.0, 0.0, 18.0, 32.0), Size::new(9, 16))
                .unwrap();
            assert_eq!(left.size(), Size::new(9, 16));
            assert_eq!(left.format(), format);
            assert_eq!(left.rgb_at(4, 8), Some([255, 0, 0]), "{format:?}");
            let right = renderer
                .render(&src, RectF::new(40.0, 2.0, 18.0, 32.0), Size::new(9, 16))
                .unwrap();
            assert_eq!(right.rgb_at(4, 8), Some([0, 0, 255]));
            assert_eq!(right.pts(), Duration::from_millis(40));
            assert_eq!(right.seq(), 3);
        }
    }

    #[test]
    fn viewport_outside_the_frame_is_clipped_or_rejected() {
        let src = split_frame(PixelFormat::Rgb8);
        let mut renderer = ViewportRenderer::new(ScaleQuality::Fast);
        let clipped = renderer.render(&src, RectF::new(-10.0, -5.0, 20.0, 50.0), Size::new(10, 20));
        assert!(clipped.is_ok());
        let outside = renderer.render(&src, RectF::new(500.0, 0.0, 20.0, 20.0), Size::new(10, 20));
        assert!(matches!(outside, Err(RenderError::EmptyViewport(_))));
        let nan = renderer.render(
            &src,
            RectF::new(f64::NAN, 0.0, 20.0, 20.0),
            Size::new(10, 20),
        );
        assert!(matches!(nan, Err(RenderError::EmptyViewport(_))));
        let empty = renderer.render(&src, RectF::new(0.0, 0.0, 20.0, 20.0), Size::new(0, 20));
        assert!(matches!(empty, Err(RenderError::EmptyOutput(_))));
    }

    #[test]
    fn render_into_reuses_the_buffer() {
        let src = split_frame(PixelFormat::Rgb8);
        let mut renderer = ViewportRenderer::new(ScaleQuality::Balanced);
        let mut buffer = Vec::new();
        renderer
            .render_into(
                &src,
                RectF::new(0.0, 0.0, 18.0, 32.0),
                Size::new(18, 32),
                &mut buffer,
            )
            .unwrap();
        let capacity = buffer.capacity();
        renderer
            .render_into(
                &src,
                RectF::new(10.0, 0.0, 18.0, 32.0),
                Size::new(18, 32),
                &mut buffer,
            )
            .unwrap();
        assert_eq!(buffer.len(), 18 * 32 * 3);
        assert_eq!(buffer.capacity(), capacity);
    }
}
