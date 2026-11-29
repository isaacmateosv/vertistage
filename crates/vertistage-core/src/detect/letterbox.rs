//! Letterbox preprocessing: the Red Zone crop is scaled (aspect preserved) into a square,
//! grey-padded model input and converted to a normalized CHW float tensor.

use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};

use super::{BBox, DetectError, ModelFamily};
use crate::frame::{Frame, PixelFormat};
use crate::geometry::{PixelRect, Size};

/// Padding value used by Ultralytics letterboxing (114 / 255).
pub const PAD_VALUE: f32 = 114.0 / 255.0;

/// How a region was fitted into the square model input.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Letterbox {
    /// Side of the square model input.
    pub input: u32,
    /// Region pixels → model pixels scale factor.
    pub scale: f32,
    pub pad_x: u32,
    pub pad_y: u32,
    /// Size of the scaled region inside the input.
    pub resized: Size,
}

impl Letterbox {
    /// Fits a region of size `src` into an `input × input` square, centred.
    pub fn fit(src: Size, input: u32) -> Self {
        let input = input.max(32);
        let (sw, sh) = (src.width.max(1) as f32, src.height.max(1) as f32);
        let scale = (input as f32 / sw).min(input as f32 / sh);
        let w = ((sw * scale).round() as u32).clamp(1, input);
        let h = ((sh * scale).round() as u32).clamp(1, input);
        Self {
            input,
            scale,
            pad_x: (input - w) / 2,
            pad_y: (input - h) / 2,
            resized: Size::new(w, h),
        }
    }

    /// Maps a box from model-input pixels back to region-local pixels.
    pub fn unmap(&self, b: BBox) -> BBox {
        let (px, py) = (self.pad_x as f32, self.pad_y as f32);
        BBox::new(
            (b.x1 - px) / self.scale,
            (b.y1 - py) / self.scale,
            (b.x2 - px) / self.scale,
            (b.y2 - py) / self.scale,
        )
    }
}

/// Reusable preprocessing stage owning its resize and tensor buffers.
pub struct Preprocessor {
    resizer: Resizer,
    scratch: Vec<u8>,
    tensor: Vec<f32>,
    family: ModelFamily,
}

impl std::fmt::Debug for Preprocessor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Preprocessor")
            .field("tensor_len", &self.tensor.len())
            .finish_non_exhaustive()
    }
}

impl Default for Preprocessor {
    fn default() -> Self {
        Self::new()
    }
}

impl Preprocessor {
    /// Preprocessing for Ultralytics-style YOLO models.
    pub fn new() -> Self {
        Self::for_family(ModelFamily::Yolo)
    }

    pub fn for_family(family: ModelFamily) -> Self {
        Self {
            resizer: Resizer::new(),
            scratch: Vec::new(),
            tensor: Vec::new(),
            family,
        }
    }

    /// Letterboxes `roi` of `frame` into a `[1, 3, input, input]` tensor in the model family's
    /// convention: RGB scaled to `0..=1` (YOLO) or BGR in `0..=255` (YOLOX).
    pub fn run(
        &mut self,
        frame: &Frame,
        roi: PixelRect,
        input: u32,
    ) -> Result<(Letterbox, &[f32]), DetectError> {
        if roi.is_empty() || !roi.fits_in(frame.size()) {
            return Err(DetectError::InvalidRoi {
                roi,
                canvas: frame.size(),
            });
        }
        let letterbox = Letterbox::fit(roi.size(), input);
        let format = frame.format();
        let bpp = format.bytes_per_pixel();
        let pixel_type = match format {
            PixelFormat::Rgb8 => PixelType::U8x3,
            PixelFormat::Rgba8 | PixelFormat::Bgra8 => PixelType::U8x4,
        };
        let src = ImageRef::new(frame.width(), frame.height(), frame.data(), pixel_type)
            .map_err(|err| DetectError::Preprocess(err.to_string()))?;
        let Size {
            width: w,
            height: h,
        } = letterbox.resized;
        self.scratch.resize(w as usize * h as usize * bpp, 0);
        let mut dst = Image::from_slice_u8(w, h, &mut self.scratch, pixel_type)
            .map_err(|err| DetectError::Preprocess(err.to_string()))?;
        let options = ResizeOptions::new()
            .resize_alg(ResizeAlg::Convolution(FilterType::Bilinear))
            .crop(
                f64::from(roi.x),
                f64::from(roi.y),
                f64::from(roi.width),
                f64::from(roi.height),
            )
            .use_alpha(false);
        self.resizer
            .resize(&src, &mut dst, &options)
            .map_err(|err| DetectError::Preprocess(err.to_string()))?;

        let side = letterbox.input as usize;
        let plane = side * side;
        let (divisor, pad) = match self.family {
            ModelFamily::Yolo => (255.0, PAD_VALUE),
            ModelFamily::Yolox => (1.0, 114.0),
        };
        self.tensor.clear();
        self.tensor.resize(3 * plane, pad);
        let (ro, go, bo) = format.rgb_offsets();
        let (first, third) = match self.family {
            ModelFamily::Yolo => (ro, bo),
            ModelFamily::Yolox => (bo, ro),
        };
        let (pad_x, pad_y) = (letterbox.pad_x as usize, letterbox.pad_y as usize);
        for (y, row) in self.scratch.chunks_exact(w as usize * bpp).enumerate() {
            let base = (y + pad_y) * side + pad_x;
            for (x, pixel) in row.chunks_exact(bpp).enumerate() {
                let i = base + x;
                self.tensor[i] = f32::from(pixel[first]) / divisor;
                self.tensor[plane + i] = f32::from(pixel[go]) / divisor;
                self.tensor[2 * plane + i] = f32::from(pixel[third]) / divisor;
            }
        }
        Ok((letterbox, &self.tensor))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::frame::frame_len;

    #[test]
    fn wide_regions_are_padded_vertically() {
        let lb = Letterbox::fit(Size::new(1600, 900), 320);
        assert_eq!(lb.resized, Size::new(320, 180));
        assert_eq!((lb.pad_x, lb.pad_y), (0, 70));
        assert!((lb.scale - 0.2).abs() < 1e-6);
    }

    #[test]
    fn unmap_inverts_the_letterbox() {
        let lb = Letterbox::fit(Size::new(1000, 500), 320);
        let model = BBox::new(32.0, lb.pad_y as f32 + 16.0, 64.0, lb.pad_y as f32 + 48.0);
        let region = lb.unmap(model);
        assert!((region.x1 - 100.0).abs() < 1e-3 && (region.y1 - 50.0).abs() < 1e-3);
        assert!((region.x2 - 200.0).abs() < 1e-3 && (region.y2 - 150.0).abs() < 1e-3);
    }

    #[test]
    fn tensor_holds_planar_rgb_with_grey_padding() {
        // 40×20 BGRA frame: left half pure red, right half pure blue.
        let (w, h) = (40u32, 20u32);
        let mut data = vec![255u8; frame_len(w, h, PixelFormat::Bgra8)];
        for (i, px) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = i as u32 % w;
            let (b, g, r) = if x < w / 2 { (0, 0, 255) } else { (255, 0, 0) };
            px[..3].copy_from_slice(&[b, g, r]);
        }
        let frame = Frame::new(w, h, PixelFormat::Bgra8, data, Duration::ZERO).unwrap();
        let mut pre = Preprocessor::new();
        let (lb, tensor) = pre.run(&frame, PixelRect::new(0, 0, w, h), 64).unwrap();
        assert_eq!(tensor.len(), 3 * 64 * 64);
        assert_eq!((lb.pad_x, lb.pad_y), (0, 16));
        let at = |c: usize, x: usize, y: usize| tensor[c * 64 * 64 + y * 64 + x];
        assert_eq!(at(0, 10, 0), PAD_VALUE, "padding row");
        assert!(at(0, 8, 32) > 0.99 && at(2, 8, 32) < 0.01, "red half");
        assert!(at(0, 56, 32) < 0.01 && at(2, 56, 32) > 0.99, "blue half");
    }

    #[test]
    fn rejects_regions_outside_the_frame() {
        let frame = Frame::solid(32, 32, PixelFormat::Rgb8, [0, 0, 0], Duration::ZERO).unwrap();
        let mut pre = Preprocessor::new();
        assert!(matches!(
            pre.run(&frame, PixelRect::new(16, 16, 32, 8), 64),
            Err(DetectError::InvalidRoi { .. })
        ));
        assert!(matches!(
            pre.run(&frame, PixelRect::new(0, 0, 0, 8), 64),
            Err(DetectError::InvalidRoi { .. })
        ));
    }
}
