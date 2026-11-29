//! Application state shared by commands, the tray and background threads.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

use serde::{Deserialize, Serialize};
use vertistage_core::batch::{BatchEngine, BatchRuntime, rfc3339_now, unique_path};
use vertistage_core::frame::Frame;
use vertistage_core::fsutil::write_atomic;
use vertistage_core::live::LivePipeline;
use vertistage_core::media::MediaCache;
use vertistage_core::media::cache::DEFAULT_CACHE_CAP;
use vertistage_core::media::ffmpeg::FfmpegTools;
use vertistage_core::media::ytdlp::{ResolverInstaller, SessionSecrets, YtDlp};
use vertistage_core::models::{ModelManifest, ModelStore};
use vertistage_core::paths::AppPaths;
use vertistage_core::profile::Profile;
use vertistage_core::source::SourceSpec;
use vertistage_outputs::SinkConfig;

use crate::error::CommandError;

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Simple (operator) or Pro (engineer) interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UiMode {
    #[default]
    Simple,
    Pro,
}

/// Which FFmpeg the app runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FfmpegSource {
    /// The LGPL build shipped next to the app (falls back to the system one if missing).
    #[default]
    Bundled,
    /// The FFmpeg installed on this computer (`PATH`, Homebrew, MacPorts, …).
    System,
}

/// OBS connection details; the password is never persisted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ObsSettings {
    pub host: String,
    pub port: u16,
}

impl Default for ObsSettings {
    fn default() -> Self {
        Self {
            host: String::from("127.0.0.1"),
            port: vertistage_outputs::obs::DEFAULT_PORT,
        }
    }
}

/// Persisted app preferences (`settings.json` in the app data directory).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AppSettings {
    pub ui_mode: UiMode,
    pub outputs: Vec<SinkConfig>,
    pub obs: ObsSettings,
    /// Keep running in the tray when the window is closed during live output or a batch run.
    pub close_to_tray: bool,
    pub notifications: bool,
    pub recordings_dir: Option<PathBuf>,
    pub last_profile: Option<PathBuf>,
    pub keep_awake: bool,
    pub ffmpeg_source: FfmpegSource,
    /// Check for VertiStage updates when the app starts.
    pub auto_update_check: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            ui_mode: UiMode::Simple,
            outputs: vec![SinkConfig::default_for_host()],
            obs: ObsSettings::default(),
            close_to_tray: true,
            notifications: true,
            recordings_dir: None,
            last_profile: None,
            keep_awake: true,
            ffmpeg_source: FfmpegSource::Bundled,
            auto_update_check: true,
        }
    }
}

/// A running live session.
pub struct LiveSession {
    pub pipeline: Arc<LivePipeline>,
    pub source: SourceSpec,
    pub outputs: Vec<SinkConfig>,
    pub recording: Option<PathBuf>,
}

/// A running offline export.
pub struct ExportJob {
    pub cancel: Arc<AtomicBool>,
    pub handle: JoinHandle<()>,
}

/// Everything the app shares between threads.
pub struct AppState {
    pub paths: AppPaths,
    pub settings: Mutex<AppSettings>,
    pub profile: Mutex<Profile>,
    pub live: Mutex<Option<LiveSession>>,
    pub export: Mutex<Option<ExportJob>>,
    pub batch: Mutex<Option<Arc<BatchEngine>>>,
    /// In-memory only: the OBS WebSocket password for this session.
    pub obs_password: Mutex<Option<String>>,
    /// In-memory only: cookies-from-browser / extra headers for private streams the user owns.
    pub secrets: Mutex<SessionSecrets>,
    /// Last still grabbed for Red Zone setup (eyedropper on files and online videos).
    pub still: Mutex<Option<Arc<Frame>>>,
    /// Located FFmpeg (with its cached encoder self-tests), per source setting.
    tools: Mutex<Option<(FfmpegSource, FfmpegTools)>>,
    /// Set once the in-app uninstall starts: shutdown must not write anything back.
    pub uninstalling: AtomicBool,
}

impl AppState {
    pub fn new(paths: AppPaths) -> Self {
        let settings = std::fs::read_to_string(paths.data.join("settings.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<AppSettings>(&text).ok())
            .unwrap_or_default();
        let profile = settings
            .last_profile
            .as_deref()
            .and_then(|p| Profile::load(p).ok())
            .unwrap_or_default();
        Self {
            paths,
            settings: Mutex::new(settings),
            profile: Mutex::new(profile),
            live: Mutex::new(None),
            export: Mutex::new(None),
            batch: Mutex::new(None),
            obs_password: Mutex::new(None),
            secrets: Mutex::new(SessionSecrets::default()),
            still: Mutex::new(None),
            tools: Mutex::new(None),
            uninstalling: AtomicBool::new(false),
        }
    }

    pub fn save_settings(&self) -> Result<(), CommandError> {
        let json = serde_json::to_vec_pretty(&*lock(&self.settings))
            .map_err(|e| CommandError::new(e.to_string()))?;
        write_atomic(&self.paths.data.join("settings.json"), &json)
            .map_err(|e| CommandError::new(format!("cannot save settings: {e}")))
    }

    /// The bundled FFmpeg next to the app (unless the user picked the system one), cached so
    /// encoder self-tests run once per session.
    pub fn tools(&self) -> Result<FfmpegTools, CommandError> {
        let source = lock(&self.settings).ffmpeg_source;
        let mut cached = lock(&self.tools);
        if let Some((cached_source, tools)) = cached.as_ref()
            && *cached_source == source
            && tools.ffmpeg().is_file()
        {
            return Ok(tools.clone());
        }
        let sidecar_dirs: Vec<PathBuf> = match source {
            FfmpegSource::System => Vec::new(),
            FfmpegSource::Bundled => std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| vec![d.to_path_buf()]))
                .unwrap_or_default(),
        };
        let tools =
            FfmpegTools::locate(&sidecar_dirs).map_err(|e| CommandError::new(e.to_string()))?;
        tracing::info!(
            ffmpeg = %tools.ffmpeg().display(),
            bundled = tools.is_bundled(),
            "FFmpeg located"
        );
        *cached = Some((source, tools.clone()));
        Ok(tools)
    }

    pub fn installer(&self) -> ResolverInstaller {
        ResolverInstaller::new(self.paths.bin())
    }

    /// The resolver with this session's secrets applied.
    pub fn ytdlp(&self, tools: Option<&FfmpegTools>) -> Option<YtDlp> {
        let ytdlp = YtDlp::locate(&self.installer())?.with_secrets(lock(&self.secrets).clone());
        Some(match tools {
            Some(tools) => ytdlp.with_ffmpeg(tools.ffmpeg().to_path_buf()),
            None => ytdlp,
        })
    }

    pub fn models(&self) -> Result<ModelStore, CommandError> {
        let store =
            ModelStore::new(self.paths.models()).map_err(|e| CommandError::new(e.to_string()))?;
        Ok(
            match std::fs::read_to_string(self.paths.model_manifest())
                .ok()
                .and_then(|t| ModelManifest::from_json(&t).ok())
            {
                Some(manifest) => store.with_manifest(manifest),
                None => store,
            },
        )
    }

    pub fn cache(&self) -> Result<MediaCache, CommandError> {
        MediaCache::new(self.paths.media_cache(), DEFAULT_CACHE_CAP)
            .map_err(|e| CommandError::new(e.to_string()))
    }

    /// The persistent batch queue (opened on first use; interrupted items are kept for resume).
    pub fn batch(&self) -> Result<Arc<BatchEngine>, CommandError> {
        let mut slot = lock(&self.batch);
        if let Some(engine) = slot.as_ref() {
            return Ok(Arc::clone(engine));
        }
        let tools = self.tools()?;
        let runtime = BatchRuntime {
            ytdlp: self.ytdlp(Some(&tools)),
            tools,
            cache: self.cache()?,
            models: self.models()?,
            base_dir: self.paths.data.clone(),
        };
        let default_out = self.videos_dir();
        let engine = Arc::new(
            BatchEngine::open(self.paths.queue_file(), default_out, runtime)
                .map_err(|e| CommandError::new(e.to_string()))?,
        );
        *slot = Some(Arc::clone(&engine));
        Ok(engine)
    }

    /// `~/Movies/VertiStage` (macOS), `Videos\VertiStage` (Windows), `~/Videos/VertiStage`.
    pub fn videos_dir(&self) -> PathBuf {
        directories::UserDirs::new()
            .and_then(|dirs| dirs.video_dir().map(|v| v.join("VertiStage")))
            .unwrap_or_else(|| self.paths.data.join("exports"))
    }

    /// A fresh, non-colliding recording path such as `VertiStage_2026-11-28_21-05-09.mp4`.
    pub fn recording_path(&self) -> Result<PathBuf, CommandError> {
        let dir = lock(&self.settings)
            .recordings_dir
            .clone()
            .unwrap_or_else(|| self.videos_dir());
        std::fs::create_dir_all(&dir)
            .map_err(|e| CommandError::new(format!("cannot create {}: {e}", dir.display())))?;
        let stamp = rfc3339_now().replace('T', "_").replace(':', "-");
        let name = format!("VertiStage_{}.mp4", stamp.trim_end_matches('Z'));
        Ok(unique_path(&dir, &name, &HashSet::new()))
    }

    pub fn is_busy(&self) -> bool {
        lock(&self.live).is_some()
            || lock(&self.batch).as_ref().is_some_and(|b| b.is_running())
            || lock(&self.export).is_some()
    }
}
