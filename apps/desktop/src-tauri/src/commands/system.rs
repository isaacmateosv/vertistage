//! App information, tool status, settings, devices, the manual, the resolver and updates.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Runtime, State};
use tauri_plugin_opener::OpenerExt;
use vertistage_core::batch::ItemState;
use vertistage_core::build_info::{BUILD_INFO, BuildInfo};
use vertistage_core::detect::ExecutionProvider;
use vertistage_core::models::InstalledModel;
use vertistage_core::source::devices::{CaptureDevice, list_capture_devices};
use vertistage_outputs::OutputKind;

use crate::error::{CommandError, CommandResult};
use crate::notify::notify;
use crate::state::{AppSettings, AppState, lock};

/// Set when the updater plugin was registered (release builds with an updater key).
pub static UPDATER_ENABLED: AtomicBool = AtomicBool::new(false);

/// Payload of `get_app_info` (status bar, About window).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub product_name: String,
    pub build: BuildInfo,
    pub os: &'static str,
    pub arch: &'static str,
    /// True when an Intel build runs on Apple Silicon through Rosetta 2.
    pub translated: bool,
    pub cpu: String,
    pub tauri_version: &'static str,
    pub webview_version: Option<String>,
    pub preferred_output: OutputKind,
}

fn cpu_name() -> String {
    #[cfg(target_os = "macos")]
    let name = std::process::Command::new("sysctl")
        .args(["-n", "machdep.cpu.brand_string"])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned());
    #[cfg(target_os = "linux")]
    let name = std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|text| {
            text.lines()
                .find(|l| l.starts_with("model name"))
                .and_then(|l| l.split_once(':'))
                .map(|(_, v)| v.trim().to_owned())
        });
    #[cfg(target_os = "windows")]
    let name = std::env::var("PROCESSOR_IDENTIFIER").ok();
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    let name: Option<String> = None;
    name.filter(|n| !n.is_empty())
        .unwrap_or_else(|| String::from(std::env::consts::ARCH))
}

/// Whether this process is an x86_64 binary translated by Rosetta 2.
fn rosetta_translated() -> bool {
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        std::process::Command::new("sysctl")
            .args(["-n", "sysctl.proc_translated"])
            .output()
            .ok()
            .is_some_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "1")
    }
    #[cfg(not(all(target_os = "macos", target_arch = "x86_64")))]
    {
        false
    }
}

#[tauri::command]
pub fn get_app_info<R: Runtime>(app: AppHandle<R>) -> AppInfo {
    AppInfo {
        product_name: app.package_info().name.clone(),
        build: BUILD_INFO,
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        translated: rosetta_translated(),
        cpu: cpu_name(),
        tauri_version: tauri::VERSION,
        webview_version: tauri::webview_version().ok(),
        preferred_output: OutputKind::preferred_for_host(),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInfo {
    id: ExecutionProvider,
    label: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputInfo {
    kind: OutputKind,
    label: &'static str,
    supported: bool,
}

/// Tool versions, installed models and capabilities (setup checklist, About window).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusReport {
    ffmpeg: Option<String>,
    /// The bundled LGPL FFmpeg is in use (as opposed to a system install).
    ffmpeg_bundled: bool,
    yt_dlp: Option<String>,
    models: Vec<InstalledModel>,
    providers: Vec<ProviderInfo>,
    outputs: Vec<OutputInfo>,
    data_dir: PathBuf,
    models_dir: PathBuf,
    interrupted_batch_items: usize,
    updater: bool,
}

#[tauri::command]
pub async fn get_status(state: State<'_, AppState>) -> CommandResult<StatusReport> {
    let tools = state.tools().ok();
    let ffmpeg_bundled = tools.as_ref().is_some_and(|t| t.is_bundled());
    let ytdlp = state.ytdlp(None);
    let models = state.models()?.installed().unwrap_or_default();
    let interrupted = lock(&state.batch).as_ref().map_or(0, |b| {
        b.snapshot()
            .items
            .iter()
            .filter(|i| i.state == ItemState::Interrupted)
            .count()
    });
    let (ffmpeg, yt_dlp) = tauri::async_runtime::spawn_blocking(move || {
        (
            tools.and_then(|t| t.version().ok()),
            ytdlp.and_then(|y| y.version().ok()),
        )
    })
    .await
    .map_err(|e| CommandError::new(e.to_string()))?;
    Ok(StatusReport {
        ffmpeg,
        ffmpeg_bundled,
        yt_dlp,
        models,
        providers: ExecutionProvider::available()
            .into_iter()
            .map(|p| ProviderInfo {
                id: p,
                label: p.label(),
            })
            .collect(),
        outputs: OutputKind::ALL
            .into_iter()
            .map(|k| OutputInfo {
                kind: k,
                label: k.display_name(),
                supported: k.platform_supported(),
            })
            .collect(),
        data_dir: state.paths.data.clone(),
        models_dir: state.paths.models(),
        interrupted_batch_items: interrupted,
        updater: UPDATER_ENABLED.load(Ordering::Relaxed),
    })
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> AppSettings {
    lock(&state.settings).clone()
}

#[tauri::command]
pub fn save_settings(
    state: State<'_, AppState>,
    settings: AppSettings,
) -> CommandResult<AppSettings> {
    *lock(&state.settings) = settings.clone();
    state.save_settings()?;
    Ok(settings)
}

#[tauri::command]
pub async fn list_devices(state: State<'_, AppState>) -> CommandResult<Vec<CaptureDevice>> {
    let tools = state.tools().ok();
    tauri::async_runtime::spawn_blocking(move || list_capture_devices(tools.as_ref()))
        .await
        .map_err(|e| CommandError::new(e.to_string()))
}

/// The bundled user manual (Markdown).
#[tauri::command]
pub fn read_manual() -> &'static str {
    include_str!("../../../../../docs/USER_MANUAL.md")
}

/// Project page opened from the About window.
pub const PROJECT_URL: &str = "https://github.com/isaacmateosv/vertistage";

/// VertiStage's licence, the licensing overview, the authors and every third-party notice,
/// compiled into the binary so they ship with every copy of the app.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LicenseTexts {
    license: &'static str,
    licensing: &'static str,
    authors: &'static str,
    third_party: &'static str,
    project_url: &'static str,
}

#[tauri::command]
pub fn read_licenses() -> LicenseTexts {
    LicenseTexts {
        license: include_str!("../../../../../LICENSE"),
        licensing: include_str!("../../../../../LICENSING.md"),
        authors: include_str!("../../../../../AUTHORS.md"),
        third_party: include_str!("../../../../../THIRD_PARTY_LICENSES.md"),
        project_url: PROJECT_URL,
    }
}

/// Installs or updates the managed yt-dlp (`resolver://progress` events).
#[tauri::command]
pub async fn install_resolver<R: Runtime>(app: AppHandle<R>) -> CommandResult<String> {
    let installer = app.state::<AppState>().installer();
    let handle = app.clone();
    let version = tauri::async_runtime::spawn_blocking(move || -> CommandResult<String> {
        let cancel = AtomicBool::new(false);
        let path = installer.install_latest(&cancel, |bytes| {
            let _ = handle.emit("resolver://progress", bytes);
        })?;
        Ok(vertistage_core::media::ytdlp::YtDlp::new(path)
            .version()
            .unwrap_or_default())
    })
    .await
    .map_err(|e| CommandError::new(e.to_string()))??;
    notify(
        &app,
        "resolver",
        "Online link resolver updated",
        &format!("yt-dlp {version}"),
        Duration::from_secs(1),
    );
    Ok(version)
}

#[tauri::command]
pub fn import_model(state: State<'_, AppState>, path: PathBuf) -> CommandResult<PathBuf> {
    Ok(state.models()?.import(&path)?)
}

/// A model that can be downloaded in one click (built-in catalog plus any user manifest).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogModel {
    pub id: String,
    pub description: String,
    pub license: String,
    pub bytes: Option<u64>,
    pub installed: bool,
}

/// Downloadable models and whether each is installed.
#[tauri::command]
pub fn model_catalog(state: State<'_, AppState>) -> CommandResult<Vec<CatalogModel>> {
    let store = state.models()?;
    let models = store
        .manifest()
        .map(|m| m.models.clone())
        .unwrap_or_default();
    Ok(models
        .into_iter()
        .filter(|m| m.url.is_some())
        .map(|m| CatalogModel {
            installed: store.dir().join(&m.file).is_file(),
            id: m.id,
            description: m.description,
            license: m.license,
            bytes: m.bytes,
        })
        .collect())
}

/// Downloads a catalog model and verifies its SHA-256 before it becomes visible
/// (`model://progress` events carry `[id, received bytes]`).
#[tauri::command]
pub async fn download_model<R: Runtime>(app: AppHandle<R>, id: String) -> CommandResult<PathBuf> {
    let store = app.state::<AppState>().models()?;
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || -> CommandResult<PathBuf> {
        let cancel = AtomicBool::new(false);
        Ok(store.fetch(&id, &cancel, |bytes| {
            let _ = handle.emit("model://progress", (&id, bytes));
        })?)
    })
    .await
    .map_err(|e| CommandError::new(e.to_string()))?
}

/// Reveals a file or folder in Finder / Explorer.
#[tauri::command]
pub fn reveal_path<R: Runtime>(app: AppHandle<R>, path: PathBuf) -> CommandResult<()> {
    app.opener()
        .reveal_item_in_dir(&path)
        .map_err(|e| CommandError::new(e.to_string()))
}

/// Opens an https link (project page, issues) in the default browser.
#[tauri::command]
pub fn open_link<R: Runtime>(app: AppHandle<R>, url: String) -> CommandResult<()> {
    if !url.starts_with("https://") {
        return Err(CommandError::new("only https links can be opened"));
    }
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| CommandError::new(e.to_string()))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    configured: bool,
    available: Option<String>,
    notes: Option<String>,
}

#[tauri::command]
pub async fn check_updates<R: Runtime>(app: AppHandle<R>) -> CommandResult<UpdateInfo> {
    if !UPDATER_ENABLED.load(Ordering::Relaxed) {
        return Ok(UpdateInfo {
            configured: false,
            available: None,
            notes: None,
        });
    }
    use tauri_plugin_updater::UpdaterExt;
    let update = app
        .updater()
        .map_err(|e| CommandError::new(e.to_string()))?
        .check()
        .await
        .map_err(|e| CommandError::new(e.to_string()))?;
    if let Some(update) = &update {
        notify(
            &app,
            "update",
            "Update available",
            &format!("VertiStage {} is ready to install", update.version),
            Duration::from_secs(3600),
        );
    }
    Ok(UpdateInfo {
        configured: true,
        available: update.as_ref().map(|u| u.version.clone()),
        notes: update.and_then(|u| u.body),
    })
}

/// Downloads and installs the available update (`update://progress` events), then restarts.
/// Refused while live output, an export or the batch queue is running.
#[tauri::command]
pub async fn install_update<R: Runtime>(app: AppHandle<R>) -> CommandResult<()> {
    if !UPDATER_ENABLED.load(Ordering::Relaxed) {
        return Err(CommandError::new(
            "updates are not configured for this build",
        ));
    }
    if app.state::<AppState>().is_busy() {
        return Err(CommandError::new(
            "stop live output, the export and the batch queue before updating",
        ));
    }
    use tauri_plugin_updater::UpdaterExt;
    let update = app
        .updater()
        .map_err(|e| CommandError::new(e.to_string()))?
        .check()
        .await
        .map_err(|e| CommandError::new(e.to_string()))?
        .ok_or_else(|| CommandError::new("VertiStage is up to date"))?;
    let handle = app.clone();
    let mut received: u64 = 0;
    update
        .download_and_install(
            move |chunk, total| {
                received += chunk as u64;
                let _ = handle.emit("update://progress", (received, total));
            },
            || tracing::info!("update downloaded; installing"),
        )
        .await
        .map_err(|e| CommandError::new(e.to_string()))?;
    app.restart()
}
