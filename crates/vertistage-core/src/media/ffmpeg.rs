//! FFmpeg and ffprobe: locating the binaries, probing media, decoding to raw frames and encoding
//! the vertical output (hardware encoders with software fallback, audio passthrough).

use std::collections::HashMap;
use std::env;
use std::ffi::OsString;
use std::io::{self, BufReader, BufWriter, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::MediaError;
use super::process::{ChildGuard, TailCollector, run_with_timeout, tail_text};
use super::timecode::{ClipRange, format_seconds};
use super::url::{MediaUrl, UrlKind};
use crate::frame::{Frame, PixelFormat, frame_len};
use crate::geometry::{Size, floor_even};
use crate::profile::{AudioMode, EncoderPreference};

const PROBE_TIMEOUT: Duration = Duration::from_secs(45);
const QUICK_TIMEOUT: Duration = Duration::from_secs(15);
/// Audio codecs that can be stream-copied into MP4.
const MP4_AUDIO_CODECS: [&str; 6] = ["aac", "mp3", "ac3", "eac3", "alac", "opus"];

/// Something FFmpeg can read.
#[derive(Debug, Clone, PartialEq)]
pub enum MediaInput {
    /// A local file (absolute path).
    File(PathBuf),
    /// A validated network URL (direct media, manifest or stream; never a web page).
    Url(MediaUrl),
    /// A capture device through FFmpeg's device demuxers.
    Device(DeviceInput),
}

/// A capture device opened through FFmpeg (`avfoundation`, `dshow` or `v4l2`).
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceInput {
    pub demuxer: &'static str,
    pub device: String,
    /// Fractional rates matter: AVFoundation only accepts a rate inside a mode's range
    /// (±0.01), so a 29.97-only or 60-only device rejects `30`.
    pub framerate: Option<f64>,
    pub size: Option<Size>,
}

/// One capture mode an AVFoundation device reports: a size and its frame-rate range.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AvfMode {
    pub size: Size,
    pub min_fps: f64,
    pub max_fps: f64,
}

impl AvfMode {
    fn accepts(&self, fps: f64) -> bool {
        fps >= self.min_fps - 0.01 && fps <= self.max_fps + 0.01
    }
}

/// Parses the `Supported modes:` list FFmpeg's avfoundation demuxer prints when a requested
/// mode does not exist, e.g. `[in#0 @ 0x…]   1920x1080@[60.000000 60.000000]fps`.
pub fn parse_avfoundation_modes(text: &str) -> Vec<AvfMode> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim_end();
            let body = line.strip_suffix("]fps")?;
            let (head, rates) = body.rsplit_once("@[")?;
            let dims = head.rsplit(char::is_whitespace).next()?;
            let (w, h) = dims.split_once('x')?;
            let (min, max) = rates.split_once(' ')?;
            Some(AvfMode {
                size: Size::new(w.parse().ok()?, h.parse().ok()?),
                min_fps: min.trim().parse().ok()?,
                max_fps: max.trim().parse().ok()?,
            })
        })
        .collect()
}

/// Picks the mode to open: the requested size when the device has it, else the largest size
/// that supports the rate, else the largest size; at the requested rate when that size
/// supports it, else the closest rate it does (30 when none was asked for). `None` when the
/// device reported no modes.
pub fn choose_avfoundation_mode(
    modes: &[AvfMode],
    size: Option<Size>,
    fps: Option<f64>,
) -> Option<(Size, f64)> {
    let want_fps = fps.unwrap_or(30.0);
    let area = |m: &&AvfMode| u64::from(m.size.width) * u64::from(m.size.height);
    let target = size
        .filter(|s| modes.iter().any(|m| m.size == *s))
        .or_else(|| {
            modes
                .iter()
                .filter(|m| m.accepts(want_fps))
                .max_by_key(area)
                .map(|m| m.size)
        })
        .or_else(|| modes.iter().max_by_key(area).map(|m| m.size))?;
    let candidates = modes.iter().filter(|m| m.size == target);
    if let Some(mode) = candidates.clone().find(|m| m.accepts(want_fps)) {
        return Some((mode.size, want_fps));
    }
    candidates
        .map(|m| want_fps.clamp(m.min_fps, m.max_fps))
        .min_by(|a, b| (a - want_fps).abs().total_cmp(&(b - want_fps).abs()))
        .map(|rate| (target, rate))
}

impl MediaInput {
    /// A local file input; relative paths are made absolute so they can never be mistaken for
    /// options (`-`) by FFmpeg.
    pub fn file(path: &Path) -> Result<Self, MediaError> {
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            env::current_dir()?.join(path)
        };
        if !absolute.is_file() {
            return Err(MediaError::Io(io::Error::new(
                ErrorKind::NotFound,
                format!("no such file: {}", absolute.display()),
            )));
        }
        Ok(Self::File(absolute))
    }

    fn arg(&self) -> OsString {
        match self {
            Self::File(path) => path.clone().into_os_string(),
            Self::Url(url) => OsString::from(url.as_str()),
            Self::Device(device) => OsString::from(&device.device),
        }
    }

    pub fn is_network(&self) -> bool {
        matches!(self, Self::Url(_))
    }

    /// Inputs that never end (network streams, devices).
    pub fn is_live(&self) -> bool {
        match self {
            Self::Url(url) => url.is_live_protocol(),
            Self::Device(_) => true,
            Self::File(_) => false,
        }
    }

    /// Log-safe description.
    pub fn describe(&self) -> String {
        match self {
            Self::File(path) => path.display().to_string(),
            Self::Url(url) => url.redacted(),
            Self::Device(device) => format!("{} device {}", device.demuxer, device.device),
        }
    }

    fn input_options(&self, args: &mut Vec<OsString>) {
        match self {
            Self::Url(url) => match url.scheme() {
                "http" | "https" => push(
                    args,
                    [
                        "-reconnect",
                        "1",
                        "-reconnect_streamed",
                        "1",
                        "-reconnect_delay_max",
                        "5",
                    ],
                ),
                "rtsp" | "rtsps" => push(args, ["-rtsp_transport", "tcp"]),
                _ => {}
            },
            Self::Device(device) => {
                push(args, ["-f", device.demuxer]);
                if let Some(fps) = device.framerate {
                    args.extend(["-framerate".into(), format!("{fps}").into()]);
                }
                if let Some(size) = device.size {
                    args.extend([
                        "-video_size".into(),
                        format!("{}x{}", size.width, size.height).into(),
                    ]);
                }
            }
            Self::File(_) => {}
        }
    }
}

fn push<const N: usize>(args: &mut Vec<OsString>, items: [&str; N]) {
    args.extend(items.into_iter().map(OsString::from));
}

/// Stream properties reported by ffprobe (display orientation already applied).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaInfo {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub duration_sec: Option<f64>,
    pub frame_count: Option<u64>,
    pub video_codec: String,
    pub audio_codec: Option<String>,
    /// Display rotation in degrees from container metadata (0, 90, 180, 270).
    pub rotation: i32,
}

impl MediaInfo {
    pub fn size(&self) -> Size {
        Size::new(self.width, self.height)
    }

    pub fn has_audio(&self) -> bool {
        self.audio_codec.is_some()
    }

    /// Whether the audio can be copied into an MP4 without re-encoding.
    pub fn audio_copyable(&self) -> bool {
        self.audio_codec
            .as_deref()
            .is_some_and(|c| MP4_AUDIO_CODECS.contains(&c))
    }
}

/// Parses ffprobe's `-show_streams -show_format` JSON.
pub fn parse_probe_json(json: &str) -> Result<MediaInfo, MediaError> {
    let parse_err = |message: String| MediaError::Parse {
        what: "ffprobe output",
        message,
    };
    let root: serde_json::Value =
        serde_json::from_str(json).map_err(|e| parse_err(e.to_string()))?;
    let streams = root["streams"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let video = streams
        .iter()
        .find(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1)
        .ok_or_else(|| MediaError::NoVideo(String::from("input")))?;
    let audio = streams.iter().find(|s| s["codec_type"] == "audio");

    let dim = |key: &str| {
        video[key]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| *v > 0)
    };
    let (mut width, mut height) = match (dim("width"), dim("height")) {
        (Some(w), Some(h)) => (w, h),
        _ => return Err(parse_err(String::from("video stream has no dimensions"))),
    };
    let rotation = rotation_of(video);
    if rotation % 180 != 0 {
        std::mem::swap(&mut width, &mut height);
    }
    let fps = [&video["avg_frame_rate"], &video["r_frame_rate"]]
        .into_iter()
        .filter_map(|v| v.as_str().and_then(parse_rate))
        .find(|fps| (1.0..=240.0).contains(fps))
        .unwrap_or(30.0);
    let number = |v: &serde_json::Value| {
        v.as_str()
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|d| d.is_finite() && *d > 0.0)
    };
    let duration_sec = number(&root["format"]["duration"]).or_else(|| number(&video["duration"]));
    let frame_count = video["nb_frames"]
        .as_str()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|n| *n > 0);
    Ok(MediaInfo {
        width,
        height,
        fps,
        duration_sec,
        frame_count,
        video_codec: video["codec_name"].as_str().unwrap_or("unknown").to_owned(),
        audio_codec: audio
            .and_then(|a| a["codec_name"].as_str())
            .map(str::to_owned),
        rotation,
    })
}

fn rotation_of(video: &serde_json::Value) -> i32 {
    let from_side_data = video["side_data_list"]
        .as_array()
        .and_then(|list| list.iter().find_map(|d| d["rotation"].as_f64()));
    let from_tag = video["tags"]["rotate"]
        .as_str()
        .and_then(|r| r.parse::<f64>().ok());
    let degrees = from_side_data.or(from_tag).unwrap_or(0.0).round() as i32;
    degrees.rem_euclid(360)
}

/// Parses `"30000/1001"` or `"25"` into frames per second.
pub fn parse_rate(text: &str) -> Option<f64> {
    let value = match text.split_once('/') {
        Some((n, d)) => {
            let (n, d): (f64, f64) = (n.trim().parse().ok()?, d.trim().parse().ok()?);
            if d == 0.0 { return None } else { n / d }
        }
        None => text.trim().parse().ok()?,
    };
    (value.is_finite() && value > 0.0).then_some(value)
}

/// File name stem of the FFmpeg VertiStage bundles (LGPL build, see `scripts/build-ffmpeg.sh`).
pub const BUNDLED_FFMPEG: &str = "vertistage-ffmpeg";
/// File name stem of the bundled ffprobe.
pub const BUNDLED_FFPROBE: &str = "vertistage-ffprobe";

/// Hardware or software H.264 encoders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum VideoEncoder {
    VideoToolbox,
    Nvenc,
    Amf,
    Qsv,
    Vaapi,
    /// libx264: GPL builds of FFmpeg only (e.g. a system install).
    X264,
    /// Cisco OpenH264: the software encoder of the bundled LGPL FFmpeg.
    #[serde(rename = "openh264")]
    OpenH264,
}

impl VideoEncoder {
    pub const fn ffmpeg_name(self) -> &'static str {
        match self {
            Self::VideoToolbox => "h264_videotoolbox",
            Self::Nvenc => "h264_nvenc",
            Self::Amf => "h264_amf",
            Self::Qsv => "h264_qsv",
            Self::Vaapi => "h264_vaapi",
            Self::X264 => "libx264",
            Self::OpenH264 => "libopenh264",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::VideoToolbox => "VideoToolbox",
            Self::Nvenc => "NVENC",
            Self::Amf => "AMF",
            Self::Qsv => "Quick Sync",
            Self::Vaapi => "VA-API",
            Self::X264 => "x264 (software)",
            Self::OpenH264 => "OpenH264 (software)",
        }
    }

    pub const fn is_hardware(self) -> bool {
        !matches!(self, Self::X264 | Self::OpenH264)
    }

    /// Software fallbacks, best first: x264 where FFmpeg was built with it, else OpenH264.
    pub const SOFTWARE: [Self; 2] = [Self::X264, Self::OpenH264];

    fn from_preference(pref: EncoderPreference) -> Option<Self> {
        match pref {
            EncoderPreference::Auto => None,
            EncoderPreference::VideoToolbox => Some(Self::VideoToolbox),
            EncoderPreference::Nvenc => Some(Self::Nvenc),
            EncoderPreference::Amf => Some(Self::Amf),
            EncoderPreference::Qsv => Some(Self::Qsv),
            EncoderPreference::Vaapi => Some(Self::Vaapi),
            EncoderPreference::X264 => Some(Self::X264),
            EncoderPreference::OpenH264 => Some(Self::OpenH264),
        }
    }

    /// Hardware encoders worth trying on this OS, best first.
    fn platform_candidates() -> &'static [Self] {
        if cfg!(target_os = "macos") {
            &[Self::VideoToolbox]
        } else if cfg!(target_os = "windows") {
            &[Self::Nvenc, Self::Amf, Self::Qsv]
        } else {
            &[Self::Nvenc, Self::Vaapi, Self::Qsv]
        }
    }

    fn args(self, bitrate_kbps: u32, args: &mut Vec<OsString>) {
        let rate = format!("{bitrate_kbps}k");
        let buffer = format!("{}k", bitrate_kbps.saturating_mul(2));
        args.extend(["-c:v".into(), self.ffmpeg_name().into()]);
        match self {
            Self::VideoToolbox => push(
                args,
                ["-profile:v", "high", "-allow_sw", "1", "-realtime", "0"],
            ),
            Self::Nvenc => push(args, ["-preset", "p5", "-rc", "vbr"]),
            Self::Amf => push(args, ["-quality", "balanced", "-rc", "vbr_peak"]),
            Self::Qsv => push(args, ["-preset", "medium"]),
            Self::Vaapi => {}
            Self::X264 => push(args, ["-preset", "veryfast", "-profile:v", "high"]),
            Self::OpenH264 => push(args, ["-rc_mode", "bitrate", "-allow_skip_frames", "0"]),
        }
        args.extend([
            "-b:v".into(),
            rate.clone().into(),
            "-maxrate".into(),
            rate.into(),
            "-bufsize".into(),
            buffer.into(),
        ]);
        if self != Self::Vaapi {
            push(args, ["-pix_fmt", "yuv420p"]);
        }
    }
}

const VAAPI_DEVICE: &str = "/dev/dri/renderD128";

/// Located FFmpeg + ffprobe binaries with cached capability checks.
#[derive(Debug, Clone)]
pub struct FfmpegTools {
    ffmpeg: PathBuf,
    ffprobe: PathBuf,
    encoders: Arc<OnceLock<Vec<String>>>,
    verified: Arc<Mutex<HashMap<VideoEncoder, bool>>>,
}

impl FfmpegTools {
    pub fn new(ffmpeg: PathBuf, ffprobe: PathBuf) -> Self {
        Self {
            ffmpeg,
            ffprobe,
            encoders: Arc::default(),
            verified: Arc::default(),
        }
    }

    /// Finds the binaries: `VERTISTAGE_FFMPEG` / `VERTISTAGE_FFPROBE`; then the bundled
    /// `vertistage-ffmpeg` / `vertistage-ffprobe` in `extra_dirs` (the app's sidecar folder — they
    /// are never searched on `PATH`); then `ffmpeg` / `ffprobe` in `extra_dirs`, `PATH` and the
    /// usual Homebrew/MacPorts/user prefixes (GUI apps on macOS start with a minimal `PATH`).
    /// Pass no `extra_dirs` to use the system FFmpeg.
    pub fn locate(extra_dirs: &[PathBuf]) -> Result<Self, MediaError> {
        let find = |bundled: &str, name: &'static str, var: &'static str| {
            env::var_os(var)
                .map(PathBuf::from)
                .filter(|p| p.is_file())
                .or_else(|| find_in_dirs(bundled, extra_dirs))
                .or_else(|| find_executable(name, extra_dirs))
                .ok_or(MediaError::ToolNotFound {
                    tool: name,
                    env_var: var,
                })
        };
        Ok(Self::new(
            find(BUNDLED_FFMPEG, "ffmpeg", "VERTISTAGE_FFMPEG")?,
            find(BUNDLED_FFPROBE, "ffprobe", "VERTISTAGE_FFPROBE")?,
        ))
    }

    /// A `Command` for ffmpeg with the environment it needs (see [`system_ca_bundle`]).
    pub fn ffmpeg_command(&self) -> Command {
        with_tls_env(Command::new(&self.ffmpeg))
    }

    /// The capture modes of an AVFoundation device (index or name). Asking for an impossible
    /// size makes FFmpeg list the real ones without starting a capture. Empty when the device
    /// cannot be reached or FFmpeg printed no list.
    pub fn avfoundation_modes(&self, device: &str) -> Vec<AvfMode> {
        let mut command = self.ffmpeg_command();
        command
            .args(["-hide_banner", "-f", "avfoundation", "-video_size", "1x1"])
            .arg("-i")
            .arg(device)
            .args(["-frames:v", "1", "-f", "null", "-"]);
        match run_with_timeout(&mut command, "ffmpeg", QUICK_TIMEOUT) {
            Ok(output) => parse_avfoundation_modes(&String::from_utf8_lossy(&output.stderr)),
            Err(err) => {
                tracing::debug!(error = %err, "avfoundation mode listing failed");
                Vec::new()
            }
        }
    }

    /// A `Command` for ffprobe with the environment it needs.
    pub fn ffprobe_command(&self) -> Command {
        with_tls_env(Command::new(&self.ffprobe))
    }

    /// Whether this is the FFmpeg bundled with VertiStage.
    pub fn is_bundled(&self) -> bool {
        self.ffmpeg
            .file_stem()
            .is_some_and(|stem| stem.to_string_lossy().starts_with(BUNDLED_FFMPEG))
    }

    pub fn ffmpeg(&self) -> &Path {
        &self.ffmpeg
    }

    pub fn ffprobe(&self) -> &Path {
        &self.ffprobe
    }

    /// First line of `ffmpeg -version`.
    pub fn version(&self) -> Result<String, MediaError> {
        let output = run_with_timeout(
            self.ffmpeg_command().args(["-hide_banner", "-version"]),
            "ffmpeg",
            QUICK_TIMEOUT,
        )?;
        Ok(String::from_utf8_lossy(&output.stdout)
            .lines()
            .next()
            .unwrap_or("ffmpeg (unknown version)")
            .trim()
            .to_owned())
    }

    /// Encoder names compiled into this FFmpeg (cached).
    pub fn encoders(&self) -> &[String] {
        self.encoders.get_or_init(|| {
            run_with_timeout(
                self.ffmpeg_command().args(["-hide_banner", "-encoders"]),
                "ffmpeg",
                QUICK_TIMEOUT,
            )
            .map(|o| parse_encoder_list(&String::from_utf8_lossy(&o.stdout)))
            .unwrap_or_default()
        })
    }

    pub fn has_encoder(&self, name: &str) -> bool {
        self.encoders().iter().any(|e| e == name)
    }

    /// Encodes one tiny frame to check that a (hardware) encoder actually works here — being
    /// compiled into FFmpeg does not mean the GPU is present. Results are cached.
    pub fn encoder_works(&self, encoder: VideoEncoder) -> bool {
        if let Ok(cache) = self.verified.lock()
            && let Some(ok) = cache.get(&encoder)
        {
            return *ok;
        }
        let ok = self.has_encoder(encoder.ffmpeg_name()) && self.self_test(encoder);
        if let Ok(mut cache) = self.verified.lock() {
            cache.insert(encoder, ok);
        }
        ok
    }

    fn self_test(&self, encoder: VideoEncoder) -> bool {
        let mut args: Vec<OsString> = Vec::new();
        if encoder == VideoEncoder::Vaapi {
            push(&mut args, ["-vaapi_device", VAAPI_DEVICE]);
        }
        push(
            &mut args,
            [
                "-hide_banner",
                "-nostdin",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=black:s=256x256:r=30:d=0.2",
            ],
        );
        if encoder == VideoEncoder::Vaapi {
            push(&mut args, ["-vf", "format=nv12,hwupload"]);
        }
        encoder.args(2000, &mut args);
        push(&mut args, ["-frames:v", "3", "-f", "null", "-"]);
        run_with_timeout(self.ffmpeg_command().args(&args), "ffmpeg", QUICK_TIMEOUT)
            .is_ok_and(|o| o.status.success())
    }

    /// Picks the encoder for a preference: the requested one if it works, else the platform's
    /// hardware encoders, else a software encoder (x264 when FFmpeg has it, else OpenH264).
    pub fn choose_encoder(&self, preference: EncoderPreference) -> VideoEncoder {
        let mut candidates: Vec<VideoEncoder> = match VideoEncoder::from_preference(preference) {
            Some(explicit) => vec![explicit],
            None => VideoEncoder::platform_candidates().to_vec(),
        };
        candidates.extend(VideoEncoder::SOFTWARE);
        candidates
            .into_iter()
            .filter(|e| *e != VideoEncoder::Vaapi || Path::new(VAAPI_DEVICE).exists())
            .find(|e| self.encoder_works(*e))
            .unwrap_or_else(|| {
                // Nothing passed the self-test: report the software encoder this FFmpeg has.
                VideoEncoder::SOFTWARE
                    .into_iter()
                    .find(|e| self.has_encoder(e.ffmpeg_name()))
                    .unwrap_or(VideoEncoder::X264)
            })
    }

    /// Probes a file, URL or device.
    pub fn probe(&self, input: &MediaInput) -> Result<MediaInfo, MediaError> {
        let mut args: Vec<OsString> = Vec::new();
        push(
            &mut args,
            [
                "-v",
                "error",
                "-print_format",
                "json",
                "-show_format",
                "-show_streams",
            ],
        );
        if let MediaInput::Url(url) = input
            && url.kind() == UrlKind::Stream
        {
            push(&mut args, ["-rw_timeout", "15000000"]);
        }
        input.input_options(&mut args);
        // `--` ends option parsing: the input can never be read as an option.
        args.push("--".into());
        args.push(input.arg());
        let output =
            run_with_timeout(self.ffprobe_command().args(&args), "ffprobe", PROBE_TIMEOUT)?;
        if !output.status.success() {
            return Err(MediaError::ToolFailed {
                tool: "ffprobe",
                message: tail_text(&output.stderr, 6),
            });
        }
        parse_probe_json(&String::from_utf8_lossy(&output.stdout)).map_err(|err| match err {
            MediaError::NoVideo(_) => MediaError::NoVideo(input.describe()),
            other => other,
        })
    }
}

/// Parses `ffmpeg -encoders` output into encoder names.
pub fn parse_encoder_list(text: &str) -> Vec<String> {
    text.lines()
        .skip_while(|l| !l.trim_start().starts_with("------"))
        .skip(1)
        .filter_map(|l| {
            let mut parts = l.split_whitespace();
            let flags = parts.next()?;
            (flags.len() == 6)
                .then(|| parts.next().map(str::to_owned))
                .flatten()
        })
        .collect()
}

/// CA bundles shipped by Linux distributions (Debian/Ubuntu/Arch, Fedora/RHEL, openSUSE, …).
const LINUX_CA_BUNDLES: [&str; 5] = [
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
    "/etc/ssl/ca-bundle.pem",
    "/etc/pki/tls/cacert.pem",
    "/etc/ssl/cert.pem",
];

/// The distribution's CA bundle on Linux. The bundled FFmpeg verifies HTTPS with OpenSSL, whose
/// default certificate location differs between distributions; `SSL_CERT_FILE` points it (and
/// every nested HLS/DASH request) at the right file. `None` on other systems, which use the OS
/// trust store, or when the user already set `SSL_CERT_FILE`.
pub fn system_ca_bundle() -> Option<&'static Path> {
    static BUNDLE: OnceLock<Option<PathBuf>> = OnceLock::new();
    if !cfg!(target_os = "linux") || env::var_os("SSL_CERT_FILE").is_some() {
        return None;
    }
    BUNDLE
        .get_or_init(|| {
            LINUX_CA_BUNDLES
                .iter()
                .map(PathBuf::from)
                .find(|p| p.is_file())
        })
        .as_deref()
}

fn with_tls_env(mut command: Command) -> Command {
    if let Some(bundle) = system_ca_bundle() {
        command.env("SSL_CERT_FILE", bundle);
    }
    command
}

/// Looks for an executable only in `dirs` (no `PATH` search).
fn find_in_dirs(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    dirs.iter().map(|d| d.join(&file)).find(|p| p.is_file())
}

/// Searches `extra_dirs`, `PATH` and common install prefixes for an executable.
pub fn find_executable(name: &str, extra_dirs: &[PathBuf]) -> Option<PathBuf> {
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    let mut dirs: Vec<PathBuf> = extra_dirs.to_vec();
    if let Some(path) = env::var_os("PATH") {
        dirs.extend(env::split_paths(&path));
    }
    if cfg!(unix) {
        dirs.extend(
            [
                "/opt/homebrew/bin",
                "/usr/local/bin",
                "/opt/local/bin",
                "/usr/bin",
            ]
            .map(PathBuf::from),
        );
        if let Some(home) = env::var_os("HOME") {
            dirs.push(PathBuf::from(home).join(".local/bin"));
        }
    }
    dirs.into_iter()
        .map(|d| d.join(&file))
        .find(|p| p.is_file())
}

/// Options for decoding to raw frames.
#[derive(Debug, Clone, PartialEq)]
pub struct ReaderOptions {
    pub clip: Option<ClipRange>,
    /// Pace file playback at its native rate (live preview of files); off for exports.
    pub realtime: bool,
    /// Minimal buffering for network streams in live mode.
    pub low_latency: bool,
    /// Force a constant output frame rate (exports keep A/V sync).
    pub constant_fps: Option<f64>,
    /// Let FFmpeg use hardware decoding.
    pub hwaccel: bool,
    pub format: PixelFormat,
    /// Downscale taller sources to this height (aspect kept) inside FFmpeg. Live cameras use
    /// it: an iPhone relaying 4K would otherwise push ~750 MB/s of raw RGB through the pipe.
    pub max_height: Option<u32>,
}

impl ReaderOptions {
    /// The frame size to decode `source` at, honouring [`Self::max_height`].
    pub fn decode_size(&self, source: Size) -> Size {
        match self.max_height {
            Some(max) if source.height > max && source.height > 0 => {
                let width = u64::from(source.width) * u64::from(max) / u64::from(source.height);
                Size::new(
                    floor_even(u32::try_from(width).unwrap_or(u32::MAX)).max(2),
                    floor_even(max).max(2),
                )
            }
            _ => source,
        }
    }
}

impl Default for ReaderOptions {
    fn default() -> Self {
        Self {
            clip: None,
            realtime: false,
            low_latency: false,
            constant_fps: None,
            hwaccel: false,
            format: PixelFormat::Rgb8,
            max_height: None,
        }
    }
}

/// FFmpeg arguments for decoding `input` into packed frames on stdout.
pub fn reader_args(input: &MediaInput, size: Size, options: &ReaderOptions) -> Vec<OsString> {
    let mut args: Vec<OsString> = Vec::new();
    push(
        &mut args,
        ["-hide_banner", "-nostdin", "-loglevel", "error"],
    );
    if options.low_latency && input.is_live() {
        push(&mut args, ["-fflags", "nobuffer", "-flags", "low_delay"]);
    }
    if options.hwaccel {
        push(&mut args, ["-hwaccel", "auto"]);
    }
    if options.realtime && !input.is_live() {
        args.push("-re".into());
    }
    if let Some(clip) = options.clip.filter(|c| c.start_sec > 0.0) {
        args.extend(["-ss".into(), format_seconds(clip.start_sec).into()]);
    }
    input.input_options(&mut args);
    args.extend(["-i".into(), input.arg()]);
    if let Some(duration) = options.clip.and_then(|c| c.duration()) {
        args.extend(["-t".into(), format_seconds(duration).into()]);
    }
    push(&mut args, ["-map", "0:v:0", "-an", "-sn", "-dn"]);
    // Forcing the probed size keeps every frame exactly `width × height` even if the stream
    // changes resolution mid-way.
    args.extend([
        "-vf".into(),
        format!("scale={}:{}:flags=bilinear", size.width, size.height).into(),
    ]);
    if let Some(fps) = options.constant_fps {
        args.extend([
            "-fps_mode".into(),
            "cfr".into(),
            "-r".into(),
            format!("{fps:.6}").into(),
        ]);
    }
    args.extend(["-pix_fmt".into(), options.format.ffmpeg_name().into()]);
    push(&mut args, ["-f", "rawvideo", "pipe:1"]);
    args
}

/// Decoder process streaming packed frames from FFmpeg's stdout.
#[derive(Debug)]
pub struct FfmpegReader {
    guard: ChildGuard,
    stdout: BufReader<ChildStdout>,
    stderr: Option<TailCollector>,
    size: Size,
    format: PixelFormat,
    fps: f64,
    index: u64,
    done: bool,
}

impl FfmpegReader {
    /// Starts decoding. `size` is the (even) frame size to produce, usually from [`MediaInfo`].
    pub fn spawn(
        tools: &FfmpegTools,
        input: &MediaInput,
        size: Size,
        fps: f64,
        options: &ReaderOptions,
    ) -> Result<Self, MediaError> {
        let size = Size::new(
            floor_even(size.width).max(2),
            floor_even(size.height).max(2),
        );
        let mut child = tools
            .ffmpeg_command()
            .args(reader_args(input, size, options))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|source| MediaError::Spawn {
                tool: "ffmpeg",
                source,
            })?;
        let stdout = child.stdout.take().ok_or_else(|| MediaError::ToolFailed {
            tool: "ffmpeg",
            message: String::from("no stdout"),
        })?;
        let stderr = child.stderr.take().map(|e| TailCollector::spawn(e, 12));
        let fps = options.constant_fps.unwrap_or(fps).clamp(1.0, 240.0);
        Ok(Self {
            guard: ChildGuard::new(child, "ffmpeg"),
            stdout: BufReader::with_capacity(
                frame_len(size.width, size.height, options.format).min(1 << 24),
                stdout,
            ),
            stderr,
            size,
            format: options.format,
            fps,
            index: 0,
            done: false,
        })
    }

    pub fn size(&self) -> Size {
        self.size
    }

    pub fn fps(&self) -> f64 {
        self.fps
    }

    /// Frames decoded so far.
    pub fn frames_read(&self) -> u64 {
        self.index
    }

    /// The next frame, `Ok(None)` at the end of the input. Timestamps count from the start of
    /// the decoded range.
    pub fn read_frame(&mut self) -> Result<Option<Frame>, MediaError> {
        if self.done {
            return Ok(None);
        }
        let len = frame_len(self.size.width, self.size.height, self.format);
        let mut buffer = vec![0u8; len];
        let mut filled = 0;
        while filled < len {
            match self.stdout.read(&mut buffer[filled..]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(err) => return Err(MediaError::Io(err)),
            }
        }
        if filled < len {
            self.done = true;
            return self.finish_status().map(|()| None);
        }
        let pts = Duration::from_secs_f64(self.index as f64 / self.fps);
        let frame = Frame::new(self.size.width, self.size.height, self.format, buffer, pts)?
            .with_seq(self.index);
        self.index += 1;
        Ok(Some(frame))
    }

    /// Reaps FFmpeg at end of stream and turns a failed exit into an error with its stderr.
    fn finish_status(&mut self) -> Result<(), MediaError> {
        let guard = std::mem::replace(&mut self.guard, ChildGuard::empty("ffmpeg"));
        let status = guard.wait()?;
        let message = self
            .stderr
            .take()
            .map(TailCollector::message)
            .unwrap_or_default();
        if status.success() || (self.index > 0 && message.is_empty()) {
            Ok(())
        } else {
            Err(MediaError::ToolFailed {
                tool: "ffmpeg",
                message: if message.is_empty() {
                    format!("exited with {status}")
                } else {
                    message
                },
            })
        }
    }

    /// Stops decoding early.
    pub fn stop(&mut self) {
        self.done = true;
        self.guard.kill();
    }
}

/// Audio to mux into the encoded output.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioSource {
    pub input: MediaInput,
    pub clip: Option<ClipRange>,
    /// Stream-copy (true) or re-encode to AAC.
    pub copy: bool,
    /// Positive values delay the audio.
    pub offset_ms: i32,
}

impl AudioSource {
    /// Decides how to carry the source audio for an [`AudioMode`]; `None` drops audio.
    pub fn for_mode(
        mode: AudioMode,
        input: &MediaInput,
        info: &MediaInfo,
        clip: Option<ClipRange>,
        offset_ms: i32,
    ) -> Option<Self> {
        if !info.has_audio() || mode == AudioMode::None {
            return None;
        }
        let copy = mode == AudioMode::Passthrough && info.audio_copyable();
        Some(Self {
            input: input.clone(),
            clip,
            copy,
            offset_ms,
        })
    }
}

/// Encoder settings.
#[derive(Debug, Clone, PartialEq)]
pub struct WriterOptions {
    pub size: Size,
    pub fps: f64,
    pub format: PixelFormat,
    pub encoder: VideoEncoder,
    pub bitrate_kbps: u32,
    pub audio: Option<AudioSource>,
}

/// FFmpeg arguments that encode raw frames from stdin into `output`.
pub fn writer_args(options: &WriterOptions, output: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = Vec::new();
    if options.encoder == VideoEncoder::Vaapi {
        push(&mut args, ["-vaapi_device", VAAPI_DEVICE]);
    }
    push(
        &mut args,
        [
            "-hide_banner",
            "-nostdin",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "rawvideo",
        ],
    );
    args.extend([
        "-pix_fmt".into(),
        options.format.ffmpeg_name().into(),
        "-s".into(),
        format!("{}x{}", options.size.width, options.size.height).into(),
        "-r".into(),
        format!("{:.6}", options.fps).into(),
    ]);
    push(&mut args, ["-i", "pipe:0"]);
    if let Some(audio) = &options.audio {
        if audio.offset_ms != 0 {
            args.extend([
                "-itsoffset".into(),
                format!("{:.3}", f64::from(audio.offset_ms) / 1000.0).into(),
            ]);
        }
        if let Some(clip) = audio.clip.filter(|c| c.start_sec > 0.0) {
            args.extend(["-ss".into(), format_seconds(clip.start_sec).into()]);
        }
        audio.input.input_options(&mut args);
        args.extend(["-i".into(), audio.input.arg()]);
        if let Some(duration) = audio.clip.and_then(|c| c.duration()) {
            args.extend(["-t".into(), format_seconds(duration).into()]);
        }
    }
    push(&mut args, ["-map", "0:v:0"]);
    if options.audio.is_some() {
        push(&mut args, ["-map", "1:a:0?"]);
    }
    if options.encoder == VideoEncoder::Vaapi {
        push(&mut args, ["-vf", "format=nv12,hwupload"]);
    }
    options
        .encoder
        .args(options.bitrate_kbps.max(500), &mut args);
    match &options.audio {
        Some(audio) if audio.copy => push(&mut args, ["-c:a", "copy"]),
        Some(_) => push(&mut args, ["-c:a", "aac", "-b:a", "192k"]),
        None => args.push("-an".into()),
    }
    push(&mut args, ["-shortest", "-movflags", "+faststart"]);
    args.push(output.as_os_str().to_owned());
    args
}

/// Encoder process. Output goes to a temporary sibling file that is renamed into place only on
/// success, so a failed or cancelled export never leaves a broken video behind.
#[derive(Debug)]
pub struct FfmpegWriter {
    guard: ChildGuard,
    stdin: Option<BufWriter<ChildStdin>>,
    stderr: Option<TailCollector>,
    temp: PathBuf,
    output: PathBuf,
    size: Size,
    format: PixelFormat,
    frames: u64,
    finished: bool,
}

impl FfmpegWriter {
    pub fn spawn(
        tools: &FfmpegTools,
        options: &WriterOptions,
        output: &Path,
    ) -> Result<Self, MediaError> {
        if let Some(dir) = output.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        let temp = partial_path(output);
        let mut child = tools
            .ffmpeg_command()
            .args(writer_args(options, &temp))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|source| MediaError::Spawn {
                tool: "ffmpeg",
                source,
            })?;
        let stdin = child
            .stdin
            .take()
            .map(|s| BufWriter::with_capacity(1 << 20, s));
        let stderr = child.stderr.take().map(|e| TailCollector::spawn(e, 12));
        Ok(Self {
            guard: ChildGuard::new(child, "ffmpeg"),
            stdin,
            stderr,
            temp,
            output: output.to_path_buf(),
            size: options.size,
            format: options.format,
            frames: 0,
            finished: false,
        })
    }

    pub fn frames_written(&self) -> u64 {
        self.frames
    }

    /// Feeds one frame (must match the configured size and format).
    pub fn write_frame(&mut self, frame: &Frame) -> Result<(), MediaError> {
        if frame.size() != self.size || frame.format() != self.format {
            return Err(MediaError::ToolFailed {
                tool: "ffmpeg",
                message: format!(
                    "frame {:?} {:?} does not match encoder {:?} {:?}",
                    frame.size(),
                    frame.format(),
                    self.size,
                    self.format
                ),
            });
        }
        let Some(stdin) = self.stdin.as_mut() else {
            return Err(MediaError::ToolFailed {
                tool: "ffmpeg",
                message: String::from("encoder input already closed"),
            });
        };
        match stdin.write_all(frame.data()) {
            Ok(()) => {
                self.frames += 1;
                Ok(())
            }
            Err(err) if err.kind() == ErrorKind::BrokenPipe => {
                Err(self.failure("encoder stopped accepting frames"))
            }
            Err(err) => Err(MediaError::Io(err)),
        }
    }

    fn failure(&mut self, fallback: &str) -> MediaError {
        self.stdin = None;
        self.guard.kill();
        let message = self
            .stderr
            .take()
            .map(TailCollector::message)
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| fallback.to_owned());
        MediaError::ToolFailed {
            tool: "ffmpeg",
            message,
        }
    }

    /// Closes the input, waits for FFmpeg and moves the file into place.
    pub fn finish(mut self) -> Result<PathBuf, MediaError> {
        if let Some(mut stdin) = self.stdin.take() {
            stdin.flush()?;
        }
        let guard = std::mem::replace(&mut self.guard, ChildGuard::empty("ffmpeg"));
        let status = guard.wait()?;
        let message = self
            .stderr
            .take()
            .map(TailCollector::message)
            .unwrap_or_default();
        if !status.success() {
            return Err(MediaError::ToolFailed {
                tool: "ffmpeg",
                message: if message.is_empty() {
                    format!("exited with {status}")
                } else {
                    message
                },
            });
        }
        std::fs::rename(&self.temp, &self.output)?;
        self.finished = true;
        Ok(self.output.clone())
    }
}

impl Drop for FfmpegWriter {
    fn drop(&mut self) {
        if !self.finished {
            self.stdin = None;
            self.guard.kill();
            let _ = std::fs::remove_file(&self.temp);
        }
    }
}

/// `clip.mp4` → `clip.partial.mp4` (same directory, same container extension).
fn partial_path(output: &Path) -> PathBuf {
    let stem = output
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| String::from("output"));
    let ext = output
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_else(|| String::from("mp4"));
    output.with_file_name(format!("{stem}.partial.{ext}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real output for a webcam app's virtual camera that only offers 1080p60 H.264.
    const AVF_MODES_60_ONLY: &str = "\
[in#0 @ 0x7b0b410000] Selected video size (1x1) is not supported by the device.
[in#0 @ 0x7b0b410000] Supported modes:
[in#0 @ 0x7b0b410000]   1920x1080@[60.000000 60.000000]fps
[in#0 @ 0x7b0a810000] Error opening input: Input/output error";

    #[test]
    fn caps_decode_height() {
        let capped = ReaderOptions {
            max_height: Some(1080),
            ..ReaderOptions::default()
        };
        assert_eq!(
            capped.decode_size(Size::new(3840, 2160)),
            Size::new(1920, 1080)
        );
        assert_eq!(
            capped.decode_size(Size::new(1280, 720)),
            Size::new(1280, 720)
        );
        // Portrait 4K keeps its aspect and even dimensions.
        assert_eq!(
            capped.decode_size(Size::new(2160, 3840)),
            Size::new(606, 1080)
        );
        assert_eq!(
            ReaderOptions::default().decode_size(Size::new(3840, 2160)),
            Size::new(3840, 2160)
        );
    }

    #[test]
    fn parses_avfoundation_modes() {
        let modes = parse_avfoundation_modes(AVF_MODES_60_ONLY);
        assert_eq!(
            modes,
            vec![AvfMode {
                size: Size::new(1920, 1080),
                min_fps: 60.0,
                max_fps: 60.0
            }]
        );
        assert!(parse_avfoundation_modes("no list here").is_empty());
    }

    #[test]
    fn chooses_a_mode_the_device_supports() {
        let only_60 = parse_avfoundation_modes(AVF_MODES_60_ONLY);
        // Nothing asked for, or an unsupported 30 fps: the device's 60 fps mode.
        assert_eq!(
            choose_avfoundation_mode(&only_60, None, None),
            Some((Size::new(1920, 1080), 60.0))
        );
        assert_eq!(
            choose_avfoundation_mode(&only_60, Some(Size::new(1280, 720)), Some(30.0)),
            Some((Size::new(1920, 1080), 60.0))
        );
        let webcam = [
            AvfMode {
                size: Size::new(1280, 720),
                min_fps: 1.0,
                max_fps: 30.0,
            },
            AvfMode {
                size: Size::new(1920, 1080),
                min_fps: 29.97,
                max_fps: 29.97,
            },
        ];
        assert_eq!(
            choose_avfoundation_mode(&webcam, Some(Size::new(1280, 720)), Some(25.0)),
            Some((Size::new(1280, 720), 25.0))
        );
        // No size asked for: the largest one that already runs at 30 fps.
        assert_eq!(
            choose_avfoundation_mode(&webcam, None, None),
            Some((Size::new(1280, 720), 30.0))
        );
        // 1080p only runs at 29.97, so 30 becomes 29.97.
        assert_eq!(
            choose_avfoundation_mode(&webcam, Some(Size::new(1920, 1080)), Some(30.0)),
            Some((Size::new(1920, 1080), 29.97))
        );
        assert_eq!(choose_avfoundation_mode(&[], None, Some(30.0)), None);
    }

    fn tools() -> Option<FfmpegTools> {
        match FfmpegTools::locate(&[]) {
            Ok(t) => Some(t),
            Err(_) => {
                eprintln!("skipped: ffmpeg/ffprobe not installed");
                None
            }
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("vertistage-ffmpeg-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// 2 s of 640×360 test pattern at 25 fps with a 440 Hz tone.
    fn test_video(tools: &FfmpegTools, path: &Path) {
        let status = tools
            .ffmpeg_command()
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=640x360:rate=25",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000",
                "-t",
                "2",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-shortest",
            ])
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn parses_probe_output_with_rotation() {
        let json = r#"{"streams":[
            {"codec_type":"video","codec_name":"hevc","width":1920,"height":1080,"avg_frame_rate":"30000/1001","r_frame_rate":"30/1","nb_frames":"300","side_data_list":[{"rotation":-90}]},
            {"codec_type":"audio","codec_name":"aac"}],
            "format":{"duration":"10.010000"}}"#;
        let info = parse_probe_json(json).unwrap();
        assert_eq!(
            (info.width, info.height),
            (1080, 1920),
            "portrait phone video"
        );
        assert!((info.fps - 29.97).abs() < 0.01);
        assert_eq!(info.duration_sec, Some(10.01));
        assert_eq!(info.frame_count, Some(300));
        assert_eq!(info.rotation, 270);
        assert!(info.audio_copyable());
    }

    #[test]
    fn probe_errors_are_explicit() {
        assert!(matches!(
            parse_probe_json(r#"{"streams":[{"codec_type":"audio","codec_name":"aac"}]}"#),
            Err(MediaError::NoVideo(_))
        ));
        assert!(matches!(
            parse_probe_json("not json"),
            Err(MediaError::Parse { .. })
        ));
        let info = parse_probe_json(r#"{"streams":[{"codec_type":"video","codec_name":"h264","width":1280,"height":720,"avg_frame_rate":"0/0","r_frame_rate":"0/0"},{"codec_type":"audio","codec_name":"vorbis"}],"format":{}}"#).unwrap();
        assert_eq!(info.fps, 30.0, "unknown rate falls back to 30");
        assert_eq!(info.duration_sec, None);
        assert!(!info.audio_copyable(), "vorbis must be re-encoded for MP4");
    }

    #[test]
    fn parses_rates_and_encoder_lists() {
        assert_eq!(parse_rate("25/1"), Some(25.0));
        assert_eq!(parse_rate("0/0"), None);
        assert_eq!(parse_rate("59.94"), Some(59.94));
        let list = " V..... = Video\n ------\n V....D libx264              libx264 H.264\n V....D h264_videotoolbox    VideoToolbox H.264\n A....D aac                  AAC\n";
        assert_eq!(
            parse_encoder_list(list),
            ["libx264", "h264_videotoolbox", "aac"]
        );
    }

    #[test]
    fn openh264_is_the_lgpl_software_fallback() {
        let mut args = Vec::new();
        VideoEncoder::OpenH264.args(4000, &mut args);
        let joined = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            joined.starts_with("-c:v libopenh264 -rc_mode bitrate"),
            "{joined}"
        );
        assert!(joined.contains("-b:v 4000k") && joined.ends_with("-pix_fmt yuv420p"));
        assert!(!VideoEncoder::OpenH264.is_hardware());
        assert_eq!(
            VideoEncoder::SOFTWARE,
            [VideoEncoder::X264, VideoEncoder::OpenH264]
        );
        assert_eq!(
            serde_json::to_string(&VideoEncoder::OpenH264).unwrap(),
            "\"openh264\""
        );
        assert_eq!(
            serde_json::from_str::<EncoderPreference>("\"openh264\"").unwrap(),
            EncoderPreference::OpenH264
        );
    }

    #[test]
    fn bundled_ffmpeg_wins_only_from_the_sidecar_folder() {
        let dir = std::env::temp_dir().join(format!("vertistage-sidecar-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = |name: &str| {
            dir.join(if cfg!(windows) {
                format!("{name}.exe")
            } else {
                name.to_owned()
            })
        };
        for name in [BUNDLED_FFMPEG, BUNDLED_FFPROBE] {
            std::fs::write(exe(name), b"").unwrap();
        }
        assert_eq!(
            find_in_dirs(BUNDLED_FFMPEG, std::slice::from_ref(&dir)),
            Some(exe(BUNDLED_FFMPEG))
        );
        assert_eq!(
            find_in_dirs(BUNDLED_FFMPEG, &[]),
            None,
            "never searched on PATH"
        );
        let tools = FfmpegTools::new(exe(BUNDLED_FFMPEG), exe(BUNDLED_FFPROBE));
        assert!(tools.is_bundled());
        assert!(
            !FfmpegTools::new(
                PathBuf::from("/usr/bin/ffmpeg"),
                PathBuf::from("/usr/bin/ffprobe")
            )
            .is_bundled()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reader_arguments_trim_pace_and_pin_the_size() {
        let input = MediaInput::Url(MediaUrl::parse("https://cdn.example.com/talk.mp4").unwrap());
        let options = ReaderOptions {
            clip: Some(ClipRange::new(600.0, Some(660.0)).unwrap()),
            constant_fps: Some(30.0),
            ..ReaderOptions::default()
        };
        let args: Vec<String> = reader_args(&input, Size::new(1920, 1080), &options)
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let joined = args.join(" ");
        assert!(joined.contains("-reconnect 1"));
        let ss = args.iter().position(|a| a == "-ss").unwrap();
        let i = args.iter().position(|a| a == "-i").unwrap();
        assert!(ss < i, "fast input seeking puts -ss before -i");
        assert_eq!(args[i + 1], "https://cdn.example.com/talk.mp4");
        assert!(joined.contains("-t 60.000"));
        assert!(joined.contains("scale=1920:1080"));
        assert!(joined.contains("-fps_mode cfr -r 30.000000"));
        assert!(joined.ends_with("-pix_fmt rgb24 -f rawvideo pipe:1"));
        assert!(!args.iter().any(|a| a == "-re"));
    }

    #[test]
    fn writer_arguments_copy_audio_and_write_a_partial_file() {
        let audio = AudioSource {
            input: MediaInput::File(PathBuf::from("/media/in.mp4")),
            clip: Some(ClipRange::new(5.0, Some(15.0)).unwrap()),
            copy: true,
            offset_ms: 120,
        };
        let options = WriterOptions {
            size: Size::new(1080, 1920),
            fps: 30.0,
            format: PixelFormat::Rgb8,
            encoder: VideoEncoder::X264,
            bitrate_kbps: 12_000,
            audio: Some(audio),
        };
        let output = PathBuf::from("/out/clip.partial.mp4");
        let joined = writer_args(&options, &output)
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(joined.contains("-s 1080x1920 -r 30.000000 -i pipe:0"));
        assert!(joined.contains("-itsoffset 0.120 -ss 5.000 -i /media/in.mp4 -t 10.000"));
        assert!(joined.contains("-map 0:v:0 -map 1:a:0?"));
        assert!(
            joined.contains("-c:v libx264")
                && joined.contains("-b:v 12000k")
                && joined.contains("-pix_fmt yuv420p")
        );
        assert!(joined.contains("-c:a copy"));
        assert!(joined.ends_with("-movflags +faststart /out/clip.partial.mp4"));
        assert_eq!(
            partial_path(Path::new("/out/clip.mp4")),
            PathBuf::from("/out/clip.partial.mp4")
        );
    }

    #[test]
    fn relative_and_missing_files_are_handled() {
        assert!(MediaInput::file(Path::new("definitely-missing-file.mp4")).is_err());
        let dir = scratch("relative");
        let file = dir.join("x.mp4");
        std::fs::write(&file, b"x").unwrap();
        match MediaInput::file(&file).unwrap() {
            MediaInput::File(p) => assert!(p.is_absolute()),
            other => panic!("unexpected {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn decodes_and_reencodes_a_real_video() {
        let Some(tools) = tools() else { return };
        let dir = scratch("roundtrip");
        let source = dir.join("source.mp4");
        test_video(&tools, &source);

        let input = MediaInput::file(&source).unwrap();
        let info = tools.probe(&input).unwrap();
        assert_eq!(info.size(), Size::new(640, 360));
        assert!((info.fps - 25.0).abs() < 0.01);
        assert!(info.has_audio());

        let options = ReaderOptions {
            clip: Some(ClipRange::new(0.5, Some(1.5)).unwrap()),
            constant_fps: Some(25.0),
            ..ReaderOptions::default()
        };
        let mut reader =
            FfmpegReader::spawn(&tools, &input, info.size(), info.fps, &options).unwrap();
        let out_size = Size::new(180, 320);
        let audio = AudioSource::for_mode(AudioMode::Passthrough, &input, &info, options.clip, 0);
        let writer_options = WriterOptions {
            size: out_size,
            fps: 25.0,
            format: PixelFormat::Rgb8,
            encoder: tools.choose_encoder(EncoderPreference::X264),
            bitrate_kbps: 1500,
            audio,
        };
        let output = dir.join("vertical.mp4");
        let mut writer = FfmpegWriter::spawn(&tools, &writer_options, &output).unwrap();
        let mut renderer = crate::render::ViewportRenderer::new(crate::render::ScaleQuality::Fast);
        let mut frames = 0u64;
        while let Some(frame) = reader.read_frame().unwrap() {
            let viewport = crate::geometry::RectF::new(200.0, 0.0, 202.0, 360.0);
            writer
                .write_frame(&renderer.render(&frame, viewport, out_size).unwrap())
                .unwrap();
            frames += 1;
        }
        assert!((24..=26).contains(&frames), "1 s at 25 fps, got {frames}");
        let written = writer.finish().unwrap();
        assert!(!partial_path(&output).exists());

        let result = tools.probe(&MediaInput::file(&written).unwrap()).unwrap();
        assert_eq!(result.size(), out_size);
        assert!(result.has_audio(), "audio passed through");
        assert!(
            result.duration_sec.is_some_and(|d| (d - 1.0).abs() < 0.2),
            "{:?}",
            result.duration_sec
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dropped_writer_leaves_no_partial_file() {
        let Some(tools) = tools() else { return };
        let dir = scratch("abort");
        let output = dir.join("aborted.mp4");
        let options = WriterOptions {
            size: Size::new(64, 64),
            fps: 25.0,
            format: PixelFormat::Rgb8,
            encoder: VideoEncoder::X264,
            bitrate_kbps: 500,
            audio: None,
        };
        let mut writer = FfmpegWriter::spawn(&tools, &options, &output).unwrap();
        let frame = Frame::solid(64, 64, PixelFormat::Rgb8, [10, 20, 30], Duration::ZERO).unwrap();
        writer.write_frame(&frame).unwrap();
        drop(writer);
        assert!(!output.exists() && !partial_path(&output).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn broken_inputs_report_ffmpeg_errors() {
        let Some(tools) = tools() else { return };
        let dir = scratch("broken");
        let bogus = dir.join("bogus.mp4");
        std::fs::write(&bogus, b"definitely not a video").unwrap();
        let err = tools.probe(&MediaInput::file(&bogus).unwrap()).unwrap_err();
        assert!(
            matches!(
                err,
                MediaError::ToolFailed {
                    tool: "ffprobe",
                    ..
                }
            ),
            "{err:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
