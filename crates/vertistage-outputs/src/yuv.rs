//! RGB → planar YUV 4:2:0 (I420, BT.709 limited range) for devices that want YUV frames.

use vertistage_core::frame::Frame;

/// Bytes of an I420 frame of `width × height` (both even).
pub fn i420_len(width: u32, height: u32) -> usize {
    let luma = width as usize * height as usize;
    luma + 2 * (luma / 4)
}

/// Converts a packed RGB/BGR(A) frame into I420 (`Y` plane, then `U`, then `V`), averaging
/// chroma over 2×2 blocks. Odd trailing rows/columns are dropped.
pub fn to_i420(frame: &Frame, out: &mut Vec<u8>) {
    let width = frame.width() as usize & !1;
    let height = frame.height() as usize & !1;
    let bpp = frame.format().bytes_per_pixel();
    let (ro, go, bo) = frame.format().rgb_offsets();
    let stride = frame.width() as usize * bpp;
    let data = frame.data();
    out.clear();
    out.resize(i420_len(width as u32, height as u32), 0);
    let (y_plane, chroma) = out.split_at_mut(width * height);
    let (u_plane, v_plane) = chroma.split_at_mut(width * height / 4);
    let rgb = |x: usize, y: usize| {
        let i = y * stride + x * bpp;
        (
            i32::from(data[i + ro]),
            i32::from(data[i + go]),
            i32::from(data[i + bo]),
        )
    };
    for y in 0..height {
        for x in 0..width {
            let (r, g, b) = rgb(x, y);
            y_plane[y * width + x] =
                (((47 * r + 157 * g + 16 * b + 128) >> 8) + 16).clamp(16, 235) as u8;
        }
    }
    for cy in 0..height / 2 {
        for cx in 0..width / 2 {
            let mut sum = (0, 0, 0);
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let (r, g, b) = rgb(cx * 2 + dx, cy * 2 + dy);
                sum = (sum.0 + r, sum.1 + g, sum.2 + b);
            }
            let (r, g, b) = (sum.0 / 4, sum.1 / 4, sum.2 / 4);
            let i = cy * (width / 2) + cx;
            u_plane[i] = (((-26 * r - 87 * g + 112 * b + 128) >> 8) + 128).clamp(16, 240) as u8;
            v_plane[i] = (((112 * r - 102 * g - 10 * b + 128) >> 8) + 128).clamp(16, 240) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use vertistage_core::frame::PixelFormat;

    use super::*;

    fn convert(rgb: [u8; 3], format: PixelFormat) -> (u8, u8, u8) {
        let frame = Frame::solid(4, 2, format, rgb, Duration::ZERO).unwrap();
        let mut out = Vec::new();
        to_i420(&frame, &mut out);
        assert_eq!(out.len(), i420_len(4, 2));
        (out[0], out[8], out[10])
    }

    #[test]
    fn converts_reference_colours() {
        let near = |a: u8, b: u8| (i16::from(a) - i16::from(b)).abs() <= 2;
        let (y, u, v) = convert([0, 0, 0], PixelFormat::Rgb8);
        assert!(
            near(y, 16) && near(u, 128) && near(v, 128),
            "black {y} {u} {v}"
        );
        let (y, u, v) = convert([255, 255, 255], PixelFormat::Rgb8);
        assert!(
            near(y, 235) && near(u, 128) && near(v, 128),
            "white {y} {u} {v}"
        );
        let (y, u, v) = convert([255, 0, 0], PixelFormat::Bgra8);
        assert!(
            near(y, 63) && near(u, 102) && near(v, 240),
            "red {y} {u} {v}"
        );
    }
}
