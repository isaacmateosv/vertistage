//! Person detection: model-agnostic pre- and post-processing plus the ONNX Runtime backend.
//!
//! Detection always runs on the Red Zone sub-frame ([`Detector::detect`] receives it as the
//! `roi`), and [`mask_to_zone`] drops any box whose centre falls outside the zone, so the
//! audience or off-stage movement can never hijack tracking.

mod ep;
mod letterbox;
#[cfg(feature = "onnx")]
mod onnx;
mod postprocess;

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use self::ep::ExecutionProvider;
pub use self::letterbox::{Letterbox, PAD_VALUE, Preprocessor};
#[cfg(feature = "onnx")]
pub use self::onnx::{OnnxDetector, OnnxOptions, set_runtime_library};
pub use self::postprocess::{OutputLayout, decode, expected_anchors, nms};
use crate::frame::Frame;
use crate::geometry::{PixelRect, Size};

/// COCO class id of "person", the default (and usually only) tracked class.
pub const PERSON_CLASS: u32 = 0;

/// Axis-aligned box in canvas pixels: `(x1, y1)` top-left, `(x2, y2)` bottom-right.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct BBox {
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
}

impl BBox {
    /// Creates a box from two corners in any order.
    pub fn new(x1: f32, y1: f32, x2: f32, y2: f32) -> Self {
        Self {
            x1: x1.min(x2),
            y1: y1.min(y2),
            x2: x1.max(x2),
            y2: y1.max(y2),
        }
    }

    /// Creates a box from its centre and size (YOLO `cx, cy, w, h`).
    pub fn from_center(cx: f32, cy: f32, w: f32, h: f32) -> Self {
        Self::new(cx - w / 2.0, cy - h / 2.0, cx + w / 2.0, cy + h / 2.0)
    }

    pub fn width(&self) -> f32 {
        (self.x2 - self.x1).max(0.0)
    }

    pub fn height(&self) -> f32 {
        (self.y2 - self.y1).max(0.0)
    }

    pub fn area(&self) -> f32 {
        self.width() * self.height()
    }

    pub fn center(&self) -> (f32, f32) {
        ((self.x1 + self.x2) / 2.0, (self.y1 + self.y2) / 2.0)
    }

    /// Finite coordinates and a positive area.
    pub fn is_valid(&self) -> bool {
        [self.x1, self.y1, self.x2, self.y2]
            .iter()
            .all(|v| v.is_finite())
            && self.width() > 0.0
            && self.height() > 0.0
    }

    /// Intersection over union (`0.0..=1.0`).
    pub fn iou(&self, other: &Self) -> f32 {
        let iw = (self.x2.min(other.x2) - self.x1.max(other.x1)).max(0.0);
        let ih = (self.y2.min(other.y2) - self.y1.max(other.y1)).max(0.0);
        let intersection = iw * ih;
        let union = self.area() + other.area() - intersection;
        if union > 0.0 {
            (intersection / union).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        (self.x1..=self.x2).contains(&x) && (self.y1..=self.y2).contains(&y)
    }

    #[must_use]
    pub fn translate(self, dx: f32, dy: f32) -> Self {
        Self {
            x1: self.x1 + dx,
            y1: self.y1 + dy,
            x2: self.x2 + dx,
            y2: self.y2 + dy,
        }
    }

    /// Intersects the box with a pixel rectangle.
    #[must_use]
    pub fn clip_to(self, rect: PixelRect) -> Self {
        let (x0, y0) = (rect.x as f32, rect.y as f32);
        let (x1, y1) = (rect.right() as f32, rect.bottom() as f32);
        Self {
            x1: self.x1.clamp(x0, x1),
            y1: self.y1.clamp(y0, y1),
            x2: self.x2.clamp(x0, x1),
            y2: self.y2.clamp(y0, y1),
        }
    }

    /// Whole-pixel rectangle covering the box, clamped to the canvas.
    pub fn to_pixel_rect(&self, canvas: Size) -> PixelRect {
        let clamp = |v: f32, max: u32| {
            if v.is_finite() {
                v.clamp(0.0, max as f32)
            } else {
                0.0
            }
        };
        let x0 = clamp(self.x1, canvas.width).floor() as u32;
        let y0 = clamp(self.y1, canvas.height).floor() as u32;
        let x1 = (clamp(self.x2, canvas.width).ceil() as u32).max(x0);
        let y1 = (clamp(self.y2, canvas.height).ceil() as u32).max(y0);
        PixelRect::new(x0, y0, x1 - x0, y1 - y0)
    }
}

/// One detected object.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Detection {
    pub bbox: BBox,
    pub score: f32,
    pub class_id: u32,
}

/// Detector settings (persisted in profiles; shown in the Pro "AI Engine" panel).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase")]
pub struct DetectorSettings {
    /// Model id from the model manifest (e.g. `yolox-nano`) or a path to an `.onnx` file.
    pub model: String,
    pub execution_provider: ExecutionProvider,
    /// Square model input size in pixels (320, 480 or 640); fixed-size models override it.
    pub input_size: u32,
    /// Maximum analysis rate of the live tracker.
    pub max_hz: f32,
    /// Minimum class confidence (`0.0..=1.0`).
    pub confidence: f32,
    /// IoU above which overlapping boxes of the same class are suppressed.
    pub nms_iou: f32,
    /// Class ids to keep; empty keeps every class.
    pub classes: Vec<u32>,
    /// Upper bound on boxes kept per frame after NMS.
    pub max_detections: usize,
}

impl Default for DetectorSettings {
    fn default() -> Self {
        Self {
            model: String::from(crate::models::DEFAULT_MODEL),
            execution_provider: ExecutionProvider::Auto,
            input_size: 320,
            max_hz: 25.0,
            confidence: 0.35,
            nms_iou: 0.45,
            classes: vec![PERSON_CLASS],
            max_detections: 50,
        }
    }
}

impl DetectorSettings {
    /// Copy with every numeric field forced into its supported range.
    #[must_use]
    pub fn sanitized(mut self) -> Self {
        let fix = |v: f32, default: f32, min: f32, max: f32| {
            if v.is_finite() {
                v.clamp(min, max)
            } else {
                default
            }
        };
        let d = Self::default();
        self.input_size = (self.input_size.clamp(128, 1280) / 32) * 32;
        self.max_hz = fix(self.max_hz, d.max_hz, 1.0, 120.0);
        self.confidence = fix(self.confidence, d.confidence, 0.01, 0.99);
        self.nms_iou = fix(self.nms_iou, d.nms_iou, 0.05, 0.95);
        self.max_detections = self.max_detections.clamp(1, 300);
        self
    }

    pub fn keeps_class(&self, class_id: u32) -> bool {
        self.classes.is_empty() || self.classes.contains(&class_id)
    }
}

/// Pre- and post-processing convention of an ONNX detection model.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ModelFamily {
    /// Ultralytics-style YOLO (v8, 11, 26 or end-to-end exports): RGB input scaled to `0..=1`,
    /// decoded boxes.
    #[default]
    Yolo,
    /// Megvii YOLOX: BGR input in `0..=255`, raw grid outputs `[1, anchors, 5 + classes]`
    /// (cell offsets, log sizes, objectness, class scores).
    Yolox,
}

impl ModelFamily {
    /// Family guessed from a model file name (`yolox_nano.onnx` is YOLOX), for imported
    /// models without a manifest entry.
    pub fn guess(path: &std::path::Path) -> Self {
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if stem.starts_with("yolox") {
            Self::Yolox
        } else {
            Self::Yolo
        }
    }
}

/// Errors from model loading and inference.
#[derive(Debug, Error)]
pub enum DetectError {
    #[error("model file not found: {}", .0.display())]
    ModelNotFound(PathBuf),
    #[error("ONNX Runtime is unavailable: {0}")]
    RuntimeUnavailable(String),
    #[error("failed to load model {}: {message}", .path.display())]
    ModelLoad { path: PathBuf, message: String },
    #[error("model output shape {0:?} is not a supported YOLO layout")]
    UnsupportedOutput(Vec<i64>),
    #[error("model output holds {actual} values but its layout needs {expected}")]
    OutputSize { expected: usize, actual: usize },
    #[error("inference failed: {0}")]
    Inference(String),
    #[error("region of interest {roi:?} is empty or outside the {canvas:?} frame")]
    InvalidRoi { roi: PixelRect, canvas: Size },
    #[error("image preprocessing failed: {0}")]
    Preprocess(String),
}

/// A person detector. Implementations must be cheap to call repeatedly (they own their buffers).
pub trait Detector: Send {
    /// Human-readable backend description, e.g. `yolox_nano.onnx (CoreML)`.
    fn name(&self) -> &str;

    /// Detects objects inside `roi` of `frame`. Returned boxes are in canvas pixels.
    fn detect(
        &mut self,
        frame: &Frame,
        roi: PixelRect,
        settings: &DetectorSettings,
    ) -> Result<Vec<Detection>, DetectError>;
}

/// Fixed framing (model id `"none"`): no AI detection at all. The Green Frame rests at the home
/// anchor or the Red Zone centre — a deliberate mode for static shots such as a lectern.
#[derive(Debug, Clone, Copy, Default)]
pub struct FixedFramingDetector;

impl Detector for FixedFramingDetector {
    fn name(&self) -> &str {
        "Fixed framing (no AI)"
    }

    fn detect(
        &mut self,
        _frame: &Frame,
        _roi: PixelRect,
        _settings: &DetectorSettings,
    ) -> Result<Vec<Detection>, DetectError> {
        Ok(Vec::new())
    }
}

/// Detection masking: keeps only boxes whose centre lies inside the Red Zone.
pub fn mask_to_zone(detections: &mut Vec<Detection>, zone: PixelRect) {
    detections.retain(|d| {
        let (cx, cy) = d.bbox.center();
        d.bbox.is_valid() && zone.contains(f64::from(cx), f64::from(cy))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iou_of_identical_disjoint_and_overlapping_boxes() {
        let a = BBox::new(0.0, 0.0, 10.0, 10.0);
        assert!((a.iou(&a) - 1.0).abs() < 1e-6);
        assert_eq!(a.iou(&BBox::new(20.0, 20.0, 30.0, 30.0)), 0.0);
        let half = BBox::new(5.0, 0.0, 15.0, 10.0);
        assert!((a.iou(&half) - 50.0 / 150.0).abs() < 1e-6);
        assert_eq!(BBox::default().iou(&BBox::default()), 0.0);
    }

    #[test]
    fn boxes_normalize_corner_order() {
        let b = BBox::new(10.0, 8.0, 2.0, 4.0);
        assert_eq!((b.x1, b.y1, b.x2, b.y2), (2.0, 4.0, 10.0, 8.0));
        let c = BBox::from_center(50.0, 40.0, 20.0, 10.0);
        assert_eq!(c, BBox::new(40.0, 35.0, 60.0, 45.0));
        assert_eq!(c.center(), (50.0, 40.0));
    }

    #[test]
    fn invalid_boxes_are_detected() {
        assert!(!BBox::new(f32::NAN, 0.0, 1.0, 1.0).is_valid());
        assert!(!BBox::new(1.0, 1.0, 1.0, 5.0).is_valid());
        assert!(BBox::new(0.0, 0.0, 1.0, 1.0).is_valid());
    }

    #[test]
    fn masking_drops_boxes_centred_outside_the_zone() {
        let zone = PixelRect::new(100, 100, 400, 300);
        let det = |cx: f32, cy: f32| Detection {
            bbox: BBox::from_center(cx, cy, 40.0, 80.0),
            score: 0.9,
            class_id: 0,
        };
        let mut dets = vec![
            det(300.0, 250.0),
            det(50.0, 250.0),
            det(300.0, 450.0),
            det(110.0, 390.0),
        ];
        mask_to_zone(&mut dets, zone);
        assert_eq!(dets.len(), 2);
        assert!(
            dets.iter()
                .all(|d| zone.contains(f64::from(d.bbox.center().0), f64::from(d.bbox.center().1)))
        );
    }

    #[test]
    fn clipping_and_pixel_rects() {
        let b = BBox::new(-10.0, 5.5, 50.2, 300.0).clip_to(PixelRect::new(0, 0, 40, 200));
        assert_eq!(b, BBox::new(0.0, 5.5, 40.0, 200.0));
        let r = b.to_pixel_rect(Size::new(1920, 1080));
        assert_eq!(r, PixelRect::new(0, 5, 40, 195));
    }

    #[test]
    fn settings_sanitize_into_supported_ranges() {
        let s = DetectorSettings {
            input_size: 333,
            confidence: 7.0,
            nms_iou: f32::NAN,
            max_detections: 0,
            ..DetectorSettings::default()
        }
        .sanitized();
        assert_eq!(s.input_size, 320);
        assert_eq!(s.confidence, 0.99);
        assert_eq!(s.nms_iou, DetectorSettings::default().nms_iou);
        assert_eq!(s.max_detections, 1);
        assert!(s.keeps_class(0) && !s.keeps_class(2));
        assert!(
            DetectorSettings {
                classes: Vec::new(),
                ..s
            }
            .keeps_class(2)
        );
    }
}
