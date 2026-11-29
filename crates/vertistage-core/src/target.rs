//! What the analysis thread hands to the render thread, and the lock-free "latest value wins"
//! slots that carry frames and target states between threads.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use arc_swap::ArcSwapOption;
use serde::{Serialize, Serializer};

use crate::detect::BBox;
use crate::gimbal::AimPoint;
use crate::scene_cut::SceneCutScore;
use crate::subject::LockStatus;

/// A tracked person, for the canvas overlay.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackedBox {
    pub id: u64,
    pub bbox: BBox,
    pub score: f32,
    pub is_target: bool,
}

/// Result of analysing one frame, published atomically for the 60 FPS render loop and the UI.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetState {
    /// Monotonic analysis counter.
    pub seq: u64,
    /// Timestamp of the analysed frame.
    #[serde(rename = "ptsMs", serialize_with = "as_millis")]
    pub pts: Duration,
    /// Where the gimbal should point.
    pub aim: AimPoint,
    /// Jump instead of panning (scene cut).
    pub snap: bool,
    pub status: LockStatus,
    pub target_id: Option<u64>,
    pub confidence: f32,
    /// Confirmed tracks inside the Red Zone.
    pub boxes: Vec<TrackedBox>,
    pub scene_cut: SceneCutScore,
    /// Detector time for this frame.
    pub inference_ms: f32,
    /// Whole analysis time (scene cut + detection + tracking + selection).
    pub analysis_ms: f32,
    /// Feedback for the latest lock command.
    pub notice: Option<String>,
    /// Detector failure for this frame, if any (the pipeline keeps running).
    pub error: Option<String>,
}

fn as_millis<S: Serializer>(value: &Duration, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_f64(value.as_secs_f64() * 1000.0)
}

/// Single-writer, many-reader slot holding only the newest value. Writers never block, readers
/// never see a queue of stale values: exactly what live video needs.
pub struct LatestSlot<T> {
    value: ArcSwapOption<T>,
    seq: AtomicU64,
}

impl<T> std::fmt::Debug for LatestSlot<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LatestSlot")
            .field("seq", &self.seq())
            .finish_non_exhaustive()
    }
}

impl<T> Default for LatestSlot<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> LatestSlot<T> {
    pub fn new() -> Self {
        Self {
            value: ArcSwapOption::empty(),
            seq: AtomicU64::new(0),
        }
    }

    /// Replaces the value; returns its sequence number (starting at 1).
    pub fn publish(&self, value: T) -> u64 {
        self.publish_arc(Arc::new(value))
    }

    pub fn publish_arc(&self, value: Arc<T>) -> u64 {
        self.value.store(Some(value));
        self.seq.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// The newest value, if any.
    pub fn latest(&self) -> Option<Arc<T>> {
        self.value.load_full()
    }

    /// Number of values published so far (lets readers detect new values cheaply).
    pub fn seq(&self) -> u64 {
        self.seq.load(Ordering::Acquire)
    }

    pub fn clear(&self) {
        self.value.store(None);
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    #[test]
    fn readers_always_see_the_newest_value() {
        let slot = LatestSlot::new();
        assert!(slot.latest().is_none());
        assert_eq!(slot.publish(1), 1);
        assert_eq!(slot.publish(2), 2);
        assert_eq!(slot.latest().as_deref(), Some(&2));
        slot.clear();
        assert!(slot.latest().is_none());
        assert_eq!(slot.seq(), 2);
    }

    #[test]
    fn concurrent_writer_and_readers_never_block_or_go_backwards() {
        let slot = Arc::new(LatestSlot::<u64>::new());
        let writer = {
            let slot = Arc::clone(&slot);
            thread::spawn(move || {
                for i in 1..=10_000u64 {
                    slot.publish(i);
                }
            })
        };
        let readers: Vec<_> = (0..4)
            .map(|_| {
                let slot = Arc::clone(&slot);
                thread::spawn(move || {
                    let mut last = 0;
                    for _ in 0..10_000 {
                        if let Some(v) = slot.latest() {
                            assert!(*v >= last, "value went backwards");
                            last = *v;
                        }
                    }
                })
            })
            .collect();
        writer.join().unwrap();
        for r in readers {
            r.join().unwrap();
        }
        assert_eq!(slot.latest().as_deref(), Some(&10_000));
    }

    #[test]
    fn target_state_serializes_for_the_ui() {
        let state = TargetState {
            seq: 3,
            pts: Duration::from_millis(1500),
            aim: AimPoint::at(10.0, 20.0),
            snap: false,
            status: LockStatus::Locked,
            target_id: Some(7),
            confidence: 0.9,
            boxes: vec![TrackedBox {
                id: 7,
                bbox: BBox::new(0.0, 0.0, 10.0, 20.0),
                score: 0.9,
                is_target: true,
            }],
            scene_cut: SceneCutScore::default(),
            inference_ms: 4.0,
            analysis_ms: 5.0,
            notice: None,
            error: None,
        };
        let json = serde_json::to_value(&state).unwrap();
        assert_eq!(json["ptsMs"], 1500.0);
        assert_eq!(json["status"], "locked");
        assert_eq!(json["boxes"][0]["isTarget"], true);
        assert_eq!(json["aim"]["x"], 10.0);
    }
}
