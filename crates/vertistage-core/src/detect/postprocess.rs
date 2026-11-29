//! Decoding of YOLO-family ONNX outputs and non-maximum suppression.
//!
//! Supported layouts (detected from the output shape):
//! * `[1, 4 + classes, anchors]` — Ultralytics YOLOv8 / YOLO11 default export,
//! * `[1, anchors, 4 + classes]` — transposed exports,
//! * `[1, detections, 6]` — exports with NMS in the graph (`x1, y1, x2, y2, score, class`),
//! * `[1, anchors, 5 + classes]` — Megvii YOLOX raw grid outputs (chosen by the model family,
//!   since the shape alone looks like a transposed YOLO export).

use super::{BBox, DetectError, Detection, DetectorSettings};

/// Candidates kept (by score) before the quadratic NMS pass.
const MAX_NMS_CANDIDATES: usize = 1000;

/// Memory layout of a detector's output tensor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputLayout {
    ChannelsFirst {
        classes: usize,
        anchors: usize,
    },
    ChannelsLast {
        classes: usize,
        anchors: usize,
    },
    EndToEnd {
        detections: usize,
    },
    /// YOLOX rows for the stride-8, -16 and -32 grids of a square `side` input.
    Yolox {
        classes: usize,
        side: usize,
    },
}

/// Number of YOLO anchor points for a square input (strides 8, 16 and 32).
pub fn expected_anchors(input: u32) -> Option<usize> {
    if input == 0 || !input.is_multiple_of(32) {
        return None;
    }
    let s = input as usize;
    Some((s / 8).pow(2) + (s / 16).pow(2) + (s / 32).pow(2))
}

impl OutputLayout {
    /// Infers the layout from an output shape and the model input size.
    pub fn infer(shape: &[i64], input: u32) -> Result<Self, DetectError> {
        let unsupported = || DetectError::UnsupportedOutput(shape.to_vec());
        let dims: Vec<usize> = shape
            .iter()
            .map(|&d| usize::try_from(d))
            .collect::<Result<_, _>>()
            .map_err(|_| unsupported())?;
        let (a, b) = match dims.as_slice() {
            [1, a, b] | [a, b] => (*a, *b),
            _ => return Err(unsupported()),
        };
        let anchors = expected_anchors(input);
        let layout = if Some(b) == anchors && a > 4 {
            Self::ChannelsFirst {
                classes: a - 4,
                anchors: b,
            }
        } else if Some(a) == anchors && b > 4 {
            Self::ChannelsLast {
                classes: b - 4,
                anchors: a,
            }
        } else if b == 6 && a > 0 {
            Self::EndToEnd { detections: a }
        } else if a > 4 && b > a {
            // Dynamic input size: channels are always far fewer than anchors.
            Self::ChannelsFirst {
                classes: a - 4,
                anchors: b,
            }
        } else if b > 4 && a > b {
            Self::ChannelsLast {
                classes: b - 4,
                anchors: a,
            }
        } else {
            return Err(unsupported());
        };
        Ok(layout)
    }

    /// The YOLOX layout: `[1, anchors, 5 + classes]` with the anchor count of a `input` square.
    pub fn yolox(shape: &[i64], input: u32) -> Result<Self, DetectError> {
        let unsupported = || DetectError::UnsupportedOutput(shape.to_vec());
        let dims: Vec<usize> = shape
            .iter()
            .map(|&d| usize::try_from(d))
            .collect::<Result<_, _>>()
            .map_err(|_| unsupported())?;
        match dims.as_slice() {
            [1, a, b] | [a, b] if Some(*a) == expected_anchors(input) && *b > 5 => {
                Ok(Self::Yolox {
                    classes: b - 5,
                    side: input as usize,
                })
            }
            _ => Err(unsupported()),
        }
    }

    /// Number of `f32` values the layout occupies.
    pub fn expected_len(&self) -> usize {
        match *self {
            Self::ChannelsFirst { classes, anchors } | Self::ChannelsLast { classes, anchors } => {
                (4 + classes) * anchors
            }
            Self::EndToEnd { detections } => detections * 6,
            Self::Yolox { classes, side } => {
                (5 + classes) * ((side / 8).pow(2) + (side / 16).pow(2) + (side / 32).pow(2))
            }
        }
    }
}

/// Decodes raw output values into detections (boxes in model-input pixels), applying the
/// confidence threshold and the class filter. NMS is applied separately with [`nms`].
pub fn decode(
    output: &[f32],
    layout: OutputLayout,
    settings: &DetectorSettings,
) -> Result<Vec<Detection>, DetectError> {
    let expected = layout.expected_len();
    if output.len() < expected {
        return Err(DetectError::OutputSize {
            expected,
            actual: output.len(),
        });
    }
    let threshold = settings.confidence;
    let mut detections = Vec::new();
    match layout {
        OutputLayout::ChannelsFirst { classes, anchors } => {
            let at = |channel: usize, anchor: usize| output[channel * anchors + anchor];
            for anchor in 0..anchors {
                if let Some((class_id, score)) =
                    best_class(classes, settings, |c| at(4 + c, anchor))
                    && score >= threshold
                {
                    let bbox = BBox::from_center(
                        at(0, anchor),
                        at(1, anchor),
                        at(2, anchor),
                        at(3, anchor),
                    );
                    detections.push(Detection {
                        bbox,
                        score,
                        class_id,
                    });
                }
            }
        }
        OutputLayout::ChannelsLast { classes, anchors } => {
            for row in output.chunks_exact(4 + classes).take(anchors) {
                if let Some((class_id, score)) = best_class(classes, settings, |c| row[4 + c])
                    && score >= threshold
                {
                    let bbox = BBox::from_center(row[0], row[1], row[2], row[3]);
                    detections.push(Detection {
                        bbox,
                        score,
                        class_id,
                    });
                }
            }
        }
        OutputLayout::EndToEnd { detections: count } => {
            for row in output.as_chunks::<6>().0.iter().take(count) {
                let (score, class) = (row[4], row[5]);
                if !(score.is_finite() && class.is_finite() && class >= 0.0) || score < threshold {
                    continue;
                }
                let class_id = class.round() as u32;
                if settings.keeps_class(class_id) {
                    detections.push(Detection {
                        bbox: BBox::new(row[0], row[1], row[2], row[3]),
                        score,
                        class_id,
                    });
                }
            }
        }
        OutputLayout::Yolox { classes, side } => {
            // Rows follow the stride-8, -16 and -32 grids, each row-major. Boxes are cell
            // offsets and log sizes; objectness and class scores are already sigmoid-activated.
            let mut rows = output.chunks_exact(5 + classes);
            for stride in [8usize, 16, 32] {
                let cells = side / stride;
                let s = stride as f32;
                for gy in 0..cells {
                    for gx in 0..cells {
                        let Some(row) = rows.next() else { break };
                        let objectness = row[4];
                        if let Some((class_id, score)) =
                            best_class(classes, settings, |c| objectness * row[5 + c])
                            && score >= threshold
                        {
                            let bbox = BBox::from_center(
                                (row[0] + gx as f32) * s,
                                (row[1] + gy as f32) * s,
                                row[2].exp() * s,
                                row[3].exp() * s,
                            );
                            detections.push(Detection {
                                bbox,
                                score,
                                class_id,
                            });
                        }
                    }
                }
            }
        }
    }
    Ok(detections)
}

/// Highest-scoring class among those the settings keep.
fn best_class(
    classes: usize,
    settings: &DetectorSettings,
    score_of: impl Fn(usize) -> f32,
) -> Option<(u32, f32)> {
    let mut best: Option<(u32, f32)> = None;
    let mut consider = |class: usize| {
        let score = score_of(class);
        if score.is_finite() && best.is_none_or(|(_, s)| score > s) {
            best = Some((class as u32, score));
        }
    };
    if settings.classes.is_empty() {
        (0..classes).for_each(&mut consider);
    } else {
        settings
            .classes
            .iter()
            .map(|&c| c as usize)
            .filter(|&c| c < classes)
            .for_each(&mut consider);
    }
    best
}

/// Greedy per-class non-maximum suppression, highest score first.
pub fn nms(
    mut detections: Vec<Detection>,
    iou_threshold: f32,
    max_detections: usize,
) -> Vec<Detection> {
    detections.retain(|d| d.bbox.is_valid() && d.score.is_finite());
    detections.sort_by(|a, b| b.score.total_cmp(&a.score));
    detections.truncate(MAX_NMS_CANDIDATES);
    let mut kept: Vec<Detection> = Vec::with_capacity(max_detections.min(detections.len()));
    for candidate in detections {
        if kept.len() >= max_detections {
            break;
        }
        let suppressed = kept.iter().any(|k| {
            k.class_id == candidate.class_id && k.bbox.iou(&candidate.bbox) > iou_threshold
        });
        if !suppressed {
            kept.push(candidate);
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> DetectorSettings {
        DetectorSettings {
            confidence: 0.3,
            ..DetectorSettings::default()
        }
    }

    #[test]
    fn anchor_counts_match_yolo_strides() {
        assert_eq!(expected_anchors(320), Some(2100));
        assert_eq!(expected_anchors(640), Some(8400));
        assert_eq!(expected_anchors(480), Some(4725));
        assert_eq!(expected_anchors(300), None);
    }

    #[test]
    fn infers_all_supported_layouts() {
        assert_eq!(
            OutputLayout::infer(&[1, 84, 2100], 320).unwrap(),
            OutputLayout::ChannelsFirst {
                classes: 80,
                anchors: 2100
            }
        );
        assert_eq!(
            OutputLayout::infer(&[1, 2100, 84], 320).unwrap(),
            OutputLayout::ChannelsLast {
                classes: 80,
                anchors: 2100
            }
        );
        assert_eq!(
            OutputLayout::infer(&[1, 300, 6], 640).unwrap(),
            OutputLayout::EndToEnd { detections: 300 }
        );
        // Single-class model with a dynamic input size.
        assert_eq!(
            OutputLayout::infer(&[1, 5, 3024], 0).unwrap(),
            OutputLayout::ChannelsFirst {
                classes: 1,
                anchors: 3024
            }
        );
        assert!(OutputLayout::infer(&[1, 3, 4], 320).is_err());
        assert!(OutputLayout::infer(&[1, -1, 84], 320).is_err());
        assert!(OutputLayout::infer(&[2, 84, 2100, 1], 320).is_err());
    }

    /// Builds a channels-first output with the given (cx, cy, w, h, person, other) anchors.
    fn channels_first(anchors: &[[f32; 6]]) -> Vec<f32> {
        let n = anchors.len();
        let mut out = vec![0.0; 6 * n];
        for (i, a) in anchors.iter().enumerate() {
            for (c, v) in a.iter().enumerate() {
                out[c * n + i] = *v;
            }
        }
        out
    }

    #[test]
    fn decodes_channels_first_with_class_filter() {
        let out = channels_first(&[
            [100.0, 100.0, 40.0, 80.0, 0.9, 0.1],
            [200.0, 100.0, 40.0, 80.0, 0.2, 0.95],
            [300.0, 100.0, 40.0, 80.0, 0.1, 0.1],
        ]);
        let layout = OutputLayout::ChannelsFirst {
            classes: 2,
            anchors: 3,
        };
        let persons = decode(&out, layout, &settings()).unwrap();
        assert_eq!(persons.len(), 1);
        assert_eq!(persons[0].class_id, 0);
        assert_eq!(persons[0].bbox, BBox::from_center(100.0, 100.0, 40.0, 80.0));

        let all = decode(
            &out,
            layout,
            &DetectorSettings {
                classes: Vec::new(),
                ..settings()
            },
        )
        .unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[1].class_id, 1);
    }

    #[test]
    fn decodes_yolox_grid_outputs() {
        // A 64x64 input has 8x8 + 4x4 + 2x2 = 84 rows; each row here is 5 + 2 classes.
        let layout = OutputLayout::yolox(&[1, 84, 7], 64).unwrap();
        assert_eq!(
            layout,
            OutputLayout::Yolox {
                classes: 2,
                side: 64
            }
        );
        assert!(
            OutputLayout::yolox(&[1, 80, 7], 64).is_err(),
            "anchor count must match"
        );
        let mut output = vec![0.0f32; layout.expected_len()];
        // Stride-16 cell (gx 1, gy 2); the 64 stride-8 rows come first.
        let row = 64 + 2 * 4 + 1;
        output[row * 7..row * 7 + 7].copy_from_slice(&[0.5, 0.25, 2.0f32.ln(), 0.0, 0.9, 0.1, 0.8]);
        let keep_all = DetectorSettings {
            classes: Vec::new(),
            confidence: 0.5,
            ..DetectorSettings::default()
        };
        let dets = decode(&output, layout, &keep_all).unwrap();
        assert_eq!(dets.len(), 1);
        assert_eq!(dets[0].class_id, 1);
        assert!(
            (dets[0].score - 0.72).abs() < 1e-6,
            "objectness x class score"
        );
        // Centre ((0.5 + 1) * 16, (0.25 + 2) * 16), size (2 * 16, 1 * 16).
        let (cx, cy) = dets[0].bbox.center();
        assert!(
            (cx - 24.0).abs() < 1e-4 && (cy - 36.0).abs() < 1e-4,
            "centre {cx},{cy}"
        );
        assert!((dets[0].bbox.x2 - dets[0].bbox.x1 - 32.0).abs() < 1e-3);
        assert!((dets[0].bbox.y2 - dets[0].bbox.y1 - 16.0).abs() < 1e-3);
    }

    #[test]
    fn decodes_channels_last_and_end_to_end() {
        let rows = [
            10.0, 20.0, 4.0, 8.0, 0.8, 0.0, 50.0, 60.0, 4.0, 8.0, 0.1, 0.0,
        ];
        let dets = decode(
            &rows,
            OutputLayout::ChannelsLast {
                classes: 2,
                anchors: 2,
            },
            &settings(),
        )
        .unwrap();
        assert_eq!(dets.len(), 1);
        assert_eq!(dets[0].bbox.center(), (10.0, 20.0));

        let e2e = [
            1.0,
            2.0,
            11.0,
            22.0,
            0.9,
            0.0,
            5.0,
            5.0,
            9.0,
            9.0,
            0.9,
            3.0,
            0.0,
            0.0,
            1.0,
            1.0,
            f32::NAN,
            0.0,
        ];
        let dets = decode(&e2e, OutputLayout::EndToEnd { detections: 3 }, &settings()).unwrap();
        assert_eq!(dets.len(), 1, "class 3 filtered, NaN score skipped");
        assert_eq!(dets[0].bbox, BBox::new(1.0, 2.0, 11.0, 22.0));
    }

    #[test]
    fn short_outputs_are_rejected() {
        let layout = OutputLayout::ChannelsFirst {
            classes: 80,
            anchors: 2100,
        };
        assert!(matches!(
            decode(&[0.0; 10], layout, &settings()),
            Err(DetectError::OutputSize { .. })
        ));
    }

    #[test]
    fn nms_suppresses_overlaps_per_class() {
        let det = |x: f32, score: f32, class_id: u32| Detection {
            bbox: BBox::new(x, 0.0, x + 100.0, 200.0),
            score,
            class_id,
        };
        let kept = nms(
            vec![
                det(0.0, 0.8, 0),
                det(5.0, 0.9, 0),
                det(300.0, 0.7, 0),
                det(5.0, 0.6, 1),
                det(f32::NAN, 0.99, 0),
            ],
            0.5,
            10,
        );
        assert_eq!(kept.len(), 3);
        assert_eq!(kept[0].score, 0.9);
        assert!(
            kept.iter().any(|d| d.class_id == 1),
            "other classes never suppress"
        );
        assert_eq!(
            nms(vec![det(0.0, 0.8, 0), det(300.0, 0.7, 0)], 0.5, 1).len(),
            1
        );
    }
}
