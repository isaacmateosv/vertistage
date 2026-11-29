//! Live sessions: start/stop, output hot-swap, profile updates, subject-lock commands and the
//! preview channel.

use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use tauri::ipc::{Channel, Response};
use tauri::{AppHandle, Manager, Runtime, State};
use vertistage_core::color::{HsvRange, sample_hsv};
use vertistage_core::live::{
    FrameSink, LiveCommand, LiveConfig, LivePipeline, RecorderSink, ThreadedSink,
};
use vertistage_core::models::create_detector;
use vertistage_core::presets::{Preset, ZonePreset};
use vertistage_core::profile::Profile;
use vertistage_core::source::{SourceSpec, open_source};
use vertistage_core::subject::{ColorLock, DEFAULT_MIN_COLOR_RATIO, LockCommand};
use vertistage_outputs::obs::{ObsClient, ObsConfig, SourceSetup};
use vertistage_outputs::{SinkConfig, SinkContext, build_sink};

use crate::error::{CommandError, CommandResult};
use crate::notify::notify;
use crate::preview::PreviewStreamer;
use crate::state::{AppState, LiveSession, lock};

/// The UI's preview channel (shared with the preview thread).
pub static PREVIEW_CHANNEL: LazyLock<Arc<Mutex<Option<Channel<Response>>>>> =
    LazyLock::new(|| Arc::new(Mutex::new(None)));
static STREAMER: LazyLock<Mutex<Option<PreviewStreamer>>> = LazyLock::new(|| Mutex::new(None));

/// Render rate of live sessions (the OBS-facing frame pacer).
const LIVE_FPS: f64 = 60.0;

/// Registers the channel receiving `[tag][width][height][JPEG]` preview messages.
#[tauri::command]
pub fn subscribe_preview(channel: Channel<Response>) {
    *lock(&PREVIEW_CHANNEL) = Some(channel);
}

#[tauri::command]
pub fn get_profile(state: State<'_, AppState>) -> Profile {
    lock(&state.profile).clone()
}

/// Validates and stores the working profile, pushes it into a running session and autosaves it
/// as `profiles/current.vertistage.json`.
pub fn apply_profile(state: &AppState, profile: Profile) -> CommandResult<Profile> {
    let profile = profile.sanitized();
    profile.validate()?;
    *lock(&state.profile) = profile.clone();
    if let Some(session) = lock(&state.live).as_ref() {
        session
            .pipeline
            .send(LiveCommand::UpdateProfile(Box::new(profile.clone())));
    }
    let autosave = state.paths.profiles().join("current.vertistage.json");
    profile.save(&autosave)?;
    let changed = {
        let mut settings = lock(&state.settings);
        let changed = settings.last_profile.as_ref() != Some(&autosave);
        settings.last_profile = Some(autosave);
        changed
    };
    if changed {
        state.save_settings()?;
    }
    Ok(profile)
}

/// Replaces the working profile; a running live session picks it up immediately.
#[tauri::command]
pub fn set_profile(state: State<'_, AppState>, profile: Profile) -> CommandResult<Profile> {
    apply_profile(&state, profile)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetInfo {
    id: Preset,
    label: &'static str,
    description: &'static str,
}

#[tauri::command]
pub fn list_presets() -> Vec<PresetInfo> {
    Preset::ALL
        .into_iter()
        .map(|p| PresetInfo {
            id: p,
            label: p.label(),
            description: p.description(),
        })
        .collect()
}

/// Applies a tracking preset to the working profile (Red Zone and outputs untouched).
#[tauri::command]
pub fn apply_preset(state: State<'_, AppState>, preset: Preset) -> CommandResult<Profile> {
    let mut profile = lock(&state.profile).clone();
    preset.apply(&mut profile);
    apply_profile(&state, profile)
}

#[tauri::command]
pub fn apply_zone_preset(state: State<'_, AppState>, preset: ZonePreset) -> CommandResult<Profile> {
    let mut profile = lock(&state.profile).clone();
    profile.red_zone = preset.zone();
    apply_profile(&state, profile)
}

#[tauri::command]
pub fn load_profile_file(state: State<'_, AppState>, path: PathBuf) -> CommandResult<Profile> {
    let profile = Profile::load(&path)?;
    apply_profile(&state, profile)
}

#[tauri::command]
pub fn save_profile_file(state: State<'_, AppState>, path: PathBuf) -> CommandResult<()> {
    lock(&state.profile).save(&path)?;
    Ok(())
}

/// Sends a subject-lock command and returns the (possibly updated) working profile.
///
/// Locks that must survive a restart, an export or a batch run are stored in the profile:
/// the home anchor and the outfit colour. Those also work on a still frame (files and online
/// videos before export); clicking a person or a track id needs a running session.
#[tauri::command]
pub fn lock_command(state: State<'_, AppState>, command: LockCommand) -> CommandResult<Profile> {
    let pipeline = lock(&state.live)
        .as_ref()
        .map(|session| Arc::clone(&session.pipeline));
    let mut profile = lock(&state.profile).clone();
    let persist = match &command {
        LockCommand::SetHome { point } => {
            profile.subject.fallback.home = *point;
            true
        }
        LockCommand::PickColorAt { point } => {
            let frame = pipeline
                .as_ref()
                .and_then(|p| p.latest_source())
                .or_else(|| lock(&state.still).clone())
                .ok_or_else(|| CommandError::new("load a frame first"))?;
            let p = point.to_pixels(frame.size());
            let sample = sample_hsv(&frame, p.x as u32, p.y as u32, 3)
                .ok_or_else(|| CommandError::new("that point is outside the video"))?;
            profile.subject.color_lock = Some(ColorLock {
                range: HsvRange::from_sample(sample),
                min_ratio: DEFAULT_MIN_COLOR_RATIO,
            });
            true
        }
        LockCommand::LockColor { lock } => {
            profile.subject.color_lock = Some(ColorLock {
                range: lock.range.sanitized(),
                ..*lock
            });
            true
        }
        LockCommand::Auto | LockCommand::Recenter => {
            let had_lock = profile.subject.color_lock.take().is_some();
            if pipeline.is_none() && !had_lock {
                return Ok(profile);
            }
            had_lock
        }
        LockCommand::LockAt { .. } | LockCommand::LockTrack { .. } => {
            if pipeline.is_none() {
                return Err(CommandError::new(
                    "start the preview first, then click the person to follow",
                ));
            }
            false
        }
    };
    let profile = if persist {
        apply_profile(&state, profile)?
    } else {
        profile
    };
    if let Some(pipeline) = pipeline {
        pipeline.send(LiveCommand::Lock(command));
    }
    Ok(profile)
}

/// Sinks for a session plus the recording they write, if any.
struct BuiltSinks {
    sinks: Vec<Box<dyn FrameSink>>,
    recording: Option<PathBuf>,
}

/// Builds the sinks for `outputs` (plus a recorder) from the current profile.
fn build_sinks(
    state: &AppState,
    outputs: &[SinkConfig],
    record: bool,
) -> CommandResult<BuiltSinks> {
    let mut sinks: Vec<Box<dyn FrameSink>> = Vec::new();
    if outputs.is_empty() && !record {
        return Ok(BuiltSinks {
            sinks,
            recording: None,
        });
    }
    let tools = state.tools()?;
    let profile = lock(&state.profile).clone();
    let encoder = tools.choose_encoder(profile.output.encoder);
    let ctx = SinkContext {
        tools: Some(tools.clone()),
        fps: LIVE_FPS,
        encoder,
        bitrate_kbps: profile.output.bitrate_kbps,
    };
    for config in outputs {
        sinks.push(build_sink(config, &ctx)?);
    }
    let recording = if record {
        let path = state.recording_path()?;
        sinks.push(Box::new(ThreadedSink::new(Box::new(RecorderSink::new(
            tools,
            path.clone(),
            LIVE_FPS,
            encoder,
            profile.output.bitrate_kbps,
        )))));
        Some(path)
    } else {
        None
    };
    Ok(BuiltSinks { sinks, recording })
}

fn output_names(outputs: &[SinkConfig], recording: Option<&PathBuf>) -> Vec<&'static str> {
    let mut names: Vec<&'static str> = outputs.iter().map(|o| o.kind().display_name()).collect();
    if recording.is_some() {
        names.push("Recording");
    }
    names
}

/// Starts (or restarts) a live session. With no outputs it is a preview: the canvas, tracking
/// and the vertical preview run, and outputs can be attached later with `set_outputs`.
#[tauri::command]
pub async fn start_live<R: Runtime>(
    app: AppHandle<R>,
    source: SourceSpec,
    outputs: Vec<SinkConfig>,
    record: bool,
) -> CommandResult<()> {
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || start_blocking(&handle, &source, outputs, record))
        .await
        .map_err(|e| CommandError::new(e.to_string()))?
}

fn start_blocking<R: Runtime>(
    app: &AppHandle<R>,
    source: &SourceSpec,
    outputs: Vec<SinkConfig>,
    record: bool,
) -> CommandResult<()> {
    stop_session(app);
    let state = app.state::<AppState>();
    let tools = state.tools()?;
    let ytdlp = state.ytdlp(Some(&tools));
    let opener = open_source(source, &tools, ytdlp.as_ref())?;
    let profile = lock(&state.profile).clone();
    let detector = create_detector(&profile.detector, &state.models()?)?;
    let BuiltSinks { sinks, recording } = build_sinks(&state, &outputs, record)?;
    let keep_awake = lock(&state.settings).keep_awake;
    let pipeline = Arc::new(LivePipeline::start(
        opener,
        detector,
        profile,
        sinks,
        LiveConfig {
            output_fps: LIVE_FPS,
            keep_awake,
            ..LiveConfig::default()
        },
    ));
    *lock(&STREAMER) = Some(PreviewStreamer::start(
        app.clone(),
        Arc::clone(&pipeline),
        Arc::clone(&PREVIEW_CHANNEL),
    ));
    let names = output_names(&outputs, recording.as_ref());
    *lock(&state.live) = Some(LiveSession {
        pipeline,
        source: source.clone(),
        outputs,
        recording,
    });
    if !names.is_empty() {
        notify(
            app,
            "output-started",
            "Live output started",
            &names.join(", "),
            Duration::from_secs(5),
        );
    }
    Ok(())
}

/// Attaches, changes or detaches the outputs of the running session without reopening the
/// source (cameras keep streaming, the tracker keeps its lock).
#[tauri::command]
pub async fn set_outputs<R: Runtime>(
    app: AppHandle<R>,
    outputs: Vec<SinkConfig>,
    record: bool,
) -> CommandResult<LiveInfo> {
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || -> CommandResult<LiveInfo> {
        let state = handle.state::<AppState>();
        let pipeline = lock(&state.live)
            .as_ref()
            .map(|s| Arc::clone(&s.pipeline))
            .ok_or_else(|| CommandError::new("start the preview first"))?;
        let previous = lock(&state.live)
            .as_ref()
            .map(|s| (s.outputs.clone(), s.recording.clone()));
        let BuiltSinks { sinks, recording } = build_sinks(&state, &outputs, record)?;
        // Blocks until the replaced sinks are closed, so a finished recording is complete.
        pipeline.replace_sinks(sinks);
        let names = output_names(&outputs, recording.as_ref());
        if let Some(session) = lock(&state.live).as_mut() {
            session.outputs = outputs;
            session.recording = recording;
        }
        match (&previous, names.is_empty()) {
            (_, false) => notify(
                &handle,
                "output-started",
                "Live output started",
                &names.join(", "),
                Duration::from_secs(5),
            ),
            (Some((old_outputs, old_recording)), true)
                if !old_outputs.is_empty() || old_recording.is_some() =>
            {
                notify_stopped(&handle, old_recording.as_ref());
            }
            _ => {}
        }
        Ok(live_info_of(&state))
    })
    .await
    .map_err(|e| CommandError::new(e.to_string()))?
}

fn notify_stopped<R: Runtime>(app: &AppHandle<R>, recording: Option<&PathBuf>) {
    let body = recording.map_or_else(
        || String::from("Outputs closed; the preview keeps running."),
        |p| format!("Recording saved to {}", p.display()),
    );
    notify(
        app,
        "output-stopped",
        "Live output stopped",
        &body,
        Duration::from_secs(5),
    );
}

/// Stops the live session, if any (also used by the tray and on exit).
pub fn stop_session<R: Runtime>(app: &AppHandle<R>) {
    if let Some(streamer) = lock(&STREAMER).take() {
        streamer.stop();
    }
    let state = app.state::<AppState>();
    let session = lock(&state.live).take();
    if let Some(session) = session {
        let had_outputs = !session.outputs.is_empty() || session.recording.is_some();
        let recording = session.recording.clone();
        drop(session);
        if had_outputs {
            notify_stopped(app, recording.as_ref());
        }
    }
}

#[tauri::command]
pub async fn stop_live<R: Runtime>(app: AppHandle<R>) -> CommandResult<()> {
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || stop_session(&handle))
        .await
        .map_err(|e| CommandError::new(e.to_string()))
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveInfo {
    running: bool,
    source: Option<SourceSpec>,
    outputs: Vec<SinkConfig>,
    recording: Option<PathBuf>,
}

fn live_info_of(state: &AppState) -> LiveInfo {
    match lock(&state.live).as_ref() {
        Some(s) => LiveInfo {
            running: true,
            source: Some(s.source.clone()),
            outputs: s.outputs.clone(),
            recording: s.recording.clone(),
        },
        None => LiveInfo {
            running: false,
            source: None,
            outputs: Vec::new(),
            recording: None,
        },
    }
}

#[tauri::command]
pub fn live_info(state: State<'_, AppState>) -> LiveInfo {
    live_info_of(&state)
}

/// Connects to OBS and adds the VertiStage source matching the first OBS-readable output.
#[tauri::command]
pub async fn obs_add_source(
    state: State<'_, AppState>,
    password: Option<String>,
) -> CommandResult<SourceSetup> {
    if let Some(password) = password.filter(|p| !p.is_empty()) {
        *lock(&state.obs_password) = Some(password);
    }
    let settings = lock(&state.settings).clone();
    let source = settings
        .outputs
        .iter()
        .find_map(SinkConfig::obs_source)
        .ok_or_else(|| {
            CommandError::new(
                "enable an output OBS can read first (Syphon, Spout2, v4l2loopback, OBS plugin \
                 or SRT)",
            )
        })?;
    let config = ObsConfig {
        host: settings.obs.host.clone(),
        port: settings.obs.port,
        password: lock(&state.obs_password).clone(),
    };
    tauri::async_runtime::spawn_blocking(move || -> CommandResult<SourceSetup> {
        let mut client = ObsClient::connect(&config, Duration::from_secs(5))?;
        Ok(client.add_source(&source)?)
    })
    .await
    .map_err(|e| CommandError::new(e.to_string()))?
}
