//! Zero-plugin network outputs: a local SRT listener or MPEG-TS over UDP that OBS reads with a
//! plain Media Source, or an RTMP push — all encoded with low-latency settings by FFmpeg.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{BufWriter, ErrorKind, Write};
use std::process::{ChildStdin, Stdio};
use std::time::{Duration, Instant};

use vertistage_core::frame::Frame;
use vertistage_core::live::{FrameSink, SinkError};
use vertistage_core::media::MediaUrl;
use vertistage_core::media::ffmpeg::{FfmpegTools, VideoEncoder};
use vertistage_core::media::process::{ChildGuard, TailCollector};

/// Restarts allowed per minute before the sink gives up (e.g. port permanently taken).
const MAX_RESTARTS_PER_MINUTE: usize = 6;

/// Where a network sink sends the stream.
#[derive(Debug, Clone, PartialEq)]
pub enum NetworkTarget {
    /// VertiStage listens; OBS connects as caller. `latency_ms` is the SRT receive latency.
    Srt {
        bind: String,
        port: u16,
        latency_ms: u32,
    },
    Udp {
        host: String,
        port: u16,
    },
    Rtmp {
        url: MediaUrl,
    },
}

impl NetworkTarget {
    /// The URL FFmpeg writes to.
    fn output_url(&self) -> String {
        match self {
            Self::Srt {
                bind,
                port,
                latency_ms,
            } => {
                format!(
                    "srt://{bind}:{port}?mode=listener&transtype=live&latency={}",
                    u64::from(*latency_ms) * 1000
                )
            }
            Self::Udp { host, port } => format!("udp://{host}:{port}?pkt_size=1316"),
            Self::Rtmp { url } => url.as_str().to_owned(),
        }
    }

    fn muxer(&self) -> &'static str {
        match self {
            Self::Srt { .. } | Self::Udp { .. } => "mpegts",
            Self::Rtmp { .. } => "flv",
        }
    }

    /// What to paste into an OBS Media Source ("Input") to receive this stream.
    pub fn obs_input_url(&self) -> String {
        match self {
            Self::Srt {
                bind,
                port,
                latency_ms,
            } => {
                let host = if bind == "0.0.0.0" { "127.0.0.1" } else { bind };
                format!(
                    "srt://{host}:{port}?mode=caller&latency={}",
                    u64::from(*latency_ms) * 1000
                )
            }
            Self::Udp { port, .. } => format!("udp://127.0.0.1:{port}"),
            Self::Rtmp { url } => url.redacted(),
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::Srt { port, .. } => format!("SRT :{port}"),
            Self::Udp { host, port } => format!("UDP {host}:{port}"),
            Self::Rtmp { url } => format!("RTMP {}", url.host()),
        }
    }
}

/// Low-latency encoder arguments (no B-frames, 1 s GOP, zero-latency tuning).
fn low_latency_args(encoder: VideoEncoder, fps: f64, bitrate_kbps: u32, args: &mut Vec<OsString>) {
    let gop = (fps.round() as u32).max(1).to_string();
    let rate = format!("{bitrate_kbps}k");
    args.extend(["-c:v".into(), encoder.ffmpeg_name().into()]);
    let tuning: &[&str] = match encoder {
        VideoEncoder::VideoToolbox => &["-realtime", "1", "-prio_speed", "1", "-profile:v", "main"],
        VideoEncoder::Nvenc => &["-preset", "p1", "-tune", "ull", "-zerolatency", "1"],
        VideoEncoder::Amf => &["-usage", "ultralowlatency", "-quality", "speed"],
        VideoEncoder::Qsv => &["-preset", "veryfast", "-low_power", "1"],
        VideoEncoder::Vaapi => &[],
        VideoEncoder::X264 => &["-preset", "ultrafast", "-tune", "zerolatency"],
        // OpenH264 is a real-time encoder by design; skipping frames under load keeps latency low.
        VideoEncoder::OpenH264 => &["-rc_mode", "bitrate", "-allow_skip_frames", "1"],
    };
    args.extend(tuning.iter().map(OsString::from));
    args.extend([
        "-g".into(),
        gop.into(),
        "-bf".into(),
        "0".into(),
        "-b:v".into(),
        rate.clone().into(),
        "-maxrate".into(),
        rate.into(),
    ]);
    if encoder != VideoEncoder::Vaapi {
        args.extend(["-pix_fmt".into(), "yuv420p".into()]);
    }
}

struct Encoder {
    guard: ChildGuard,
    stdin: BufWriter<ChildStdin>,
    stderr: Option<TailCollector>,
    width: u32,
    height: u32,
}

/// Streams the vertical output over the network. Wrap it in
/// [`vertistage_core::live::ThreadedSink`]: an SRT listener blocks until OBS connects.
pub struct NetworkSink {
    tools: FfmpegTools,
    target: NetworkTarget,
    fps: f64,
    encoder: VideoEncoder,
    bitrate_kbps: u32,
    child: Option<Encoder>,
    restarts: VecDeque<Instant>,
    name: String,
}

impl NetworkSink {
    pub fn new(
        tools: FfmpegTools,
        target: NetworkTarget,
        fps: f64,
        encoder: VideoEncoder,
        bitrate_kbps: u32,
    ) -> Self {
        let name = target.label();
        Self {
            tools,
            target,
            fps,
            encoder,
            bitrate_kbps,
            child: None,
            restarts: VecDeque::new(),
            name,
        }
    }

    pub fn target(&self) -> &NetworkTarget {
        &self.target
    }

    /// FFmpeg arguments for a `width × height` stream of `format` frames.
    pub fn ffmpeg_args(&self, frame: &Frame) -> Vec<OsString> {
        let mut args: Vec<OsString> = [
            "-hide_banner",
            "-nostdin",
            "-loglevel",
            "error",
            "-f",
            "rawvideo",
            "-pix_fmt",
        ]
        .map(OsString::from)
        .to_vec();
        args.push(frame.format().ffmpeg_name().into());
        args.extend([
            "-s".into(),
            format!("{}x{}", frame.width(), frame.height()).into(),
            "-r".into(),
            format!("{:.3}", self.fps).into(),
        ]);
        args.extend(["-i".into(), "pipe:0".into()]);
        low_latency_args(self.encoder, self.fps, self.bitrate_kbps, &mut args);
        args.extend(["-an".into(), "-f".into(), self.target.muxer().into()]);
        if self.target.muxer() == "mpegts" {
            args.extend([
                "-flush_packets".into(),
                "1".into(),
                "-muxdelay".into(),
                "0".into(),
            ]);
        }
        args.push(self.target.output_url().into());
        args
    }

    fn spawn(&mut self, frame: &Frame) -> Result<(), SinkError> {
        let now = Instant::now();
        while self
            .restarts
            .front()
            .is_some_and(|t| now.duration_since(*t) > Duration::from_secs(60))
        {
            self.restarts.pop_front();
        }
        if self.restarts.len() >= MAX_RESTARTS_PER_MINUTE {
            return Err(SinkError::Disconnected(format!(
                "{} keeps failing; giving up",
                self.name
            )));
        }
        self.restarts.push_back(now);
        let mut child = self
            .tools
            .ffmpeg_command()
            .args(self.ffmpeg_args(frame))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| SinkError::Disconnected(format!("cannot start ffmpeg: {e}")))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| SinkError::Failed(String::from("ffmpeg has no stdin")))?;
        let stderr = child.stderr.take().map(|e| TailCollector::spawn(e, 8));
        tracing::info!(target = %self.name, obs_url = %self.target.obs_input_url(), "network output started");
        self.child = Some(Encoder {
            guard: ChildGuard::new(child, "ffmpeg"),
            stdin: BufWriter::with_capacity(1 << 20, stdin),
            stderr,
            width: frame.width(),
            height: frame.height(),
        });
        Ok(())
    }
}

impl FrameSink for NetworkSink {
    fn name(&self) -> &str {
        &self.name
    }

    fn send(&mut self, frame: &Frame) -> Result<(), SinkError> {
        if self
            .child
            .as_ref()
            .is_some_and(|c| c.width != frame.width() || c.height != frame.height())
        {
            // Output size changed (new aspect / resolution): restart the encoder.
            self.child = None;
        }
        if self.child.is_none() {
            self.spawn(frame)?;
        }
        let Some(child) = self.child.as_mut() else {
            return Err(SinkError::Failed(String::from("encoder not running")));
        };
        match child.stdin.write_all(frame.data()) {
            Ok(()) => Ok(()),
            Err(err) => {
                let mut dead = self.child.take();
                let message = dead
                    .as_mut()
                    .and_then(|c| {
                        c.guard.kill();
                        c.stderr.take()
                    })
                    .map(TailCollector::message)
                    .filter(|m| !m.is_empty())
                    .unwrap_or_else(|| err.to_string());
                // The viewer disconnected or FFmpeg exited: restart on the next frame.
                if err.kind() == ErrorKind::BrokenPipe {
                    Err(SinkError::Failed(format!(
                        "{} stopped: {message}; restarting",
                        self.name
                    )))
                } else {
                    Err(SinkError::Failed(message))
                }
            }
        }
    }

    fn close(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.stdin.flush();
            child.guard.kill();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use vertistage_core::frame::PixelFormat;

    use super::*;

    fn frame() -> Frame {
        Frame::solid(1080, 1920, PixelFormat::Rgb8, [0, 0, 0], Duration::ZERO).unwrap()
    }

    #[test]
    fn srt_listener_arguments_and_obs_url() {
        let tools = FfmpegTools::new(PathBuf::from("ffmpeg"), PathBuf::from("ffprobe"));
        let target = NetworkTarget::Srt {
            bind: String::from("127.0.0.1"),
            port: 9710,
            latency_ms: 20,
        };
        let sink = NetworkSink::new(tools, target, 60.0, VideoEncoder::X264, 8000);
        let joined = sink
            .ffmpeg_args(&frame())
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(joined.contains("-s 1080x1920 -r 60.000 -i pipe:0"));
        assert!(
            joined.contains("-tune zerolatency")
                && joined.contains("-bf 0")
                && joined.contains("-g 60")
        );
        assert!(joined.ends_with("-f mpegts -flush_packets 1 -muxdelay 0 srt://127.0.0.1:9710?mode=listener&transtype=live&latency=20000"));
        assert_eq!(
            sink.target().obs_input_url(),
            "srt://127.0.0.1:9710?mode=caller&latency=20000"
        );
    }

    #[test]
    fn rtmp_and_udp_targets() {
        let rtmp = NetworkTarget::Rtmp {
            url: MediaUrl::parse("rtmp://live.example.com/app/streamkey").unwrap(),
        };
        assert_eq!(rtmp.muxer(), "flv");
        assert!(!rtmp.label().contains("streamkey"));
        let udp = NetworkTarget::Udp {
            host: String::from("127.0.0.1"),
            port: 9711,
        };
        assert_eq!(udp.output_url(), "udp://127.0.0.1:9711?pkt_size=1316");
        assert_eq!(udp.obs_input_url(), "udp://127.0.0.1:9711");
    }

    #[test]
    fn streams_frames_over_udp() {
        let Ok(tools) = FfmpegTools::locate(&[]) else {
            eprintln!("skipped: ffmpeg not installed");
            return;
        };
        // UDP needs no receiver: the encoder must accept frames continuously.
        let target = NetworkTarget::Udp {
            host: String::from("127.0.0.1"),
            port: 49_711,
        };
        let mut sink = NetworkSink::new(tools, target, 30.0, VideoEncoder::X264, 1000);
        let small =
            Frame::solid(180, 320, PixelFormat::Rgb8, [30, 60, 90], Duration::ZERO).unwrap();
        for _ in 0..30 {
            sink.send(&small).unwrap();
        }
        sink.close();
    }
}
