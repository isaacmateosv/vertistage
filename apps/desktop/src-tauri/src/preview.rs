//! Live preview for the UI: JPEG frames over a Tauri channel, overlay state events, and
//! notifications when the source drops or the subject is lost.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::ipc::{Channel, Response};
use tauri::{AppHandle, Emitter, Runtime};
use vertistage_core::frame::{Frame, PixelFormat};
use vertistage_core::geometry::{RectF, Size};
use vertistage_core::live::{LivePipeline, TelemetrySnapshot};
use vertistage_core::render::{ScaleQuality, ViewportRenderer};
use vertistage_core::source::CaptureStatus;
use vertistage_core::subject::LockStatus;
use vertistage_core::target::TargetState;

use crate::notify::notify;

/// Message tags (first byte of every preview message).
pub const TAG_SOURCE: u8 = 1;
pub const TAG_OUTPUT: u8 = 2;
const SOURCE_MAX: Size = Size::new(960, 540);
const OUTPUT_MAX: Size = Size::new(360, 640);
const FRAME_INTERVAL: Duration = Duration::from_millis(66);
const SUBJECT_LOST_AFTER: Duration = Duration::from_secs(5);

/// Overlay state pushed to the UI as the `live://state` event.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveState {
    pub capture: CaptureStatus,
    pub telemetry: TelemetrySnapshot,
    pub frame_width: u32,
    pub frame_height: u32,
    pub viewport: Option<RectF>,
    pub target: Option<TargetState>,
}

/// Fits `size` inside `max` keeping the aspect ratio; even dimensions.
fn fit(size: Size, max: Size) -> Size {
    let scale = (f64::from(max.width) / f64::from(size.width.max(1)))
        .min(f64::from(max.height) / f64::from(size.height.max(1)))
        .min(1.0);
    let even = |v: f64| ((v.round() as u32) & !1).max(2);
    Size::new(
        even(f64::from(size.width) * scale),
        even(f64::from(size.height) * scale),
    )
}

/// Encodes a frame (downscaled to fit `max`) as `[tag][u32 width][u32 height][JPEG…]`.
pub fn encode_preview(
    frame: &Frame,
    max: Size,
    tag: u8,
    renderer: &mut ViewportRenderer,
) -> Option<Vec<u8>> {
    let size = fit(frame.size(), max);
    let small = if size == frame.size() {
        frame.clone()
    } else {
        let full = RectF::new(
            0.0,
            0.0,
            f64::from(frame.width()),
            f64::from(frame.height()),
        );
        renderer.render(frame, full, size).ok()?
    };
    let rgb = small.to_format(PixelFormat::Rgb8);
    let mut out = Vec::with_capacity(9 + rgb.data().len() / 8);
    out.push(tag);
    out.extend_from_slice(&size.width.to_le_bytes());
    out.extend_from_slice(&size.height.to_le_bytes());
    let encoder = jpeg_encoder::Encoder::new(&mut out, 72);
    encoder
        .encode(
            rgb.data(),
            u16::try_from(size.width).ok()?,
            u16::try_from(size.height).ok()?,
            jpeg_encoder::ColorType::Rgb,
        )
        .ok()?;
    Some(out)
}

/// Background thread feeding the UI while a live session runs.
pub struct PreviewStreamer {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl PreviewStreamer {
    pub fn start<R: Runtime>(
        app: AppHandle<R>,
        pipeline: Arc<LivePipeline>,
        channel: Arc<std::sync::Mutex<Option<Channel<Response>>>>,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let handle = thread::Builder::new()
            .name(String::from("vertistage-preview"))
            .spawn(move || run(&app, &pipeline, &channel, &flag))
            .ok();
        Self { stop, handle }
    }

    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for PreviewStreamer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn run<R: Runtime>(
    app: &AppHandle<R>,
    pipeline: &LivePipeline,
    channel: &std::sync::Mutex<Option<Channel<Response>>>,
    stop: &AtomicBool,
) {
    let mut renderer = ViewportRenderer::new(ScaleQuality::Fast);
    let (mut last_source, mut last_output) = (0u64, 0u64);
    let mut last_capture: Option<CaptureStatus> = None;
    let mut lost_since: Option<Instant> = None;
    while !stop.load(Ordering::Relaxed) {
        let started = Instant::now();
        let source = pipeline.latest_source();
        let sender = channel.lock().ok().and_then(|c| c.clone());
        if let Some(sender) = sender {
            if let Some(frame) = source.as_ref().filter(|f| f.seq() != last_source) {
                last_source = frame.seq();
                if let Some(bytes) = encode_preview(frame, SOURCE_MAX, TAG_SOURCE, &mut renderer) {
                    let _ = sender.send(Response::new(bytes));
                }
            }
            if let Some(frame) = pipeline.latest_output().filter(|f| f.seq() != last_output) {
                last_output = frame.seq();
                if let Some(bytes) = encode_preview(&frame, OUTPUT_MAX, TAG_OUTPUT, &mut renderer) {
                    let _ = sender.send(Response::new(bytes));
                }
            }
        }

        let capture = pipeline.capture_status();
        let target = pipeline.latest_target();
        let state = LiveState {
            capture: capture.clone(),
            telemetry: pipeline.telemetry(),
            frame_width: source.as_ref().map_or(0, |f| f.width()),
            frame_height: source.as_ref().map_or(0, |f| f.height()),
            viewport: pipeline.latest_viewport().map(|v| *v),
            target: target.as_deref().cloned(),
        };
        let _ = app.emit("live://state", &state);
        watch_capture(app, last_capture.as_ref(), &capture);
        last_capture = Some(capture);
        match target.as_ref().map(|t| t.status) {
            Some(LockStatus::Searching | LockStatus::Fallback) => {
                let since = *lost_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= SUBJECT_LOST_AFTER {
                    notify(
                        app,
                        "subject-lost",
                        "Subject lost",
                        "VertiStage lost the subject and is applying the fallback framing.",
                        Duration::from_secs(120),
                    );
                }
            }
            _ => lost_since = None,
        }
        thread::sleep(FRAME_INTERVAL.saturating_sub(started.elapsed()));
    }
}

fn watch_capture<R: Runtime>(
    app: &AppHandle<R>,
    previous: Option<&CaptureStatus>,
    current: &CaptureStatus,
) {
    match (previous, current) {
        (Some(CaptureStatus::Live { .. }), CaptureStatus::Reconnecting { reason, .. }) => {
            notify(
                app,
                "capture-lost",
                "Source disconnected",
                &format!("Reconnecting… ({reason})"),
                Duration::from_secs(30),
            );
        }
        (Some(CaptureStatus::Reconnecting { .. }), CaptureStatus::Live { source, .. }) => {
            notify(
                app,
                "capture-back",
                "Source reconnected",
                source,
                Duration::from_secs(30),
            );
        }
        (Some(prev), CaptureStatus::Failed { reason })
            if !matches!(prev, CaptureStatus::Failed { .. }) =>
        {
            notify(
                app,
                "capture-failed",
                "Source failed",
                reason,
                Duration::from_secs(10),
            );
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_fit_and_stay_even() {
        assert_eq!(fit(Size::new(1920, 1080), SOURCE_MAX), Size::new(960, 540));
        assert_eq!(fit(Size::new(1080, 1920), OUTPUT_MAX), Size::new(360, 640));
        assert_eq!(
            fit(Size::new(640, 360), SOURCE_MAX),
            Size::new(640, 360),
            "never upscales"
        );
    }

    #[test]
    fn encodes_tagged_jpegs() {
        let frame = Frame::solid(
            1280,
            720,
            PixelFormat::Rgb8,
            [200, 30, 30],
            std::time::Duration::ZERO,
        )
        .unwrap();
        let mut renderer = ViewportRenderer::new(ScaleQuality::Fast);
        let bytes = encode_preview(&frame, SOURCE_MAX, TAG_SOURCE, &mut renderer).unwrap();
        assert_eq!(bytes[0], TAG_SOURCE);
        assert_eq!(
            u32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]),
            960
        );
        assert_eq!(&bytes[9..11], &[0xFF, 0xD8], "JPEG SOI marker");
    }
}
