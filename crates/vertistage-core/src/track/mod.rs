//! Multi-object tracking with persistent track ids (ByteTrack-style).
//!
//! Each analysed frame:
//! 1. confident detections are matched to tracked *and* recently lost tracks (IoU, Hungarian),
//! 2. leftover tracked tracks get a second chance against low-confidence detections, which
//!    keeps ids alive through partial occlusion and motion blur,
//! 3. tentative tracks are confirmed by a second sighting or dropped,
//! 4. unmatched confident detections start new tracks; lost tracks expire after a timeout.

mod assignment;
mod kalman;

use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub use self::assignment::assign;
pub use self::kalman::KalmanBoxFilter;
use crate::detect::{BBox, Detection};

/// Tracker settings (persisted in profiles).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase")]
pub struct TrackerSettings {
    /// Detections at or above this score take part in the first association.
    pub high_threshold: f32,
    /// Detections between this and `high_threshold` only rescue existing tracks.
    pub low_threshold: f32,
    /// Minimum score for an unmatched detection to start a new track.
    pub new_track_threshold: f32,
    /// Minimum IoU for the first (confident) association.
    pub match_iou: f32,
    /// Minimum IoU for the second (low-confidence) association.
    pub low_match_iou: f32,
    /// Minimum IoU to confirm a tentative track.
    pub tentative_match_iou: f32,
    /// How long a lost track is kept for re-association.
    pub lost_timeout_ms: u32,
    /// Detections smaller than this area (px²) are ignored.
    pub min_box_area: f32,
}

impl Default for TrackerSettings {
    fn default() -> Self {
        Self {
            high_threshold: 0.5,
            low_threshold: 0.1,
            new_track_threshold: 0.6,
            match_iou: 0.2,
            low_match_iou: 0.5,
            tentative_match_iou: 0.3,
            lost_timeout_ms: 1500,
            min_box_area: 100.0,
        }
    }
}

/// Lifecycle of a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TrackState {
    /// Seen once; needs a second sighting to be trusted.
    Tentative,
    /// Matched in the latest frame.
    Tracked,
    /// Not matched recently; kept (with predicted motion) for re-association.
    Lost,
}

/// A tracked object.
#[derive(Debug, Clone)]
pub struct Track {
    pub id: u64,
    pub state: TrackState,
    pub class_id: u32,
    /// Score of the latest matched detection.
    pub score: f32,
    /// Number of frames the track was matched in.
    pub hits: u32,
    pub first_seen: Duration,
    pub last_seen: Duration,
    filter: KalmanBoxFilter,
    velocity: (f64, f64),
}

impl Track {
    /// Current (filtered or predicted) box.
    pub fn bbox(&self) -> BBox {
        self.filter.bbox()
    }

    /// Centre velocity in pixels per second.
    pub fn velocity(&self) -> (f64, f64) {
        self.velocity
    }

    pub fn is_tracked(&self) -> bool {
        self.state == TrackState::Tracked
    }

    fn matched(&mut self, detection: &Detection, pts: Duration) {
        self.filter.update(&detection.bbox);
        self.score = detection.score;
        self.hits = self.hits.saturating_add(1);
        self.last_seen = pts;
        self.state = TrackState::Tracked;
    }
}

/// ByteTrack-style multi-object tracker.
#[derive(Debug, Clone)]
pub struct ByteTracker {
    settings: TrackerSettings,
    tracks: Vec<Track>,
    next_id: u64,
    last_pts: Option<Duration>,
    /// Smoothed seconds per analysed frame (converts per-step velocity to px/s).
    step_seconds: f64,
    frames: u64,
}

impl ByteTracker {
    pub fn new(settings: TrackerSettings) -> Self {
        Self {
            settings,
            tracks: Vec::new(),
            next_id: 1,
            last_pts: None,
            step_seconds: 1.0 / 25.0,
            frames: 0,
        }
    }

    pub fn settings(&self) -> &TrackerSettings {
        &self.settings
    }

    pub fn set_settings(&mut self, settings: TrackerSettings) {
        self.settings = settings;
    }

    /// Drops every track (scene cut, new source, seek). Ids keep increasing so the UI never
    /// confuses a new person with an old one.
    pub fn reset(&mut self) {
        self.tracks.clear();
        self.last_pts = None;
        self.frames = 0;
    }

    /// All live tracks (tentative, tracked and lost).
    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    /// Tracks matched in the latest frame.
    pub fn tracked(&self) -> impl Iterator<Item = &Track> {
        self.tracks.iter().filter(|t| t.is_tracked())
    }

    pub fn track(&self, id: u64) -> Option<&Track> {
        self.tracks.iter().find(|t| t.id == id)
    }

    /// Feeds the detections of one analysed frame taken at `pts`.
    pub fn update(&mut self, detections: &[Detection], pts: Duration) -> &[Track] {
        if let Some(last) = self.last_pts {
            let dt = pts.saturating_sub(last).as_secs_f64();
            if dt > 0.0 {
                self.step_seconds = 0.8 * self.step_seconds + 0.2 * dt.clamp(1.0 / 240.0, 1.0);
            }
        }
        self.last_pts = Some(pts);
        let first_frame = self.frames == 0;
        self.frames += 1;

        let s = self.settings;
        let usable = |d: &&Detection| d.bbox.is_valid() && d.bbox.area() >= s.min_box_area;
        let high: Vec<Detection> = detections
            .iter()
            .filter(usable)
            .filter(|d| d.score >= s.high_threshold)
            .copied()
            .collect();
        let low: Vec<Detection> = detections
            .iter()
            .filter(usable)
            .filter(|d| d.score >= s.low_threshold && d.score < s.high_threshold)
            .copied()
            .collect();

        for track in &mut self.tracks {
            if track.state != TrackState::Tracked {
                track.filter.freeze_height_velocity();
            }
            track.filter.predict();
        }

        // 1. Tracked + lost tracks vs confident detections.
        let pool: Vec<usize> = (0..self.tracks.len())
            .filter(|&i| self.tracks[i].state != TrackState::Tentative)
            .collect();
        let (matches, unmatched_pool, unmatched_high) = self.associate(&pool, &high, s.match_iou);
        for (t, d) in matches {
            self.tracks[t].matched(&high[d], pts);
        }

        // 2. Still-unmatched *tracked* tracks vs low-confidence detections.
        let tracked_left: Vec<usize> = unmatched_pool
            .iter()
            .copied()
            .filter(|&i| self.tracks[i].state == TrackState::Tracked)
            .collect();
        let (matches, still_unmatched, _) = self.associate(&tracked_left, &low, s.low_match_iou);
        for (t, d) in matches {
            self.tracks[t].matched(&low[d], pts);
        }
        for i in still_unmatched {
            self.tracks[i].state = TrackState::Lost;
        }

        // 3. Tentative tracks vs the remaining confident detections.
        let remaining_high: Vec<Detection> = unmatched_high.iter().map(|&d| high[d]).collect();
        let tentative: Vec<usize> = (0..self.tracks.len())
            .filter(|&i| self.tracks[i].state == TrackState::Tentative)
            .collect();
        let (matches, unconfirmed, new_candidates) =
            self.associate(&tentative, &remaining_high, s.tentative_match_iou);
        for (t, d) in matches {
            self.tracks[t].matched(&remaining_high[d], pts);
        }
        let mut doomed = vec![false; self.tracks.len()];
        for i in unconfirmed {
            doomed[i] = true;
        }

        // 4. Expire old lost tracks, then start new ones.
        let timeout = Duration::from_millis(u64::from(s.lost_timeout_ms));
        for (i, track) in self.tracks.iter().enumerate() {
            if track.state == TrackState::Lost && pts.saturating_sub(track.last_seen) > timeout {
                doomed[i] = true;
            }
        }
        let mut index = 0;
        self.tracks.retain(|_| {
            let keep = !doomed[index];
            index += 1;
            keep
        });

        for d in new_candidates.into_iter().map(|d| remaining_high[d]) {
            if d.score < s.new_track_threshold {
                continue;
            }
            let id = self.next_id;
            self.next_id += 1;
            self.tracks.push(Track {
                id,
                // Everything seen on the very first frame is trusted immediately.
                state: if first_frame {
                    TrackState::Tracked
                } else {
                    TrackState::Tentative
                },
                class_id: d.class_id,
                score: d.score,
                hits: 1,
                first_seen: pts,
                last_seen: pts,
                filter: KalmanBoxFilter::new(&d.bbox),
                velocity: (0.0, 0.0),
            });
        }

        let per_second = 1.0 / self.step_seconds.max(1e-3);
        for track in &mut self.tracks {
            let (vx, vy) = track.filter.velocity();
            track.velocity = (vx * per_second, vy * per_second);
        }
        &self.tracks
    }

    /// IoU association between `track_indices` and `detections`. Returns matched
    /// `(track index, detection index)` pairs, unmatched track indices and unmatched detection
    /// indices.
    fn associate(
        &self,
        track_indices: &[usize],
        detections: &[Detection],
        min_iou: f32,
    ) -> (Vec<(usize, usize)>, Vec<usize>, Vec<usize>) {
        let (rows, cols) = (track_indices.len(), detections.len());
        let mut costs = Vec::with_capacity(rows * cols);
        for &t in track_indices {
            let tb = self.tracks[t].bbox();
            costs.extend(detections.iter().map(|d| f64::from(1.0 - tb.iou(&d.bbox))));
        }
        let pairs = assign(&costs, rows, cols, f64::from(1.0 - min_iou));
        let mut track_matched = vec![false; rows];
        let mut det_matched = vec![false; cols];
        let matches = pairs
            .into_iter()
            .map(|(r, c)| {
                track_matched[r] = true;
                det_matched[c] = true;
                (track_indices[r], c)
            })
            .collect();
        let unmatched_tracks = (0..rows)
            .filter(|&r| !track_matched[r])
            .map(|r| track_indices[r])
            .collect();
        let unmatched_dets = (0..cols).filter(|&c| !det_matched[c]).collect();
        (matches, unmatched_tracks, unmatched_dets)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(cx: f32, cy: f32, score: f32) -> Detection {
        Detection {
            bbox: BBox::from_center(cx, cy, 80.0, 220.0),
            score,
            class_id: 0,
        }
    }

    fn ms(v: u64) -> Duration {
        Duration::from_millis(v)
    }

    #[test]
    fn keeps_ids_for_walking_people() {
        let mut tracker = ByteTracker::new(TrackerSettings::default());
        let mut ids = None;
        for step in 0..60u64 {
            let x = step as f32 * 6.0;
            let tracks = tracker.update(
                &[
                    person(300.0 + x, 400.0, 0.9),
                    person(1500.0 - x, 420.0, 0.85),
                ],
                ms(step * 40),
            );
            let mut current: Vec<u64> = tracks
                .iter()
                .filter(|t| t.is_tracked())
                .map(|t| t.id)
                .collect();
            current.sort_unstable();
            assert_eq!(current.len(), 2, "step {step}");
            match &ids {
                None => ids = Some(current),
                Some(first) => assert_eq!(first, &current, "ids changed at step {step}"),
            }
        }
        let walker = tracker
            .tracked()
            .find(|t| t.bbox().center().0 < 900.0)
            .unwrap();
        let (vx, _) = walker.velocity();
        assert!(
            (vx - 150.0).abs() < 30.0,
            "6 px per 40 ms = 150 px/s, got {vx}"
        );
    }

    #[test]
    fn low_confidence_detections_keep_a_track_alive() {
        let mut tracker = ByteTracker::new(TrackerSettings::default());
        tracker.update(&[person(500.0, 400.0, 0.9)], ms(0));
        tracker.update(&[person(505.0, 400.0, 0.9)], ms(40));
        let id = tracker.tracked().next().unwrap().id;
        // Partially occluded: the detector is unsure, but the track survives.
        for step in 2..10u64 {
            tracker.update(
                &[person(500.0 + step as f32 * 5.0, 400.0, 0.3)],
                ms(step * 40),
            );
            let t = tracker.track(id).unwrap();
            assert_eq!(t.state, TrackState::Tracked, "step {step}");
        }
    }

    #[test]
    fn lost_tracks_are_reacquired_then_expire() {
        let settings = TrackerSettings {
            lost_timeout_ms: 500,
            ..TrackerSettings::default()
        };
        let mut tracker = ByteTracker::new(settings);
        tracker.update(&[person(500.0, 400.0, 0.9)], ms(0));
        let id = tracker.tracked().next().unwrap().id;
        tracker.update(&[], ms(40));
        assert_eq!(tracker.track(id).unwrap().state, TrackState::Lost);
        tracker.update(&[person(500.0, 400.0, 0.9)], ms(200));
        assert_eq!(
            tracker.track(id).unwrap().state,
            TrackState::Tracked,
            "re-associated"
        );
        for step in 0..20u64 {
            tracker.update(&[], ms(240 + step * 40));
        }
        assert!(tracker.track(id).is_none(), "expired after the timeout");
    }

    #[test]
    fn single_noisy_detections_do_not_become_tracks() {
        let mut tracker = ByteTracker::new(TrackerSettings::default());
        tracker.update(&[person(500.0, 400.0, 0.9)], ms(0));
        // A one-frame false positive somewhere else.
        tracker.update(
            &[person(500.0, 400.0, 0.9), person(1500.0, 300.0, 0.7)],
            ms(40),
        );
        tracker.update(&[person(500.0, 400.0, 0.9)], ms(80));
        assert_eq!(tracker.tracks().len(), 1);
    }

    #[test]
    fn tentative_tracks_confirm_on_second_sighting() {
        let mut tracker = ByteTracker::new(TrackerSettings::default());
        tracker.update(&[], ms(0));
        tracker.update(&[person(800.0, 400.0, 0.9)], ms(40));
        assert_eq!(tracker.tracks()[0].state, TrackState::Tentative);
        tracker.update(&[person(804.0, 400.0, 0.9)], ms(80));
        assert_eq!(tracker.tracks()[0].state, TrackState::Tracked);
    }

    #[test]
    fn reset_clears_tracks_but_not_the_id_sequence() {
        let mut tracker = ByteTracker::new(TrackerSettings::default());
        tracker.update(&[person(500.0, 400.0, 0.9)], ms(0));
        let first = tracker.tracks()[0].id;
        tracker.reset();
        assert!(tracker.tracks().is_empty());
        tracker.update(&[person(500.0, 400.0, 0.9)], ms(40));
        assert!(tracker.tracks()[0].id > first);
    }

    #[test]
    fn tiny_and_invalid_boxes_are_ignored() {
        let mut tracker = ByteTracker::new(TrackerSettings::default());
        let tiny = Detection {
            bbox: BBox::from_center(10.0, 10.0, 5.0, 5.0),
            score: 0.99,
            class_id: 0,
        };
        let nan = Detection {
            bbox: BBox::new(f32::NAN, 0.0, 1.0, 1.0),
            score: 0.99,
            class_id: 0,
        };
        tracker.update(&[tiny, nan], ms(0));
        assert!(tracker.tracks().is_empty());
    }
}
