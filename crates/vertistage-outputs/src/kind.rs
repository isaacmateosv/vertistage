use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Families of sinks the rendered vertical frame can be published to.
///
/// The serialized names are part of the profile / IPC contract — never rename them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum OutputKind {
    /// macOS zero-copy GPU texture sharing (Metal / IOSurface) via a Syphon server.
    #[serde(rename = "syphon")]
    Syphon,
    /// Windows zero-copy DirectX texture sharing via a Spout2 sender.
    #[serde(rename = "spout2")]
    Spout2,
    /// Linux virtual V4L2 device (`/dev/videoN`) backed by v4l2loopback; PipeWire exposes it to
    /// PipeWire-based apps as a camera node automatically.
    #[serde(rename = "v4l2loopback")]
    V4l2Loopback,
    /// Shared-memory frame ring read by the VertiStage OBS source plugin.
    #[serde(rename = "shared-memory")]
    SharedMemory,
    /// "VertiStage Camera": the CoreMediaIO extension (macOS) reading the shared-memory ring.
    #[serde(rename = "virtual-camera")]
    VirtualCamera,
    /// Local low-latency SRT stream that OBS reads with a plain Media Source.
    #[serde(rename = "srt")]
    Srt,
    /// Local MPEG-TS over UDP.
    #[serde(rename = "udp-mpegts")]
    UdpMpegTs,
    /// RTMP push to a local relay or a streaming ingest.
    #[serde(rename = "rtmp")]
    Rtmp,
}

impl OutputKind {
    /// Every output kind, in UI display order.
    pub const ALL: [Self; 8] = [
        Self::Syphon,
        Self::Spout2,
        Self::V4l2Loopback,
        Self::SharedMemory,
        Self::VirtualCamera,
        Self::Srt,
        Self::UdpMpegTs,
        Self::Rtmp,
    ];

    /// Stable wire name, identical to the serde representation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Syphon => "syphon",
            Self::Spout2 => "spout2",
            Self::V4l2Loopback => "v4l2loopback",
            Self::SharedMemory => "shared-memory",
            Self::VirtualCamera => "virtual-camera",
            Self::Srt => "srt",
            Self::UdpMpegTs => "udp-mpegts",
            Self::Rtmp => "rtmp",
        }
    }

    /// Human-readable name for menus and status lines.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Syphon => "Syphon",
            Self::Spout2 => "Spout2",
            Self::V4l2Loopback => "v4l2loopback",
            Self::SharedMemory => "OBS Plugin (shared memory)",
            Self::VirtualCamera => "VertiStage Camera",
            Self::Srt => "Local SRT",
            Self::UdpMpegTs => "MPEG-TS over UDP",
            Self::Rtmp => "RTMP",
        }
    }

    /// Whether the operating system this binary targets can host this kind of sink at all.
    pub const fn platform_supported(self) -> bool {
        match self {
            Self::Syphon | Self::VirtualCamera => cfg!(target_os = "macos"),
            Self::Spout2 => cfg!(target_os = "windows"),
            Self::V4l2Loopback => cfg!(target_os = "linux"),
            Self::SharedMemory | Self::Srt | Self::UdpMpegTs | Self::Rtmp => true,
        }
    }

    /// Whether frames reach the consumer as a shared GPU texture, with no encode.
    pub const fn is_zero_copy(self) -> bool {
        matches!(self, Self::Syphon | Self::Spout2)
    }

    /// The sink OBS should use on this OS: the zero-copy texture share where one exists, the
    /// v4l2loopback device on Linux, local SRT anywhere else.
    pub const fn preferred_for_host() -> Self {
        if cfg!(target_os = "macos") {
            Self::Syphon
        } else if cfg!(target_os = "windows") {
            Self::Spout2
        } else if cfg!(target_os = "linux") {
            Self::V4l2Loopback
        } else {
            Self::Srt
        }
    }
}

impl fmt::Display for OutputKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn preferred_sink_is_supported_on_this_host() {
        assert!(OutputKind::preferred_for_host().platform_supported());
    }

    #[test]
    fn portable_sinks_work_everywhere() {
        for kind in [
            OutputKind::Srt,
            OutputKind::UdpMpegTs,
            OutputKind::Rtmp,
            OutputKind::SharedMemory,
        ] {
            assert!(
                kind.platform_supported(),
                "{kind} must be available on every OS"
            );
            assert!(!kind.is_zero_copy());
        }
    }

    #[test]
    fn wire_names_are_unique_and_match_serde() {
        let mut seen = HashSet::new();
        for kind in OutputKind::ALL {
            assert!(
                seen.insert(kind.as_str()),
                "duplicate wire name {}",
                kind.as_str()
            );
            let json = serde_json::to_string(&kind).unwrap();
            assert_eq!(json, format!("\"{}\"", kind.as_str()));
            let back: OutputKind = serde_json::from_str(&json).unwrap();
            assert_eq!(back, kind);
        }
    }

    #[test]
    fn unknown_wire_name_is_rejected() {
        assert!(serde_json::from_str::<OutputKind>("\"ndi\"").is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_prefers_syphon() {
        assert_eq!(OutputKind::preferred_for_host(), OutputKind::Syphon);
        assert!(!OutputKind::Spout2.platform_supported());
    }
}
