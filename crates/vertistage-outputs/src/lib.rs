//! # vertistage-outputs
//!
//! Low-latency sinks that publish VertiStage's rendered vertical frame to OBS Studio and other
//! consumers, plus the OBS WebSocket v5 controller:
//!
//! * **macOS** — [`syphon::SyphonSink`] (zero-copy Metal/IOSurface) and the shared-memory ring
//!   read by the "VertiStage Camera" CoreMediaIO extension.
//! * **Windows** — [`spout::SpoutSink`] (zero-copy DirectX 11).
//! * **Linux** — [`v4l2::V4l2LoopbackSink`] (a virtual `/dev/videoN` webcam, also visible to
//!   PipeWire apps).
//! * **Everywhere** — [`network::NetworkSink`] (local SRT listener, MPEG-TS over UDP, RTMP) and
//!   [`shm::SharedMemorySink`] for the OBS source plugin in `obs-plugin/`.
//!
//! Platform sinks are compiled behind `#[cfg(target_os = "...")]`; CI builds every OS.

pub mod network;
pub mod obs;
pub mod shm;
#[cfg(target_os = "windows")]
pub mod spout;
#[cfg(target_os = "macos")]
pub mod syphon;
#[cfg(target_os = "linux")]
pub mod v4l2;
pub mod yuv;

mod kind;

use std::net::IpAddr;
use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use vertistage_core::live::{FrameSink, ThreadedSink};
use vertistage_core::media::MediaUrl;
use vertistage_core::media::ffmpeg::{FfmpegTools, VideoEncoder};

pub use self::kind::OutputKind;
use self::network::{NetworkSink, NetworkTarget};
use self::obs::ObsSource;

/// Name every VertiStage sink publishes under by default.
pub const DEFAULT_SOURCE_NAME: &str = "VertiStage Live";
/// Default local SRT port.
pub const DEFAULT_SRT_PORT: u16 = 9710;

fn default_name() -> String {
    String::from(DEFAULT_SOURCE_NAME)
}

fn default_shm() -> String {
    String::from(shm::DEFAULT_NAME)
}

fn default_bind() -> String {
    String::from("127.0.0.1")
}

fn default_srt_port() -> u16 {
    DEFAULT_SRT_PORT
}

fn default_latency() -> u32 {
    20
}

/// A configured output (persisted in app settings, never in profiles).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum SinkConfig {
    Syphon {
        #[serde(default = "default_name")]
        name: String,
    },
    Spout2 {
        #[serde(default = "default_name")]
        name: String,
    },
    V4l2Loopback {
        device: PathBuf,
    },
    SharedMemory {
        #[serde(default = "default_shm")]
        name: String,
    },
    /// The macOS camera extension's ring; signed builds use the app-group name configured in the
    /// extension's `VertiStageSharedMemoryName` (e.g. `<TeamID>.com.vertistage/vcam`).
    VirtualCamera {
        #[serde(default = "default_shm")]
        name: String,
    },
    Srt {
        #[serde(default = "default_bind")]
        bind: String,
        #[serde(default = "default_srt_port")]
        port: u16,
        #[serde(default = "default_latency")]
        latency_ms: u32,
    },
    Udp {
        host: String,
        port: u16,
    },
    Rtmp {
        url: String,
    },
}

#[derive(Debug, Error)]
pub enum OutputError {
    #[error("{0} is not available on this operating system")]
    Unsupported(OutputKind),
    #[error("invalid output settings: {0}")]
    Invalid(String),
    #[error("FFmpeg is required for {0} outputs")]
    NeedsFfmpeg(OutputKind),
    #[error("{0}")]
    Failed(String),
}

/// Encoding parameters for sinks that encode (network outputs).
#[derive(Debug, Clone)]
pub struct SinkContext {
    pub tools: Option<FfmpegTools>,
    pub fps: f64,
    pub encoder: VideoEncoder,
    pub bitrate_kbps: u32,
}

impl SinkConfig {
    pub fn kind(&self) -> OutputKind {
        match self {
            Self::Syphon { .. } => OutputKind::Syphon,
            Self::Spout2 { .. } => OutputKind::Spout2,
            Self::V4l2Loopback { .. } => OutputKind::V4l2Loopback,
            Self::SharedMemory { .. } => OutputKind::SharedMemory,
            Self::VirtualCamera { .. } => OutputKind::VirtualCamera,
            Self::Srt { .. } => OutputKind::Srt,
            Self::Udp { .. } => OutputKind::UdpMpegTs,
            Self::Rtmp { .. } => OutputKind::Rtmp,
        }
    }

    /// The recommended OBS output for this OS.
    pub fn default_for_host() -> Self {
        match OutputKind::preferred_for_host() {
            OutputKind::Syphon => Self::Syphon {
                name: default_name(),
            },
            OutputKind::Spout2 => Self::Spout2 {
                name: default_name(),
            },
            OutputKind::V4l2Loopback => Self::V4l2Loopback {
                device: PathBuf::from("/dev/video10"),
            },
            _ => Self::Srt {
                bind: default_bind(),
                port: DEFAULT_SRT_PORT,
                latency_ms: default_latency(),
            },
        }
    }

    fn network_target(&self) -> Result<Option<NetworkTarget>, OutputError> {
        Ok(match self {
            Self::Srt {
                bind,
                port,
                latency_ms,
            } => {
                bind.parse::<IpAddr>().map_err(|_| {
                    OutputError::Invalid(format!("SRT bind address {bind:?} is not an IP address"))
                })?;
                if *port == 0 {
                    return Err(OutputError::Invalid(String::from("SRT port must not be 0")));
                }
                Some(NetworkTarget::Srt {
                    bind: bind.clone(),
                    port: *port,
                    latency_ms: (*latency_ms).clamp(1, 2000),
                })
            }
            Self::Udp { host, port } => {
                host.parse::<IpAddr>().map_err(|_| {
                    OutputError::Invalid(format!("UDP host {host:?} is not an IP address"))
                })?;
                Some(NetworkTarget::Udp {
                    host: host.clone(),
                    port: *port,
                })
            }
            Self::Rtmp { url } => {
                let url = MediaUrl::parse(url).map_err(|e| OutputError::Invalid(e.to_string()))?;
                if !matches!(url.scheme(), "rtmp" | "rtmps") {
                    return Err(OutputError::Invalid(String::from(
                        "RTMP outputs need an rtmp:// or rtmps:// URL",
                    )));
                }
                Some(NetworkTarget::Rtmp { url })
            }
            _ => None,
        })
    }

    /// How OBS should read this output (for the one-click OBS setup).
    pub fn obs_source(&self) -> Option<ObsSource> {
        match self {
            Self::Syphon { name } => Some(ObsSource::Syphon {
                server: name.clone(),
                app_name: host_app_name(),
            }),
            Self::Spout2 { name } => Some(ObsSource::Spout {
                sender: name.clone(),
            }),
            Self::V4l2Loopback { device } => Some(ObsSource::V4l2 {
                device: device.clone(),
            }),
            Self::Srt { .. } | Self::Udp { .. } => {
                self.network_target()
                    .ok()
                    .flatten()
                    .map(|t| ObsSource::MediaSource {
                        url: t.obs_input_url(),
                    })
            }
            Self::SharedMemory { name } => Some(ObsSource::Plugin {
                shm_name: name.clone(),
            }),
            Self::VirtualCamera { .. } | Self::Rtmp { .. } => None,
        }
    }
}

/// The process name Syphon clients see as the server's application.
fn host_app_name() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or_else(|| String::from("VertiStage"))
}

/// Builds a live sink. Sinks that may block (network encoders) are wrapped in a
/// [`ThreadedSink`] so they can never stall the 60 FPS render loop.
pub fn build_sink(
    config: &SinkConfig,
    ctx: &SinkContext,
) -> Result<Box<dyn FrameSink>, OutputError> {
    let kind = config.kind();
    if !kind.platform_supported() {
        return Err(OutputError::Unsupported(kind));
    }
    if let Some(target) = config.network_target()? {
        let tools = ctx.tools.clone().ok_or(OutputError::NeedsFfmpeg(kind))?;
        let sink = NetworkSink::new(tools, target, ctx.fps, ctx.encoder, ctx.bitrate_kbps);
        return Ok(Box::new(ThreadedSink::new(Box::new(sink))));
    }
    match config {
        SinkConfig::SharedMemory { name } => Ok(Box::new(
            shm::SharedMemorySink::new(name).map_err(|e| OutputError::Failed(e.to_string()))?,
        )),
        SinkConfig::VirtualCamera { name } => Ok(Box::new(
            shm::SharedMemorySink::new(name).map_err(|e| OutputError::Failed(e.to_string()))?,
        )),
        #[cfg(target_os = "macos")]
        SinkConfig::Syphon { name } => Ok(Box::new(
            syphon::SyphonSink::new(name).map_err(|e| OutputError::Failed(e.to_string()))?,
        )),
        #[cfg(target_os = "windows")]
        SinkConfig::Spout2 { name } => Ok(Box::new(
            spout::SpoutSink::new(name).map_err(|e| OutputError::Failed(e.to_string()))?,
        )),
        #[cfg(target_os = "linux")]
        SinkConfig::V4l2Loopback { device } => Ok(Box::new(ThreadedSink::new(Box::new(
            v4l2::V4l2LoopbackSink::new(device),
        )))),
        _ => Err(OutputError::Unsupported(kind)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configs_serialize_with_defaults() {
        let config: SinkConfig = serde_json::from_str(r#"{"kind":"srt"}"#).unwrap();
        assert_eq!(
            config,
            SinkConfig::Srt {
                bind: String::from("127.0.0.1"),
                port: 9710,
                latency_ms: 20
            }
        );
        assert_eq!(config.kind(), OutputKind::Srt);
        let syphon: SinkConfig = serde_json::from_str(r#"{"kind":"syphon"}"#).unwrap();
        assert_eq!(
            syphon,
            SinkConfig::Syphon {
                name: String::from(DEFAULT_SOURCE_NAME)
            }
        );
        assert!(SinkConfig::default_for_host().kind().platform_supported());
    }

    #[test]
    fn invalid_network_settings_are_rejected() {
        let ctx = SinkContext {
            tools: None,
            fps: 60.0,
            encoder: VideoEncoder::X264,
            bitrate_kbps: 8000,
        };
        let bad_bind = SinkConfig::Srt {
            bind: String::from("not an ip; rm -rf /"),
            port: 9710,
            latency_ms: 20,
        };
        assert!(matches!(
            build_sink(&bad_bind, &ctx),
            Err(OutputError::Invalid(_))
        ));
        let bad_rtmp = SinkConfig::Rtmp {
            url: String::from("https://example.com/live"),
        };
        assert!(matches!(
            build_sink(&bad_rtmp, &ctx),
            Err(OutputError::Invalid(_))
        ));
        let no_ffmpeg = SinkConfig::Udp {
            host: String::from("127.0.0.1"),
            port: 9000,
        };
        assert!(matches!(
            build_sink(&no_ffmpeg, &ctx),
            Err(OutputError::NeedsFfmpeg(_))
        ));
    }

    #[test]
    fn obs_sources_follow_the_sink() {
        let srt = SinkConfig::Srt {
            bind: String::from("127.0.0.1"),
            port: 9710,
            latency_ms: 20,
        };
        assert_eq!(
            srt.obs_source(),
            Some(ObsSource::MediaSource {
                url: String::from("srt://127.0.0.1:9710?mode=caller&latency=20000")
            })
        );
        assert!(matches!(
            SinkConfig::Spout2 {
                name: String::from("X")
            }
            .obs_source(),
            Some(ObsSource::Spout { .. })
        ));
        assert_eq!(
            SinkConfig::Rtmp {
                url: String::from("rtmp://e.com/app")
            }
            .obs_source(),
            None
        );
    }

    #[test]
    fn unsupported_platform_sinks_are_refused() {
        let ctx = SinkContext {
            tools: None,
            fps: 60.0,
            encoder: VideoEncoder::X264,
            bitrate_kbps: 8000,
        };
        let foreign = if cfg!(target_os = "windows") {
            SinkConfig::Syphon {
                name: default_name(),
            }
        } else {
            SinkConfig::Spout2 {
                name: default_name(),
            }
        };
        assert!(matches!(
            build_sink(&foreign, &ctx),
            Err(OutputError::Unsupported(_))
        ));
    }

    #[test]
    fn shared_memory_sinks_build_everywhere() {
        let ctx = SinkContext {
            tools: None,
            fps: 60.0,
            encoder: VideoEncoder::X264,
            bitrate_kbps: 8000,
        };
        let config = SinkConfig::SharedMemory {
            name: format!("vs-lib-{}", std::process::id() % 100_000),
        };
        let mut sink = build_sink(&config, &ctx).unwrap();
        sink.close();
    }
}
