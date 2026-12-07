//! VertiStage desktop studio — the Tauri v2 shell.
//!
//! The shell owns windows, IPC, OS integration (tray, notifications, wake lock, updater) and
//! delegates every frame-level decision to `vertistage-core` and `vertistage-outputs`.

mod commands;
mod error;
mod notify;
mod preview;
mod state;
mod tray;
mod uninstall;

use std::process::ExitCode;
use std::sync::atomic::Ordering;
use std::time::Duration;

use tauri::{AppHandle, Manager, RunEvent, Runtime, WindowEvent};
use tracing_subscriber::EnvFilter;
use vertistage_core::build_info::VERSION_LINE;
use vertistage_core::paths::AppPaths;

use crate::commands::{batch, live, media, system};
use crate::notify::notify;
use crate::state::{AppState, lock};

/// Label of the main studio window; must match `app.windows[].label` in `tauri.conf.json`.
pub const MAIN_WINDOW: &str = "main";

/// Environment variable holding a `tracing` filter, e.g. `VERTISTAGE_LOG=debug`.
pub const LOG_ENV: &str = "VERTISTAGE_LOG";

/// Starts the studio and blocks until it quits.
pub fn run() -> ExitCode {
    init_tracing();
    tracing::info!(version = VERSION_LINE, "starting VertiStage");
    let Some(paths) = AppPaths::discover() else {
        tracing::error!("cannot determine the user data directory");
        return ExitCode::FAILURE;
    };
    if let Err(err) = paths.ensure() {
        tracing::error!(error = %err, "cannot create the data directories");
        return ExitCode::FAILURE;
    }

    let app = tauri::Builder::default()
        // Registered first: a second launch focuses the running studio instead of opening a
        // competing instance that would fight over cameras and output sinks.
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            tracing::info!(args = argv.len(), "second launch detected; focusing the studio");
            focus_main_window(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .manage(AppState::new(paths))
        .setup(|app| {
            // Release builds inject the updater key and endpoint through `tauri build --config`.
            if app.config().plugins.0.contains_key("updater") {
                app.handle().plugin(tauri_plugin_updater::Builder::new().build())?;
                system::UPDATER_ENABLED.store(true, Ordering::Relaxed);
            }
            tray::build(app.handle())?;
            // The window starts hidden and the UI shows it once its first real frame is drawn
            // (`ui_ready`), so the placeholder layout never flashes. Show it anyway if the UI
            // never reports in.
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(4));
                show_main_window(&handle);
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let app = window.app_handle();
                let state = app.state::<AppState>();
                if lock(&state.settings).close_to_tray && state.is_busy() {
                    api.prevent_close();
                    let _ = window.hide();
                    notify(app, "tray", "VertiStage is still running", "Live output or the batch queue keeps going from the menu bar.", Duration::from_secs(600));
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            ui_ready,
            system::get_app_info,
            system::get_status,
            system::get_settings,
            system::save_settings,
            system::list_devices,
            system::read_manual,
            system::read_licenses,
            system::install_resolver,
            system::import_model,
            system::model_catalog,
            system::download_model,
            system::reveal_path,
            system::open_link,
            system::check_updates,
            system::install_update,
            uninstall::uninstall_plan,
            uninstall::uninstall,
            live::subscribe_preview,
            live::get_profile,
            live::set_profile,
            live::list_presets,
            live::apply_preset,
            live::apply_zone_preset,
            live::load_profile_file,
            live::save_profile_file,
            live::lock_command,
            live::start_live,
            live::set_outputs,
            live::stop_live,
            live::live_info,
            live::obs_add_source,
            media::probe_input,
            media::grab_frame,
            media::start_export,
            media::cancel_export,
            media::session_secrets,
            media::set_session_secrets,
            batch::batch_snapshot,
            batch::batch_state,
            batch::batch_add,
            batch::batch_add_list,
            batch::batch_remove,
            batch::batch_move,
            batch::batch_update_settings,
            batch::batch_set_output_dir,
            batch::batch_use_current_profile,
            batch::batch_start,
            batch::batch_pause,
            batch::batch_resume,
            batch::batch_cancel_item,
            batch::batch_retry_failed,
            batch::batch_resume_interrupted,
        ])
        .build(tauri::generate_context!());

    match app {
        Ok(app) => {
            app.run(|handle, event| {
                if let RunEvent::Exit = event {
                    shutdown(handle);
                }
            });
            ExitCode::SUCCESS
        }
        Err(err) => {
            tracing::error!(error = %err, "VertiStage failed to start");
            ExitCode::FAILURE
        }
    }
}

/// Stops live output and exports, leaves the batch queue resumable and cleans the media cache.
fn shutdown<R: Runtime>(app: &AppHandle<R>) {
    let state = app.state::<AppState>();
    if state.uninstalling.load(Ordering::SeqCst) {
        // The uninstaller already stopped everything and deleted the data folders.
        return;
    }
    live::stop_session(app);
    if let Some(job) = lock(&state.export).take() {
        job.cancel.store(true, Ordering::Relaxed);
        let _ = job.handle.join();
    }
    let batch = lock(&state.batch).clone();
    let unfinished = batch.as_ref().is_some_and(|engine| {
        if engine.is_running() {
            engine.stop();
        }
        engine
            .snapshot()
            .items
            .iter()
            .any(|item| !item.state.is_finished())
    });
    // Cached downloads are only kept while unfinished batch items may still need them.
    if !unfinished && let Ok(cache) = state.cache() {
        let _ = cache.purge();
    }
}

/// Called by the UI once its first real layout is painted.
#[tauri::command]
fn ui_ready<R: Runtime>(app: AppHandle<R>) {
    show_main_window(&app);
}

/// Shows the main window if it is still hidden (startup only; never steals focus later).
fn show_main_window<R: Runtime>(app: &AppHandle<R>) {
    let Some(window) = app.get_webview_window(MAIN_WINDOW) else {
        return;
    };
    if window.is_visible().unwrap_or(true) {
        return;
    }
    if let Err(err) = window.show().and_then(|()| window.set_focus()) {
        tracing::warn!(error = %err, "failed to show the main window");
    }
}

fn focus_main_window<R: Runtime>(app: &AppHandle<R>) {
    let Some(window) = app.get_webview_window(MAIN_WINDOW) else {
        tracing::warn!("main window not found; nothing to focus");
        return;
    };
    let focused = window
        .unminimize()
        .and_then(|()| window.show())
        .and_then(|()| window.set_focus());
    if let Err(err) = focused {
        tracing::warn!(error = %err, "failed to focus the main window");
    }
}

fn init_tracing() {
    let filter = EnvFilter::try_from_env(LOG_ENV).unwrap_or_else(|_| EnvFilter::new("info"));
    // A global subscriber may already be installed (embedding, tests); keeping it is correct.
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}
