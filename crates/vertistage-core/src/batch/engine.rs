//! Batch execution: a coordinator thread that schedules worker threads, prefetches the next
//! online item, retries transient failures, persists every state change and emits events.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::Serialize;

use super::BatchError;
use super::model::{BatchItem, BatchSettings, BatchSource, ItemState, ProfileRef, QueueDocument};
use super::naming::{NameContext, render_template, sanitize_file_name, today, unique_path};
use super::report::BatchReport;
use crate::export::{ExportError, ExportRequest, export};
use crate::fsutil::write_atomic;
use crate::media::ffmpeg::{FfmpegTools, MediaInput};
use crate::media::url::MediaUrl;
use crate::media::ytdlp::{YtDlp, format_expression};
use crate::media::{ClipRange, MediaCache, MediaError};
use crate::models::{ModelStore, create_detector};
use crate::profile::Profile;
use crate::wakelock::WakeLock;

/// Minimum interval between persisting pure progress updates.
const PERSIST_INTERVAL: Duration = Duration::from_secs(2);
/// Minimum interval between progress events per item.
const EVENT_INTERVAL: Duration = Duration::from_millis(250);

/// Tools and stores the batch needs.
#[derive(Debug, Clone)]
pub struct BatchRuntime {
    pub tools: FfmpegTools,
    pub ytdlp: Option<YtDlp>,
    pub cache: MediaCache,
    pub models: ModelStore,
    /// Base directory for relative profile and file paths (e.g. the manifest's folder).
    pub base_dir: PathBuf,
}

/// Events for the UI, the tray and notifications.
#[derive(Debug, Clone, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum BatchEvent {
    Started,
    ItemUpdated { index: usize, item: BatchItem },
    Paused,
    Resumed,
    Finished { report: BatchReport },
}

#[derive(Default)]
struct Control {
    running: bool,
    paused: bool,
    stop: bool,
    /// Cancel flags of items being worked on (including prefetches).
    active: HashMap<String, Arc<AtomicBool>>,
    planned_outputs: HashSet<PathBuf>,
}

struct Shared {
    queue_path: PathBuf,
    doc: Mutex<QueueDocument>,
    control: Mutex<Control>,
    signal: Condvar,
    subscribers: Mutex<Vec<Sender<BatchEvent>>>,
    last_persist: Mutex<Instant>,
    last_event: Mutex<HashMap<String, Instant>>,
    runtime: BatchRuntime,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Failure of one attempt.
#[derive(Debug)]
struct ItemError {
    message: String,
    transient: bool,
    cancelled: bool,
}

impl ItemError {
    fn permanent(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            transient: false,
            cancelled: false,
        }
    }
    fn cancelled() -> Self {
        Self {
            message: String::from("cancelled"),
            transient: false,
            cancelled: true,
        }
    }
}

impl From<MediaError> for ItemError {
    fn from(err: MediaError) -> Self {
        match err {
            MediaError::Cancelled => Self::cancelled(),
            other => Self {
                transient: other.is_transient(),
                message: other.to_string(),
                cancelled: false,
            },
        }
    }
}

impl From<ExportError> for ItemError {
    fn from(err: ExportError) -> Self {
        match err {
            ExportError::Cancelled => Self::cancelled(),
            other => Self {
                transient: other.is_transient(),
                message: other.to_string(),
                cancelled: false,
            },
        }
    }
}

impl From<BatchError> for ItemError {
    fn from(err: BatchError) -> Self {
        Self::permanent(err.to_string())
    }
}

/// An item ready to export (downloaded or local).
struct Prepared {
    input: MediaInput,
    clip: Option<ClipRange>,
    title: String,
}

/// A download started ahead of time for the next item in queue order.
struct Prefetch {
    item_id: String,
    cancel: Arc<AtomicBool>,
    handle: JoinHandle<Result<Prepared, ItemError>>,
}

/// Online VOD pages are downloaded before export; files and direct URLs are not.
fn needs_download(item: &BatchItem) -> bool {
    matches!(&item.source, BatchSource::Url { url } if MediaUrl::parse(url).is_ok_and(|u| u.needs_resolver()))
}

/// Handle to a persistent batch queue.
pub struct BatchEngine {
    shared: Arc<Shared>,
    coordinator: Mutex<Option<JoinHandle<()>>>,
}

impl std::fmt::Debug for BatchEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BatchEngine")
            .field("queue", &self.shared.queue_path)
            .finish_non_exhaustive()
    }
}

impl BatchEngine {
    /// Opens an existing `queue.json` (in-flight items become `Interrupted`) or creates an empty
    /// queue writing to `output_dir`.
    pub fn open(
        queue_path: PathBuf,
        output_dir: PathBuf,
        runtime: BatchRuntime,
    ) -> Result<Self, BatchError> {
        let doc = match std::fs::read_to_string(&queue_path) {
            Ok(text) => {
                let mut doc = QueueDocument::from_json(&text)?;
                let interrupted = doc.mark_interrupted();
                if interrupted > 0 {
                    tracing::warn!(interrupted, "previous batch run stopped unexpectedly");
                }
                doc
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                QueueDocument::new(output_dir)
            }
            Err(source) => {
                return Err(BatchError::Io {
                    path: queue_path,
                    source,
                });
            }
        };
        Self::create(queue_path, doc, runtime)
    }

    /// Starts from a ready queue document (e.g. built from a manifest), persisting it.
    pub fn create(
        queue_path: PathBuf,
        mut doc: QueueDocument,
        runtime: BatchRuntime,
    ) -> Result<Self, BatchError> {
        doc.settings = doc.settings.clone().sanitized();
        let shared = Arc::new(Shared {
            queue_path,
            doc: Mutex::new(doc),
            control: Mutex::new(Control::default()),
            signal: Condvar::new(),
            subscribers: Mutex::new(Vec::new()),
            last_persist: Mutex::new(Instant::now()),
            last_event: Mutex::new(HashMap::new()),
            runtime,
        });
        shared.persist(true)?;
        Ok(Self {
            shared,
            coordinator: Mutex::new(None),
        })
    }

    pub fn queue_path(&self) -> &Path {
        &self.shared.queue_path
    }

    /// A copy of the current queue.
    pub fn snapshot(&self) -> QueueDocument {
        lock(&self.shared.doc).clone()
    }

    /// Receives every subsequent event.
    pub fn subscribe(&self) -> Receiver<BatchEvent> {
        let (tx, rx) = mpsc::channel();
        lock(&self.shared.subscribers).push(tx);
        rx
    }

    pub fn add_items(&self, items: Vec<BatchItem>) -> Result<(), BatchError> {
        lock(&self.shared.doc).items.extend(items);
        self.shared.persist(true)?;
        self.shared.signal.notify_all();
        Ok(())
    }

    /// Removes an item that is not currently being worked on.
    pub fn remove_item(&self, id: &str) -> Result<bool, BatchError> {
        if lock(&self.shared.control).active.contains_key(id) {
            return Ok(false);
        }
        let removed = {
            let mut doc = lock(&self.shared.doc);
            let before = doc.items.len();
            doc.items.retain(|item| item.id != id);
            before != doc.items.len()
        };
        self.shared.persist(true)?;
        Ok(removed)
    }

    /// Moves an item to `index` (drag-to-reorder priority).
    pub fn move_item(&self, id: &str, index: usize) -> Result<bool, BatchError> {
        let moved = {
            let mut doc = lock(&self.shared.doc);
            match doc.items.iter().position(|item| item.id == id) {
                Some(from) => {
                    let item = doc.items.remove(from);
                    let to = index.min(doc.items.len());
                    doc.items.insert(to, item);
                    true
                }
                None => false,
            }
        };
        self.shared.persist(true)?;
        Ok(moved)
    }

    pub fn update_settings(&self, settings: BatchSettings) -> Result<(), BatchError> {
        lock(&self.shared.doc).settings = settings.sanitized();
        self.shared.persist(true)?;
        self.shared.signal.notify_all();
        Ok(())
    }

    pub fn set_default_profile(&self, profile: Option<ProfileRef>) -> Result<(), BatchError> {
        lock(&self.shared.doc).default_profile = profile;
        self.shared.persist(true)
    }

    pub fn set_output_dir(&self, dir: PathBuf) -> Result<(), BatchError> {
        lock(&self.shared.doc).output_dir = dir;
        self.shared.persist(true)
    }

    /// Interrupted items (from a crash) go back to the queue.
    pub fn resume_interrupted(&self) -> Result<usize, BatchError> {
        let count = lock(&self.shared.doc).resume_interrupted();
        self.shared.persist(true)?;
        self.shared.signal.notify_all();
        Ok(count)
    }

    /// Failed and cancelled items are queued again.
    pub fn retry_failed(&self) -> Result<usize, BatchError> {
        let mut count = 0;
        for item in &mut lock(&self.shared.doc).items {
            if matches!(item.state, ItemState::Failed { .. } | ItemState::Cancelled) {
                item.state = ItemState::Pending;
                item.attempts = 0;
                count += 1;
            }
        }
        self.shared.persist(true)?;
        self.shared.signal.notify_all();
        Ok(count)
    }

    pub fn is_running(&self) -> bool {
        lock(&self.shared.control).running
    }

    pub fn is_paused(&self) -> bool {
        lock(&self.shared.control).paused
    }

    /// Starts processing pending items (no-op if already running).
    pub fn start(&self) {
        {
            let mut control = lock(&self.shared.control);
            if control.running {
                control.paused = false;
                self.shared.signal.notify_all();
                return;
            }
            control.running = true;
            control.paused = false;
            control.stop = false;
        }
        let shared = Arc::clone(&self.shared);
        let handle = thread::Builder::new()
            .name(String::from("vertistage-batch"))
            .spawn(move || coordinate(&shared));
        match handle {
            Ok(handle) => *lock(&self.coordinator) = Some(handle),
            Err(err) => {
                tracing::error!(error = %err, "could not start the batch coordinator");
                lock(&self.shared.control).running = false;
            }
        }
    }

    /// Finishes running exports but starts no new ones.
    pub fn pause(&self) {
        lock(&self.shared.control).paused = true;
        self.shared.emit(BatchEvent::Paused);
        self.shared.signal.notify_all();
    }

    pub fn resume(&self) {
        lock(&self.shared.control).paused = false;
        self.shared.emit(BatchEvent::Resumed);
        self.shared.signal.notify_all();
    }

    /// Cancels one item: a running export stops (no partial file), a pending item is skipped.
    pub fn cancel_item(&self, id: &str) -> Result<(), BatchError> {
        if let Some(flag) = lock(&self.shared.control).active.get(id) {
            flag.store(true, Ordering::Relaxed);
            return Ok(());
        }
        self.shared.set_state(id, ItemState::Cancelled, true);
        Ok(())
    }

    /// Stops the queue (e.g. app quit): running items are interrupted and resume next time.
    pub fn stop(&self) {
        {
            let mut control = lock(&self.shared.control);
            control.stop = true;
            for flag in control.active.values() {
                flag.store(true, Ordering::Relaxed);
            }
        }
        self.shared.signal.notify_all();
        self.wait();
    }

    /// Blocks until the coordinator exits.
    pub fn wait(&self) {
        let handle = lock(&self.coordinator).take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
    }

    /// Runs every pending item and returns the final report (headless CLI).
    pub fn run_to_completion(&self) -> BatchReport {
        self.start();
        self.wait();
        let doc = self.snapshot();
        BatchReport::from_queue(&doc, 0.0)
    }
}

impl Shared {
    fn persist(&self, force: bool) -> Result<(), BatchError> {
        let mut last = lock(&self.last_persist);
        if !force && last.elapsed() < PERSIST_INTERVAL {
            return Ok(());
        }
        let json = lock(&self.doc).to_json()?;
        write_atomic(&self.queue_path, json.as_bytes()).map_err(|source| BatchError::Io {
            path: self.queue_path.clone(),
            source,
        })?;
        *last = Instant::now();
        Ok(())
    }

    fn emit(&self, event: BatchEvent) {
        lock(&self.subscribers).retain(|tx| tx.send(event.clone()).is_ok());
    }

    /// Applies `change` to an item, persists (throttled for progress) and emits an update.
    fn update(&self, id: &str, important: bool, change: impl FnOnce(&mut BatchItem)) {
        let snapshot = {
            let mut doc = lock(&self.doc);
            let Some(index) = doc.items.iter().position(|item| item.id == id) else {
                return;
            };
            change(&mut doc.items[index]);
            (index, doc.items[index].clone())
        };
        if let Err(err) = self.persist(important) {
            tracing::warn!(error = %err, "could not persist queue state");
        }
        let due = {
            let mut events = lock(&self.last_event);
            let due = important || events.get(id).is_none_or(|t| t.elapsed() >= EVENT_INTERVAL);
            if due {
                events.insert(id.to_owned(), Instant::now());
            }
            due
        };
        if due {
            self.emit(BatchEvent::ItemUpdated {
                index: snapshot.0,
                item: snapshot.1,
            });
        }
    }

    fn set_state(&self, id: &str, state: ItemState, important: bool) {
        self.update(id, important, |item| item.state = state);
    }

    fn item(&self, id: &str) -> Option<(usize, BatchItem)> {
        let doc = lock(&self.doc);
        doc.items
            .iter()
            .position(|item| item.id == id)
            .map(|i| (i, doc.items[i].clone()))
    }

    fn settings(&self) -> BatchSettings {
        lock(&self.doc).settings.clone()
    }

    /// Next pending item (queue order) not already being worked on.
    fn next_pending(&self) -> Option<BatchItem> {
        let control = lock(&self.control);
        let doc = lock(&self.doc);
        doc.items
            .iter()
            .find(|item| item.state == ItemState::Pending && !control.active.contains_key(&item.id))
            .cloned()
    }

    fn register(&self, id: &str) -> Arc<AtomicBool> {
        let flag = Arc::new(AtomicBool::new(false));
        lock(&self.control)
            .active
            .insert(id.to_owned(), Arc::clone(&flag));
        flag
    }

    fn unregister(&self, id: &str) {
        lock(&self.control).active.remove(id);
        self.signal.notify_all();
    }

    fn stopping(&self) -> bool {
        lock(&self.control).stop
    }
}

fn coordinate(shared: &Arc<Shared>) {
    let started = Instant::now();
    let _wake = shared
        .settings()
        .keep_awake
        .then(|| WakeLock::acquire("VertiStage batch queue is exporting videos"));
    shared.emit(BatchEvent::Started);
    let mut workers: Vec<JoinHandle<()>> = Vec::new();
    let mut prefetch: Option<Prefetch> = None;

    loop {
        let (finished, running): (Vec<_>, Vec<_>) =
            workers.into_iter().partition(JoinHandle::is_finished);
        for handle in finished {
            let _ = handle.join();
        }
        workers = running;

        let (paused, stop) = {
            let control = lock(&shared.control);
            (control.paused, control.stop)
        };
        if stop {
            break;
        }
        let settings = shared.settings();
        if !paused && workers.len() < usize::from(settings.max_workers) {
            // A prefetched item was the next pending item when its download started, so
            // handing it out first keeps queue order.
            let job = match prefetch.take() {
                Some(p) => Some((p.item_id, p.cancel, Some(p.handle))),
                None => shared.next_pending().map(|item| {
                    let cancel = shared.register(&item.id);
                    (item.id, cancel, None)
                }),
            };
            if let Some((id, cancel, prefetched)) = job {
                let worker_shared = Arc::clone(shared);
                let spawned = thread::Builder::new()
                    .name(String::from("vertistage-batch-worker"))
                    .spawn(move || run_item(&worker_shared, &id, &cancel, prefetched));
                match spawned {
                    Ok(handle) => workers.push(handle),
                    Err(err) => tracing::error!(error = %err, "could not start a batch worker"),
                }
                continue;
            }
        }
        if settings.prefetch
            && !paused
            && prefetch.is_none()
            && !workers.is_empty()
            && let Some(item) = shared.next_pending()
            && needs_download(&item)
        {
            let cancel = shared.register(&item.id);
            let prefetch_shared = Arc::clone(shared);
            let prefetch_cancel = Arc::clone(&cancel);
            let id = item.id.clone();
            match thread::Builder::new()
                .name(String::from("vertistage-batch-prefetch"))
                .spawn(move || prepare(&prefetch_shared, &item, &prefetch_cancel))
            {
                Ok(handle) => {
                    prefetch = Some(Prefetch {
                        item_id: id,
                        cancel,
                        handle,
                    })
                }
                Err(_) => shared.unregister(&id),
            }
        }
        if workers.is_empty() && prefetch.is_none() && (paused || shared.next_pending().is_none()) {
            if paused {
                // Paused with nothing running: wait for resume or stop.
                let control = lock(&shared.control);
                let _ = shared
                    .signal
                    .wait_timeout(control, Duration::from_millis(250));
                continue;
            }
            break;
        }
        let control = lock(&shared.control);
        let _ = shared
            .signal
            .wait_timeout(control, Duration::from_millis(200));
    }

    for handle in workers {
        let _ = handle.join();
    }
    if let Some(p) = prefetch {
        let _ = p.handle.join();
        shared.unregister(&p.item_id);
        // A prefetched item that never ran goes back to pending.
        if let Some((_, item)) = shared.item(&p.item_id)
            && item.state.is_active()
        {
            shared.set_state(&p.item_id, ItemState::Pending, true);
        }
    }
    let doc = lock(&shared.doc).clone();
    let report = BatchReport::from_queue(&doc, started.elapsed().as_secs_f64());
    if let Err(err) = report.write(&doc.output_dir) {
        tracing::warn!(error = %err, "could not write batch-report.json");
    }
    if let Err(err) = shared.persist(true) {
        tracing::warn!(error = %err, "could not persist the final queue state");
    }
    tracing::info!(summary = %report.headline(), "batch queue finished");
    lock(&shared.control).running = false;
    shared.emit(BatchEvent::Finished { report });
}

fn run_item(
    shared: &Arc<Shared>,
    id: &str,
    cancel: &AtomicBool,
    mut prefetched: Option<JoinHandle<Result<Prepared, ItemError>>>,
) {
    let mut attempt = 0u32;
    loop {
        attempt += 1;
        shared.update(id, true, |item| item.attempts = attempt);
        let result = attempt_item(shared, id, cancel, prefetched.take());
        let retries = shared.settings().retries;
        match result {
            Ok((output_path, duration_sec)) => {
                shared.set_state(
                    id,
                    ItemState::Completed {
                        output_path,
                        duration_sec,
                    },
                    true,
                );
                break;
            }
            Err(err) if err.cancelled || cancel.load(Ordering::Relaxed) => {
                let state = if shared.stopping() {
                    ItemState::Interrupted
                } else {
                    ItemState::Cancelled
                };
                shared.set_state(id, state, true);
                break;
            }
            Err(err) if err.transient && attempt <= retries => {
                let backoff = Duration::from_secs(
                    u64::from(shared.settings().backoff_sec) << (attempt - 1).min(6),
                );
                tracing::warn!(attempt, error = %err.message, backoff_s = backoff.as_secs(), "transient failure; retrying");
                shared.set_state(id, ItemState::Pending, true);
                let deadline = Instant::now() + backoff;
                while Instant::now() < deadline && !cancel.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(100));
                }
                if cancel.load(Ordering::Relaxed) {
                    let state = if shared.stopping() {
                        ItemState::Interrupted
                    } else {
                        ItemState::Cancelled
                    };
                    shared.set_state(id, state, true);
                    break;
                }
            }
            Err(err) => {
                tracing::warn!(error = %err.message, "batch item failed");
                shared.set_state(
                    id,
                    ItemState::Failed {
                        reason: err.message,
                        attempts: attempt,
                    },
                    true,
                );
                break;
            }
        }
    }
    shared.unregister(id);
}

fn attempt_item(
    shared: &Arc<Shared>,
    id: &str,
    cancel: &AtomicBool,
    prefetched: Option<JoinHandle<Result<Prepared, ItemError>>>,
) -> Result<(PathBuf, f64), ItemError> {
    let (index, item) = shared
        .item(id)
        .ok_or_else(|| ItemError::permanent("item was removed"))?;
    let profile = resolve_profile(shared, &item)?;
    let prepared = match prefetched {
        Some(handle) => handle
            .join()
            .map_err(|_| ItemError::permanent("download thread crashed"))??,
        None => prepare(shared, &item, cancel)?,
    };
    if cancel.load(Ordering::Relaxed) {
        return Err(ItemError::cancelled());
    }
    shared.set_state(
        id,
        ItemState::Processing {
            progress_pct: 0.0,
            fps: 0.0,
            eta_sec: None,
        },
        true,
    );
    let output = plan_output(shared, index, &item, &prepared.title, &profile);
    let detector = create_detector(&profile.detector, &shared.runtime.models)
        .map_err(|e| ItemError::permanent(e.to_string()))?;
    let request = ExportRequest {
        input: prepared.input,
        clip: prepared.clip,
        profile,
        output,
        debug_overlay: shared.settings().debug_overlay,
    };
    let summary = export(&shared.runtime.tools, &request, detector, cancel, |p| {
        let state = ItemState::Processing {
            progress_pct: p.percent.unwrap_or(0.0),
            fps: p.fps,
            eta_sec: p.eta_sec,
        };
        shared.set_state(id, state, false);
    })?;
    Ok((summary.output, summary.duration_sec))
}

fn resolve_profile(shared: &Shared, item: &BatchItem) -> Result<Profile, ItemError> {
    let reference = item
        .profile
        .clone()
        .or_else(|| lock(&shared.doc).default_profile.clone());
    match reference {
        Some(reference) => Ok(reference.load(&shared.runtime.base_dir)?),
        None => Ok(Profile::default()),
    }
}

/// Probes and (for online VODs) downloads the item's media into the cache.
fn prepare(shared: &Shared, item: &BatchItem, cancel: &AtomicBool) -> Result<Prepared, ItemError> {
    shared.set_state(&item.id, ItemState::Probing, true);
    match &item.source {
        BatchSource::File { path } => {
            let path = if path.is_absolute() {
                path.clone()
            } else {
                shared.runtime.base_dir.join(path)
            };
            let input = MediaInput::file(&path).map_err(|e| ItemError::permanent(e.to_string()))?;
            let title = path.file_stem().map_or_else(
                || String::from("video"),
                |s| s.to_string_lossy().into_owned(),
            );
            shared.update(&item.id, true, |i| i.title = Some(title.clone()));
            Ok(Prepared {
                input,
                clip: item.clip,
                title,
            })
        }
        BatchSource::Url { url } => {
            let url = MediaUrl::parse(url).map_err(|e| ItemError::permanent(e.to_string()))?;
            if !url.needs_resolver() {
                // Direct media URL: FFmpeg reads (and seeks) it directly.
                let title = url_stem(&url);
                shared.update(&item.id, true, |i| i.title = Some(title.clone()));
                return Ok(Prepared {
                    input: MediaInput::Url(url),
                    clip: item.clip,
                    title,
                });
            }
            let ytdlp = shared.runtime.ytdlp.as_ref().ok_or_else(|| {
                ItemError::permanent(
                    "yt-dlp is not installed; install the online link resolver first",
                )
            })?;
            let media = ytdlp.probe(&url)?;
            if media.is_live {
                return Err(ItemError::permanent(
                    "this is a live stream; batch jobs need recorded videos",
                ));
            }
            shared.update(&item.id, true, |i| i.title = Some(media.title.clone()));
            let key = format!("{}|{:?}", url.as_str(), item.clip);
            let path = shared.runtime.cache.path_for(&key, "mp4");
            if !path.is_file() {
                shared.set_state(&item.id, ItemState::Downloading { progress_pct: 0.0 }, true);
                let format = format_expression(Some(1080), None);
                ytdlp.download(&url, &format, item.clip, &path, cancel, |pct| {
                    shared.set_state(
                        &item.id,
                        ItemState::Downloading { progress_pct: pct },
                        false,
                    );
                })?;
            }
            if let Err(err) = shared
                .runtime
                .cache
                .enforce_cap(std::slice::from_ref(&path))
            {
                tracing::warn!(error = %err, "could not enforce the media cache cap");
            }
            let input = MediaInput::file(&path).map_err(|e| ItemError::permanent(e.to_string()))?;
            // The download already contains only the requested section.
            Ok(Prepared {
                input,
                clip: None,
                title: media.title,
            })
        }
    }
}

fn url_stem(url: &MediaUrl) -> String {
    let redacted = url.redacted();
    let path = redacted.split(['?', '#']).next().unwrap_or_default();
    let last = path.rsplit('/').next().unwrap_or_default();
    let stem = last.rsplit_once('.').map_or(last, |(stem, _)| stem);
    if stem.is_empty() {
        url.host().to_owned()
    } else {
        stem.to_owned()
    }
}

fn plan_output(
    shared: &Shared,
    index: usize,
    item: &BatchItem,
    title: &str,
    profile: &Profile,
) -> PathBuf {
    let (template, output_dir) = {
        let doc = lock(&shared.doc);
        (doc.settings.template.clone(), doc.output_dir.clone())
    };
    let source = match &item.source {
        BatchSource::File { path } => path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default(),
        BatchSource::Url { .. } => String::new(),
    };
    let name = match &item.output_name {
        Some(explicit) => sanitize_file_name(explicit),
        None => render_template(
            &template,
            &NameContext {
                index: index + 1,
                title,
                aspect: profile.aspect,
                profile: &profile.name,
                source: &source,
                start_sec: item.clip.map(|c| c.start_sec),
                end_sec: item.clip.and_then(|c| c.end_sec),
                id: &item.id,
                date: today(),
            },
        ),
    };
    let mut control = lock(&shared.control);
    let path = unique_path(&output_dir, &name, &control.planned_outputs);
    control.planned_outputs.insert(path.clone());
    path
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::geometry::NormRect;
    use crate::models::FIXED_FRAMING_MODEL;

    struct Fixture {
        dir: PathBuf,
        runtime: BatchRuntime,
    }

    fn fixture(name: &str) -> Option<Fixture> {
        let tools = FfmpegTools::locate(&[]).ok().or_else(|| {
            eprintln!("skipped: ffmpeg not installed");
            None
        })?;
        let dir =
            std::env::temp_dir().join(format!("vertistage-batch-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("in")).ok()?;
        for (file, seconds) in [("a.mp4", "1.2"), ("b.mp4", "0.8")] {
            let ok = tools
                .ffmpeg_command()
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-y",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=480x270:rate=25",
                    "-t",
                    seconds,
                    "-c:v",
                    "libx264",
                    "-pix_fmt",
                    "yuv420p",
                ])
                .arg(dir.join("in").join(file))
                .status()
                .is_ok_and(|s| s.success());
            if !ok {
                return None;
            }
        }
        let runtime = BatchRuntime {
            tools,
            ytdlp: None,
            cache: MediaCache::new(dir.join("cache"), 1 << 30).ok()?,
            models: ModelStore::new(dir.join("models")).ok()?,
            base_dir: dir.clone(),
        };
        Some(Fixture { dir, runtime })
    }

    fn fixed_profile() -> ProfileRef {
        let mut profile = Profile {
            name: String::from("Test"),
            ..Profile::default()
        };
        profile.detector.model = String::from(FIXED_FRAMING_MODEL);
        profile.output.width = 144;
        profile.output.bitrate_kbps = 600;
        profile.red_zone = NormRect::new(0.1, 0.0, 0.8, 1.0).unwrap();
        ProfileRef::Inline(Box::new(profile))
    }

    fn queue(fixture: &Fixture, items: Vec<BatchItem>) -> QueueDocument {
        let mut doc = QueueDocument::new(fixture.dir.join("out"));
        doc.default_profile = Some(fixed_profile());
        doc.settings.keep_awake = false;
        doc.items = items;
        doc
    }

    fn file_item(path: &str) -> BatchItem {
        BatchItem::new(
            BatchSource::File {
                path: PathBuf::from(path),
            },
            None,
        )
    }

    #[test]
    fn processes_a_mixed_queue_and_writes_a_report() {
        let Some(fx) = fixture("mixed") else { return };
        let items = vec![
            file_item("in/a.mp4"),
            file_item("in/missing.mp4"),
            BatchItem::new(
                BatchSource::File {
                    path: PathBuf::from("in/b.mp4"),
                },
                Some(ClipRange::new(0.2, Some(0.6)).unwrap()),
            ),
            file_item("in/a.mp4"),
        ];
        let engine = BatchEngine::create(
            fx.dir.join("queue.json"),
            queue(&fx, items),
            fx.runtime.clone(),
        )
        .unwrap();
        let events = engine.subscribe();
        let report = engine.run_to_completion();
        assert_eq!((report.completed, report.failed), (3, 1), "{report:#?}");
        let outputs: Vec<PathBuf> = report
            .items
            .iter()
            .filter_map(|i| i.output.clone())
            .collect();
        let names: Vec<String> = outputs
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["01_a_9x16.mp4", "03_b_9x16.mp4", "04_a_9x16.mp4"]);
        assert!(outputs.iter().all(|p| p.is_file()));
        assert!(fx.dir.join("out").join("batch-report.json").is_file());
        let persisted =
            QueueDocument::from_json(&std::fs::read_to_string(fx.dir.join("queue.json")).unwrap())
                .unwrap();
        assert!(persisted.items.iter().all(|i| i.state.is_finished()));
        let received: Vec<BatchEvent> = events.try_iter().collect();
        assert!(matches!(received.first(), Some(BatchEvent::Started)));
        assert!(matches!(received.last(), Some(BatchEvent::Finished { .. })));
        let _ = std::fs::remove_dir_all(&fx.dir);
    }

    #[test]
    fn names_never_collide_with_existing_files() {
        let Some(fx) = fixture("collide") else { return };
        std::fs::create_dir_all(fx.dir.join("out")).unwrap();
        std::fs::write(fx.dir.join("out").join("talk.mp4"), b"keep me").unwrap();
        let mut item = file_item("in/a.mp4");
        item.output_name = Some(String::from("talk.mp4"));
        let engine = BatchEngine::create(
            fx.dir.join("queue.json"),
            queue(&fx, vec![item]),
            fx.runtime.clone(),
        )
        .unwrap();
        let report = engine.run_to_completion();
        assert_eq!(
            report.items[0].output.as_deref(),
            Some(fx.dir.join("out").join("talk_1.mp4").as_path())
        );
        assert_eq!(
            std::fs::read(fx.dir.join("out").join("talk.mp4")).unwrap(),
            b"keep me"
        );
        let _ = std::fs::remove_dir_all(&fx.dir);
    }

    #[test]
    fn reopening_after_a_crash_marks_interrupted_items() {
        let Some(fx) = fixture("crash") else { return };
        let mut doc = queue(&fx, vec![file_item("in/a.mp4"), file_item("in/b.mp4")]);
        doc.items[0].state = ItemState::Processing {
            progress_pct: 42.0,
            fps: 30.0,
            eta_sec: Some(10.0),
        };
        std::fs::write(fx.dir.join("queue.json"), doc.to_json().unwrap()).unwrap();
        let engine = BatchEngine::open(
            fx.dir.join("queue.json"),
            fx.dir.join("out"),
            fx.runtime.clone(),
        )
        .unwrap();
        assert_eq!(engine.snapshot().items[0].state, ItemState::Interrupted);
        assert_eq!(engine.resume_interrupted().unwrap(), 1);
        let report = engine.run_to_completion();
        assert_eq!(report.completed, 2);
        let _ = std::fs::remove_dir_all(&fx.dir);
    }

    #[test]
    fn cancelled_pending_items_are_skipped_and_retry_requeues() {
        let Some(fx) = fixture("cancel") else { return };
        let items = vec![file_item("in/a.mp4"), file_item("in/b.mp4")];
        let second = items[1].id.clone();
        let engine = BatchEngine::create(
            fx.dir.join("queue.json"),
            queue(&fx, items),
            fx.runtime.clone(),
        )
        .unwrap();
        engine.cancel_item(&second).unwrap();
        let report = engine.run_to_completion();
        assert_eq!((report.completed, report.cancelled), (1, 1));
        assert_eq!(engine.retry_failed().unwrap(), 1);
        let report = engine.run_to_completion();
        assert_eq!(report.completed, 2);
        let _ = std::fs::remove_dir_all(&fx.dir);
    }

    #[test]
    fn reorders_and_removes_items() {
        let Some(fx) = fixture("reorder") else { return };
        let items = vec![file_item("in/a.mp4"), file_item("in/b.mp4")];
        let (first, second) = (items[0].id.clone(), items[1].id.clone());
        let engine = BatchEngine::create(
            fx.dir.join("queue.json"),
            queue(&fx, items),
            fx.runtime.clone(),
        )
        .unwrap();
        assert!(engine.move_item(&second, 0).unwrap());
        assert_eq!(engine.snapshot().items[0].id, second);
        assert!(engine.remove_item(&first).unwrap());
        assert_eq!(engine.snapshot().items.len(), 1);
        let _ = std::fs::remove_dir_all(&fx.dir);
    }

    #[test]
    fn url_stems() {
        assert_eq!(
            url_stem(
                &MediaUrl::parse("https://cdn.example.com/media/keynote-2026.mp4?sig=abc").unwrap()
            ),
            "keynote-2026"
        );
        assert_eq!(
            url_stem(&MediaUrl::parse("https://cdn.example.com/").unwrap()),
            "cdn.example.com"
        );
    }
}
