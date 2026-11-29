//! Dual-Frame ROI geometry: the normalized Red Zone, the even-sized Green viewport and the pan
//! rail that keeps the viewport inside the zone.
//!
//! Everything persisted (profiles, queues, manifests) uses [`NormRect`] / [`NormPoint`] so one
//! profile applies to 720p, 1080p and 4K sources alike. [`ViewportGeometry::resolve`] turns
//! those into pixels for one concrete source resolution.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Tolerance for normalized coordinates that went through float round-trips (JS → JSON → Rust).
const NORM_EPSILON: f64 = 1e-6;

/// Smallest Red Zone accepted, as a fraction of the canvas on each axis.
pub const MIN_ZONE_FRACTION: f64 = 0.02;

/// Errors produced while validating or resolving geometry.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum GeometryError {
    #[error("coordinates must be finite numbers")]
    NonFinite,
    #[error("normalized rectangle ({x:.4}, {y:.4}, {w:.4}, {h:.4}) lies outside 0.0..=1.0")]
    OutOfBounds { x: f64, y: f64, w: f64, h: f64 },
    #[error("normalized point ({x:.4}, {y:.4}) lies outside 0.0..=1.0")]
    PointOutOfBounds { x: f64, y: f64 },
    #[error("red zone is too small: {w:.4} × {h:.4} of the canvas (minimum {MIN_ZONE_FRACTION})")]
    ZoneTooSmall { w: f64, h: f64 },
    #[error("canvas {width}×{height} is too small (needs at least 2×2 pixels)")]
    CanvasTooSmall { width: u32, height: u32 },
    #[error("red zone maps to {width}×{height} px, too small for a viewport")]
    ZonePixelsTooSmall { width: u32, height: u32 },
}

/// Integer frame size in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

impl Size {
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    pub const fn area(self) -> u64 {
        self.width as u64 * self.height as u64
    }
}

/// A point in canvas pixels (sub-pixel precision).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct PointF {
    pub x: f64,
    pub y: f64,
}

impl PointF {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

/// A point in normalized canvas coordinates (`0.0..=1.0` on both axes).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct NormPoint {
    pub x: f64,
    pub y: f64,
}

impl NormPoint {
    /// Creates a validated normalized point.
    pub fn new(x: f64, y: f64) -> Result<Self, GeometryError> {
        let point = Self { x, y };
        point.validate()?;
        Ok(point)
    }

    pub fn validate(&self) -> Result<(), GeometryError> {
        if !(self.x.is_finite() && self.y.is_finite()) {
            return Err(GeometryError::NonFinite);
        }
        let inside = |v: f64| (-NORM_EPSILON..=1.0 + NORM_EPSILON).contains(&v);
        if !(inside(self.x) && inside(self.y)) {
            return Err(GeometryError::PointOutOfBounds {
                x: self.x,
                y: self.y,
            });
        }
        Ok(())
    }

    /// Converts to canvas pixels.
    pub fn to_pixels(self, canvas: Size) -> PointF {
        PointF::new(
            self.x.clamp(0.0, 1.0) * f64::from(canvas.width),
            self.y.clamp(0.0, 1.0) * f64::from(canvas.height),
        )
    }

    /// Converts a canvas-pixel point back to normalized coordinates (clamped into the canvas).
    pub fn from_pixels(point: PointF, canvas: Size) -> Self {
        let norm = |v: f64, extent: u32| {
            if extent == 0 || !v.is_finite() {
                0.0
            } else {
                (v / f64::from(extent)).clamp(0.0, 1.0)
            }
        };
        Self {
            x: norm(point.x, canvas.width),
            y: norm(point.y, canvas.height),
        }
    }
}

/// Axis-aligned rectangle in normalized canvas coordinates (`0.0..=1.0`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct NormRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Default for NormRect {
    fn default() -> Self {
        Self::FULL
    }
}

impl NormRect {
    /// The whole canvas ("Snap to Full Canvas").
    pub const FULL: Self = Self {
        x: 0.0,
        y: 0.0,
        w: 1.0,
        h: 1.0,
    };

    /// Creates a validated normalized rectangle.
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Result<Self, GeometryError> {
        let rect = Self { x, y, w, h };
        rect.validate()?;
        Ok(rect)
    }

    /// Checks finiteness, minimum size and that the rectangle lies inside the canvas.
    pub fn validate(&self) -> Result<(), GeometryError> {
        let Self { x, y, w, h } = *self;
        if ![x, y, w, h].iter().all(|v| v.is_finite()) {
            return Err(GeometryError::NonFinite);
        }
        if w < MIN_ZONE_FRACTION - NORM_EPSILON || h < MIN_ZONE_FRACTION - NORM_EPSILON {
            return Err(GeometryError::ZoneTooSmall { w, h });
        }
        if x < -NORM_EPSILON
            || y < -NORM_EPSILON
            || x + w > 1.0 + NORM_EPSILON
            || y + h > 1.0 + NORM_EPSILON
        {
            return Err(GeometryError::OutOfBounds { x, y, w, h });
        }
        Ok(())
    }

    /// Forces an arbitrary rectangle (e.g. mid-drag in the editor) into a valid one: non-finite
    /// input becomes the full canvas, the size is clamped to `MIN_ZONE_FRACTION..=1.0` and the
    /// position is shifted inside the canvas.
    pub fn sanitized(self) -> Self {
        let Self { x, y, w, h } = self;
        if ![x, y, w, h].iter().all(|v| v.is_finite()) {
            return Self::FULL;
        }
        let w = w.clamp(MIN_ZONE_FRACTION, 1.0);
        let h = h.clamp(MIN_ZONE_FRACTION, 1.0);
        Self {
            x: x.clamp(0.0, 1.0 - w),
            y: y.clamp(0.0, 1.0 - h),
            w,
            h,
        }
    }

    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }

    pub fn center(&self) -> NormPoint {
        NormPoint {
            x: self.x + self.w / 2.0,
            y: self.y + self.h / 2.0,
        }
    }

    pub fn contains(&self, point: NormPoint) -> bool {
        (self.x..=self.right()).contains(&point.x) && (self.y..=self.bottom()).contains(&point.y)
    }

    /// Maps the rectangle onto a canvas, rounding edges to whole pixels and clamping them inside.
    pub fn to_pixel_rect(self, canvas: Size) -> PixelRect {
        let sane = self.sanitized();
        let edge = |v: f64, extent: u32| {
            (v * f64::from(extent))
                .round()
                .clamp(0.0, f64::from(extent)) as u32
        };
        let x0 = edge(sane.x, canvas.width);
        let y0 = edge(sane.y, canvas.height);
        let x1 = edge(sane.right(), canvas.width).max(x0);
        let y1 = edge(sane.bottom(), canvas.height).max(y0);
        PixelRect {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        }
    }
}

/// Integer pixel rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl PixelRect {
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// The full extent of a canvas.
    pub const fn full(canvas: Size) -> Self {
        Self {
            x: 0,
            y: 0,
            width: canvas.width,
            height: canvas.height,
        }
    }

    pub const fn right(&self) -> u32 {
        self.x.saturating_add(self.width)
    }

    pub const fn bottom(&self) -> u32 {
        self.y.saturating_add(self.height)
    }

    pub const fn size(&self) -> Size {
        Size::new(self.width, self.height)
    }

    pub const fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// Whether the rectangle lies entirely inside a canvas of the given size.
    pub const fn fits_in(&self, canvas: Size) -> bool {
        self.right() <= canvas.width && self.bottom() <= canvas.height
    }

    /// Whether a (sub-pixel) point lies inside the rectangle.
    pub fn contains(&self, x: f64, y: f64) -> bool {
        (f64::from(self.x)..=f64::from(self.right())).contains(&x)
            && (f64::from(self.y)..=f64::from(self.bottom())).contains(&y)
    }

    pub fn to_rect_f(self) -> RectF {
        RectF {
            x: f64::from(self.x),
            y: f64::from(self.y),
            w: f64::from(self.width),
            h: f64::from(self.height),
        }
    }
}

/// Floating-point rectangle in canvas pixels; viewports move with sub-pixel precision.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct RectF {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl RectF {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }

    pub fn center(&self) -> PointF {
        PointF::new(self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    /// Shifts (never resizes) the rectangle so it lies inside `bounds`; a rectangle larger than
    /// the bounds is aligned to their top-left corner.
    pub fn shifted_inside(self, bounds: RectF) -> Self {
        let x = if self.w >= bounds.w {
            bounds.x
        } else {
            self.x.clamp(bounds.x, bounds.right() - self.w)
        };
        let y = if self.h >= bounds.h {
            bounds.y
        } else {
            self.y.clamp(bounds.y, bounds.bottom() - self.h)
        };
        Self { x, y, ..self }
    }
}

/// Output aspect ratios of the Green viewport (width : height).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
pub enum AspectRatio {
    /// TikTok, Reels, Shorts.
    #[default]
    #[serde(rename = "9:16")]
    Portrait9x16,
    /// Instagram feed portrait.
    #[serde(rename = "4:5")]
    Portrait4x5,
    #[serde(rename = "3:4")]
    Portrait3x4,
    #[serde(rename = "1:1")]
    Square,
}

impl AspectRatio {
    pub const ALL: [Self; 4] = [
        Self::Portrait9x16,
        Self::Portrait4x5,
        Self::Portrait3x4,
        Self::Square,
    ];

    /// `(width, height)` terms of the ratio.
    pub const fn terms(self) -> (u32, u32) {
        match self {
            Self::Portrait9x16 => (9, 16),
            Self::Portrait4x5 => (4, 5),
            Self::Portrait3x4 => (3, 4),
            Self::Square => (1, 1),
        }
    }

    /// Width divided by height.
    pub fn value(self) -> f64 {
        let (w, h) = self.terms();
        f64::from(w) / f64::from(h)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Portrait9x16 => "9:16",
            Self::Portrait4x5 => "4:5",
            Self::Portrait3x4 => "3:4",
            Self::Square => "1:1",
        }
    }

    /// Output frame size for a given output width: `1080` → `1080×1920` for 9:16.
    pub fn output_size(self, width: u32) -> Size {
        let width = floor_even(width).max(2);
        Size::new(width, round_even(f64::from(width) / self.value()))
    }
}

/// Rounds to the nearest even integer, never below 2 (yuv420 encoders need even dimensions).
pub fn round_even(value: f64) -> u32 {
    if !value.is_finite() || value <= 2.0 {
        return 2;
    }
    let halves = (value / 2.0).round().min(f64::from(u32::MAX / 2));
    (halves as u32).saturating_mul(2).max(2)
}

/// Largest even integer not above `value`.
pub const fn floor_even(value: u32) -> u32 {
    value & !1
}

/// Resolved pixel geometry of the Dual-Frame model for one source resolution.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewportGeometry {
    /// Layer 1: the full input canvas.
    pub canvas: Size,
    /// Layer 2: the Red Zone in pixels.
    pub red: PixelRect,
    /// Layer 3: the Green viewport size (both dimensions even).
    pub crop: Size,
    /// Allowed range of the viewport's left edge.
    pub rail_x: (f64, f64),
    /// Allowed range of the viewport's top edge (a single point unless the crop is width-limited).
    pub rail_y: (f64, f64),
    /// The aspect ratio the crop was resolved for.
    pub aspect: AspectRatio,
}

impl ViewportGeometry {
    /// Resolves the normalized Red Zone and aspect ratio against a concrete canvas.
    ///
    /// `crop_h = red_h` and `crop_w = round_even(red_h × aspect)`; when the zone is narrower than
    /// that, the crop becomes width-limited (`crop_w = even(red_w)`) and gains vertical travel.
    pub fn resolve(
        canvas: Size,
        zone: NormRect,
        aspect: AspectRatio,
    ) -> Result<Self, GeometryError> {
        if canvas.width < 2 || canvas.height < 2 {
            return Err(GeometryError::CanvasTooSmall {
                width: canvas.width,
                height: canvas.height,
            });
        }
        zone.validate()?;
        let red = zone.to_pixel_rect(canvas);
        if red.width < 2 || red.height < 2 {
            return Err(GeometryError::ZonePixelsTooSmall {
                width: red.width,
                height: red.height,
            });
        }

        let ratio = aspect.value();
        let max_w = floor_even(red.width);
        let max_h = floor_even(red.height);
        let mut crop_h = max_h;
        let mut crop_w = round_even(f64::from(crop_h) * ratio);
        if crop_w > max_w {
            crop_w = max_w;
            crop_h = round_even(f64::from(crop_w) / ratio).min(max_h);
        }

        let rail_x = (
            f64::from(red.x),
            f64::from(red.x + red.width.saturating_sub(crop_w)),
        );
        let rail_y = (
            f64::from(red.y),
            f64::from(red.y + red.height.saturating_sub(crop_h)),
        );
        Ok(Self {
            canvas,
            red,
            crop: Size::new(crop_w, crop_h),
            rail_x,
            rail_y,
            aspect,
        })
    }

    /// True when the crop could not use the full zone height (zone narrower than the aspect).
    pub fn is_width_limited(&self) -> bool {
        self.rail_y.1 > self.rail_y.0
    }

    pub fn crop_w(&self) -> f64 {
        f64::from(self.crop.width)
    }

    pub fn crop_h(&self) -> f64 {
        f64::from(self.crop.height)
    }

    /// Range of the viewport *centre* along x.
    pub fn center_rail_x(&self) -> (f64, f64) {
        let half = self.crop_w() / 2.0;
        (self.rail_x.0 + half, self.rail_x.1 + half)
    }

    /// Range of the viewport *centre* along y.
    pub fn center_rail_y(&self) -> (f64, f64) {
        let half = self.crop_h() / 2.0;
        (self.rail_y.0 + half, self.rail_y.1 + half)
    }

    pub fn clamp_left(&self, left: f64) -> f64 {
        clamp_finite(left, self.rail_x.0, self.rail_x.1)
    }

    pub fn clamp_top(&self, top: f64) -> f64 {
        clamp_finite(top, self.rail_y.0, self.rail_y.1)
    }

    /// The viewport whose centre is as close as possible to `(cx, cy)` while staying on the rail.
    pub fn viewport_centered_at(&self, cx: f64, cy: f64) -> RectF {
        let left = self.clamp_left(cx - self.crop_w() / 2.0);
        let top = self.clamp_top(cy - self.crop_h() / 2.0);
        RectF::new(left, top, self.crop_w(), self.crop_h())
    }

    pub fn red_rect(&self) -> RectF {
        self.red.to_rect_f()
    }

    pub fn red_center(&self) -> PointF {
        self.red_rect().center()
    }

    /// Whether a canvas point lies inside the Red Zone (detection masking).
    pub fn zone_contains(&self, x: f64, y: f64) -> bool {
        self.red.contains(x, y)
    }
}

fn clamp_finite(value: f64, min: f64, max: f64) -> f64 {
    if value.is_finite() {
        value.clamp(min, max.max(min))
    } else {
        min
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HD: Size = Size::new(1920, 1080);

    fn resolve(canvas: Size, zone: NormRect, aspect: AspectRatio) -> ViewportGeometry {
        ViewportGeometry::resolve(canvas, zone, aspect).unwrap()
    }

    #[test]
    fn full_canvas_1080p_is_a_608x1080_crop() {
        let g = resolve(HD, NormRect::FULL, AspectRatio::Portrait9x16);
        assert_eq!(g.red, PixelRect::new(0, 0, 1920, 1080));
        assert_eq!(g.crop, Size::new(608, 1080));
        assert_eq!(g.rail_x, (0.0, 1312.0));
        assert_eq!(g.rail_y, (0.0, 0.0));
        assert!(!g.is_width_limited());
    }

    #[test]
    fn crop_height_follows_red_zone_height() {
        let zone = NormRect::new(0.1, 0.25, 0.8, 0.5).unwrap();
        let g = resolve(HD, zone, AspectRatio::Portrait9x16);
        assert_eq!(g.red, PixelRect::new(192, 270, 1536, 540));
        assert_eq!(g.crop.height, 540);
        assert_eq!(g.crop.width, round_even(540.0 * 9.0 / 16.0));
        assert_eq!(g.rail_x, (192.0, f64::from(192 + 1536 - g.crop.width)));
    }

    #[test]
    fn one_normalized_zone_scales_across_resolutions() {
        let zone = NormRect::new(0.125, 0.2, 0.75, 0.6).unwrap();
        for (canvas, expected_h) in [
            (Size::new(1280, 720), 432),
            (HD, 648),
            (Size::new(3840, 2160), 1296),
        ] {
            let g = resolve(canvas, zone, AspectRatio::Portrait9x16);
            assert_eq!(g.crop.height, expected_h, "{canvas:?}");
            // crop_w / W = zone_h × (9/16) × (H/W) for a 16:9 canvas.
            let relative = f64::from(g.crop.width) / f64::from(canvas.width);
            assert!(
                (relative - 0.6 * (9.0 / 16.0) * (9.0 / 16.0)).abs() < 0.005,
                "{relative}"
            );
        }
    }

    #[test]
    fn crop_dimensions_are_always_even() {
        for (w, h) in [(1281, 721), (1919, 1079), (641, 359), (3841, 2161)] {
            for aspect in AspectRatio::ALL {
                let g = resolve(Size::new(w, h), NormRect::FULL, aspect);
                assert_eq!(g.crop.width % 2, 0, "{w}x{h} {aspect:?}");
                assert_eq!(g.crop.height % 2, 0, "{w}x{h} {aspect:?}");
                assert!(g.crop.width <= g.red.width && g.crop.height <= g.red.height);
            }
        }
    }

    #[test]
    fn narrow_zone_becomes_width_limited_with_vertical_travel() {
        let zone = NormRect::new(0.4, 0.0, 0.2, 1.0).unwrap();
        let g = resolve(HD, zone, AspectRatio::Portrait9x16);
        assert_eq!(g.red.width, 384);
        assert_eq!(g.crop, Size::new(384, 682));
        assert!(g.is_width_limited());
        assert_eq!(g.rail_x.0, g.rail_x.1);
        assert_eq!(g.rail_y, (0.0, 398.0));
    }

    #[test]
    fn square_and_portrait_aspects() {
        assert_eq!(
            resolve(HD, NormRect::FULL, AspectRatio::Square).crop,
            Size::new(1080, 1080)
        );
        assert_eq!(
            resolve(HD, NormRect::FULL, AspectRatio::Portrait4x5).crop,
            Size::new(864, 1080)
        );
        assert_eq!(
            resolve(HD, NormRect::FULL, AspectRatio::Portrait3x4).crop,
            Size::new(810, 1080)
        );
    }

    #[test]
    fn viewport_is_clamped_to_the_pan_rail() {
        let zone = NormRect::new(0.1, 0.0, 0.8, 1.0).unwrap();
        let g = resolve(HD, zone, AspectRatio::Portrait9x16);
        let left = g.viewport_centered_at(0.0, 540.0);
        assert_eq!(left.x, g.rail_x.0);
        let right = g.viewport_centered_at(10_000.0, 540.0);
        assert_eq!(right.x, g.rail_x.1);
        assert!(right.right() <= f64::from(g.red.right()));
        let nan = g.viewport_centered_at(f64::NAN, f64::NAN);
        assert_eq!((nan.x, nan.y), (g.rail_x.0, g.rail_y.0));
    }

    #[test]
    fn invalid_zones_are_rejected() {
        assert_eq!(
            NormRect::new(f64::NAN, 0.0, 1.0, 1.0),
            Err(GeometryError::NonFinite)
        );
        assert!(matches!(
            NormRect::new(0.5, 0.0, 0.6, 1.0),
            Err(GeometryError::OutOfBounds { .. })
        ));
        assert!(matches!(
            NormRect::new(-0.1, 0.0, 0.5, 1.0),
            Err(GeometryError::OutOfBounds { .. })
        ));
        assert!(matches!(
            NormRect::new(0.0, 0.0, 0.001, 1.0),
            Err(GeometryError::ZoneTooSmall { .. })
        ));
        assert!(matches!(
            ViewportGeometry::resolve(
                Size::new(1, 1080),
                NormRect::FULL,
                AspectRatio::Portrait9x16
            ),
            Err(GeometryError::CanvasTooSmall { .. })
        ));
    }

    #[test]
    fn float_round_trip_noise_is_tolerated() {
        assert!(NormRect::new(0.3, 0.0, 0.7 + 1e-9, 1.0).is_ok());
        assert!(NormPoint::new(1.0 + 1e-9, -1e-9).is_ok());
    }

    #[test]
    fn sanitize_repairs_dragged_rectangles() {
        let r = NormRect {
            x: 0.9,
            y: -0.2,
            w: 0.5,
            h: 0.001,
        }
        .sanitized();
        assert!(r.validate().is_ok());
        assert_eq!(r.w, 0.5);
        assert!((r.x - 0.5).abs() < 1e-12);
        assert_eq!(r.y, 0.0);
        assert_eq!(r.h, MIN_ZONE_FRACTION);
        assert_eq!(
            NormRect {
                x: f64::INFINITY,
                y: 0.0,
                w: 1.0,
                h: 1.0
            }
            .sanitized(),
            NormRect::FULL
        );
    }

    #[test]
    fn output_sizes_match_social_presets() {
        assert_eq!(
            AspectRatio::Portrait9x16.output_size(1080),
            Size::new(1080, 1920)
        );
        assert_eq!(
            AspectRatio::Portrait9x16.output_size(720),
            Size::new(720, 1280)
        );
        assert_eq!(
            AspectRatio::Portrait9x16.output_size(2160),
            Size::new(2160, 3840)
        );
        assert_eq!(
            AspectRatio::Portrait4x5.output_size(1080),
            Size::new(1080, 1350)
        );
        assert_eq!(
            AspectRatio::Portrait3x4.output_size(1080),
            Size::new(1080, 1440)
        );
        assert_eq!(AspectRatio::Square.output_size(1081), Size::new(1080, 1080));
    }

    #[test]
    fn rounding_helpers() {
        assert_eq!(round_even(607.5), 608);
        assert_eq!(round_even(405.0), 406);
        assert_eq!(round_even(404.9), 404);
        assert_eq!(round_even(1.0), 2);
        assert_eq!(round_even(f64::NAN), 2);
        assert_eq!(floor_even(1081), 1080);
        assert_eq!(floor_even(1080), 1080);
    }

    #[test]
    fn aspect_serializes_as_ratio_labels() {
        for aspect in AspectRatio::ALL {
            let json = serde_json::to_string(&aspect).unwrap();
            assert_eq!(json, format!("\"{}\"", aspect.label()));
        }
    }

    #[test]
    fn normalized_point_round_trip() {
        let p = NormPoint::new(0.25, 0.75).unwrap();
        let px = p.to_pixels(HD);
        assert_eq!(px, PointF::new(480.0, 810.0));
        assert_eq!(NormPoint::from_pixels(px, HD), p);
        assert!(NormRect::FULL.contains(p));
    }
}
