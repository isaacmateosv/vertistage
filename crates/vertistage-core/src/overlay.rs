//! Debug overlays: the Red Zone, the Green viewport and tracked boxes drawn onto the full frame
//! (Pro-mode debug video export and diagnostics).

use crate::frame::{Frame, FrameError, PixelFormat};
use crate::geometry::{RectF, Size, ViewportGeometry};
use crate::target::TargetState;

pub const RED: [u8; 3] = [255, 77, 79];
pub const GREEN: [u8; 3] = [34, 229, 132];
pub const AMBER: [u8; 3] = [255, 176, 32];
pub const GREY: [u8; 3] = [170, 178, 190];

/// Draws a rectangle outline of `thickness` pixels, clipped to the frame.
pub fn draw_rect(
    data: &mut [u8],
    size: Size,
    format: PixelFormat,
    rect: RectF,
    rgb: [u8; 3],
    thickness: u32,
) {
    let RectF { x, y, w, h } = rect;
    if ![x, y, w, h].iter().all(|v| v.is_finite()) || size.width == 0 || size.height == 0 {
        return;
    }
    let max_x = f64::from(size.width - 1);
    let max_y = f64::from(size.height - 1);
    let x0 = x.clamp(0.0, max_x) as u32;
    let y0 = y.clamp(0.0, max_y) as u32;
    let x1 = (x + w - 1.0).clamp(0.0, max_x) as u32;
    let y1 = (y + h - 1.0).clamp(0.0, max_y) as u32;
    if x1 < x0 || y1 < y0 {
        return;
    }
    let t = thickness.max(1);
    let (ro, go, bo) = format.rgb_offsets();
    let bpp = format.bytes_per_pixel();
    let stride = size.width as usize * bpp;
    let mut paint = |px: u32, py: u32| {
        let i = py as usize * stride + px as usize * bpp;
        if let Some(pixel) = data.get_mut(i..i + bpp) {
            pixel[ro] = rgb[0];
            pixel[go] = rgb[1];
            pixel[bo] = rgb[2];
        }
    };
    for py in y0..=y1 {
        let on_horizontal_edge = py < y0 + t || py + t > y1;
        if on_horizontal_edge {
            for px in x0..=x1 {
                paint(px, py);
            }
        } else {
            for px in (x0..=x1.min(x0 + t - 1)).chain(x1.saturating_sub(t - 1).max(x0)..=x1) {
                paint(px, py);
            }
        }
    }
}

/// A copy of `frame` with the Dual-Frame layers and tracked boxes drawn on top.
pub fn debug_frame(
    frame: &Frame,
    geometry: &ViewportGeometry,
    viewport: RectF,
    target: Option<&TargetState>,
) -> Result<Frame, FrameError> {
    let mut data = frame.data().to_vec();
    let size = frame.size();
    let format = frame.format();
    let line = (size.width / 400).max(2);
    if let Some(target) = target {
        for b in &target.boxes {
            let rect = RectF::new(
                f64::from(b.bbox.x1),
                f64::from(b.bbox.y1),
                f64::from(b.bbox.width()),
                f64::from(b.bbox.height()),
            );
            draw_rect(
                &mut data,
                size,
                format,
                rect,
                if b.is_target { AMBER } else { GREY },
                line,
            );
        }
    }
    draw_rect(&mut data, size, format, geometry.red_rect(), RED, line);
    draw_rect(&mut data, size, format, viewport, GREEN, line * 2);
    Ok(Frame::new(size.width, size.height, format, data, frame.pts())?.with_seq(frame.seq()))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::geometry::{AspectRatio, NormRect};

    #[test]
    fn outlines_are_drawn_and_interiors_untouched() {
        let frame = Frame::solid(100, 60, PixelFormat::Rgb8, [0, 0, 0], Duration::ZERO).unwrap();
        let mut data = frame.data().to_vec();
        draw_rect(
            &mut data,
            frame.size(),
            frame.format(),
            RectF::new(10.0, 10.0, 40.0, 30.0),
            RED,
            2,
        );
        let drawn = Frame::new(100, 60, PixelFormat::Rgb8, data, Duration::ZERO).unwrap();
        assert_eq!(drawn.rgb_at(10, 10), Some(RED));
        assert_eq!(drawn.rgb_at(49, 39), Some(RED));
        assert_eq!(drawn.rgb_at(11, 25), Some(RED), "left edge, 2 px thick");
        assert_eq!(drawn.rgb_at(30, 25), Some([0, 0, 0]), "interior untouched");
        assert_eq!(drawn.rgb_at(60, 25), Some([0, 0, 0]), "outside untouched");
    }

    #[test]
    fn out_of_bounds_and_nan_rects_are_safe() {
        let mut data = vec![0u8; 20 * 10 * 4];
        let size = Size::new(20, 10);
        draw_rect(
            &mut data,
            size,
            PixelFormat::Bgra8,
            RectF::new(-50.0, -50.0, 500.0, 500.0),
            GREEN,
            3,
        );
        draw_rect(
            &mut data,
            size,
            PixelFormat::Bgra8,
            RectF::new(f64::NAN, 0.0, 5.0, 5.0),
            GREEN,
            3,
        );
        draw_rect(
            &mut data,
            size,
            PixelFormat::Bgra8,
            RectF::new(30.0, 30.0, 5.0, 5.0),
            GREEN,
            3,
        );
        assert_eq!(
            &data[..3],
            &[GREEN[2], GREEN[1], GREEN[0]],
            "BGRA channel order"
        );
    }

    #[test]
    fn debug_frames_show_both_layers() {
        let frame =
            Frame::solid(320, 180, PixelFormat::Rgb8, [10, 10, 10], Duration::ZERO).unwrap();
        let geometry = ViewportGeometry::resolve(
            frame.size(),
            NormRect::new(0.1, 0.1, 0.8, 0.8).unwrap(),
            AspectRatio::Portrait9x16,
        )
        .unwrap();
        let viewport = geometry.viewport_centered_at(160.0, 90.0);
        let out = debug_frame(&frame, &geometry, viewport, None).unwrap();
        assert_eq!(out.rgb_at(geometry.red.x, geometry.red.y + 50), Some(RED));
        assert_eq!(out.rgb_at(viewport.x as u32 + 1, 90), Some(GREEN));
    }
}
