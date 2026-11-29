//! Offline export: reframes a file, a trimmed clip or a direct media URL into a vertical MP4
//! with hardware encoding and audio passthrough — using exactly the analyzer and gimbal the
//! live output uses.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;
use thiserror::Error;

use crate::analyzer::{Analyzer, ViewportDriver};
use crate::detect::{DetectError, Detector};
use crate::frame::Frame;
use crate::geometry::{GeometryError, Size, ViewportGeometry};
use crate::media::ffmpeg::{
    AudioSource, FfmpegReader, FfmpegTools, FfmpegWriter, MediaInput, ReaderOptions, VideoEncoder,
    WriterOptions,
};
use crate::media::{ClipRange, MediaError};
use crate::overlay::debug_frame;
use crate::profile::{Profile, ProfileError};
use crate::render::{RenderError, ScaleQuality, ViewportRenderer};
use crate::source::expected_frames;
use crate::target::TargetState;

/// Width of the optional debug-overlay video.
const DEBUG_WIDTH: u32 = 1280;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(400);

/// What to export.
#[derive(Debug, Clone)]
pub struct ExportRequest {
    pub input: MediaInput,
    pub clip: Option<ClipRange>,
    pub profile: Profile,
    pub output: PathBuf,
    /// Also write `<output>.debug.mp4` with the Red Zone, viewport and boxes drawn.
    pub debug_overlay: bool,
}

/// Progress callback payload.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportProgress {
    pub frames: u64,
    pub total_frames: Option<u64>,
    pub percent: Option<f32>,
    /// Processing speed in frames per second.
    pub fps: f32,
    pub eta_sec: Option<f32>,
}

/// Result of a finished export.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportSummary {
    pub output: PathBuf,
    pub debug_output: Option<PathBuf>,
    pub frames: u64,
    pub duration_sec: f64,
    pub encoder: VideoEncoder,
    pub elapsed_sec: f64,
    pub source_size: Size,
    pub output_size: Size,
}

#[derive(Debug, Error)]
pub enum ExportError {
    #[error(transparent)]
    Media(#[from] MediaError),
    #[error(transparent)]
    Geometry(#[from] GeometryError),
    #[error(transparent)]
    Render(#[from] RenderError),
    #[error(transparent)]
    Profile(#[from] ProfileError),
    #[error(transparent)]
    Detect(#[from] DetectError),
    #[error("live streams cannot be exported; record them from the live output instead")]
    LiveInput,
    #[error("the export produced no frames (is the clip range inside the video?)")]
    NoFrames,
    #[error("export cancelled")]
    Cancelled,
}

impl ExportError {
    /// Retrying later might help (network hiccups while reading a URL).
    pub fn is_transient(&self) -> bool {
        matches!(self, Self::Media(err) if err.is_transient())
    }
}

/// `clip.mp4` → `clip.debug.mp4`.
pub fn debug_path(output: &Path) -> PathBuf {
    let stem = output
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| String::from("output"));
    output.with_file_name(format!("{stem}.debug.mp4"))
}

/// Runs an export to completion. `cancel` is polled every frame; on cancel or error no partial
/// output files remain.
pub fn export(
    tools: &FfmpegTools,
    request: &ExportRequest,
    detector: Box<dyn Detector>,
    cancel: &AtomicBool,
    mut progress: impl FnMut(&ExportProgress),
) -> Result<ExportSummary, ExportError> {
    if request.input.is_live() {
        return Err(ExportError::LiveInput);
    }
    let started = Instant::now();
    let profile = request.profile.clone().sanitized();
    profile.validate()?;
    let info = tools.probe(&request.input)?;
    let fps = profile
        .output
        .fps_cap
        .map_or(info.fps, |cap| info.fps.min(f64::from(cap.max(1))));
    let reader_options = ReaderOptions {
        clip: request.clip,
        constant_fps: Some(fps),
        ..ReaderOptions::default()
    };
    let mut reader = FfmpegReader::spawn(
        tools,
        &request.input,
        info.size(),
        info.fps,
        &reader_options,
    )?;
    let source_size = reader.size();
    let geometry = ViewportGeometry::resolve(source_size, profile.red_zone, profile.aspect)?;
    let output_size = profile.output_size();
    let total_frames = expected_frames(info.duration_sec, request.clip, fps);

    let encoder = tools.choose_encoder(profile.output.encoder);
    let audio = AudioSource::for_mode(
        profile.output.audio,
        &request.input,
        &info,
        request.clip,
        profile.output.audio_offset_ms,
    );
    let format = reader_options.format;
    let writer_options = WriterOptions {
        size: output_size,
        fps,
        format,
        encoder,
        bitrate_kbps: profile.output.bitrate_kbps,
        audio,
    };
    let mut writer = FfmpegWriter::spawn(tools, &writer_options, &request.output)?;
    let mut debug = if request.debug_overlay {
        let width = DEBUG_WIDTH.min(source_size.width) & !1;
        let height = ((u64::from(source_size.height) * u64::from(width)
            / u64::from(source_size.width.max(1))) as u32
            & !1)
            .max(2);
        let size = Size::new(width.max(2), height);
        let options = WriterOptions {
            size,
            fps,
            format,
            encoder: VideoEncoder::X264,
            bitrate_kbps: 4000,
            audio: None,
        };
        Some((
            FfmpegWriter::spawn(tools, &options, &debug_path(&request.output))?,
            size,
        ))
    } else {
        None
    };

    let mut analyzer = Analyzer::new(detector, profile.analyzer_settings());
    let mut driver = ViewportDriver::new(profile.gimbal);
    // Offline exports are not time-critical: always scale with the best filter.
    let mut renderer = ViewportRenderer::new(ScaleQuality::Best);
    let mut debug_renderer = ViewportRenderer::new(ScaleQuality::Fast);
    let analysis_stride = (fps / f64::from(profile.detector.max_hz.max(1.0)))
        .round()
        .max(1.0) as u64;
    let dt = 1.0 / fps;
    let mut target: Option<TargetState> = None;
    let mut buffer = Vec::new();
    let mut frames = 0u64;
    let mut last_report = Instant::now();

    while let Some(frame) = reader.read_frame()? {
        if cancel.load(Ordering::Relaxed) {
            reader.stop();
            return Err(ExportError::Cancelled);
        }
        if frames.is_multiple_of(analysis_stride) {
            let state = analyzer.analyze(&frame, &geometry);
            if let Some(err) = &state.error {
                tracing::warn!(frame = frames, error = %err, "detector failed on this frame");
            }
            target = Some(state);
        }
        let viewport = driver.step(&geometry, target.as_ref(), frame.pts(), dt);
        renderer.render_into(&frame, viewport, output_size, &mut buffer)?;
        let vertical = Frame::new(
            output_size.width,
            output_size.height,
            format,
            std::mem::take(&mut buffer),
            frame.pts(),
        )
        .map_err(MediaError::from)?;
        writer.write_frame(&vertical)?;
        if let Some((debug_writer, size)) = debug.as_mut() {
            let overlay = debug_frame(&frame, &geometry, viewport, target.as_ref())
                .map_err(MediaError::from)?;
            let full = crate::geometry::RectF::new(
                0.0,
                0.0,
                f64::from(source_size.width),
                f64::from(source_size.height),
            );
            debug_writer.write_frame(&debug_renderer.render(&overlay, full, *size)?)?;
        }
        frames += 1;
        if last_report.elapsed() >= PROGRESS_INTERVAL {
            last_report = Instant::now();
            progress(&progress_of(frames, total_frames, started));
        }
    }
    if frames == 0 {
        return Err(ExportError::NoFrames);
    }
    let output = writer.finish()?;
    let debug_output = match debug {
        Some((debug_writer, _)) => Some(debug_writer.finish()?),
        None => None,
    };
    let summary = ExportSummary {
        output,
        debug_output,
        frames,
        duration_sec: frames as f64 / fps,
        encoder,
        elapsed_sec: started.elapsed().as_secs_f64(),
        source_size,
        output_size,
    };
    progress(&ExportProgress {
        frames,
        total_frames: Some(frames),
        percent: Some(100.0),
        fps: (frames as f64 / summary.elapsed_sec.max(1e-3)) as f32,
        eta_sec: Some(0.0),
    });
    Ok(summary)
}

fn progress_of(frames: u64, total: Option<u64>, started: Instant) -> ExportProgress {
    let elapsed = started.elapsed().as_secs_f64().max(1e-3);
    let fps = frames as f64 / elapsed;
    let percent = total
        .filter(|t| *t > 0)
        .map(|t| ((frames as f64 / t as f64) * 100.0).min(99.9) as f32);
    let eta_sec = total
        .filter(|_| fps > 0.0)
        .map(|t| (t.saturating_sub(frames) as f64 / fps) as f32);
    ExportProgress {
        frames,
        total_frames: total,
        percent,
        fps: fps as f32,
        eta_sec,
    }
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::detect::{BBox, Detection, DetectorSettings, FixedFramingDetector};
    use crate::geometry::{NormRect, PixelRect};

    /// Reports one person moving left to right across the frame.
    struct Walker;

    impl Detector for Walker {
        fn name(&self) -> &str {
            "walker"
        }
        fn detect(
            &mut self,
            frame: &Frame,
            _roi: PixelRect,
            _settings: &DetectorSettings,
        ) -> Result<Vec<Detection>, DetectError> {
            let x = 80.0 + frame.pts().as_secs_f32() * 200.0;
            Ok(vec![Detection {
                bbox: BBox::from_center(x, 180.0, 60.0, 200.0),
                score: 0.9,
                class_id: 0,
            }])
        }
    }

    fn setup(name: &str) -> Option<(FfmpegTools, PathBuf, PathBuf)> {
        let tools = FfmpegTools::locate(&[]).ok().or_else(|| {
            eprintln!("skipped: ffmpeg not installed");
            None
        })?;
        let dir =
            std::env::temp_dir().join(format!("vertistage-export-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).ok()?;
        let source = dir.join("wide.mp4");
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
                "testsrc2=size=640x360:rate=25",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=330",
                "-t",
                "2",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-shortest",
            ])
            .arg(&source)
            .status()
            .is_ok_and(|s| s.success());
        ok.then_some((tools, dir, source))
    }

    fn small_profile() -> Profile {
        let mut profile = Profile::default();
        profile.output.width = 180;
        profile.output.bitrate_kbps = 800;
        profile.red_zone = NormRect::new(0.0, 0.1, 1.0, 0.8).unwrap();
        profile
    }

    #[test]
    fn exports_a_vertical_clip_with_audio_and_debug_overlay() {
        let Some((tools, dir, source)) = setup("full") else {
            return;
        };
        let request = ExportRequest {
            input: MediaInput::file(&source).unwrap(),
            clip: Some(ClipRange::new(0.2, Some(1.4)).unwrap()),
            profile: small_profile(),
            output: dir.join("out").join("vertical.mp4"),
            debug_overlay: true,
        };
        let mut reports = Vec::new();
        let summary = export(
            &tools,
            &request,
            Box::new(Walker),
            &AtomicBool::new(false),
            |p| reports.push(*p),
        )
        .unwrap();
        assert_eq!(summary.output_size, Size::new(180, 320));
        assert!(
            (28..=32).contains(&summary.frames),
            "1.2 s at 25 fps, got {}",
            summary.frames
        );
        let out = tools
            .probe(&MediaInput::file(&summary.output).unwrap())
            .unwrap();
        assert_eq!(out.size(), Size::new(180, 320));
        assert!(out.has_audio());
        let debug = summary.debug_output.unwrap();
        assert_eq!(
            tools
                .probe(&MediaInput::file(&debug).unwrap())
                .unwrap()
                .width,
            640
        );
        assert_eq!(reports.last().and_then(|p| p.percent), Some(100.0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancelling_leaves_no_files() {
        let Some((tools, dir, source)) = setup("cancel") else {
            return;
        };
        let output = dir.join("cancelled.mp4");
        let request = ExportRequest {
            input: MediaInput::file(&source).unwrap(),
            clip: None,
            profile: small_profile(),
            output: output.clone(),
            debug_overlay: false,
        };
        let cancel = AtomicBool::new(true);
        let err = export(
            &tools,
            &request,
            Box::new(FixedFramingDetector),
            &cancel,
            |_| {},
        )
        .unwrap_err();
        assert!(matches!(err, ExportError::Cancelled));
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name() != "wide.mp4")
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_live_inputs_and_empty_ranges() {
        let tools = FfmpegTools::new(PathBuf::from("ffmpeg"), PathBuf::from("ffprobe"));
        let live = crate::media::MediaUrl::parse("srt://10.0.0.2:9000").unwrap();
        let request = ExportRequest {
            input: MediaInput::Url(live),
            clip: None,
            profile: Profile::default(),
            output: PathBuf::from("x.mp4"),
            debug_overlay: false,
        };
        assert!(matches!(
            export(
                &tools,
                &request,
                Box::new(FixedFramingDetector),
                &AtomicBool::new(false),
                |_| {}
            ),
            Err(ExportError::LiveInput)
        ));

        let Some((tools, dir, source)) = setup("empty") else {
            return;
        };
        let request = ExportRequest {
            input: MediaInput::file(&source).unwrap(),
            clip: Some(ClipRange::new(30.0, Some(31.0)).unwrap()),
            profile: small_profile(),
            output: dir.join("empty.mp4"),
            debug_overlay: false,
        };
        assert!(matches!(
            export(
                &tools,
                &request,
                Box::new(FixedFramingDetector),
                &AtomicBool::new(false),
                |_| {}
            ),
            Err(ExportError::NoFrames)
        ));
        assert!(!dir.join("empty.mp4").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn progress_math() {
        let p = progress_of(50, Some(100), Instant::now() - Duration::from_secs(1));
        assert!((p.percent.unwrap() - 50.0).abs() < 0.1);
        assert!(p.fps > 40.0 && p.eta_sec.unwrap() > 0.5);
        assert_eq!(
            debug_path(Path::new("/a/b/clip.mp4")),
            PathBuf::from("/a/b/clip.debug.mp4")
        );
    }
}
