//! The per-frame analysis pipeline — scene cut → Red Zone detection → tracking → subject
//! selection — and the render-rate [`ViewportDriver`]. Both the live tracker thread and the
//! offline exporter use these, so live output and exports frame subjects identically.

use std::time::{Duration, Instant};

use crate::detect::{Detector, DetectorSettings, mask_to_zone};
use crate::frame::Frame;
use crate::geometry::{RectF, ViewportGeometry};
use crate::gimbal::{AimPoint, GimbalParams, VirtualGimbal};
use crate::scene_cut::{SceneCutDetector, SceneCutParams};
use crate::subject::{LockCommand, LockStatus, SubjectSelector, SubjectSettings};
use crate::target::{TargetState, TrackedBox};
use crate::track::{ByteTracker, TrackerSettings};

/// Longest time the aim point is extrapolated ahead of the latest analysis.
const MAX_EXTRAPOLATION: Duration = Duration::from_millis(150);

/// Settings for one [`Analyzer`] (usually taken from a profile).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AnalyzerSettings {
    pub detector: DetectorSettings,
    pub tracker: TrackerSettings,
    pub subject: SubjectSettings,
    pub scene_cut: SceneCutParams,
}

/// Turns frames into [`TargetState`]s.
pub struct Analyzer {
    detector: Box<dyn Detector>,
    detector_settings: DetectorSettings,
    tracker: ByteTracker,
    selector: SubjectSelector,
    scene_cut: SceneCutDetector,
    seq: u64,
}

impl std::fmt::Debug for Analyzer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Analyzer")
            .field("detector", &self.detector.name())
            .field("seq", &self.seq)
            .finish_non_exhaustive()
    }
}

impl Analyzer {
    pub fn new(detector: Box<dyn Detector>, settings: AnalyzerSettings) -> Self {
        Self {
            detector,
            detector_settings: settings.detector.sanitized(),
            tracker: ByteTracker::new(settings.tracker),
            selector: SubjectSelector::new(settings.subject),
            scene_cut: SceneCutDetector::new(settings.scene_cut),
            seq: 0,
        }
    }

    pub fn detector_name(&self) -> &str {
        self.detector.name()
    }

    /// Applies live setting changes without losing tracks or the current lock.
    pub fn apply_settings(&mut self, settings: &AnalyzerSettings) {
        self.detector_settings = settings.detector.clone().sanitized();
        self.tracker.set_settings(settings.tracker);
        self.selector.set_settings(settings.subject.clone());
        self.scene_cut.set_params(settings.scene_cut);
    }

    /// Queues a subject-lock command (applied with the next analysed frame).
    pub fn command(&mut self, command: LockCommand) {
        self.selector.push(command);
    }

    /// Forgets tracks and scene history (new source, seek, trim change).
    pub fn reset(&mut self) {
        self.tracker.reset();
        self.scene_cut.reset();
    }

    /// Analyses one frame. Never fails: a detector error is reported in
    /// [`TargetState::error`] and treated as "no detections" so fallback policies take over.
    pub fn analyze(&mut self, frame: &Frame, geometry: &ViewportGeometry) -> TargetState {
        let started = Instant::now();
        self.seq += 1;

        let cut = self.scene_cut.process(frame);
        if cut.cut {
            tracing::debug!(pts = ?frame.pts(), "hard scene cut");
            self.tracker.reset();
            self.selector.scene_cut(frame.pts());
        }

        let inference_started = Instant::now();
        let (detections, error) =
            match self
                .detector
                .detect(frame, geometry.red, &self.detector_settings)
            {
                Ok(mut detections) => {
                    mask_to_zone(&mut detections, geometry.red);
                    (detections, None)
                }
                Err(err) => (Vec::new(), Some(err.to_string())),
            };
        let inference_ms = inference_started.elapsed().as_secs_f32() * 1000.0;

        let tracks = self.tracker.update(&detections, frame.pts());
        let decision = self.selector.update(frame, tracks, geometry);
        let boxes = tracks
            .iter()
            .filter(|t| t.is_tracked())
            .map(|t| TrackedBox {
                id: t.id,
                bbox: t.bbox(),
                score: t.score,
                is_target: decision.target_id == Some(t.id),
            })
            .collect();

        TargetState {
            seq: self.seq,
            pts: frame.pts(),
            aim: decision.aim,
            snap: decision.snap || (cut.cut && decision.status == LockStatus::Locked),
            status: decision.status,
            target_id: decision.target_id,
            confidence: decision.confidence,
            boxes,
            scene_cut: cut,
            inference_ms,
            analysis_ms: started.elapsed().as_secs_f32() * 1000.0,
            notice: decision.notice,
            error,
        }
    }
}

/// Integrates the virtual gimbal at render rate (e.g. 60 FPS) from the latest [`TargetState`].
#[derive(Debug, Clone)]
pub struct ViewportDriver {
    gimbal: VirtualGimbal,
    last_snap_seq: Option<u64>,
}

impl ViewportDriver {
    pub fn new(params: GimbalParams) -> Self {
        Self {
            gimbal: VirtualGimbal::new(params),
            last_snap_seq: None,
        }
    }

    pub fn set_params(&mut self, params: GimbalParams) {
        self.gimbal.set_params(params);
    }

    pub fn params(&self) -> &GimbalParams {
        self.gimbal.params()
    }

    /// The next step snaps to wherever the target is.
    pub fn reset(&mut self) {
        self.gimbal.reset();
        self.last_snap_seq = None;
    }

    /// Advances the gimbal by `dt` seconds. `frame_pts` is the timestamp of the frame being
    /// rendered; a locked aim point is extrapolated from the analysed frame to it.
    pub fn step(
        &mut self,
        geometry: &ViewportGeometry,
        target: Option<&TargetState>,
        frame_pts: Duration,
        dt: f64,
    ) -> RectF {
        let Some(target) = target else {
            let c = geometry.red_center();
            return self
                .gimbal
                .update(geometry, AimPoint::glide_to(c.x, c.y), dt);
        };
        if target.snap && self.last_snap_seq != Some(target.seq) {
            self.last_snap_seq = Some(target.seq);
            return self.gimbal.snap(geometry, target.aim);
        }
        let aim = if target.status == LockStatus::Locked {
            target.aim.extrapolated(
                frame_pts
                    .saturating_sub(target.pts)
                    .min(MAX_EXTRAPOLATION)
                    .as_secs_f64(),
            )
        } else {
            target.aim
        };
        self.gimbal.update(geometry, aim, dt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::{BBox, DetectError, Detection};
    use crate::frame::PixelFormat;
    use crate::geometry::{AspectRatio, NormPoint, NormRect, PixelRect, Size};

    const CANVAS: Size = Size::new(1280, 720);

    /// Test detector replaying scripted boxes per frame sequence number.
    struct Scripted {
        script: Box<dyn Fn(u64) -> Result<Vec<Detection>, DetectError> + Send>,
    }

    impl Detector for Scripted {
        fn name(&self) -> &str {
            "scripted"
        }

        fn detect(
            &mut self,
            frame: &Frame,
            _roi: PixelRect,
            _settings: &DetectorSettings,
        ) -> Result<Vec<Detection>, DetectError> {
            (self.script)(frame.seq())
        }
    }

    fn person(cx: f32) -> Detection {
        Detection {
            bbox: BBox::from_center(cx, 400.0, 100.0, 300.0),
            score: 0.9,
            class_id: 0,
        }
    }

    fn frame(seq: u64, grey: u8) -> Frame {
        Frame::solid(
            CANVAS.width,
            CANVAS.height,
            PixelFormat::Rgb8,
            [grey, grey, grey],
            Duration::from_millis(seq * 40),
        )
        .unwrap()
        .with_seq(seq)
    }

    fn geometry(zone: NormRect) -> ViewportGeometry {
        ViewportGeometry::resolve(CANVAS, zone, AspectRatio::Portrait9x16).unwrap()
    }

    #[test]
    fn viewport_follows_a_walking_subject_inside_the_rails() {
        let geom = geometry(NormRect::FULL);
        let detector = Scripted {
            script: Box::new(|seq| Ok(vec![person(200.0 + seq as f32 * 8.0)])),
        };
        let mut analyzer = Analyzer::new(Box::new(detector), AnalyzerSettings::default());
        let mut driver = ViewportDriver::new(GimbalParams::default());
        let mut viewport = RectF::default();
        for seq in 0..100u64 {
            let f = frame(seq, 60);
            let state = analyzer.analyze(&f, &geom);
            assert_eq!(state.error, None);
            viewport = driver.step(&geom, Some(&state), f.pts(), 0.04);
            assert!(viewport.x >= geom.rail_x.0 && viewport.x <= geom.rail_x.1);
        }
        let subject_x = 200.0 + 99.0 * 8.0;
        assert!(
            (viewport.center().x - subject_x).abs() < 60.0,
            "viewport at {}",
            viewport.center().x
        );
    }

    #[test]
    fn detections_outside_the_red_zone_are_ignored() {
        // Zone covers the left half; the only person stands in the right half (the audience).
        let geom = geometry(NormRect::new(0.0, 0.0, 0.5, 1.0).unwrap());
        let detector = Scripted {
            script: Box::new(|_| Ok(vec![person(1000.0)])),
        };
        let mut analyzer = Analyzer::new(Box::new(detector), AnalyzerSettings::default());
        let state = analyzer.analyze(&frame(0, 60), &geom);
        assert!(state.boxes.is_empty());
        assert_eq!(state.status, LockStatus::Idle);
    }

    #[test]
    fn detector_errors_degrade_gracefully() {
        let geom = geometry(NormRect::FULL);
        let detector = Scripted {
            script: Box::new(|seq| {
                if seq < 3 {
                    Ok(vec![person(400.0)])
                } else {
                    Err(DetectError::Inference(String::from("GPU lost")))
                }
            }),
        };
        let mut analyzer = Analyzer::new(Box::new(detector), AnalyzerSettings::default());
        for seq in 0..3 {
            assert_eq!(
                analyzer.analyze(&frame(seq, 60), &geom).status,
                LockStatus::Locked
            );
        }
        let failed = analyzer.analyze(&frame(3, 60), &geom);
        assert!(
            failed
                .error
                .as_deref()
                .is_some_and(|e| e.contains("GPU lost"))
        );
        assert_eq!(
            failed.status,
            LockStatus::Searching,
            "holds the shot while the detector recovers"
        );
    }

    #[test]
    fn scene_cut_snaps_the_viewport_to_the_new_subject() {
        let geom = geometry(NormRect::FULL);
        let detector = Scripted {
            script: Box::new(|seq| Ok(vec![person(if seq < 10 { 250.0 } else { 1050.0 })])),
        };
        let mut analyzer = Analyzer::new(Box::new(detector), AnalyzerSettings::default());
        let mut driver = ViewportDriver::new(GimbalParams::default());
        for seq in 0..10u64 {
            let f = frame(seq, 20);
            let state = analyzer.analyze(&f, &geom);
            driver.step(&geom, Some(&state), f.pts(), 0.04);
        }
        // Hard cut: the picture changes completely and the subject is elsewhere.
        let f = frame(10, 230);
        let state = analyzer.analyze(&f, &geom);
        assert!(state.scene_cut.cut);
        assert!(state.snap);
        let viewport = driver.step(&geom, Some(&state), f.pts(), 0.04);
        assert!(
            (viewport.center().x - 1050.0).abs() < 1.0,
            "snapped to {}",
            viewport.center().x
        );
    }

    #[test]
    fn lock_commands_flow_through_the_analyzer() {
        let geom = geometry(NormRect::FULL);
        let detector = Scripted {
            script: Box::new(|_| Ok(vec![person(300.0), person(900.0)])),
        };
        let mut analyzer = Analyzer::new(Box::new(detector), AnalyzerSettings::default());
        analyzer.analyze(&frame(0, 60), &geom);
        analyzer.command(LockCommand::LockAt {
            point: NormPoint::new(900.0 / 1280.0, 400.0 / 720.0).unwrap(),
        });
        let state = analyzer.analyze(&frame(1, 60), &geom);
        assert!((state.aim.x - 900.0).abs() < 2.0);
        assert_eq!(state.boxes.iter().filter(|b| b.is_target).count(), 1);
    }

    #[test]
    fn driver_without_analysis_idles_at_the_zone_centre() {
        let geom = geometry(NormRect::new(0.5, 0.0, 0.5, 1.0).unwrap());
        let mut driver = ViewportDriver::new(GimbalParams::default());
        let viewport = driver.step(&geom, None, Duration::ZERO, 0.016);
        assert!((viewport.center().x - 960.0).abs() < 1e-6);
    }
}
