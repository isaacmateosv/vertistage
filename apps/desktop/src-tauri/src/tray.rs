//! System tray / macOS menu bar: live and batch status, quick controls, always reachable when
//! the window is hidden.

use std::thread;
use std::time::Duration;

use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, Runtime, Wry};
use vertistage_core::batch::ItemState;
use vertistage_core::live::LiveCommand;
use vertistage_core::subject::LockCommand;

use crate::MAIN_WINDOW;
use crate::state::{AppState, lock};

const TRAY_ID: &str = "vertistage";

struct TrayItems {
    status: MenuItem<Wry>,
    pause: MenuItem<Wry>,
    output: MenuItem<Wry>,
}

pub fn build(app: &AppHandle) -> tauri::Result<()> {
    let status = MenuItem::with_id(app, "status", "○ Idle", false, None::<&str>)?;
    let show = MenuItem::with_id(app, "show", "Show / Hide Studio Window", true, None::<&str>)?;
    let pause = MenuItem::with_id(app, "pause", "Pause Batch Queue", false, None::<&str>)?;
    let recenter = MenuItem::with_id(app, "recenter", "Recenter Frame", true, None::<&str>)?;
    let output = MenuItem::with_id(app, "output", "Stop Live Output", false, None::<&str>)?;
    let manual = MenuItem::with_id(app, "manual", "Open User Manual", true, None::<&str>)?;
    let updates = MenuItem::with_id(app, "updates", "Check for Updates…", true, None::<&str>)?;
    let uninstall = MenuItem::with_id(
        app,
        "uninstall",
        "Uninstall VertiStage…",
        true,
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(app, "quit", "Quit VertiStage", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &status,
            &PredefinedMenuItem::separator(app)?,
            &show,
            &pause,
            &recenter,
            &output,
            &PredefinedMenuItem::separator(app)?,
            &manual,
            &updates,
            &uninstall,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;
    let (icon_bytes, template): (&[u8], bool) = if cfg!(target_os = "macos") {
        (include_bytes!("../icons/tray/36x36.png"), true)
    } else {
        (include_bytes!("../icons/32x32.png"), false)
    };
    TrayIconBuilder::with_id(TRAY_ID)
        .icon(Image::from_bytes(icon_bytes)?)
        .icon_as_template(template)
        .tooltip("VertiStage")
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| on_menu(app, event.id().as_ref()))
        .build(app)?;
    app.manage(TrayItems {
        status,
        pause,
        output,
    });
    let handle = app.clone();
    thread::Builder::new()
        .name(String::from("vertistage-tray"))
        .spawn(move || refresh_loop(&handle))?;
    Ok(())
}

fn on_menu<R: Runtime>(app: &AppHandle<R>, id: &str) {
    let state = app.state::<AppState>();
    match id {
        "show" => {
            if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
                let visible = window.is_visible().unwrap_or(false);
                let _ = if visible {
                    window.hide()
                } else {
                    window.show().and_then(|()| window.set_focus())
                };
            }
        }
        "pause" => {
            if let Ok(engine) = state.batch() {
                if engine.is_paused() {
                    engine.resume()
                } else {
                    engine.pause()
                }
            }
        }
        "recenter" => {
            if let Some(session) = lock(&state.live).as_ref() {
                session
                    .pipeline
                    .send(LiveCommand::Lock(LockCommand::Recenter));
            }
        }
        "output" => {
            crate::commands::live::stop_session(app);
        }
        "manual" => {
            if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
                let _ = window.show().and_then(|()| window.set_focus());
            }
            let _ = app.emit("app://open-manual", ());
        }
        "updates" => {
            let _ = app.emit("app://check-updates", ());
        }
        "uninstall" => {
            if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
                let _ = window.show().and_then(|()| window.set_focus());
            }
            let _ = app.emit("app://open-uninstall", ());
        }
        "quit" => app.exit(0),
        _ => {}
    }
}

/// Status line for the tray, e.g. `● Live → Syphon (60 FPS)` or `● Batch: 2/5 (64%) • ETA 3m`.
fn status_line(state: &AppState) -> (String, bool, Option<bool>) {
    if let Some(session) = lock(&state.live).as_ref() {
        let outputs: Vec<String> = session
            .outputs
            .iter()
            .map(|o| o.kind().display_name().to_owned())
            .collect();
        let fps = session.pipeline.telemetry().output_fps;
        let target = if outputs.is_empty() {
            String::from("preview")
        } else {
            outputs.join(", ")
        };
        return (format!("● Live → {target} ({fps:.0} FPS)"), true, None);
    }
    if let Some(engine) = lock(&state.batch).as_ref().filter(|b| b.is_running()) {
        let doc = engine.snapshot();
        let total = doc.items.len();
        let done = doc.items.iter().filter(|i| i.state.is_finished()).count();
        let active = doc.items.iter().find_map(|i| match &i.state {
            ItemState::Processing {
                progress_pct,
                eta_sec,
                ..
            } => Some((*progress_pct, *eta_sec)),
            _ => None,
        });
        let detail = active.map_or_else(String::new, |(pct, eta)| {
            let eta = eta.map_or_else(String::new, |s| format!(" • ETA {}m", (s / 60.0).ceil()));
            format!(" ({pct:.0}%){eta}")
        });
        let paused = if engine.is_paused() {
            " — paused"
        } else {
            ""
        };
        return (
            format!("● Batch: {done}/{total}{detail}{paused}"),
            false,
            Some(engine.is_paused()),
        );
    }
    (String::from("○ Idle"), false, None)
}

fn refresh_loop(app: &AppHandle) {
    loop {
        thread::sleep(Duration::from_secs(1));
        let state = app.state::<AppState>();
        let items = app.state::<TrayItems>();
        let (line, live, batch_paused) = status_line(&state);
        let _ = items.status.set_text(&line);
        let _ = items.output.set_enabled(live);
        let _ = items.pause.set_enabled(batch_paused.is_some());
        let _ = items.pause.set_text(if batch_paused == Some(true) {
            "Resume Batch Queue"
        } else {
            "Pause Batch Queue"
        });
        if let Some(tray) = app.tray_by_id(TRAY_ID) {
            let _ = tray.set_tooltip(Some(format!("VertiStage — {line}")));
        }
    }
}
