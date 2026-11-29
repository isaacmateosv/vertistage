//! Colour tools for subject locking: HSV conversion, outfit-colour ranges (eyedropper lock) and
//! appearance signatures used to re-identify a person after occlusion.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::frame::Frame;
use crate::geometry::PixelRect;

/// Saturation below which a colour is treated as achromatic (white, grey, black clothing).
pub const ACHROMATIC_SATURATION: f32 = 0.18;
/// Default number of pixels sampled per region.
pub const DEFAULT_SAMPLE_BUDGET: u32 = 1600;

const HUE_BINS: usize = 12;
const SAT_BINS: usize = 3;
const VALUE_BINS: usize = 4;
const HIST_BINS: usize = HUE_BINS * SAT_BINS + VALUE_BINS;

/// A colour in HSV space: hue in degrees `0.0..360.0`, saturation and value in `0.0..=1.0`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Hsv {
    pub h: f32,
    pub s: f32,
    pub v: f32,
}

/// Converts 8-bit RGB to HSV.
pub fn rgb_to_hsv([r, g, b]: [u8; 3]) -> Hsv {
    let (r, g, b) = (
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
    );
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let h = if delta <= f32::EPSILON {
        0.0
    } else if max == r {
        60.0 * ((g - b) / delta).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };
    let s = if max <= f32::EPSILON {
        0.0
    } else {
        delta / max
    };
    Hsv {
        h: h.rem_euclid(360.0),
        s,
        v: max,
    }
}

/// Shortest angular distance between two hues, in degrees.
pub fn hue_distance(a: f32, b: f32) -> f32 {
    let d = (a - b).rem_euclid(360.0);
    d.min(360.0 - d)
}

/// An HSV colour range picked with the eyedropper (outfit lock).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HsvRange {
    /// Centre hue in degrees.
    pub hue: f32,
    /// Accepted hue deviation in degrees (ignored for achromatic ranges).
    pub hue_tolerance: f32,
    pub sat_min: f32,
    pub sat_max: f32,
    pub val_min: f32,
    pub val_max: f32,
}

impl HsvRange {
    /// Default tolerances used by the eyedropper.
    pub const DEFAULT_HUE_TOLERANCE: f32 = 14.0;
    pub const DEFAULT_SAT_TOLERANCE: f32 = 0.30;
    pub const DEFAULT_VAL_TOLERANCE: f32 = 0.35;

    /// A range centred on a sampled colour.
    pub fn around(sample: Hsv, hue_tolerance: f32, sat_tolerance: f32, val_tolerance: f32) -> Self {
        Self {
            hue: sample.h,
            hue_tolerance,
            sat_min: sample.s - sat_tolerance,
            sat_max: sample.s + sat_tolerance,
            val_min: sample.v - val_tolerance,
            val_max: sample.v + val_tolerance,
        }
        .sanitized()
    }

    /// Range around a sample with the default eyedropper tolerances. Achromatic samples get a
    /// saturation ceiling so grey suits do not match every desaturated pixel of the stage.
    pub fn from_sample(sample: Hsv) -> Self {
        let mut range = Self::around(
            sample,
            Self::DEFAULT_HUE_TOLERANCE,
            Self::DEFAULT_SAT_TOLERANCE,
            Self::DEFAULT_VAL_TOLERANCE,
        );
        if sample.s < ACHROMATIC_SATURATION {
            range.sat_min = 0.0;
            range.sat_max = ACHROMATIC_SATURATION;
        }
        range
    }

    /// Whether hue is irrelevant for this range (it only covers near-grey colours).
    pub fn is_achromatic(&self) -> bool {
        self.sat_max <= ACHROMATIC_SATURATION
    }

    pub fn contains(&self, c: Hsv) -> bool {
        (self.sat_min..=self.sat_max).contains(&c.s)
            && (self.val_min..=self.val_max).contains(&c.v)
            && (self.is_achromatic() || hue_distance(c.h, self.hue) <= self.hue_tolerance)
    }

    /// Copy with every bound forced into its valid domain.
    #[must_use]
    pub fn sanitized(self) -> Self {
        let unit = |v: f32| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        let (sat_min, sat_max) = ordered(unit(self.sat_min), unit(self.sat_max));
        let (val_min, val_max) = ordered(unit(self.val_min), unit(self.val_max));
        Self {
            hue: if self.hue.is_finite() {
                self.hue.rem_euclid(360.0)
            } else {
                0.0
            },
            hue_tolerance: if self.hue_tolerance.is_finite() {
                self.hue_tolerance.clamp(1.0, 180.0)
            } else {
                15.0
            },
            sat_min,
            sat_max,
            val_min,
            val_max,
        }
    }
}

fn ordered(a: f32, b: f32) -> (f32, f32) {
    if a <= b { (a, b) } else { (b, a) }
}

/// Iterates over evenly spread sample positions inside `rect`, at most about `budget` of them.
fn sample_positions(
    frame: &Frame,
    rect: PixelRect,
    budget: u32,
) -> impl Iterator<Item = (u32, u32)> {
    let x1 = rect.right().min(frame.width());
    let y1 = rect.bottom().min(frame.height());
    let x0 = rect.x.min(x1);
    let y0 = rect.y.min(y1);
    let area = u64::from(x1 - x0) * u64::from(y1 - y0);
    let step = ((area as f64 / f64::from(budget.max(1))).sqrt().ceil() as u32).max(1);
    (y0..y1)
        .step_by(step as usize)
        .flat_map(move |y| (x0..x1).step_by(step as usize).map(move |x| (x, y)))
}

/// Fraction of sampled pixels inside `rect` whose colour lies in `range`.
pub fn color_ratio(frame: &Frame, rect: PixelRect, range: &HsvRange) -> f32 {
    let mut total = 0u32;
    let mut hits = 0u32;
    for (x, y) in sample_positions(frame, rect, DEFAULT_SAMPLE_BUDGET) {
        if let Some(rgb) = frame.rgb_at(x, y) {
            total += 1;
            if range.contains(rgb_to_hsv(rgb)) {
                hits += 1;
            }
        }
    }
    if total == 0 {
        0.0
    } else {
        hits as f32 / total as f32
    }
}

/// Average colour in a `(2r+1)²` window around a point (eyedropper). Averaging happens in RGB to
/// avoid hue wrap-around artefacts.
pub fn sample_hsv(frame: &Frame, x: u32, y: u32, radius: u32) -> Option<Hsv> {
    if x >= frame.width() || y >= frame.height() {
        return None;
    }
    let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
    let ys = y.saturating_sub(radius)..=(y.saturating_add(radius)).min(frame.height() - 1);
    for sy in ys {
        let xs = x.saturating_sub(radius)..=(x.saturating_add(radius)).min(frame.width() - 1);
        for sx in xs {
            if let Some([pr, pg, pb]) = frame.rgb_at(sx, sy) {
                r += u64::from(pr);
                g += u64::from(pg);
                b += u64::from(pb);
                n += 1;
            }
        }
    }
    if n == 0 {
        return None;
    }
    let avg = |v: u64| (v / n).min(255) as u8;
    Some(rgb_to_hsv([avg(r), avg(g), avg(b)]))
}

/// Normalized hue–saturation histogram with extra value bins for achromatic pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct HsHistogram {
    bins: [f32; HIST_BINS],
}

impl HsHistogram {
    /// Histogram of the sampled pixels in `rect`; `None` when the region has no pixels.
    pub fn from_region(frame: &Frame, rect: PixelRect) -> Option<Self> {
        let mut bins = [0.0f32; HIST_BINS];
        let mut total = 0.0f32;
        for (x, y) in sample_positions(frame, rect, DEFAULT_SAMPLE_BUDGET) {
            let Some(rgb) = frame.rgb_at(x, y) else {
                continue;
            };
            let c = rgb_to_hsv(rgb);
            let index = if c.s < ACHROMATIC_SATURATION {
                HUE_BINS * SAT_BINS + ((c.v * VALUE_BINS as f32) as usize).min(VALUE_BINS - 1)
            } else {
                let hue = ((c.h / 360.0 * HUE_BINS as f32) as usize).min(HUE_BINS - 1);
                let sat_span = 1.0 - ACHROMATIC_SATURATION;
                let sat = (((c.s - ACHROMATIC_SATURATION) / sat_span * SAT_BINS as f32) as usize)
                    .min(SAT_BINS - 1);
                hue * SAT_BINS + sat
            };
            bins[index] += 1.0;
            total += 1.0;
        }
        if total == 0.0 {
            return None;
        }
        for bin in &mut bins {
            *bin /= total;
        }
        Some(Self { bins })
    }

    /// Bhattacharyya coefficient: `1.0` for identical distributions, `0.0` for disjoint ones.
    pub fn similarity(&self, other: &Self) -> f32 {
        self.bins
            .iter()
            .zip(other.bins.iter())
            .map(|(a, b)| (a * b).sqrt())
            .sum::<f32>()
            .clamp(0.0, 1.0)
    }

    /// Exponential blend towards `other` (`weight` = share of the new observation).
    pub fn blend(&mut self, other: &Self, weight: f32) {
        let w = weight.clamp(0.0, 1.0);
        for (mine, theirs) in self.bins.iter_mut().zip(other.bins.iter()) {
            *mine = *mine * (1.0 - w) + theirs * w;
        }
    }
}

/// Upper- and lower-body colour distributions of a person, for re-identification.
#[derive(Debug, Clone, PartialEq)]
pub struct AppearanceSignature {
    upper: HsHistogram,
    lower: HsHistogram,
}

impl AppearanceSignature {
    /// Signature of the person inside `person` (a detection box in canvas pixels): the torso
    /// excludes the head, the lower region covers the legs.
    pub fn from_person(frame: &Frame, person: PixelRect) -> Option<Self> {
        let upper = HsHistogram::from_region(frame, torso_region(person))?;
        let lower = HsHistogram::from_region(frame, sub_rect(person, 0.25, 0.55, 0.75, 0.92))
            .unwrap_or_else(|| upper.clone());
        Some(Self { upper, lower })
    }

    /// Weighted similarity (`0.0..=1.0`); the torso carries most of the identity.
    pub fn similarity(&self, other: &Self) -> f32 {
        0.6 * self.upper.similarity(&other.upper) + 0.4 * self.lower.similarity(&other.lower)
    }

    pub fn blend(&mut self, other: &Self, weight: f32) {
        self.upper.blend(&other.upper, weight);
        self.lower.blend(&other.lower, weight);
    }
}

/// The torso region of a person box (where the outfit colour is sampled).
pub fn torso_region(person: PixelRect) -> PixelRect {
    sub_rect(person, 0.2, 0.18, 0.8, 0.52)
}

/// Sub-rectangle from fractional edges of `rect`.
fn sub_rect(rect: PixelRect, fx0: f32, fy0: f32, fx1: f32, fy1: f32) -> PixelRect {
    let at = |origin: u32, extent: u32, f: f32| origin + (extent as f32 * f).round() as u32;
    let x0 = at(rect.x, rect.width, fx0);
    let y0 = at(rect.y, rect.height, fy0);
    let x1 = at(rect.x, rect.width, fx1).max(x0);
    let y1 = at(rect.y, rect.height, fy1).max(y0);
    PixelRect::new(x0, y0, x1 - x0, y1 - y0)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::frame::{PixelFormat, frame_len};

    /// 100×100 frame painted by `f`.
    fn painted(f: impl Fn(u32, u32) -> [u8; 3]) -> Frame {
        let (w, h) = (100u32, 100u32);
        let mut data = vec![0u8; frame_len(w, h, PixelFormat::Rgb8)];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 3) as usize;
                data[i..i + 3].copy_from_slice(&f(x, y));
            }
        }
        Frame::new(w, h, PixelFormat::Rgb8, data, Duration::ZERO).unwrap()
    }

    #[test]
    fn converts_primary_colours() {
        let check = |rgb, h: f32, s: f32, v: f32| {
            let c = rgb_to_hsv(rgb);
            assert!(
                (c.h - h).abs() < 0.5 && (c.s - s).abs() < 0.01 && (c.v - v).abs() < 0.01,
                "{rgb:?} → {c:?}"
            );
        };
        check([255, 0, 0], 0.0, 1.0, 1.0);
        check([0, 255, 0], 120.0, 1.0, 1.0);
        check([0, 0, 255], 240.0, 1.0, 1.0);
        check([255, 220, 0], 51.8, 1.0, 1.0);
        check([128, 128, 128], 0.0, 0.0, 0.502);
        check([0, 0, 0], 0.0, 0.0, 0.0);
        check([255, 0, 128], 329.9, 1.0, 1.0);
    }

    #[test]
    fn hue_ranges_wrap_around_red() {
        let range = HsvRange {
            hue: 355.0,
            hue_tolerance: 10.0,
            sat_min: 0.3,
            sat_max: 1.0,
            val_min: 0.2,
            val_max: 1.0,
        };
        assert!(range.contains(Hsv {
            h: 3.0,
            s: 0.8,
            v: 0.8
        }));
        assert!(range.contains(Hsv {
            h: 348.0,
            s: 0.8,
            v: 0.8
        }));
        assert!(!range.contains(Hsv {
            h: 20.0,
            s: 0.8,
            v: 0.8
        }));
        assert!(!range.contains(Hsv {
            h: 0.0,
            s: 0.1,
            v: 0.8
        }));
    }

    #[test]
    fn achromatic_samples_ignore_hue() {
        let grey = rgb_to_hsv([140, 140, 145]);
        let range = HsvRange::from_sample(grey);
        assert!(range.is_achromatic());
        assert!(range.contains(rgb_to_hsv([150, 145, 140])));
        assert!(!range.contains(rgb_to_hsv([200, 40, 40])));
    }

    #[test]
    fn color_ratio_measures_outfit_coverage() {
        let frame = painted(|x, _| {
            if x < 50 {
                [240, 200, 20]
            } else {
                [30, 60, 200]
            }
        });
        let yellow = HsvRange::from_sample(rgb_to_hsv([240, 200, 20]));
        let full = PixelRect::new(0, 0, 100, 100);
        let ratio = color_ratio(&frame, full, &yellow);
        assert!((ratio - 0.5).abs() < 0.05, "{ratio}");
        assert_eq!(
            color_ratio(&frame, PixelRect::new(60, 0, 40, 100), &yellow),
            0.0
        );
        assert_eq!(
            color_ratio(&frame, PixelRect::new(200, 200, 10, 10), &yellow),
            0.0
        );
    }

    #[test]
    fn eyedropper_averages_a_window() {
        let frame = painted(|x, _| if x % 2 == 0 { [200, 0, 0] } else { [180, 0, 0] });
        let c = sample_hsv(&frame, 50, 50, 2).unwrap();
        assert!(
            c.h < 1.0 && c.s > 0.99 && (c.v - 0.745).abs() < 0.02,
            "{c:?}"
        );
        assert!(sample_hsv(&frame, 100, 0, 2).is_none());
        assert!(sample_hsv(&frame, 0, 0, 3).is_some());
    }

    #[test]
    fn signatures_distinguish_outfits() {
        // Left person: yellow top, black trousers. Right person: blue top, grey trousers.
        let frame = painted(|x, y| match (x < 50, y < 50) {
            (true, true) => [235, 200, 30],
            (true, false) => [20, 20, 20],
            (false, true) => [30, 70, 210],
            (false, false) => [120, 120, 120],
        });
        let left = AppearanceSignature::from_person(&frame, PixelRect::new(0, 0, 50, 100)).unwrap();
        let right =
            AppearanceSignature::from_person(&frame, PixelRect::new(50, 0, 50, 100)).unwrap();
        assert!(left.similarity(&left) > 0.99);
        assert!(left.similarity(&right) < 0.2, "{}", left.similarity(&right));

        let mut blended = left.clone();
        blended.blend(&right, 0.5);
        assert!(blended.similarity(&left) > left.similarity(&right));
    }

    #[test]
    fn sanitized_ranges_are_ordered_and_bounded() {
        let r = HsvRange {
            hue: -30.0,
            hue_tolerance: 500.0,
            sat_min: 0.9,
            sat_max: -1.0,
            val_min: f32::NAN,
            val_max: 2.0,
        }
        .sanitized();
        assert_eq!(r.hue, 330.0);
        assert_eq!(r.hue_tolerance, 180.0);
        assert_eq!((r.sat_min, r.sat_max), (0.0, 0.9));
        assert_eq!((r.val_min, r.val_max), (0.0, 1.0));
    }
}
