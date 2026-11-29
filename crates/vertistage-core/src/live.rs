//! The live reframing pipeline: three threads that never wait on each other.
//!
//! 1. **Capture** ([`LatestFrameGrabber`]) drains the source into a latest-frame slot.
//! 2. **Tracker** analyses the newest frame at the profile's `max_hz` and publishes a
//!    [`TargetState`].
//! 3. **Render** runs on a steady frame pacer (default 60 FPS): gimbal step, sub-pixel crop and
//!    scale, then hands the vertical frame to every [`FrameSink`] and the UI preview slot.
//!
//! Sinks must not block the render loop; wrap slow ones in [`ThreadedSink`].

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::Serialize;
use thiserror::Error;

use crate::analyzer::{Analyzer, ViewportDriver};
use crate::detect::Detector;
use crate::frame::Frame;
use crate::geometry::{NormRect, RectF, Size, ViewportGeometry};
use crate::media::ffmpeg::{FfmpegTools, FfmpegWriter, VideoEncoder, WriterOptions};
use crate::profile::Profile;
use crate::render::ViewportRenderer;
use crate::source::{CaptureStatus, GrabberConfig, LatestFrameGrabber, SourceOpener};
use crate::subject::{LockCommand, LockStatus};
use crate::target::{LatestSlot, TargetState};
use crate::wakelock::WakeLock;

#[derive(Debug, Error)]
pub enum SinkError {
    #[error("{0}")]
    Failed(String),
    #[error("output disconnected: {0}")]
    Disconnected(String),
}

/// Consumer of rendered vertical frames (Syphon, Spout2, v4l2loopback, SRT, recorder, …).
pub trait FrameSink: Send {
    fn name(&self) -> &str;
    /// Delivers one frame. Implementations must return quickly.
    fn send(&mut self, frame: &Frame) -> Result<(), SinkError>;
    /// Releases resources when the pipeline stops.
    fn close(&mut self) {}
}

/// Runs a (possibly slow) sink on its own thread. The render loop only publishes into a
/// latest-frame slot, so a stalled encoder or network sink can never slow the live output; it
/// simply skips frames it cannot keep up with.
pub struct ThreadedSink {
    name: String,
    slot: Arc<LatestSlot<Frame>>,
    stop: Arc<AtomicBool>,
    failed: Arc<Mutex<Option<String>>>,
    handle: Option<JoinHandle<()>>,
}

impl ThreadedSink {
    pub fn new(mut inner: Box<dyn FrameSink>) -> Self {
        let name = inner.name().to_owned();
        let slot: Arc<LatestSlot<Frame>> = Arc::new(LatestSlot::new());
        let stop = Arc::new(AtomicBool::new(false));
        let failed = Arc::new(Mutex::new(None));
        let (slot_w, stop_w, failed_w) =
            (Arc::clone(&slot), Arc::clone(&stop), Arc::clone(&failed));
        let handle = thread::Builder::new()
            .name(format!("vertistage-sink-{name}"))
            .spawn(move || {
                let mut last_seq = 0;
                while !stop_w.load(Ordering::Relaxed) {
                    let seq = slot_w.seq();
                    if seq == last_seq {
                        thread::sleep(Duration::from_millis(1));
                        continue;
                    }
                    last_seq = seq;
                    if let Some(frame) = slot_w.latest()
                        && let Err(err) = inner.send(&frame)
                    {
                        *failed_w.lock().unwrap_or_else(PoisonError::into_inner) =
                            Some(err.to_string());
                        if matches!(err, SinkError::Disconnected(_)) {
                            break;
                        }
                    }
                }
                inner.close();
            })
            .ok();
        Self {
            name,
            slot,
            stop,
            failed,
            handle,
        }
    }
}

impl FrameSink for ThreadedSink {
    fn name(&self) -> &str {
        &self.name
    }

    fn send(&mut self, frame: &Frame) -> Result<(), SinkError> {
        if let Some(reason) = self
            .failed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            if self.handle.as_ref().is_none_or(JoinHandle::is_finished) {
                return Err(SinkError::Disconnected(reason));
            }
            return Err(SinkError::Failed(reason));
        }
        self.slot.publish(frame.clone());
        Ok(())
    }

    fn close(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for ThreadedSink {
    fn drop(&mut self) {
        self.close();
    }
}

/// Local recording of the vertical output with a hardware encoder (VideoToolbox, NVENC, VA-API…).
/// The encoder starts on the first frame, once the output size is known.
pub struct RecorderSink {
    tools: FfmpegTools,
    path: PathBuf,
    fps: f64,
    encoder: VideoEncoder,
    bitrate_kbps: u32,
    writer: Option<FfmpegWriter>,
}

impl RecorderSink {
    pub fn new(
        tools: FfmpegTools,
        path: PathBuf,
        fps: f64,
        encoder: VideoEncoder,
        bitrate_kbps: u32,
    ) -> Self {
        Self {
            tools,
            path,
            fps,
            encoder,
            bitrate_kbps,
            writer: None,
        }
    }
}

impl FrameSink for RecorderSink {
    fn name(&self) -> &str {
        "recorder"
    }

    fn send(&mut self, frame: &Frame) -> Result<(), SinkError> {
        if self.writer.is_none() {
            let options = WriterOptions {
                size: frame.size(),
                fps: self.fps,
                format: frame.format(),
                encoder: self.encoder,
                bitrate_kbps: self.bitrate_kbps,
                audio: None,
            };
            self.writer = Some(
                FfmpegWriter::spawn(&self.tools, &options, &self.path)
                    .map_err(|e| SinkError::Disconnected(e.to_string()))?,
            );
        }
        match self.writer.as_mut() {
            Some(writer) => writer
                .write_frame(frame)
                .map_err(|e| SinkError::Disconnected(e.to_string())),
            None => Err(SinkError::Failed(String::from("recorder not started"))),
        }
    }

    fn close(&mut self) {
        if let Some(writer) = self.writer.take() {
            match writer.finish() {
                Ok(path) => tracing::info!(path = %path.display(), "recording saved"),
                Err(err) => tracing::warn!(error = %err, "recording could not be finalized"),
            }
        }
    }
}

/// Runtime control of a running pipeline.
#[derive(Debug, Clone)]
pub enum LiveCommand {
    Lock(LockCommand),
    /// Applies a new profile live (Red Zone, aspect, physics, detector thresholds…).
    UpdateProfile(Box<Profile>),
}

/// Pipeline settings that are not part of the profile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiveConfig {
    /// Render/output frame rate (the frame pacer).
    pub output_fps: f64,
    pub grabber: GrabberConfig,
    /// Hold an OS wake lock while live.
    pub keep_awake: bool,
}

impl Default for LiveConfig {
    fn default() -> Self {
        Self {
            output_fps: 60.0,
            grabber: GrabberConfig::default(),
            keep_awake: true,
        }
    }
}

#[derive(Debug, Default)]
struct Telemetry {
    analysis_hz_x100: AtomicU64,
    inference_us: AtomicU64,
    analysis_us: AtomicU64,
    render_us: AtomicU64,
    output_fps_x100: AtomicU64,
    frames_out: AtomicU64,
    sink_errors: AtomicU64,
}

/// Live counters for the telemetry HUD.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TelemetrySnapshot {
    pub capture_fps: f64,
    pub analysis_hz: f64,
    pub inference_ms: f64,
    pub analysis_ms: f64,
    pub render_ms: f64,
    pub output_fps: f64,
    pub frames_out: u64,
    pub sink_errors: u64,
    pub reconnects: u64,
    pub lock_status: Option<LockStatus>,
    pub target_id: Option<u64>,
}

/// A request to the render thread to swap its sinks; the replaced sinks come back on `reply`.
struct SinkSwap {
    sinks: Vec<Box<dyn FrameSink>>,
    reply: Sender<Vec<Box<dyn FrameSink>>>,
}

/// How long `replace_sinks` waits for the render thread to hand back the replaced sinks.
const SINK_SWAP_TIMEOUT: Duration = Duration::from_secs(2);

/// A running live session.
pub struct LivePipeline {
    grabber: LatestFrameGrabber,
    targets: Arc<LatestSlot<TargetState>>,
    output: Arc<LatestSlot<Frame>>,
    viewport: Arc<LatestSlot<RectF>>,
    profile: Arc<LatestSlot<Profile>>,
    commands: Sender<LockCommand>,
    sink_swaps: Sender<SinkSwap>,
    stop: Arc<AtomicBool>,
    telemetry: Arc<Telemetry>,
    threads: Vec<JoinHandle<()>>,
    _wake: Option<WakeLock>,
}

impl std::fmt::Debug for LivePipeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LivePipeline")
            .field("capture", &self.grabber.status())
            .finish_non_exhaustive()
    }
}

impl LivePipeline {
    /// Starts capture, tracking and rendering.
    pub fn start(
        opener: SourceOpener,
        detector: Box<dyn Detector>,
        profile: Profile,
        sinks: Vec<Box<dyn FrameSink>>,
        config: LiveConfig,
    ) -> Self {
        let profile = profile.sanitized();
        let grabber = LatestFrameGrabber::start(opener, config.grabber);
        let frames = grabber.frames();
        let targets: Arc<LatestSlot<TargetState>> = Arc::new(LatestSlot::new());
        let output: Arc<LatestSlot<Frame>> = Arc::new(LatestSlot::new());
        let viewport: Arc<LatestSlot<RectF>> = Arc::new(LatestSlot::new());
        let profile_slot: Arc<LatestSlot<Profile>> = Arc::new(LatestSlot::new());
        profile_slot.publish(profile.clone());
        let stop = Arc::new(AtomicBool::new(false));
        let telemetry = Arc::new(Telemetry::default());
        let (commands, command_rx) = mpsc::channel();
        let (sink_swaps, swap_rx) = mpsc::channel();

        let analysis = {
            let ctx = (
                Arc::clone(&frames),
                Arc::clone(&targets),
                Arc::clone(&profile_slot),
                Arc::clone(&stop),
                Arc::clone(&telemetry),
            );
            let analyzer = Analyzer::new(detector, profile.analyzer_settings());
            thread::Builder::new()
                .name(String::from("vertistage-tracker"))
                .spawn(move || analysis_loop(analyzer, &ctx, &command_rx))
        };
        let render = {
            let ctx = RenderShared {
                frames,
                targets: Arc::clone(&targets),
                output: Arc::clone(&output),
                viewports: Arc::clone(&viewport),
                profiles: Arc::clone(&profile_slot),
                stop: Arc::clone(&stop),
                telemetry: Arc::clone(&telemetry),
            };
            thread::Builder::new()
                .name(String::from("vertistage-render"))
                .spawn(move || render_loop(sinks, &swap_rx, &ctx, config.output_fps))
        };
        let threads = [analysis, render]
            .into_iter()
            .filter_map(|spawned| {
                spawned
                    .map_err(|err| tracing::error!(error = %err, "could not start a live thread"))
                    .ok()
            })
            .collect();
        let wake = config
            .keep_awake
            .then(|| WakeLock::acquire("VertiStage live output is running"));
        Self {
            grabber,
            targets,
            output,
            viewport,
            profile: profile_slot,
            commands,
            sink_swaps,
            stop,
            telemetry,
            threads,
            _wake: wake,
        }
    }

    pub fn send(&self, command: LiveCommand) {
        match command {
            LiveCommand::Lock(lock) => {
                let _ = self.commands.send(lock);
            }
            LiveCommand::UpdateProfile(profile) => {
                self.profile.publish(profile.sanitized());
            }
        }
    }

    /// Replaces the output sinks without restarting capture or tracking (e.g. going from
    /// preview-only to live output). The replaced sinks are closed on the calling thread, so a
    /// recording is finalized when this returns and the 60 FPS render loop never waits on it.
    pub fn replace_sinks(&self, sinks: Vec<Box<dyn FrameSink>>) {
        let (reply, replaced) = mpsc::channel();
        let mut old = match self.sink_swaps.send(SinkSwap { sinks, reply }) {
            Ok(()) => replaced
                .recv_timeout(SINK_SWAP_TIMEOUT)
                .unwrap_or_else(|_| {
                    tracing::warn!("render thread did not hand back the previous sinks");
                    Vec::new()
                }),
            // The render thread is gone: close the sinks that never went live.
            Err(mpsc::SendError(swap)) => swap.sinks,
        };
        for sink in &mut old {
            sink.close();
        }
    }

    /// Newest wide source frame (canvas preview).
    pub fn latest_source(&self) -> Option<Arc<Frame>> {
        self.grabber.frames().latest()
    }

    /// Newest rendered vertical frame (output preview).
    pub fn latest_output(&self) -> Option<Arc<Frame>> {
        self.output.latest()
    }

    /// Current Green viewport in source pixels (canvas overlay).
    pub fn latest_viewport(&self) -> Option<Arc<RectF>> {
        self.viewport.latest()
    }

    pub fn latest_target(&self) -> Option<Arc<TargetState>> {
        self.targets.latest()
    }

    pub fn capture_status(&self) -> CaptureStatus {
        self.grabber.status()
    }

    pub fn profile(&self) -> Option<Arc<Profile>> {
        self.profile.latest()
    }

    pub fn telemetry(&self) -> TelemetrySnapshot {
        let t = &self.telemetry;
        let ms = |v: &AtomicU64| v.load(Ordering::Relaxed) as f64 / 1000.0;
        let x100 = |v: &AtomicU64| v.load(Ordering::Relaxed) as f64 / 100.0;
        let target = self.targets.latest();
        let stats = self.grabber.stats();
        TelemetrySnapshot {
            capture_fps: stats.fps(),
            analysis_hz: x100(&t.analysis_hz_x100),
            inference_ms: ms(&t.inference_us),
            analysis_ms: ms(&t.analysis_us),
            render_ms: ms(&t.render_us),
            output_fps: x100(&t.output_fps_x100),
            frames_out: t.frames_out.load(Ordering::Relaxed),
            sink_errors: t.sink_errors.load(Ordering::Relaxed),
            reconnects: stats.reconnects.load(Ordering::Relaxed),
            lock_status: target.as_ref().map(|s| s.status),
            target_id: target.as_ref().and_then(|s| s.target_id),
        }
    }

    /// Stops every thread and closes the sinks.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for handle in self.threads.drain(..) {
            let _ = handle.join();
        }
    }
}

impl Drop for LivePipeline {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Caches the resolved geometry for the current frame size and profile.
#[derive(Default)]
struct GeometryCache {
    key: Option<(Size, NormRect, crate::geometry::AspectRatio)>,
    value: Option<ViewportGeometry>,
}

impl GeometryCache {
    fn get(&mut self, size: Size, profile: &Profile) -> Option<ViewportGeometry> {
        let key = (size, profile.red_zone, profile.aspect);
        if self.key != Some(key) {
            self.value = ViewportGeometry::resolve(size, profile.red_zone, profile.aspect)
                .map_err(|err| tracing::warn!(error = %err, "invalid Red Zone for this source"))
                .ok();
            self.key = Some(key);
        }
        self.value
    }
}

type AnalysisCtx = (
    Arc<LatestSlot<Frame>>,
    Arc<LatestSlot<TargetState>>,
    Arc<LatestSlot<Profile>>,
    Arc<AtomicBool>,
    Arc<Telemetry>,
);

fn analysis_loop(mut analyzer: Analyzer, ctx: &AnalysisCtx, commands: &Receiver<LockCommand>) {
    let (frames, targets, profiles, stop, telemetry) = ctx;
    let mut geometry = GeometryCache::default();
    let mut last_seq = 0;
    let mut last_profile_seq = profiles.seq();
    let mut last_run = Instant::now() - Duration::from_secs(1);
    let mut rate = (Instant::now(), 0u32);
    while !stop.load(Ordering::Relaxed) {
        while let Ok(command) = commands.try_recv() {
            analyzer.command(command);
        }
        let Some(profile) = profiles.latest() else {
            break;
        };
        if profiles.seq() != last_profile_seq {
            last_profile_seq = profiles.seq();
            analyzer.apply_settings(&profile.analyzer_settings());
        }
        let period = Duration::from_secs_f64(1.0 / f64::from(profile.detector.max_hz.max(1.0)));
        let since = last_run.elapsed();
        if since < period {
            thread::sleep((period - since).min(Duration::from_millis(5)));
            continue;
        }
        let Some(frame) = frames.latest().filter(|f| f.seq() != last_seq) else {
            thread::sleep(Duration::from_millis(2));
            continue;
        };
        last_seq = frame.seq();
        last_run = Instant::now();
        let Some(geom) = geometry.get(frame.size(), &profile) else {
            thread::sleep(Duration::from_millis(20));
            continue;
        };
        let state = analyzer.analyze(&frame, &geom);
        telemetry.inference_us.store(
            (f64::from(state.inference_ms) * 1000.0) as u64,
            Ordering::Relaxed,
        );
        telemetry.analysis_us.store(
            (f64::from(state.analysis_ms) * 1000.0) as u64,
            Ordering::Relaxed,
        );
        targets.publish(state);
        rate.1 += 1;
        if rate.0.elapsed() >= Duration::from_secs(1) {
            let hz = f64::from(rate.1) / rate.0.elapsed().as_secs_f64();
            telemetry
                .analysis_hz_x100
                .store((hz * 100.0) as u64, Ordering::Relaxed);
            rate = (Instant::now(), 0);
        }
    }
}

struct RenderShared {
    frames: Arc<LatestSlot<Frame>>,
    targets: Arc<LatestSlot<TargetState>>,
    output: Arc<LatestSlot<Frame>>,
    viewports: Arc<LatestSlot<RectF>>,
    profiles: Arc<LatestSlot<Profile>>,
    stop: Arc<AtomicBool>,
    telemetry: Arc<Telemetry>,
}

fn render_loop(
    mut sinks: Vec<Box<dyn FrameSink>>,
    swaps: &Receiver<SinkSwap>,
    ctx: &RenderShared,
    output_fps: f64,
) {
    let RenderShared {
        frames,
        targets,
        output,
        viewports,
        profiles,
        stop,
        telemetry,
    } = ctx;
    let period = Duration::from_secs_f64(1.0 / output_fps.clamp(1.0, 240.0));
    let mut geometry = GeometryCache::default();
    let mut driver: Option<ViewportDriver> = None;
    let mut renderer: Option<ViewportRenderer> = None;
    let mut next_tick = Instant::now();
    let mut last_render = Instant::now();
    let mut rate = (Instant::now(), 0u32);
    let mut buffer = Vec::new();
    let mut last_error_log = Instant::now() - Duration::from_secs(60);

    while !stop.load(Ordering::Relaxed) {
        // Checked before waiting for frames so outputs can change while the source connects.
        while let Ok(swap) = swaps.try_recv() {
            let old = std::mem::replace(&mut sinks, swap.sinks);
            if let Err(mpsc::SendError(mut orphaned)) = swap.reply.send(old) {
                orphaned.iter_mut().for_each(|sink| sink.close());
            }
        }
        let now = Instant::now();
        if now < next_tick {
            thread::sleep((next_tick - now).min(Duration::from_millis(5)));
            continue;
        }
        next_tick = if now - next_tick > period {
            now + period
        } else {
            next_tick + period
        };

        let (Some(frame), Some(profile)) = (frames.latest(), profiles.latest()) else {
            continue;
        };
        let Some(geom) = geometry.get(frame.size(), &profile) else {
            continue;
        };
        let started = Instant::now();
        let driver = driver.get_or_insert_with(|| ViewportDriver::new(profile.gimbal));
        if driver.params() != &profile.gimbal.sanitized() {
            driver.set_params(profile.gimbal);
        }
        let renderer =
            renderer.get_or_insert_with(|| ViewportRenderer::new(profile.output.scale_quality));
        renderer.set_quality(profile.output.scale_quality);

        let dt = last_render.elapsed().as_secs_f64();
        last_render = Instant::now();
        let target = targets.latest();
        let viewport = driver.step(&geom, target.as_deref(), frame.pts(), dt);
        viewports.publish(viewport);
        let out_size = profile.output_size();
        if let Err(err) = renderer.render_into(&frame, viewport, out_size, &mut buffer) {
            tracing::warn!(error = %err, "render failed");
            continue;
        }
        let rendered = match Frame::new(
            out_size.width,
            out_size.height,
            frame.format(),
            std::mem::take(&mut buffer),
            frame.pts(),
        ) {
            Ok(f) => f.with_seq(frame.seq()),
            Err(err) => {
                tracing::warn!(error = %err, "render produced an invalid frame");
                continue;
            }
        };
        sinks.retain_mut(|sink| match sink.send(&rendered) {
            Ok(()) => true,
            Err(err) => {
                telemetry.sink_errors.fetch_add(1, Ordering::Relaxed);
                if last_error_log.elapsed() > Duration::from_secs(5) {
                    tracing::warn!(sink = sink.name(), error = %err, "output sink error");
                    last_error_log = Instant::now();
                }
                if matches!(err, SinkError::Disconnected(_)) {
                    sink.close();
                    false
                } else {
                    true
                }
            }
        });
        output.publish(rendered);
        telemetry
            .render_us
            .store(started.elapsed().as_micros() as u64, Ordering::Relaxed);
        telemetry.frames_out.fetch_add(1, Ordering::Relaxed);
        rate.1 += 1;
        if rate.0.elapsed() >= Duration::from_secs(1) {
            let fps = f64::from(rate.1) / rate.0.elapsed().as_secs_f64();
            telemetry
                .output_fps_x100
                .store((fps * 100.0) as u64, Ordering::Relaxed);
            rate = (Instant::now(), 0);
        }
    }
    for sink in &mut sinks {
        sink.close();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::*;
    use crate::detect::{BBox, DetectError, Detection, DetectorSettings};
    use crate::frame::{PixelFormat, frame_len};
    use crate::geometry::PixelRect;
    use crate::source::{FrameSource, SourceError};

    struct Moving(u64);

    impl FrameSource for Moving {
        fn describe(&self) -> String {
            String::from("moving")
        }
        fn size(&self) -> Size {
            Size::new(320, 180)
        }
        fn fps(&self) -> f64 {
            60.0
        }
        fn next_frame(&mut self) -> Result<Option<Frame>, SourceError> {
            thread::sleep(Duration::from_millis(16));
            self.0 += 1;
            let mut data = vec![0u8; frame_len(320, 180, PixelFormat::Rgb8)];
            for (i, px) in data.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                let v = ((i as u64 + self.0 * 3) % 251) as u8;
                *px = [v, v / 2, 255 - v];
            }
            Ok(Some(
                Frame::new(320, 180, PixelFormat::Rgb8, data, Duration::ZERO)
                    .map_err(crate::media::MediaError::from)?,
            ))
        }
    }

    struct Person;

    impl Detector for Person {
        fn name(&self) -> &str {
            "person"
        }
        fn detect(
            &mut self,
            _frame: &Frame,
            _roi: PixelRect,
            _settings: &DetectorSettings,
        ) -> Result<Vec<Detection>, DetectError> {
            Ok(vec![Detection {
                bbox: BBox::from_center(240.0, 90.0, 30.0, 100.0),
                score: 0.9,
                class_id: 0,
            }])
        }
    }

    struct Counting {
        frames: Arc<AtomicUsize>,
        size: Arc<Mutex<Option<Size>>>,
    }

    impl FrameSink for Counting {
        fn name(&self) -> &str {
            "counting"
        }
        fn send(&mut self, frame: &Frame) -> Result<(), SinkError> {
            self.frames.fetch_add(1, Ordering::Relaxed);
            *self.size.lock().unwrap() = Some(frame.size());
            Ok(())
        }
    }

    struct Broken;

    impl FrameSink for Broken {
        fn name(&self) -> &str {
            "broken"
        }
        fn send(&mut self, _frame: &Frame) -> Result<(), SinkError> {
            Err(SinkError::Disconnected(String::from("cable pulled")))
        }
    }

    #[test]
    fn delivers_reframed_frames_to_every_sink() {
        let frames = Arc::new(AtomicUsize::new(0));
        let size = Arc::new(Mutex::new(None));
        let mut profile = Profile::default();
        profile.output.width = 90;
        let sinks: Vec<Box<dyn FrameSink>> = vec![
            Box::new(ThreadedSink::new(Box::new(Counting {
                frames: Arc::clone(&frames),
                size: Arc::clone(&size),
            }))),
            Box::new(Broken),
        ];
        let opener: SourceOpener = Box::new(|| Ok(Box::new(Moving(0)) as Box<dyn FrameSource>));
        let config = LiveConfig {
            output_fps: 60.0,
            keep_awake: false,
            ..LiveConfig::default()
        };
        let pipeline = LivePipeline::start(opener, Box::new(Person), profile, sinks, config);

        let deadline = Instant::now() + Duration::from_secs(10);
        while frames.load(Ordering::Relaxed) < 20 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(
            frames.load(Ordering::Relaxed) >= 20,
            "sink received {} frames",
            frames.load(Ordering::Relaxed)
        );
        assert_eq!(*size.lock().unwrap(), Some(Size::new(90, 160)));
        let target = pipeline.latest_target().unwrap();
        assert_eq!(target.status, LockStatus::Locked);
        assert!((target.aim.x - 240.0).abs() < 1.0);
        let telemetry = pipeline.telemetry();
        assert!(telemetry.frames_out >= 20);
        assert!(
            telemetry.sink_errors >= 1,
            "the broken sink was reported and dropped"
        );
        assert_eq!(pipeline.latest_output().unwrap().size(), Size::new(90, 160));
        assert!(pipeline.latest_source().is_some());

        let mut tighter = Profile::default();
        tighter.output.width = 180;
        pipeline.send(LiveCommand::UpdateProfile(Box::new(tighter)));
        let deadline = Instant::now() + Duration::from_secs(5);
        while pipeline
            .latest_output()
            .is_none_or(|f| f.size() != Size::new(180, 320))
            && Instant::now() < deadline
        {
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            pipeline.latest_output().unwrap().size(),
            Size::new(180, 320),
            "profile changes apply live"
        );
        // Outputs swap live: the replaced sink stops receiving, the new one starts.
        let swapped = Arc::new(AtomicUsize::new(0));
        let before_swap = frames.load(Ordering::Relaxed);
        pipeline.replace_sinks(vec![Box::new(Counting {
            frames: Arc::clone(&swapped),
            size: Arc::clone(&size),
        })]);
        let after_swap = frames.load(Ordering::Relaxed);
        let deadline = Instant::now() + Duration::from_secs(5);
        while swapped.load(Ordering::Relaxed) < 5 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(swapped.load(Ordering::Relaxed) >= 5, "new sink is fed");
        assert!(
            frames.load(Ordering::Relaxed) <= after_swap.max(before_swap) + 2,
            "old sink was detached"
        );
        pipeline.replace_sinks(Vec::new());
        assert!(pipeline.latest_output().is_some(), "preview keeps running");

        let started = Instant::now();
        pipeline.stop();
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn records_the_vertical_output() {
        let Ok(tools) = FfmpegTools::locate(&[]) else {
            eprintln!("skipped: ffmpeg not installed");
            return;
        };
        let path = std::env::temp_dir().join(format!("vertistage-rec-{}.mp4", std::process::id()));
        let mut recorder =
            RecorderSink::new(tools.clone(), path.clone(), 30.0, VideoEncoder::X264, 800);
        let frame =
            Frame::solid(90, 160, PixelFormat::Rgb8, [200, 40, 40], Duration::ZERO).unwrap();
        for _ in 0..15 {
            recorder.send(&frame).unwrap();
        }
        recorder.close();
        let info = tools
            .probe(&crate::media::MediaInput::file(&path).unwrap())
            .unwrap();
        assert_eq!(info.size(), Size::new(90, 160));
        let _ = std::fs::remove_file(&path);
    }
}
