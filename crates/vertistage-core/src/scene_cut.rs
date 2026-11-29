//! Hard scene-cut detector.
//!
//! Multi-camera switchers and edited online videos cut between shots; panning the viewport
//! across a cut looks broken, so the gimbal snaps instead. A cut is declared when *both* the
//! luminance histogram and the spatial thumbnail of consecutive analysed frames change sharply:
//! fast pans change the thumbnail but not the histogram, lighting drifts change the histogram
//! slowly, so requiring both keeps false positives low.

use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::frame::Frame;

const THUMB_W: usize = 64;
const THUMB_H: usize = 36;
const BINS: usize = 32;
/// Samples per thumbnail cell along each axis.
const CELL_SAMPLES: u32 = 3;

/// Scene-cut detection settings (persisted in profiles).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase")]
pub struct SceneCutParams {
    pub enabled: bool,
    /// `0.0` reacts only to obvious cuts, `1.0` is very sensitive.
    pub sensitivity: f64,
    /// Minimum time between two detected cuts.
    pub cooldown_ms: u32,
}

impl Default for SceneCutParams {
    fn default() -> Self {
        Self {
            enabled: true,
            sensitivity: 0.5,
            cooldown_ms: 500,
        }
    }
}

impl SceneCutParams {
    /// `(histogram, thumbnail)` difference thresholds for the configured sensitivity.
    pub fn thresholds(&self) -> (f64, f64) {
        let s = if self.sensitivity.is_finite() {
            self.sensitivity.clamp(0.0, 1.0)
        } else {
            0.5
        };
        (0.55 - 0.40 * s, 0.30 - 0.22 * s)
    }
}

/// Measurements for one analysed frame.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneCutScore {
    /// Total-variation distance between luminance histograms (`0.0..=1.0`).
    pub histogram: f64,
    /// Mean absolute difference between luminance thumbnails (`0.0..=1.0`).
    pub thumbnail: f64,
    pub cut: bool,
}

struct Thumbnail {
    luma: Vec<u8>,
    histogram: [f64; BINS],
}

/// Stateful cut detector fed with the frames the analysis thread processes.
pub struct SceneCutDetector {
    params: SceneCutParams,
    previous: Option<Thumbnail>,
    last_cut: Option<Duration>,
}

impl std::fmt::Debug for SceneCutDetector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SceneCutDetector")
            .field("params", &self.params)
            .field("last_cut", &self.last_cut)
            .finish_non_exhaustive()
    }
}

impl SceneCutDetector {
    pub fn new(params: SceneCutParams) -> Self {
        Self {
            params,
            previous: None,
            last_cut: None,
        }
    }

    pub fn params(&self) -> &SceneCutParams {
        &self.params
    }

    pub fn set_params(&mut self, params: SceneCutParams) {
        self.params = params;
    }

    /// Forgets history (new source, seek).
    pub fn reset(&mut self) {
        self.previous = None;
        self.last_cut = None;
    }

    /// Compares `frame` with the previously processed frame.
    pub fn process(&mut self, frame: &Frame) -> SceneCutScore {
        let current = thumbnail(frame);
        let Some(previous) = self.previous.replace(current) else {
            return SceneCutScore::default();
        };
        let (histogram, thumbnail) = match &self.previous {
            Some(current) => differences(&previous, current),
            None => (0.0, 0.0),
        };

        let (hist_threshold, thumb_threshold) = self.params.thresholds();
        let cooled_down = self.last_cut.is_none_or(|last| {
            frame.pts().saturating_sub(last)
                >= Duration::from_millis(u64::from(self.params.cooldown_ms))
        });
        let cut = self.params.enabled
            && cooled_down
            && histogram >= hist_threshold
            && thumbnail >= thumb_threshold;
        if cut {
            self.last_cut = Some(frame.pts());
        }
        SceneCutScore {
            histogram,
            thumbnail,
            cut,
        }
    }
}

/// `(histogram total-variation distance, mean absolute thumbnail difference)`, both `0..=1`.
fn differences(previous: &Thumbnail, current: &Thumbnail) -> (f64, f64) {
    let histogram = 0.5
        * previous
            .histogram
            .iter()
            .zip(current.histogram.iter())
            .map(|(a, b)| (a - b).abs())
            .sum::<f64>();
    let thumbnail = previous
        .luma
        .iter()
        .zip(current.luma.iter())
        .map(|(a, b)| f64::from(a.abs_diff(*b)))
        .sum::<f64>()
        / (255.0 * current.luma.len().max(1) as f64);
    (histogram, thumbnail)
}

/// Downscales the frame to a 64×36 luminance thumbnail and its normalized histogram.
fn thumbnail(frame: &Frame) -> Thumbnail {
    let (w, h) = (frame.width(), frame.height());
    let mut luma = Vec::with_capacity(THUMB_W * THUMB_H);
    let mut histogram = [0.0f64; BINS];
    for ty in 0..THUMB_H as u32 {
        for tx in 0..THUMB_W as u32 {
            let mut sum = 0u32;
            let mut count = 0u32;
            for sy in 0..CELL_SAMPLES {
                for sx in 0..CELL_SAMPLES {
                    // Sample points spread evenly inside the cell.
                    let fx = (u64::from(tx) * u64::from(CELL_SAMPLES) + u64::from(sx)) * 2 + 1;
                    let fy = (u64::from(ty) * u64::from(CELL_SAMPLES) + u64::from(sy)) * 2 + 1;
                    let x =
                        (fx * u64::from(w) / (2 * THUMB_W as u64 * u64::from(CELL_SAMPLES))) as u32;
                    let y =
                        (fy * u64::from(h) / (2 * THUMB_H as u64 * u64::from(CELL_SAMPLES))) as u32;
                    if let Some([r, g, b]) = frame.rgb_at(x.min(w - 1), y.min(h - 1)) {
                        sum += luminance(r, g, b);
                        count += 1;
                    }
                }
            }
            let value = sum.checked_div(count).map_or(0, |mean| mean.min(255) as u8);
            luma.push(value);
            histogram[usize::from(value) * BINS / 256] += 1.0;
        }
    }
    let total = luma.len().max(1) as f64;
    for bin in &mut histogram {
        *bin /= total;
    }
    Thumbnail { luma, histogram }
}

/// Integer Rec.601 luma.
fn luminance(r: u8, g: u8, b: u8) -> u32 {
    (77 * u32::from(r) + 150 * u32::from(g) + 29 * u32::from(b)) >> 8
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{PixelFormat, frame_len};

    fn frame_from(f: impl Fn(u32, u32) -> u8, pts_ms: u64) -> Frame {
        let (w, h) = (320u32, 180u32);
        let mut data = vec![0u8; frame_len(w, h, PixelFormat::Rgb8)];
        for y in 0..h {
            for x in 0..w {
                let v = f(x, y);
                let i = ((y * w + x) * 3) as usize;
                data[i..i + 3].copy_from_slice(&[v, v, v]);
            }
        }
        Frame::new(w, h, PixelFormat::Rgb8, data, Duration::from_millis(pts_ms)).unwrap()
    }

    fn gradient(offset: u32) -> impl Fn(u32, u32) -> u8 {
        move |x, y| ((x + y + offset) % 200) as u8
    }

    #[test]
    fn identical_frames_are_not_cuts() {
        let mut d = SceneCutDetector::new(SceneCutParams::default());
        assert!(!d.process(&frame_from(gradient(0), 0)).cut);
        let score = d.process(&frame_from(gradient(0), 40));
        assert!(!score.cut);
        assert_eq!(score.histogram, 0.0);
        assert_eq!(score.thumbnail, 0.0);
    }

    #[test]
    fn small_motion_and_noise_are_not_cuts() {
        let mut d = SceneCutDetector::new(SceneCutParams {
            sensitivity: 1.0,
            ..SceneCutParams::default()
        });
        d.process(&frame_from(gradient(0), 0));
        for i in 1..30u32 {
            let score = d.process(&frame_from(gradient(i * 3), u64::from(i) * 40));
            assert!(!score.cut, "frame {i}: {score:?}");
        }
    }

    #[test]
    fn dark_to_bright_shot_change_is_a_cut() {
        let mut d = SceneCutDetector::new(SceneCutParams::default());
        d.process(&frame_from(|x, _| (x % 40) as u8, 0));
        let score = d.process(&frame_from(|_, y| 180 + (y % 60) as u8, 40));
        assert!(score.cut, "{score:?}");
    }

    #[test]
    fn gradual_lighting_ramp_is_not_a_cut() {
        let mut d = SceneCutDetector::new(SceneCutParams::default());
        for i in 0..60u32 {
            let score = d.process(&frame_from(
                move |x, _| (40 + i * 3 + x % 20) as u8,
                u64::from(i) * 40,
            ));
            assert!(!score.cut, "step {i}: {score:?}");
        }
    }

    #[test]
    fn cooldown_suppresses_back_to_back_cuts() {
        let mut d = SceneCutDetector::new(SceneCutParams {
            cooldown_ms: 500,
            ..SceneCutParams::default()
        });
        let dark = |pts| frame_from(|x, _| (x % 30) as u8, pts);
        let bright = |pts| frame_from(|_, y| 200 + (y % 50) as u8, pts);
        d.process(&dark(0));
        assert!(d.process(&bright(40)).cut);
        assert!(!d.process(&dark(80)).cut, "inside cooldown");
        assert!(d.process(&bright(700)).cut, "after cooldown");
    }

    #[test]
    fn disabled_detector_never_fires() {
        let mut d = SceneCutDetector::new(SceneCutParams {
            enabled: false,
            ..SceneCutParams::default()
        });
        d.process(&frame_from(|_, _| 0, 0));
        assert!(!d.process(&frame_from(|_, _| 255, 40)).cut);
    }

    #[test]
    fn sensitivity_lowers_thresholds() {
        let low = SceneCutParams {
            sensitivity: 0.0,
            ..SceneCutParams::default()
        }
        .thresholds();
        let high = SceneCutParams {
            sensitivity: 1.0,
            ..SceneCutParams::default()
        }
        .thresholds();
        assert!(high.0 < low.0 && high.1 < low.1);
    }
}
