//! Shared CLI context: app directories, tools, profiles, detectors and input parsing.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context as _, Result, anyhow, bail};
use vertistage_core::detect::Detector;
use vertistage_core::media::ffmpeg::FfmpegTools;
use vertistage_core::media::ytdlp::{ResolverInstaller, YtDlp};
use vertistage_core::media::{MediaCache, MediaUrl};
use vertistage_core::models::{ModelManifest, ModelStore, create_detector};
use vertistage_core::paths::AppPaths;
use vertistage_core::presets::Preset;
use vertistage_core::profile::Profile;

/// What `--input` names.
#[derive(Debug, Clone, PartialEq)]
pub enum CliInput {
    File(PathBuf),
    /// `camera:<device id>` from `vertistage-cli devices`.
    Camera(String),
    Url(MediaUrl),
}

impl CliInput {
    pub fn parse(text: &str) -> Result<Self> {
        if let Some(device) = text.strip_prefix("camera:") {
            if device.is_empty() {
                bail!("`camera:` needs a device id; list them with `vertistage-cli devices`");
            }
            return Ok(Self::Camera(device.to_owned()));
        }
        if text.contains("://") || text.starts_with("javascript:") || text.starts_with("data:") {
            return Ok(Self::Url(MediaUrl::parse(text)?));
        }
        Ok(Self::File(PathBuf::from(text)))
    }
}

/// Lazily resolved tools and stores.
pub struct Context {
    pub paths: AppPaths,
    pub stop: Arc<AtomicBool>,
}

impl Context {
    pub fn new(data_dir: Option<PathBuf>) -> Result<Self> {
        let paths = match data_dir {
            Some(dir) => AppPaths::under(dir),
            None => AppPaths::discover().ok_or_else(|| {
                anyhow!("cannot determine the user data directory; pass --data-dir")
            })?,
        };
        paths
            .ensure()
            .with_context(|| format!("cannot create {}", paths.data.display()))?;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        // Ctrl-C asks running work to stop cleanly (recordings are finalized, queues resumable).
        if let Err(err) = ctrlc::set_handler(move || {
            if flag.swap(true, Ordering::SeqCst) {
                eprintln!("\nForce quit.");
                std::process::exit(130);
            }
            eprintln!("\nStopping… (press Ctrl-C again to force quit)");
        }) {
            tracing::warn!(error = %err, "could not install the Ctrl-C handler");
        }
        Ok(Self { paths, stop })
    }

    pub fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    pub fn tools(&self) -> Result<FfmpegTools> {
        FfmpegTools::locate(&[]).context("FFmpeg is required (install ffmpeg + ffprobe, or set VERTISTAGE_FFMPEG / VERTISTAGE_FFPROBE)")
    }

    pub fn installer(&self) -> ResolverInstaller {
        ResolverInstaller::new(self.paths.bin())
    }

    /// yt-dlp (managed copy first, then PATH), wired to our FFmpeg.
    pub fn ytdlp(&self, tools: Option<&FfmpegTools>) -> Option<YtDlp> {
        let ytdlp = YtDlp::locate(&self.installer())?;
        Some(match tools {
            Some(tools) => ytdlp.with_ffmpeg(tools.ffmpeg().to_path_buf()),
            None => ytdlp,
        })
    }

    pub fn models(&self) -> Result<ModelStore> {
        let store =
            ModelStore::new(self.paths.models()).context("cannot create the model directory")?;
        let manifest_path = self.paths.model_manifest();
        Ok(match std::fs::read_to_string(&manifest_path) {
            Ok(text) => store.with_manifest(
                ModelManifest::from_json(&text)
                    .with_context(|| format!("invalid {}", manifest_path.display()))?,
            ),
            Err(_) => store,
        })
    }

    pub fn cache(&self) -> Result<MediaCache> {
        MediaCache::new(
            self.paths.media_cache(),
            vertistage_core::media::cache::DEFAULT_CACHE_CAP,
        )
        .context("cannot create the media cache")
    }

    pub fn detector(&self, profile: &Profile) -> Result<Box<dyn Detector>> {
        let store = self.models()?;
        create_detector(&profile.detector, &store).map_err(|err| {
            anyhow!("{err}\nhint: import a YOLO model with `vertistage-cli models import <model.onnx>`, or pass `--model none` for fixed framing")
        })
    }
}

/// Loads `--profile`, else applies `--preset`, else the defaults; `--model` overrides the model.
pub fn load_profile(
    profile: Option<&Path>,
    preset: Option<&str>,
    model: Option<&str>,
) -> Result<Profile> {
    let mut loaded = match (profile, preset) {
        (Some(path), _) => Profile::load(path)
            .with_context(|| format!("cannot load profile {}", path.display()))?,
        (None, Some(name)) => preset_by_name(name)?.profile(),
        (None, None) => Profile::default(),
    };
    if let Some(model) = model {
        loaded.detector.model = model.to_owned();
    }
    Ok(loaded)
}

pub fn preset_by_name(name: &str) -> Result<Preset> {
    let wanted = name.to_ascii_lowercase().replace(['-', '_', ' '], "");
    Preset::ALL
        .into_iter()
        .find(|p| format!("{p:?}").to_ascii_lowercase() == wanted)
        .ok_or_else(|| anyhow!("unknown preset {name:?}; choose one of: stage-speaker, live-band, desk-podcast, fast-action, edited-video"))
}

/// `h:mm:ss` for progress lines.
pub fn hms(seconds: f64) -> String {
    let s = seconds.max(0.0).round() as u64;
    format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_inputs() {
        assert_eq!(
            CliInput::parse("talk.mp4").unwrap(),
            CliInput::File(PathBuf::from("talk.mp4"))
        );
        assert_eq!(
            CliInput::parse("camera:native:0").unwrap(),
            CliInput::Camera(String::from("native:0"))
        );
        assert!(matches!(
            CliInput::parse("https://youtu.be/x").unwrap(),
            CliInput::Url(_)
        ));
        assert!(CliInput::parse("file:///etc/passwd").is_err());
        assert!(CliInput::parse("javascript:alert(1)").is_err());
        assert!(CliInput::parse("camera:").is_err());
    }

    #[test]
    fn presets_by_name() {
        assert_eq!(
            preset_by_name("stage-speaker").unwrap(),
            Preset::StageSpeaker
        );
        assert_eq!(preset_by_name("Edited_Video").unwrap(), Preset::EditedVideo);
        assert!(preset_by_name("nope").is_err());
        assert_eq!(hms(3725.0), "1:02:05");
    }
}
