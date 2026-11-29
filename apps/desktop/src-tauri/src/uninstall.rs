//! In-app uninstall: removes everything VertiStage put on this computer — settings, profiles,
//! models, the managed yt-dlp, caches, logs, web-view storage, preferences, privacy permissions
//! and the application itself — then quits.
//!
//! Only VertiStage's own locations are touched: directories named after the bundle identifier or
//! carrying the `.vertistage` marker, never the home folder or anything above it. Exported videos
//! are user content and are removed only on explicit request.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, Runtime, State};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
use vertistage_core::paths::{APP_IDENTIFIER, AppPaths};
use vertistage_outputs::SinkConfig;
use vertistage_outputs::obs::{ObsClient, ObsConfig};

use crate::commands::live;
use crate::error::{CommandError, CommandResult};
use crate::state::{AppState, lock};

/// How the application itself is removed.
#[allow(
    dead_code,
    reason = "each platform constructs only its own variants (bundle, AppImage, uninstaller…)"
)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AppRemoval {
    /// macOS: the `.app` bundle is deleted.
    Bundle { path: PathBuf },
    /// Linux AppImage: the image file is deleted.
    AppImage { path: PathBuf },
    /// Windows: the installer's own uninstaller removes the program files, shortcuts and
    /// registry entries after VertiStage quits.
    Uninstaller { path: PathBuf },
    /// Linux package: `apt-get remove` runs through pkexec (asks for the administrator password).
    Package { name: String },
    /// Installed in a way VertiStage cannot undo itself; the hint tells the user how.
    Manual { hint: String },
    /// A development build: only the data is removed.
    Development,
}

/// One location that will be deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanItem {
    pub label: String,
    pub path: PathBuf,
}

/// What `uninstall` would remove (shown before the user confirms).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UninstallPlan {
    pub items: Vec<PlanItem>,
    /// `Videos/VertiStage`, offered separately because it holds the user's own videos.
    pub exports_dir: Option<PathBuf>,
    pub app: AppRemoval,
    /// An output OBS can read is configured (offer to remove the OBS source).
    pub obs_configured: bool,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UninstallOptions {
    pub delete_exports: bool,
    pub remove_obs_source: bool,
}

/// Whether `path` may be deleted: absolute, not the home folder or one of its ancestors, and
/// VertiStage's own (named after the bundle identifier or carrying the `.vertistage` marker).
fn deletable(path: &Path, home: Option<&Path>) -> bool {
    if !path.is_absolute() || path.components().count() < 3 {
        return false;
    }
    if home.is_some_and(|home| home.starts_with(path)) {
        return false;
    }
    let named = path
        .file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with(APP_IDENTIFIER));
    named || AppPaths::is_marked(path)
}

fn home_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf())
}

/// Collects every existing VertiStage location on this computer.
fn collect_items<R: Runtime>(app: &AppHandle<R>, state: &AppState) -> Vec<PlanItem> {
    let home = home_dir();
    let mut items: Vec<PlanItem> = Vec::new();
    let mut add = |label: &str, path: PathBuf| {
        if path.symlink_metadata().is_ok()
            && deletable(&path, home.as_deref())
            && !items.iter().any(|i| i.path == path)
        {
            items.push(PlanItem {
                label: label.to_owned(),
                path,
            });
        }
    };
    add(
        "Settings, profiles, models and the online link resolver",
        state.paths.data.clone(),
    );
    add("Caches and temporary downloads", state.paths.cache.clone());
    let resolver = app.path();
    for (label, dir) in [
        ("App data", resolver.app_data_dir()),
        (
            "Local app data and web view storage",
            resolver.app_local_data_dir(),
        ),
        ("Caches", resolver.app_cache_dir()),
        ("Configuration", resolver.app_config_dir()),
        ("Logs", resolver.app_log_dir()),
    ] {
        if let Ok(dir) = dir {
            add(label, dir);
        }
    }
    if cfg!(target_os = "macos")
        && let Some(home) = &home
    {
        let library = home.join("Library");
        add(
            "Web view storage",
            library.join("WebKit").join(APP_IDENTIFIER),
        );
        add(
            "Network cache",
            library.join("HTTPStorages").join(APP_IDENTIFIER),
        );
        add(
            "Network cookies",
            library
                .join("HTTPStorages")
                .join(format!("{APP_IDENTIFIER}.binarycookies")),
        );
        add(
            "Saved window state",
            library
                .join("Saved Application State")
                .join(format!("{APP_IDENTIFIER}.savedState")),
        );
        add(
            "Preferences",
            library
                .join("Preferences")
                .join(format!("{APP_IDENTIFIER}.plist")),
        );
    }
    items
}

/// The installation of the running executable.
fn app_removal() -> AppRemoval {
    let Ok(exe) = std::env::current_exe() else {
        return AppRemoval::Development;
    };
    let exe = exe.canonicalize().unwrap_or(exe);
    let development = exe.ancestors().any(|dir| {
        dir.file_name().is_some_and(|n| n == "target")
            && dir.parent().is_some_and(|p| p.join("Cargo.toml").is_file())
    });
    if development {
        return AppRemoval::Development;
    }
    platform_removal(&exe)
}

#[cfg(target_os = "macos")]
fn platform_removal(exe: &Path) -> AppRemoval {
    let bundle = exe
        .ancestors()
        .find(|dir| dir.extension().is_some_and(|e| e == "app"));
    match bundle {
        Some(bundle) if bundle_is_ours(bundle) => AppRemoval::Bundle {
            path: bundle.to_path_buf(),
        },
        _ => AppRemoval::Manual {
            hint: String::from("Drag VertiStage to the Trash to finish."),
        },
    }
}

/// The bundle's `Info.plist` (XML or binary) names VertiStage's identifier.
#[cfg(target_os = "macos")]
fn bundle_is_ours(bundle: &Path) -> bool {
    std::fs::read(bundle.join("Contents/Info.plist")).is_ok_and(|plist| {
        plist
            .windows(APP_IDENTIFIER.len())
            .any(|w| w == APP_IDENTIFIER.as_bytes())
    })
}

#[cfg(target_os = "windows")]
fn platform_removal(exe: &Path) -> AppRemoval {
    match exe.parent().map(|dir| dir.join("uninstall.exe")) {
        Some(uninstaller) if uninstaller.is_file() => AppRemoval::Uninstaller { path: uninstaller },
        _ => AppRemoval::Manual {
            hint: String::from(
                "Open Settings → Apps → Installed apps and uninstall VertiStage to finish.",
            ),
        },
    }
}

#[cfg(target_os = "linux")]
fn platform_removal(exe: &Path) -> AppRemoval {
    if let Some(image) = std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
    {
        return AppRemoval::AppImage { path: image };
    }
    if exe.starts_with("/usr")
        && let Some(name) = owning_package(exe)
    {
        return AppRemoval::Package { name };
    }
    AppRemoval::Manual {
        hint: format!("Delete {} to finish.", exe.display()),
    }
}

/// The Debian package that installed `exe` (`dpkg-query -S`).
#[cfg(target_os = "linux")]
fn owning_package(exe: &Path) -> Option<String> {
    let output = Command::new("dpkg-query")
        .arg("-S")
        .arg(exe)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let name = text.split(':').next()?.trim();
    let valid = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '+' | '-'));
    (output.status.success() && valid).then(|| name.to_owned())
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn platform_removal(exe: &Path) -> AppRemoval {
    AppRemoval::Manual {
        hint: format!("Delete {} to finish.", exe.display()),
    }
}

fn build_plan<R: Runtime>(app: &AppHandle<R>, state: &AppState) -> UninstallPlan {
    let exports = state.videos_dir();
    let exports_dir = (exports.is_dir() && exports.file_name().is_some_and(|n| n == "VertiStage"))
        .then_some(exports);
    UninstallPlan {
        items: collect_items(app, state),
        exports_dir,
        app: app_removal(),
        obs_configured: lock(&state.settings)
            .outputs
            .iter()
            .any(|o| SinkConfig::obs_source(o).is_some()),
    }
}

/// Everything `uninstall` would remove, for the confirmation dialog.
#[tauri::command]
pub fn uninstall_plan<R: Runtime>(app: AppHandle<R>, state: State<'_, AppState>) -> UninstallPlan {
    build_plan(&app, &state)
}

/// Removes VertiStage and quits. Runs on its own thread so the UI can show progress until its
/// window closes.
#[tauri::command]
pub fn uninstall<R: Runtime>(app: AppHandle<R>, options: UninstallOptions) -> CommandResult<()> {
    let state = app.state::<AppState>();
    if state.uninstalling.swap(true, Ordering::SeqCst) {
        return Err(CommandError::new("VertiStage is already being uninstalled"));
    }
    let plan = build_plan(&app, &state);
    let handle = app.clone();
    std::thread::Builder::new()
        .name(String::from("vertistage-uninstall"))
        .spawn(move || run(&handle, &plan, options))?;
    Ok(())
}

fn run<R: Runtime>(app: &AppHandle<R>, plan: &UninstallPlan, options: UninstallOptions) {
    let state = app.state::<AppState>();
    tracing::info!(items = plan.items.len(), "uninstalling VertiStage");

    // Stop everything that writes files.
    live::stop_session(app);
    if let Some(job) = lock(&state.export).take() {
        job.cancel.store(true, Ordering::Relaxed);
        let _ = job.handle.join();
    }
    let batch = lock(&state.batch).take();
    if let Some(engine) = batch {
        engine.stop();
    }

    let mut notes: Vec<String> = Vec::new();
    if options.remove_obs_source {
        match remove_obs_source(&state) {
            Ok(true) => notes.push(String::from("The VertiStage source was removed from OBS.")),
            Ok(false) => {}
            Err(err) => notes.push(format!(
                "OBS was not reachable, so its VertiStage source was kept ({err})."
            )),
        }
    }

    // Close the window so the web view releases its storage before it is deleted.
    std::thread::sleep(Duration::from_millis(400));
    for window in app.webview_windows().into_values() {
        let _ = window.destroy();
    }
    std::thread::sleep(Duration::from_millis(1500));

    #[cfg(target_os = "macos")]
    reset_macos_preferences();

    let mut failed: Vec<PathBuf> = Vec::new();
    if options.delete_exports
        && let Some(dir) = &plan.exports_dir
    {
        remove_path(dir, &mut failed);
    }
    for item in &plan.items {
        remove_path(&item.path, &mut failed);
    }

    let mut after_quit: Option<Command> = None;
    let app_note = match &plan.app {
        AppRemoval::Bundle { path } | AppRemoval::AppImage { path } => {
            remove_path(path, &mut failed);
            String::from("The VertiStage app was deleted.")
        }
        AppRemoval::Uninstaller { path } => {
            let mut command = Command::new(path);
            command.arg("/S");
            after_quit = Some(command);
            String::from("Windows removes the program files as soon as you click OK.")
        }
        AppRemoval::Package { name } => {
            if executable_on_path("pkexec") {
                let mut command = Command::new("pkexec");
                command.args(["apt-get", "remove", "-y"]).arg(name);
                after_quit = Some(command);
                format!("Enter your password when asked to remove the {name} package.")
            } else {
                format!("Run `sudo apt remove {name}` to remove the program files.")
            }
        }
        AppRemoval::Manual { hint } => hint.clone(),
        AppRemoval::Development => {
            String::from("This is a development build, so its program files were left in place.")
        }
    };

    let mut message =
        String::from("VertiStage's settings, profiles, models, caches and logs were removed.");
    if options.delete_exports && plan.exports_dir.is_some() {
        message.push_str(" Your exported videos in the VertiStage folder were deleted too.");
    }
    message.push_str("\n\n");
    message.push_str(&app_note);
    for note in &notes {
        message.push_str("\n\n");
        message.push_str(note);
    }
    if !failed.is_empty() {
        message.push_str("\n\nThese could not be removed; delete them by hand:\n");
        for path in &failed {
            message.push_str(&format!("• {}\n", path.display()));
        }
    }
    app.dialog()
        .message(message)
        .title("VertiStage was uninstalled")
        .kind(if failed.is_empty() {
            MessageDialogKind::Info
        } else {
            MessageDialogKind::Warning
        })
        .blocking_show();

    if let Some(mut command) = after_quit
        && let Err(err) = command.spawn()
    {
        tracing::warn!(error = %err, "could not start the final uninstall step");
    }
    app.exit(0);
}

/// Deletes a file or directory tree, retrying briefly for files another process still holds
/// (web view helpers on Windows). Symlinks are removed, never followed.
fn remove_path(path: &Path, failed: &mut Vec<PathBuf>) {
    const ATTEMPTS: u32 = 6;
    for attempt in 1..=ATTEMPTS {
        let result = match std::fs::symlink_metadata(path) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
            Err(err) => Err(err),
            Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(path),
            Ok(_) => std::fs::remove_file(path),
        };
        match result {
            Ok(()) => return,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
            Err(err) if attempt == ATTEMPTS => {
                tracing::warn!(path = %path.display(), error = %err, "could not remove");
                failed.push(path.to_path_buf());
            }
            Err(_) => std::thread::sleep(Duration::from_millis(500)),
        }
    }
}

fn remove_obs_source(state: &AppState) -> Result<bool, String> {
    let settings = lock(&state.settings).clone();
    let config = ObsConfig {
        host: settings.obs.host,
        port: settings.obs.port,
        password: lock(&state.obs_password).clone(),
    };
    let mut client =
        ObsClient::connect(&config, Duration::from_secs(3)).map_err(|e| e.to_string())?;
    client.remove_source().map_err(|e| e.to_string())
}

/// Clears VertiStage's defaults domain (so cfprefsd does not write it back) and its privacy
/// permissions (camera, microphone).
#[cfg(target_os = "macos")]
fn reset_macos_preferences() {
    let steps: [(&str, Vec<&str>); 2] = [
        ("/usr/bin/defaults", vec!["delete", APP_IDENTIFIER]),
        ("/usr/bin/tccutil", vec!["reset", "All", APP_IDENTIFIER]),
    ];
    for (tool, args) in steps {
        if let Err(err) = Command::new(tool).args(&args).output() {
            tracing::warn!(tool, error = %err, "could not reset macOS preferences");
        }
    }
}

fn executable_on_path(name: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(name).is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An absolute path on the host OS: `/Users/x` stays as is on Unix, `C:\Users\x` on Windows.
    fn absolute(path: &str) -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(format!("C:{}", path.replace('/', "\\")))
        } else {
            PathBuf::from(path)
        }
    }

    #[test]
    fn only_vertistage_locations_are_deletable() {
        let home = absolute("/Users/someone");
        let ours = home.join("Library/Application Support/com.vertistage.studio");
        assert!(deletable(&ours, Some(home.as_path())));
        assert!(deletable(
            &home.join("Library/Preferences/com.vertistage.studio.plist"),
            Some(home.as_path())
        ));
        for refused in [
            absolute("/"),
            absolute("/Users"),
            home.clone(),
            home.join("Documents"),
            home.join("Library/Application Support"),
            PathBuf::from("relative/com.vertistage.studio"),
        ] {
            assert!(
                !deletable(&refused, Some(home.as_path())),
                "{}",
                refused.display()
            );
        }
    }

    #[test]
    fn marked_custom_folders_are_deletable() {
        let root =
            std::env::temp_dir().join(format!("vertistage-uninstall-{}", std::process::id()));
        let paths = AppPaths::under(root.join("custom-home"));
        assert!(!deletable(&paths.data, None), "unmarked folders are kept");
        paths.ensure().unwrap();
        assert!(deletable(&paths.data, None));
        let mut failed = Vec::new();
        remove_path(&root, &mut failed);
        assert!(failed.is_empty() && !root.exists());
        remove_path(&root, &mut failed);
        assert!(failed.is_empty(), "missing paths are not failures");
    }
}
