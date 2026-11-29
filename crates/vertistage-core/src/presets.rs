//! One-click presets for Simple mode: tracking behaviour presets and Red Zone framing presets.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::geometry::NormRect;
use crate::profile::Profile;
use crate::subject::{AutoStrategy, FallbackAction};

/// Tracking behaviour presets. They tune physics, locking and fallbacks, never the Red Zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Preset {
    /// Church service or keynote: calm, slow, generous dead zone.
    StageSpeaker,
    /// Concerts: steady framing that resists hopping between band members.
    LiveBand,
    /// Desk or podcast: almost static, ignores small movements.
    DeskPodcast,
    /// Sports, dance: responsive pans that keep up with fast subjects.
    FastAction,
    /// Edited online videos: aggressive scene-cut snapping.
    EditedVideo,
}

impl Preset {
    pub const ALL: [Self; 5] = [
        Self::StageSpeaker,
        Self::LiveBand,
        Self::DeskPodcast,
        Self::FastAction,
        Self::EditedVideo,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::StageSpeaker => "Stage Speaker",
            Self::LiveBand => "Live Band / Musician",
            Self::DeskPodcast => "Desk / Podcast",
            Self::FastAction => "Fast Action",
            Self::EditedVideo => "Edited Video / YouTube Clip",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::StageSpeaker => {
                "Calm, slow pans for a speaker walking the stage; returns to centre when they leave."
            }
            Self::LiveBand => {
                "Steady framing that stays on one performer instead of hopping between band members."
            }
            Self::DeskPodcast => "Nearly static framing that ignores small movements at a desk.",
            Self::FastAction => "Quick, responsive pans that keep up with fast-moving subjects.",
            Self::EditedVideo => "Snaps instantly at every camera cut of an edited video.",
        }
    }

    /// Applies the preset's tuning to a profile (Red Zone, aspect and output stay untouched).
    pub fn apply(self, profile: &mut Profile) {
        let g = &mut profile.gimbal;
        let s = &mut profile.subject;
        match self {
            Self::StageSpeaker => {
                (g.deadzone, g.kp, g.feedforward, g.max_speed, g.max_accel) =
                    (0.10, 2.2, 0.4, 0.35, 0.9);
                s.auto_strategy = AutoStrategy::Balanced;
                (s.fallback.hold_ms, s.fallback.action) = (3000, FallbackAction::ReturnToCenter);
                profile.scene_cut.sensitivity = 0.4;
            }
            Self::LiveBand => {
                (g.deadzone, g.kp, g.feedforward, g.max_speed, g.max_accel) =
                    (0.07, 3.0, 0.55, 0.5, 1.4);
                s.switch_margin = 1.6;
                s.switch_dwell_ms = 1200;
                (s.fallback.hold_ms, s.fallback.action) = (2500, FallbackAction::HoldPosition);
                profile.scene_cut.sensitivity = 0.5;
            }
            Self::DeskPodcast => {
                (g.deadzone, g.kp, g.feedforward, g.max_speed, g.max_accel) =
                    (0.15, 1.6, 0.2, 0.25, 0.6);
                s.auto_strategy = AutoStrategy::Largest;
                (s.fallback.hold_ms, s.fallback.action) = (5000, FallbackAction::HoldPosition);
                profile.scene_cut.sensitivity = 0.3;
            }
            Self::FastAction => {
                (g.deadzone, g.kp, g.feedforward, g.max_speed, g.max_accel) =
                    (0.03, 5.5, 0.85, 1.2, 4.0);
                profile.detector.max_hz = 30.0;
                (s.fallback.hold_ms, s.fallback.action) =
                    (800, FallbackAction::SwitchToNextSubject);
                profile.scene_cut.sensitivity = 0.5;
            }
            Self::EditedVideo => {
                (g.deadzone, g.kp, g.feedforward, g.max_speed, g.max_accel) =
                    (0.05, 4.0, 0.6, 0.8, 2.5);
                profile.tracker.lost_timeout_ms = 800;
                (s.fallback.hold_ms, s.fallback.action) =
                    (600, FallbackAction::SwitchToNextSubject);
                profile.scene_cut.sensitivity = 0.8;
                profile.scene_cut.cooldown_ms = 300;
            }
        }
    }

    /// A default profile with this preset applied.
    pub fn profile(self) -> Profile {
        let mut profile = Profile {
            name: String::from(self.label()),
            ..Profile::default()
        };
        self.apply(&mut profile);
        profile
    }
}

/// Quick Red Zone framings for Simple mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ZonePreset {
    /// The whole input canvas.
    FullFrame,
    /// Excludes ceiling banners above and the audience below.
    StageCrop,
    /// A tighter zone: shorter zone height means a closer vertical crop.
    CloseUp,
}

impl ZonePreset {
    pub const ALL: [Self; 3] = [Self::FullFrame, Self::StageCrop, Self::CloseUp];

    pub const fn label(self) -> &'static str {
        match self {
            Self::FullFrame => "Full Frame",
            Self::StageCrop => "Stage Crop",
            Self::CloseUp => "Close-Up",
        }
    }

    pub const fn zone(self) -> NormRect {
        match self {
            Self::FullFrame => NormRect::FULL,
            Self::StageCrop => NormRect {
                x: 0.0,
                y: 0.12,
                w: 1.0,
                h: 0.70,
            },
            Self::CloseUp => NormRect {
                x: 0.1,
                y: 0.15,
                w: 0.8,
                h: 0.5,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gimbal::GimbalParams;

    #[test]
    fn presets_produce_valid_distinct_profiles() {
        let profiles: Vec<Profile> = Preset::ALL.iter().map(|p| p.profile()).collect();
        for (preset, profile) in Preset::ALL.iter().zip(&profiles) {
            assert!(profile.validate().is_ok(), "{preset:?}");
            assert_eq!(
                profile.gimbal,
                profile.gimbal.sanitized(),
                "{preset:?} stays inside supported ranges"
            );
            assert_eq!(
                profile.red_zone,
                NormRect::FULL,
                "presets never move the Red Zone"
            );
        }
        for (i, a) in profiles.iter().enumerate() {
            for b in &profiles[i + 1..] {
                assert_ne!(a.gimbal, b.gimbal);
            }
        }
    }

    #[test]
    fn fast_action_is_quicker_than_stage_speaker() {
        let fast = Preset::FastAction.profile().gimbal;
        let calm = Preset::StageSpeaker.profile().gimbal;
        assert!(
            fast.max_speed > calm.max_speed && fast.kp > calm.kp && fast.deadzone < calm.deadzone
        );
        assert_ne!(fast, GimbalParams::default());
    }

    #[test]
    fn edited_video_snaps_aggressively() {
        let p = Preset::EditedVideo.profile();
        assert!(p.scene_cut.sensitivity > Profile::default().scene_cut.sensitivity);
    }

    #[test]
    fn zone_presets_are_valid() {
        for z in ZonePreset::ALL {
            assert!(z.zone().validate().is_ok(), "{z:?}");
        }
    }
}
