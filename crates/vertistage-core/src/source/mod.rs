//! Input sources: cameras and capture cards, local files, network streams and online links,
//! all delivering frames into the live pipeline through [`LatestFrameGrabber`].

#[cfg(feature = "camera")]
pub mod camera;
pub mod devices;
mod grabber;
mod open;

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use self::grabber::{
    CaptureStats, CaptureStatus, GrabberConfig, LatestFrameGrabber, ReconnectPolicy, SourceOpener,
};
pub use self::open::{FfmpegSource, expected_frames, open_source};
use crate::frame::Frame;
use crate::geometry::Size;
use crate::media::{ClipRange, MediaError};

/// What the user picked as input (one session at a time; not part of a profile).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum SourceSpec {
    /// A camera, capture card or virtual camera (Canon EOS Webcam Utility, Camo, DroidCam, …).
    Camera {
        /// Device id from [`devices::list_capture_devices`].
        device: String,
        #[serde(default)]
        width: Option<u32>,
        #[serde(default)]
        height: Option<u32>,
        #[serde(default)]
        fps: Option<u32>,
    },
    /// A local video file, played back in real time for the live preview.
    File {
        path: PathBuf,
        #[serde(default)]
        clip: Option<ClipRange>,
        #[serde(default)]
        looped: bool,
    },
    /// RTSP / SRT / RTMP stream or a direct HTTP media / HLS / DASH URL.
    Stream { url: String },
    /// A web page (YouTube, Twitch, Vimeo, …) resolved with yt-dlp.
    Online {
        url: String,
        /// yt-dlp format expression; `None` picks the best ≤ 1080p.
        #[serde(default)]
        format: Option<String>,
    },
}

/// Errors opening or reading a source.
#[derive(Debug, Error)]
pub enum SourceError {
    #[error(transparent)]
    Media(#[from] MediaError),
    #[error("camera error: {0}")]
    Camera(String),
    #[error("camera {0:?} was not found")]
    DeviceNotFound(String),
    #[error("{0}")]
    Unsupported(String),
}

impl SourceError {
    /// Errors that a reconnect cannot fix (bad URL, missing file, unsupported input).
    pub fn is_permanent(&self) -> bool {
        match self {
            Self::Media(
                MediaError::Url(_)
                | MediaError::NoVideo(_)
                | MediaError::ToolNotFound { .. }
                | MediaError::Timecode(_),
            ) => true,
            Self::Media(MediaError::Io(err)) => err.kind() == std::io::ErrorKind::NotFound,
            Self::Unsupported(_) => true,
            _ => false,
        }
    }
}

/// A stream of frames. Sources are created and used on the capture thread, so they need not be
/// `Send` (native camera handles often are not).
pub trait FrameSource {
    /// Log-safe description (URLs redacted).
    fn describe(&self) -> String;
    fn size(&self) -> Size;
    fn fps(&self) -> f64;
    /// Blocks for the next frame; `Ok(None)` at the end of finite inputs.
    fn next_frame(&mut self) -> Result<Option<Frame>, SourceError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_specs_serialize_with_a_kind_tag() {
        let spec = SourceSpec::Online {
            url: String::from("https://youtu.be/x"),
            format: None,
        };
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(json["kind"], "online");
        let back: SourceSpec =
            serde_json::from_value(serde_json::json!({"kind": "camera", "device": "native:0"}))
                .unwrap();
        assert_eq!(
            back,
            SourceSpec::Camera {
                device: String::from("native:0"),
                width: None,
                height: None,
                fps: None
            }
        );
    }

    #[test]
    fn permanent_errors_are_not_retried() {
        assert!(SourceError::Media(MediaError::NoVideo(String::from("x"))).is_permanent());
        assert!(SourceError::Unsupported(String::from("x")).is_permanent());
        assert!(!SourceError::Camera(String::from("device busy")).is_permanent());
        assert!(
            !SourceError::Media(MediaError::ToolFailed {
                tool: "ffmpeg",
                message: String::from("Connection reset")
            })
            .is_permanent()
        );
    }
}
