//! `UrlMediaResolver`: online video and live-stream links through a managed `yt-dlp` binary.
//!
//! VertiStage never scrapes platforms itself; yt-dlp (kept up to date by the in-app updater)
//! resolves YouTube / Twitch / Vimeo / … pages into stream URLs or downloads trimmed VOD clips.

use std::ffi::OsString;
use std::fmt;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Serialize;

use super::MediaError;
use super::ffmpeg::find_executable;
use super::process::{ChildGuard, TailCollector, run_with_timeout, tail_text};
use super::timecode::{ClipRange, format_timecode};
use super::url::MediaUrl;
use crate::fsutil::write_atomic;
use crate::net::{self, DownloadError};

const PROBE_TIMEOUT: Duration = Duration::from_secs(90);
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(60);
const RELEASE_BASE: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";
/// Upper bound for the downloaded resolver binary.
const MAX_BINARY_BYTES: u64 = 200 * 1024 * 1024;

/// Session-only secrets for private or unlisted streams the user owns. Never logged (the
/// `Debug` impl redacts values) and never serializable.
#[derive(Clone, Default)]
pub struct SessionSecrets {
    /// Browser to read cookies from (`--cookies-from-browser`), e.g. `firefox`.
    pub cookies_from_browser: Option<String>,
    /// Extra HTTP headers (`--add-header`).
    pub headers: Vec<(String, String)>,
}

impl fmt::Debug for SessionSecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionSecrets")
            .field(
                "cookies_from_browser",
                &self.cookies_from_browser.as_ref().map(|_| "<set>"),
            )
            .field(
                "headers",
                &self
                    .headers
                    .iter()
                    .map(|(name, _)| format!("{name}: <redacted>"))
                    .collect::<Vec<_>>(),
            )
            .finish()
    }
}

impl SessionSecrets {
    /// Checks the browser name and header syntax without running yt-dlp.
    pub fn validate(&self) -> Result<(), MediaError> {
        self.args(&mut Vec::new())
    }

    pub fn is_empty(&self) -> bool {
        self.cookies_from_browser.is_none() && self.headers.is_empty()
    }

    fn is_valid_browser(name: &str) -> bool {
        const BROWSERS: [&str; 9] = [
            "brave", "chrome", "chromium", "edge", "firefox", "opera", "safari", "vivaldi", "whale",
        ];
        let base = name
            .split([':', '+'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        BROWSERS.contains(&base.as_str())
    }

    fn args(&self, args: &mut Vec<OsString>) -> Result<(), MediaError> {
        if let Some(browser) = &self.cookies_from_browser {
            if !Self::is_valid_browser(browser) {
                return Err(MediaError::ToolFailed {
                    tool: "yt-dlp",
                    message: format!("unsupported cookie browser {browser:?}"),
                });
            }
            args.extend(["--cookies-from-browser".into(), browser.into()]);
        }
        for (name, value) in &self.headers {
            let valid_name =
                !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
            if !valid_name || value.chars().any(|c| c == '\r' || c == '\n') {
                return Err(MediaError::ToolFailed {
                    tool: "yt-dlp",
                    message: format!("invalid header {name:?}"),
                });
            }
            args.extend(["--add-header".into(), format!("{name}:{value}").into()]);
        }
        Ok(())
    }
}

/// A selectable quality, as shown in the "Paste Online Link" picker.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QualityOption {
    pub label: String,
    pub height: u32,
    pub fps: Option<f64>,
    /// yt-dlp format expression selecting this quality.
    pub format: String,
}

/// Metadata of an online video or stream.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OnlineMedia {
    pub title: String,
    pub extractor: String,
    pub uploader: Option<String>,
    pub thumbnail: Option<String>,
    pub is_live: bool,
    pub duration_sec: Option<f64>,
    pub qualities: Vec<QualityOption>,
}

/// yt-dlp format expression for the best video up to `max_height` / `max_fps` plus best audio.
pub fn format_expression(max_height: Option<u32>, max_fps: Option<u32>) -> String {
    let mut filter = String::new();
    if let Some(h) = max_height {
        filter.push_str(&format!("[height<={h}]"));
    }
    if let Some(fps) = max_fps {
        filter.push_str(&format!("[fps<={fps}]"));
    }
    format!("bestvideo{filter}+bestaudio/best{filter}/best")
}

/// Parses `yt-dlp --dump-single-json` output.
pub fn parse_probe(json: &str) -> Result<OnlineMedia, MediaError> {
    let root: serde_json::Value = serde_json::from_str(json).map_err(|e| MediaError::Parse {
        what: "yt-dlp metadata",
        message: e.to_string(),
    })?;
    let text = |key: &str| {
        root[key]
            .as_str()
            .map(str::to_owned)
            .filter(|s| !s.is_empty())
    };
    let mut heights: Vec<(u32, Option<f64>)> = root["formats"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|f| f["vcodec"].as_str().is_none_or(|v| v != "none"))
        .filter_map(|f| {
            let height = f["height"]
                .as_u64()
                .and_then(|h| u32::try_from(h).ok())
                .filter(|h| *h >= 144)?;
            Some((height, f["fps"].as_f64().filter(|fps| *fps > 0.0)))
        })
        .collect();
    heights.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(b.1.unwrap_or(0.0).total_cmp(&a.1.unwrap_or(0.0)))
    });
    heights.dedup_by_key(|(h, _)| *h);
    let qualities = heights
        .into_iter()
        .map(|(height, fps)| {
            let high_fps = fps.is_some_and(|f| f > 31.0);
            QualityOption {
                label: if high_fps {
                    format!("{height}p{}", fps.unwrap_or(60.0).round())
                } else {
                    format!("{height}p")
                },
                height,
                fps,
                format: format_expression(Some(height), None),
            }
        })
        .collect();
    Ok(OnlineMedia {
        title: text("title").unwrap_or_else(|| String::from("Untitled")),
        extractor: text("extractor_key")
            .or_else(|| text("extractor"))
            .unwrap_or_else(|| String::from("generic")),
        uploader: text("uploader").or_else(|| text("channel")),
        thumbnail: text("thumbnail"),
        is_live: root["is_live"].as_bool().unwrap_or(false) || root["live_status"] == "is_live",
        duration_sec: root["duration"].as_f64().filter(|d| *d > 0.0),
        qualities,
    })
}

/// The yt-dlp asset name for this platform.
pub const fn release_asset() -> &'static str {
    if cfg!(target_os = "macos") {
        "yt-dlp_macos"
    } else if cfg!(target_os = "windows") {
        "yt-dlp.exe"
    } else if cfg!(target_arch = "aarch64") {
        "yt-dlp_linux_aarch64"
    } else {
        "yt-dlp_linux"
    }
}

/// Installs and updates the managed yt-dlp binary in the app's data directory.
#[derive(Debug, Clone)]
pub struct ResolverInstaller {
    dir: PathBuf,
}

impl ResolverInstaller {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// Where the managed binary lives.
    pub fn binary_path(&self) -> PathBuf {
        self.dir.join(if cfg!(windows) {
            "yt-dlp.exe"
        } else {
            "yt-dlp"
        })
    }

    pub fn is_installed(&self) -> bool {
        self.binary_path().is_file()
    }

    /// Downloads the latest release, verifies it against the published `SHA2-256SUMS` and
    /// atomically replaces the managed binary.
    pub fn install_latest(
        &self,
        cancel: &AtomicBool,
        progress: impl FnMut(u64),
    ) -> Result<PathBuf, MediaError> {
        let asset = release_asset();
        let sums = net::fetch_text(&format!("{RELEASE_BASE}/SHA2-256SUMS"), 64 * 1024)
            .map_err(download_error)?;
        let expected = net::checksum_for(&sums, asset).ok_or_else(|| MediaError::ToolFailed {
            tool: "yt-dlp installer",
            message: format!("{asset} missing from SHA2-256SUMS"),
        })?;
        let target = self.binary_path();
        net::download_verified(
            &format!("{RELEASE_BASE}/{asset}"),
            &target,
            Some(&expected),
            MAX_BINARY_BYTES,
            cancel,
            progress,
        )
        .map_err(download_error)?;
        make_executable(&target)?;
        write_atomic(&self.dir.join("yt-dlp.sha256"), expected.as_bytes())?;
        Ok(target)
    }
}

fn download_error(err: DownloadError) -> MediaError {
    match err {
        DownloadError::Cancelled => MediaError::Cancelled,
        DownloadError::Checksum {
            what,
            expected,
            actual,
        } => MediaError::Checksum {
            what,
            expected,
            actual,
        },
        other => MediaError::ToolFailed {
            tool: "download",
            message: other.to_string(),
        },
    }
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<(), MediaError> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> Result<(), MediaError> {
    Ok(())
}

/// A resolved yt-dlp binary plus the session's secrets.
#[derive(Debug, Clone)]
pub struct YtDlp {
    binary: PathBuf,
    ffmpeg: Option<PathBuf>,
    secrets: SessionSecrets,
}

impl YtDlp {
    pub fn new(binary: PathBuf) -> Self {
        Self {
            binary,
            ffmpeg: None,
            secrets: SessionSecrets::default(),
        }
    }

    /// Managed binary first, then `VERTISTAGE_YTDLP`, then `PATH`.
    pub fn locate(installer: &ResolverInstaller) -> Option<Self> {
        let managed = installer.binary_path();
        let binary = if managed.is_file() {
            Some(managed)
        } else {
            std::env::var_os("VERTISTAGE_YTDLP")
                .map(PathBuf::from)
                .filter(|p| p.is_file())
                .or_else(|| find_executable("yt-dlp", &[]))
        };
        binary.map(Self::new)
    }

    /// FFmpeg for yt-dlp to merge and trim with.
    #[must_use]
    pub fn with_ffmpeg(mut self, ffmpeg: PathBuf) -> Self {
        self.ffmpeg = Some(ffmpeg);
        self
    }

    #[must_use]
    pub fn with_secrets(mut self, secrets: SessionSecrets) -> Self {
        self.secrets = secrets;
        self
    }

    pub fn binary(&self) -> &Path {
        &self.binary
    }

    fn base_args(&self) -> Result<Vec<OsString>, MediaError> {
        // `--ignore-config` keeps behaviour predictable regardless of the user's yt-dlp config.
        let mut args: Vec<OsString> = [
            "--ignore-config",
            "--no-playlist",
            "--no-warnings",
            "--no-progress",
        ]
        .map(OsString::from)
        .to_vec();
        if let Some(ffmpeg) = &self.ffmpeg {
            args.extend(["--ffmpeg-location".into(), ffmpeg.clone().into_os_string()]);
        }
        self.secrets.args(&mut args)?;
        Ok(args)
    }

    pub fn version(&self) -> Result<String, MediaError> {
        let output = run_with_timeout(
            Command::new(&self.binary).arg("--version"),
            "yt-dlp",
            Duration::from_secs(20),
        )?;
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }

    /// Title, thumbnail, live flag, duration and qualities.
    pub fn probe(&self, url: &MediaUrl) -> Result<OnlineMedia, MediaError> {
        let mut args = self.base_args()?;
        args.extend([
            "--dump-single-json".into(),
            "--skip-download".into(),
            "--".into(),
            url.as_str().into(),
        ]);
        let output = run_with_timeout(
            Command::new(&self.binary).args(&args),
            "yt-dlp",
            PROBE_TIMEOUT,
        )?;
        if !output.status.success() {
            return Err(MediaError::ToolFailed {
                tool: "yt-dlp",
                message: tail_text(&output.stderr, 4),
            });
        }
        parse_probe(&String::from_utf8_lossy(&output.stdout))
    }

    /// Direct stream URL(s) for a format (an HLS/DASH manifest for live streams). Signed URLs
    /// expire, so callers re-resolve when the stream drops with HTTP 403/410.
    pub fn stream_urls(&self, url: &MediaUrl, format: &str) -> Result<Vec<MediaUrl>, MediaError> {
        let mut args = self.base_args()?;
        args.extend([
            "-f".into(),
            format.into(),
            "--get-url".into(),
            "--".into(),
            url.as_str().into(),
        ]);
        let output = run_with_timeout(
            Command::new(&self.binary).args(&args),
            "yt-dlp",
            RESOLVE_TIMEOUT,
        )?;
        if !output.status.success() {
            return Err(MediaError::ToolFailed {
                tool: "yt-dlp",
                message: tail_text(&output.stderr, 4),
            });
        }
        let urls: Vec<MediaUrl> = String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|l| MediaUrl::parse(l).ok())
            .collect();
        if urls.is_empty() {
            return Err(MediaError::ToolFailed {
                tool: "yt-dlp",
                message: String::from("no playable stream URL returned"),
            });
        }
        Ok(urls)
    }

    /// Downloads a VOD (or only `clip` of it) to `output` as MP4, reporting percent progress.
    pub fn download(
        &self,
        url: &MediaUrl,
        format: &str,
        clip: Option<ClipRange>,
        output: &Path,
        cancel: &AtomicBool,
        mut progress: impl FnMut(f32),
    ) -> Result<PathBuf, MediaError> {
        let mut args = self.base_args()?;
        // `--no-progress` from the base args would hide our template; re-enable line progress.
        args.retain(|a| a != "--no-progress");
        args.extend([
            "--newline".into(),
            "--progress-template".into(),
            "download:VSPROGRESS %(progress._percent_str)s".into(),
        ]);
        args.extend([
            "-f".into(),
            format.into(),
            "--merge-output-format".into(),
            "mp4".into(),
        ]);
        if let Some(clip) = clip {
            let end = clip
                .end_sec
                .map_or_else(|| String::from("inf"), format_timecode);
            args.extend([
                "--download-sections".into(),
                format!("*{}-{end}", format_timecode(clip.start_sec)).into(),
            ]);
            args.push("--force-keyframes-at-cuts".into());
        }
        args.extend([
            "-o".into(),
            output.as_os_str().to_owned(),
            "--".into(),
            url.as_str().into(),
        ]);

        let mut child = Command::new(&self.binary)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|source| MediaError::Spawn {
                tool: "yt-dlp",
                source,
            })?;
        let stdout = child.stdout.take();
        let stderr = child.stderr.take().map(|e| TailCollector::spawn(e, 8));
        let mut guard = ChildGuard::new(child, "yt-dlp");
        if let Some(stdout) = stdout {
            for line in BufReader::new(stdout).lines() {
                if cancel.load(Ordering::Relaxed) {
                    guard.kill();
                    return Err(MediaError::Cancelled);
                }
                let Ok(line) = line else { break };
                if let Some(pct) = parse_progress(&line) {
                    progress(pct);
                }
            }
        }
        let status = guard.wait()?;
        let message = stderr.map(TailCollector::message).unwrap_or_default();
        if !status.success() {
            return Err(MediaError::ToolFailed {
                tool: "yt-dlp",
                message,
            });
        }
        if !output.is_file() {
            return Err(MediaError::ToolFailed {
                tool: "yt-dlp",
                message: String::from("download finished but produced no file"),
            });
        }
        Ok(output.to_path_buf())
    }
}

/// Extracts the percentage from our `VSPROGRESS  42.0%` progress lines.
fn parse_progress(line: &str) -> Option<f32> {
    let rest = line.trim().strip_prefix("VSPROGRESS")?;
    rest.trim()
        .trim_end_matches('%')
        .trim()
        .parse::<f32>()
        .ok()
        .filter(|p| p.is_finite())
        .map(|p| p.clamp(0.0, 100.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROBE: &str = r#"{
        "title": "Sunday Service — Live",
        "extractor_key": "Youtube",
        "uploader": "Grace Church",
        "thumbnail": "https://i.ytimg.com/vi/x/maxresdefault.jpg",
        "is_live": false,
        "duration": 7265.0,
        "formats": [
            {"format_id": "18", "height": 360, "fps": 30, "vcodec": "avc1"},
            {"format_id": "137", "height": 1080, "fps": 30, "vcodec": "avc1"},
            {"format_id": "299", "height": 1080, "fps": 60, "vcodec": "avc1"},
            {"format_id": "140", "vcodec": "none", "acodec": "mp4a"},
            {"format_id": "sb0", "height": 90, "vcodec": "none"}
        ]
    }"#;

    #[test]
    fn parses_online_metadata_and_qualities() {
        let media = parse_probe(PROBE).unwrap();
        assert_eq!(media.title, "Sunday Service — Live");
        assert_eq!(media.extractor, "Youtube");
        assert!(!media.is_live);
        assert_eq!(media.duration_sec, Some(7265.0));
        let labels: Vec<&str> = media.qualities.iter().map(|q| q.label.as_str()).collect();
        assert_eq!(labels, ["1080p60", "360p"]);
        assert_eq!(
            media.qualities[0].format,
            "bestvideo[height<=1080]+bestaudio/best[height<=1080]/best"
        );
    }

    #[test]
    fn detects_live_streams() {
        let live =
            parse_probe(r#"{"title":"Live now","live_status":"is_live","formats":[]}"#).unwrap();
        assert!(live.is_live);
        assert_eq!(live.duration_sec, None);
        assert!(parse_probe("[]").is_ok_and(|m| m.title == "Untitled"));
        assert!(matches!(
            parse_probe("<html>"),
            Err(MediaError::Parse { .. })
        ));
    }

    #[test]
    fn format_expressions() {
        assert_eq!(
            format_expression(Some(720), Some(30)),
            "bestvideo[height<=720][fps<=30]+bestaudio/best[height<=720][fps<=30]/best"
        );
        assert_eq!(
            format_expression(None, None),
            "bestvideo+bestaudio/best/best"
        );
    }

    #[test]
    fn progress_lines() {
        assert_eq!(parse_progress("VSPROGRESS  42.5%"), Some(42.5));
        assert_eq!(parse_progress("VSPROGRESS 100.0%"), Some(100.0));
        assert_eq!(parse_progress("[download] Destination: x.mp4"), None);
    }

    #[test]
    fn secrets_are_validated_and_never_printed() {
        let secrets = SessionSecrets {
            cookies_from_browser: Some(String::from("firefox:default")),
            headers: vec![(String::from("Authorization"), String::from("Bearer s3cret"))],
        };
        let shown = format!("{secrets:?}");
        assert!(!shown.contains("s3cret") && !shown.contains("default"));
        let mut args = Vec::new();
        secrets.args(&mut args).unwrap();
        assert_eq!(args.len(), 4);

        let mut args = Vec::new();
        let bad_header = SessionSecrets {
            headers: vec![(String::from("X-A"), String::from("v\r\nInjected: 1"))],
            ..SessionSecrets::default()
        };
        assert!(bad_header.args(&mut args).is_err());
        let bad_browser = SessionSecrets {
            cookies_from_browser: Some(String::from("--exec")),
            ..SessionSecrets::default()
        };
        assert!(bad_browser.args(&mut args).is_err());
    }

    #[test]
    fn urls_follow_the_option_terminator() {
        let ytdlp = YtDlp::new(PathBuf::from("/bin/yt-dlp"));
        let args = ytdlp.base_args().unwrap();
        assert!(args.iter().any(|a| a == "--ignore-config"));
        assert!(
            !args.iter().any(|a| a == "--"),
            "terminator is appended right before the URL"
        );
    }

    #[test]
    fn installer_paths() {
        let installer = ResolverInstaller::new(PathBuf::from("/data/vertistage/bin"));
        assert!(installer.binary_path().starts_with("/data/vertistage/bin"));
        assert!(!release_asset().is_empty());
    }
}
