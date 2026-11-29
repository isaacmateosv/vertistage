//! Batch queue commands and the event bridge to the UI (`batch://event`).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager, Runtime, State};
use vertistage_core::batch::{
    BatchEngine, BatchEvent, BatchItem, BatchSettings, BatchSource, ProfileRef, QueueDocument,
    parse_url_list,
};
use vertistage_core::media::ClipRange;

use crate::error::{CommandError, CommandResult};
use crate::notify::notify;
use crate::state::{AppState, lock};

static FORWARDER: AtomicBool = AtomicBool::new(false);

/// The engine, with its events forwarded to the UI (started once).
fn engine<R: Runtime>(app: &AppHandle<R>) -> CommandResult<Arc<BatchEngine>> {
    let state = app.state::<AppState>();
    let engine = state.batch()?;
    if !FORWARDER.swap(true, Ordering::SeqCst) {
        let events = engine.subscribe();
        let handle = app.clone();
        std::thread::Builder::new()
            .name(String::from("vertistage-batch-events"))
            .spawn(move || {
                for event in events {
                    if let BatchEvent::Finished { report } = &event {
                        notify(
                            &handle,
                            "batch-done",
                            "Batch queue finished",
                            &report.headline(),
                            Duration::from_secs(1),
                        );
                    }
                    let _ = handle.emit("batch://event", &event);
                }
            })?;
    }
    Ok(engine)
}

#[tauri::command]
pub fn batch_snapshot<R: Runtime>(app: AppHandle<R>) -> CommandResult<QueueDocument> {
    Ok(engine(&app)?.snapshot())
}

/// Adds files or URLs (each optionally trimmed to `clip`).
#[tauri::command]
pub fn batch_add<R: Runtime>(
    app: AppHandle<R>,
    inputs: Vec<String>,
    clip: Option<ClipRange>,
) -> CommandResult<QueueDocument> {
    let items = inputs
        .iter()
        .map(|i| BatchSource::parse(i).map(|s| BatchItem::new(s, clip)))
        .collect::<Result<Vec<_>, _>>()?;
    let engine = engine(&app)?;
    engine.add_items(items)?;
    Ok(engine.snapshot())
}

/// Adds a pasted multi-line list of `URL [START [END]]` entries.
#[tauri::command]
pub fn batch_add_list<R: Runtime>(app: AppHandle<R>, text: String) -> CommandResult<QueueDocument> {
    let items = parse_url_list(&text)?;
    if items.is_empty() {
        return Err(CommandError::new("no links found"));
    }
    let engine = engine(&app)?;
    engine.add_items(items)?;
    Ok(engine.snapshot())
}

#[tauri::command]
pub fn batch_remove<R: Runtime>(app: AppHandle<R>, id: String) -> CommandResult<QueueDocument> {
    let engine = engine(&app)?;
    if !engine.remove_item(&id)? {
        return Err(CommandError::new("that item is running; cancel it first"));
    }
    Ok(engine.snapshot())
}

#[tauri::command]
pub fn batch_move<R: Runtime>(
    app: AppHandle<R>,
    id: String,
    index: usize,
) -> CommandResult<QueueDocument> {
    let engine = engine(&app)?;
    engine.move_item(&id, index)?;
    Ok(engine.snapshot())
}

#[tauri::command]
pub fn batch_update_settings<R: Runtime>(
    app: AppHandle<R>,
    settings: BatchSettings,
) -> CommandResult<QueueDocument> {
    let engine = engine(&app)?;
    engine.update_settings(settings)?;
    Ok(engine.snapshot())
}

#[tauri::command]
pub fn batch_set_output_dir<R: Runtime>(
    app: AppHandle<R>,
    dir: PathBuf,
) -> CommandResult<QueueDocument> {
    let engine = engine(&app)?;
    engine.set_output_dir(dir)?;
    Ok(engine.snapshot())
}

/// Uses the studio's current profile (Red Zone, lock, physics, encoder) for the whole queue.
#[tauri::command]
pub fn batch_use_current_profile<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
) -> CommandResult<QueueDocument> {
    let profile = lock(&state.profile).clone();
    let engine = engine(&app)?;
    engine.set_default_profile(Some(ProfileRef::Inline(Box::new(profile))))?;
    Ok(engine.snapshot())
}

#[tauri::command]
pub fn batch_start<R: Runtime>(app: AppHandle<R>, state: State<'_, AppState>) -> CommandResult<()> {
    let engine = engine(&app)?;
    if engine.snapshot().default_profile.is_none() {
        engine.set_default_profile(Some(ProfileRef::Inline(Box::new(
            lock(&state.profile).clone(),
        ))))?;
    }
    engine.start();
    Ok(())
}

#[tauri::command]
pub fn batch_pause<R: Runtime>(app: AppHandle<R>) -> CommandResult<()> {
    engine(&app)?.pause();
    Ok(())
}

#[tauri::command]
pub fn batch_resume<R: Runtime>(app: AppHandle<R>) -> CommandResult<()> {
    engine(&app)?.resume();
    Ok(())
}

#[tauri::command]
pub fn batch_cancel_item<R: Runtime>(app: AppHandle<R>, id: String) -> CommandResult<()> {
    Ok(engine(&app)?.cancel_item(&id)?)
}

#[tauri::command]
pub fn batch_retry_failed<R: Runtime>(app: AppHandle<R>) -> CommandResult<QueueDocument> {
    let engine = engine(&app)?;
    engine.retry_failed()?;
    Ok(engine.snapshot())
}

#[tauri::command]
pub fn batch_resume_interrupted<R: Runtime>(app: AppHandle<R>) -> CommandResult<QueueDocument> {
    let engine = engine(&app)?;
    engine.resume_interrupted()?;
    Ok(engine.snapshot())
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchState {
    running: bool,
    paused: bool,
}

/// Whether the queue is running or paused (the UI resyncs with it after a reload).
#[tauri::command]
pub fn batch_state(state: State<'_, AppState>) -> BatchState {
    lock(&state.batch).as_ref().map_or(
        BatchState {
            running: false,
            paused: false,
        },
        |engine| BatchState {
            running: engine.is_running(),
            paused: engine.is_paused(),
        },
    )
}
