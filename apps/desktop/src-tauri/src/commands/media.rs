//! Probing inputs, grabbing still frames for Red Zone setup, and single exports.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Serialize;
use tauri::ipc::Response;
use tauri::{AppHandle, Emitter, Manager, Runtime, State};
use vertistage_core::export::{ExportProgress, ExportRequest, export};
use vertistage_core::geometry::Size;
use vertistage_core::media::ffmpeg::{
    FfmpegReader, FfmpegTools, MediaInfo, MediaInput, ReaderOptions,
};
use vertistage_core::media::ytdlp::{OnlineMedia, SessionSecrets, YtDlp, format_expression};
use vertistage_core::media::{ClipRange, MediaUrl};
use vertistage_core::models::create_detector;
use vertistage_core::render::{ScaleQuality, ViewportRenderer};

use crate::error::{CommandError, CommandResult};
use crate::notify::notify;
use crate::preview::{TAG_SOURCE, encode_preview};
use crate::state::{AppState, ExportJob, lock};

#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ProbeResult {
    File {
        path: PathBuf,
        info: MediaInfo,
    },
    Online {
        url: String,
        media: OnlineMedia,
    },
    Stream {
        url: String,
        live: bool,
        info: Option<MediaInfo>,
    },
}

/// Runs blocking work (FFmpeg/yt-dlp processes) off the async runtime.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> CommandResult<T> + Send + 'static,
) -> CommandResult<T> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| CommandError::new(e.to_string()))?
}

/// Probes a file path or URL (online pages via yt-dlp: title, thumbnail, LIVE flag, qualities).
#[tauri::command]
pub async fn probe_input(state: State<'_, AppState>, input: String) -> CommandResult<ProbeResult> {
    let tools = state.tools()?;
    let ytdlp = state.ytdlp(Some(&tools));
    blocking(move || {
        let trimmed = input.trim();
        if !trimmed.contains("://") {
            let path = PathBuf::from(trimmed);
            let info = tools.probe(&MediaInput::file(&path)?)?;
            return Ok(ProbeResult::File { path, info });
        }
        let url = MediaUrl::parse(trimmed)?;
        if url.needs_resolver() {
            let ytdlp = ytdlp.ok_or_else(|| {
                CommandError::new("install the online link resolver (yt-dlp) first")
            })?;
            let media = ytdlp.probe(&url)?;
            return Ok(ProbeResult::Online {
                url: url.as_str().to_owned(),
                media,
            });
        }
        let live = url.is_live_protocol();
        let info = tools.probe(&MediaInput::Url(url.clone())).ok();
        Ok(ProbeResult::Stream {
            url: url.as_str().to_owned(),
            live,
            info,
        })
    })
    .await
}

/// Resolves user input into something FFmpeg can read (online pages → a ≤ 720p stream URL).
fn readable(input: &str, ytdlp: Option<&YtDlp>, max_height: u32) -> CommandResult<MediaInput> {
    let trimmed = input.trim();
    if !trimmed.contains("://") {
        return Ok(MediaInput::file(Path::new(trimmed))?);
    }
    let url = MediaUrl::parse(trimmed)?;
    if !url.needs_resolver() {
        return Ok(MediaInput::Url(url));
    }
    let ytdlp = ytdlp
        .ok_or_else(|| CommandError::new("install the online link resolver (yt-dlp) first"))?;
    let stream = ytdlp
        .stream_urls(&url, &format_expression(Some(max_height), None))?
        .into_iter()
        .next()
        .ok_or_else(|| CommandError::new("no playable stream"))?;
    Ok(MediaInput::Url(stream))
}

/// A still frame at `time_sec` (`[tag][width][height][JPEG]`) for setting up the Red Zone on
/// files and online videos.
#[tauri::command]
pub async fn grab_frame(
    state: State<'_, AppState>,
    input: String,
    time_sec: f64,
) -> CommandResult<Response> {
    let tools = state.tools()?;
    let ytdlp = state.ytdlp(Some(&tools));
    let (frame, bytes) = blocking(move || {
        let media = readable(&input, ytdlp.as_ref(), 720)?;
        let info = tools.probe(&media)?;
        let start = if time_sec.is_finite() {
            time_sec.max(0.0)
        } else {
            0.0
        };
        let options = ReaderOptions {
            clip: Some(ClipRange::new(start, None)?),
            ..ReaderOptions::default()
        };
        let mut reader = FfmpegReader::spawn(&tools, &media, info.size(), info.fps, &options)?;
        let frame = reader
            .read_frame()?
            .ok_or_else(|| CommandError::new("no frame at that time"))?;
        reader.stop();
        let mut renderer = ViewportRenderer::new(ScaleQuality::Balanced);
        let bytes = encode_preview(&frame, Size::new(1280, 720), TAG_SOURCE, &mut renderer)
            .ok_or_else(|| CommandError::new("could not encode the frame"))?;
        Ok((frame, bytes))
    })
    .await?;
    // Kept for the eyedropper: picking an outfit colour works before any export starts.
    *lock(&state.still) = Some(Arc::new(frame));
    Ok(Response::new(bytes))
}

/// Which session secrets are set (values are never sent back to the UI).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretsStatus {
    cookies_from_browser: Option<String>,
    header_names: Vec<String>,
}

fn secrets_status(secrets: &SessionSecrets) -> SecretsStatus {
    SecretsStatus {
        cookies_from_browser: secrets.cookies_from_browser.clone(),
        header_names: secrets
            .headers
            .iter()
            .map(|(name, _)| name.clone())
            .collect(),
    }
}

#[tauri::command]
pub fn session_secrets(state: State<'_, AppState>) -> SecretsStatus {
    secrets_status(&lock(&state.secrets))
}

/// Sets cookies-from-browser and extra headers for private streams the user owns. They live in
/// memory for this session only: never logged, saved to profiles, queues or settings.
#[tauri::command]
pub fn set_session_secrets(
    state: State<'_, AppState>,
    cookies_from_browser: Option<String>,
    headers: Vec<(String, String)>,
) -> CommandResult<SecretsStatus> {
    let secrets = SessionSecrets {
        cookies_from_browser: cookies_from_browser
            .map(|b| b.trim().to_owned())
            .filter(|b| !b.is_empty()),
        headers: headers
            .into_iter()
            .map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
            .filter(|(name, _)| !name.is_empty())
            .collect(),
    };
    secrets.validate()?;
    let status = secrets_status(&secrets);
    *lock(&state.secrets) = secrets;
    Ok(status)
}

#[derive(Clone, Serialize)]
#[serde(
    tag = "stage",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum ExportEvent {
    Download {
        percent: f32,
    },
    Export {
        progress: ExportProgress,
    },
    Done {
        output: PathBuf,
        debug_output: Option<PathBuf>,
    },
    Failed {
        error: String,
    },
    Cancelled,
}

/// Exports one file, direct URL or online VOD clip in the background (`export://event`).
#[tauri::command]
pub fn start_export<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    input: String,
    clip: Option<ClipRange>,
    output: PathBuf,
    debug_overlay: bool,
) -> CommandResult<()> {
    let mut job = lock(&state.export);
    if job.as_ref().is_some_and(|j| !j.handle.is_finished()) {
        return Err(CommandError::new("an export is already running"));
    }
    let tools = state.tools()?;
    let ytdlp = state.ytdlp(Some(&tools));
    let profile = lock(&state.profile).clone();
    let models = state.models()?;
    let cache = state.cache()?;
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&cancel);
    let handle = std::thread::Builder::new()
        .name(String::from("vertistage-export"))
        .spawn(move || {
            let emit = |event: ExportEvent| {
                let _ = app.emit("export://event", event);
            };
            let result = (|| -> CommandResult<_> {
                let (media, clip) =
                    resolve_for_export(&input, clip, &tools, ytdlp.as_ref(), &cache, &flag, &emit)?;
                let detector = create_detector(&profile.detector, &models)?;
                let request = ExportRequest {
                    input: media,
                    clip,
                    profile,
                    output,
                    debug_overlay,
                };
                Ok(export(&tools, &request, detector, &flag, |p| {
                    emit(ExportEvent::Export { progress: *p })
                })?)
            })();
            match result {
                Ok(summary) => {
                    notify(
                        &app,
                        "export-done",
                        "Export finished",
                        &summary.output.display().to_string(),
                        Duration::from_secs(1),
                    );
                    emit(ExportEvent::Done {
                        output: summary.output,
                        debug_output: summary.debug_output,
                    });
                }
                Err(_) if flag.load(Ordering::Relaxed) => emit(ExportEvent::Cancelled),
                Err(err) => emit(ExportEvent::Failed {
                    error: err.to_string(),
                }),
            }
            if let Some(state) = app.try_state::<AppState>() {
                lock(&state.export).take();
            }
        })?;
    *job = Some(ExportJob { cancel, handle });
    Ok(())
}

/// Online pages are downloaded (only the clip) into the cache first.
fn resolve_for_export(
    input: &str,
    clip: Option<ClipRange>,
    tools: &FfmpegTools,
    ytdlp: Option<&YtDlp>,
    cache: &vertistage_core::media::MediaCache,
    cancel: &AtomicBool,
    emit: &impl Fn(ExportEvent),
) -> CommandResult<(MediaInput, Option<ClipRange>)> {
    let trimmed = input.trim();
    if trimmed.contains("://") {
        let url = MediaUrl::parse(trimmed)?;
        if url.needs_resolver() {
            let ytdlp = ytdlp
                .ok_or_else(|| {
                    CommandError::new("install the online link resolver (yt-dlp) first")
                })?
                .clone()
                .with_ffmpeg(tools.ffmpeg().to_path_buf());
            let path = cache.path_for(&format!("{}|{clip:?}", url.as_str()), "mp4");
            if !path.is_file() {
                ytdlp.download(
                    &url,
                    &format_expression(Some(1080), None),
                    clip,
                    &path,
                    cancel,
                    |percent| emit(ExportEvent::Download { percent }),
                )?;
            }
            return Ok((MediaInput::file(&path)?, None));
        }
        return Ok((MediaInput::Url(url), clip));
    }
    Ok((MediaInput::file(Path::new(trimmed))?, clip))
}

#[tauri::command]
pub fn cancel_export(state: State<'_, AppState>) {
    if let Some(job) = lock(&state.export).as_ref() {
        job.cancel.store(true, Ordering::Relaxed);
    }
}
