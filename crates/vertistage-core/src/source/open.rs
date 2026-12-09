//! Turning a [`SourceSpec`] into a reconnecting [`SourceOpener`].

use std::time::Duration;

use super::devices::{CaptureDevice, DeviceBackend};
use super::{FrameSource, SourceError, SourceOpener, SourceSpec};
use crate::frame::Frame;
use crate::geometry::Size;
use crate::media::ffmpeg::{
    FfmpegReader, FfmpegTools, MediaInput, ReaderOptions, choose_avfoundation_mode,
};
use crate::media::url::MediaUrl;
use crate::media::ytdlp::{YtDlp, format_expression};
use crate::media::{ClipRange, MediaError};

/// Frames decoded by FFmpeg: files, network streams, devices and resolved online links.
pub struct FfmpegSource {
    reader: FfmpegReader,
    description: String,
    /// Restart state for looping file playback.
    looping: Option<Loop>,
}

struct Loop {
    tools: FfmpegTools,
    input: MediaInput,
    options: ReaderOptions,
}

impl FfmpegSource {
    fn new(reader: FfmpegReader, description: String, looping: Option<Loop>) -> Self {
        Self {
            reader,
            description,
            looping,
        }
    }
}

impl FrameSource for FfmpegSource {
    fn describe(&self) -> String {
        self.description.clone()
    }

    fn size(&self) -> Size {
        self.reader.size()
    }

    fn fps(&self) -> f64 {
        self.reader.fps()
    }

    fn next_frame(&mut self) -> Result<Option<Frame>, SourceError> {
        match self.reader.read_frame()? {
            Some(frame) => Ok(Some(frame)),
            None => match &self.looping {
                Some(lp) => {
                    self.reader = FfmpegReader::spawn(
                        &lp.tools,
                        &lp.input,
                        self.reader.size(),
                        self.reader.fps(),
                        &lp.options,
                    )?;
                    Ok(self.reader.read_frame()?)
                }
                None => Ok(None),
            },
        }
    }
}

fn ffmpeg_source(
    tools: &FfmpegTools,
    input: &MediaInput,
    options: ReaderOptions,
    looped: bool,
) -> Result<FfmpegSource, SourceError> {
    let info = tools.probe(input)?;
    let size = options.decode_size(info.size());
    if size != info.size() {
        tracing::info!(
            source_width = info.size().width,
            source_height = info.size().height,
            width = size.width,
            height = size.height,
            "downscaling the source for live processing"
        );
    }
    let reader = FfmpegReader::spawn(tools, input, size, info.fps, &options)?;
    let looping = looped.then(|| Loop {
        tools: tools.clone(),
        input: input.clone(),
        options: options.clone(),
    });
    Ok(FfmpegSource::new(reader, input.describe(), looping))
}

fn reader_source(
    tools: &FfmpegTools,
    input: &MediaInput,
    options: ReaderOptions,
    looped: bool,
) -> Result<Box<dyn FrameSource>, SourceError> {
    Ok(Box::new(ffmpeg_source(tools, input, options, looped)?))
}

/// Builds an opener for `spec`. Cheap checks (URL syntax, file existence, tool availability)
/// run now so the UI gets immediate feedback; each call of the opener then (re)connects —
/// re-probing streams and re-resolving online links, which refreshes expired signed URLs.
pub fn open_source(
    spec: &SourceSpec,
    tools: &FfmpegTools,
    ytdlp: Option<&YtDlp>,
) -> Result<SourceOpener, SourceError> {
    let tools = tools.clone();
    match spec {
        SourceSpec::File { path, clip, looped } => {
            let input = MediaInput::file(path)?;
            let options = ReaderOptions {
                clip: *clip,
                realtime: true,
                ..ReaderOptions::default()
            };
            let looped = *looped;
            Ok(Box::new(move || {
                reader_source(&tools, &input, options.clone(), looped)
            }))
        }
        SourceSpec::Stream { url } => {
            let url = MediaUrl::parse(url).map_err(MediaError::from)?;
            if url.needs_resolver() {
                return Err(SourceError::Unsupported(String::from(
                    "this is a web page link; add it as an online link instead",
                )));
            }
            let input = MediaInput::Url(url);
            let options = ReaderOptions {
                low_latency: true,
                realtime: !input.is_live(),
                ..ReaderOptions::default()
            };
            Ok(Box::new(move || {
                reader_source(&tools, &input, options.clone(), false)
            }))
        }
        SourceSpec::Online { url, format } => {
            let url = MediaUrl::parse(url).map_err(MediaError::from)?;
            let ytdlp = ytdlp.cloned().ok_or(MediaError::ToolNotFound {
                tool: "yt-dlp",
                env_var: "VERTISTAGE_YTDLP",
            })?;
            let format = format
                .clone()
                .unwrap_or_else(|| format_expression(Some(1080), Some(60)));
            Ok(Box::new(move || {
                let media = ytdlp.probe(&url)?;
                let streams = ytdlp.stream_urls(&url, &format)?;
                let stream = streams
                    .into_iter()
                    .next()
                    .ok_or_else(|| MediaError::ToolFailed {
                        tool: "yt-dlp",
                        message: String::from("no stream URL"),
                    })?;
                let input = MediaInput::Url(stream);
                // VODs are paced to real time; live streams pace themselves.
                let options = ReaderOptions {
                    low_latency: media.is_live,
                    realtime: !media.is_live,
                    ..ReaderOptions::default()
                };
                let mut source = ffmpeg_source(&tools, &input, options, false)?;
                source.description = format!("{} ({})", media.title, url.redacted());
                tracing::info!(title = %media.title, live = media.is_live, "opened online source");
                Ok(Box::new(source) as Box<dyn FrameSource>)
            }))
        }
        SourceSpec::Camera {
            device,
            width,
            height,
            fps,
        } => open_camera(device, *width, *height, *fps, tools),
    }
}

/// Default decode height for live cameras.
const LIVE_CAMERA_HEIGHT: u32 = 1080;

fn open_camera(
    device: &str,
    width: Option<u32>,
    height: Option<u32>,
    fps: Option<u32>,
    tools: FfmpegTools,
) -> Result<SourceOpener, SourceError> {
    if let Some(index) = device.strip_prefix("native:") {
        return open_native(index.to_owned(), width, height, fps, tools);
    }
    let input = ffmpeg_device_input(device, width, height, fps)
        .ok_or_else(|| SourceError::DeviceNotFound(device.to_owned()))?;
    Ok(Box::new(move || device_source(&tools, &input, height)))
}

/// The FFmpeg input for an `ffmpeg:<demuxer>:<device>` id (30 fps unless asked otherwise).
fn ffmpeg_device_input(
    id: &str,
    width: Option<u32>,
    height: Option<u32>,
    fps: Option<u32>,
) -> Option<MediaInput> {
    let size = width.zip(height).map(|(w, h)| Size::new(w, h));
    CaptureDevice {
        id: id.to_owned(),
        name: id.to_owned(),
        backend: DeviceBackend::Ffmpeg,
    }
    .ffmpeg_input(Some(fps.map_or(30.0, f64::from)), size)
}

/// Opens an FFmpeg capture device. AVFoundation refuses any size or rate the device does not
/// list (a 60-only virtual camera rejects 30 fps), so on macOS the request is first matched
/// against the modes the device reports.
///
/// Frames are decoded at most 1080 lines tall (or the height the user picked): a 9:16 crop
/// never needs more, and 4K raw RGB would starve the live pipeline.
fn device_source(
    tools: &FfmpegTools,
    input: &MediaInput,
    requested_height: Option<u32>,
) -> Result<Box<dyn FrameSource>, SourceError> {
    let mut input = input.clone();
    if let MediaInput::Device(device) = &mut input
        && device.demuxer == "avfoundation"
    {
        let modes = tools.avfoundation_modes(&device.device);
        if let Some((size, fps)) = choose_avfoundation_mode(&modes, device.size, device.framerate) {
            if device.size != Some(size) || device.framerate != Some(fps) {
                tracing::info!(
                    device = %device.device,
                    width = size.width,
                    height = size.height,
                    fps,
                    "using a capture mode the device supports"
                );
            }
            device.size = Some(size);
            device.framerate = Some(fps);
        }
    }
    let options = ReaderOptions {
        low_latency: true,
        max_height: Some(
            requested_height
                .unwrap_or(LIVE_CAMERA_HEIGHT)
                .max(LIVE_CAMERA_HEIGHT),
        ),
        ..ReaderOptions::default()
    };
    reader_source(tools, &input, options, false)
}

#[cfg(feature = "camera")]
fn open_native(
    index: String,
    width: Option<u32>,
    height: Option<u32>,
    fps: Option<u32>,
    tools: FfmpegTools,
) -> Result<SourceOpener, SourceError> {
    Ok(Box::new(move || {
        match super::camera::CameraSource::open(&index, width, height, fps) {
            Ok(camera) => Ok(Box::new(camera) as Box<dyn FrameSource>),
            // Permission refusals are permanent: FFmpeg would be refused too.
            Err(err) if err.is_permanent() => Err(err),
            Err(err) => {
                // nokhwa only decodes a few pixel formats; virtual cameras that send only
                // H.264 (avc1) or BGRA have no format it accepts. FFmpeg reads them all.
                let Some(input) = native_fallback_input(&index, width, height, fps) else {
                    return Err(err);
                };
                tracing::warn!(
                    error = %err,
                    input = %input.describe(),
                    "native capture cannot open this camera; reading it through FFmpeg"
                );
                device_source(&tools, &input, height)
            }
        }
    }))
}

/// The FFmpeg device that is the same camera as native `index`, found by name.
#[cfg(feature = "camera")]
fn native_fallback_input(
    index: &str,
    width: Option<u32>,
    height: Option<u32>,
    fps: Option<u32>,
) -> Option<MediaInput> {
    let name = super::camera::camera_name(index)?;
    let id = if cfg!(target_os = "macos") {
        // avfoundation reads `video:audio`; a ':' in the name would be misparsed.
        if name.contains(':') {
            return None;
        }
        format!("ffmpeg:avfoundation:{name}")
    } else if cfg!(target_os = "windows") {
        format!("ffmpeg:dshow:video={name}")
    } else {
        return None;
    };
    ffmpeg_device_input(&id, width, height, fps)
}

#[cfg(not(feature = "camera"))]
fn open_native(
    _index: String,
    _width: Option<u32>,
    _height: Option<u32>,
    _fps: Option<u32>,
    _tools: FfmpegTools,
) -> Result<SourceOpener, SourceError> {
    Err(SourceError::Unsupported(String::from(
        "this build has no native camera support; pick an FFmpeg device instead",
    )))
}

/// Duration helper for callers converting clip ranges into progress estimates.
pub fn expected_frames(
    info_duration: Option<f64>,
    clip: Option<ClipRange>,
    fps: f64,
) -> Option<u64> {
    let duration = match clip {
        Some(c) => c.effective_duration(info_duration)?,
        None => info_duration?,
    };
    Some((Duration::from_secs_f64(duration.max(0.0)).as_secs_f64() * fps).round() as u64)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn tools() -> FfmpegTools {
        FfmpegTools::new(
            PathBuf::from("/nonexistent/ffmpeg"),
            PathBuf::from("/nonexistent/ffprobe"),
        )
    }

    #[test]
    fn rejects_bad_specs_before_connecting() {
        let bad_url = SourceSpec::Stream {
            url: String::from("file:///etc/passwd"),
        };
        assert!(matches!(
            open_source(&bad_url, &tools(), None),
            Err(SourceError::Media(MediaError::Url(_)))
        ));
        let page = SourceSpec::Stream {
            url: String::from("https://www.youtube.com/watch?v=x"),
        };
        assert!(matches!(
            open_source(&page, &tools(), None),
            Err(SourceError::Unsupported(_))
        ));
        let online = SourceSpec::Online {
            url: String::from("https://www.youtube.com/watch?v=x"),
            format: None,
        };
        assert!(matches!(
            open_source(&online, &tools(), None),
            Err(SourceError::Media(MediaError::ToolNotFound { .. }))
        ));
        let missing = SourceSpec::File {
            path: PathBuf::from("/definitely/missing.mp4"),
            clip: None,
            looped: false,
        };
        assert!(open_source(&missing, &tools(), None).is_err());
        let device = SourceSpec::Camera {
            device: String::from("ffmpeg:lavfi:testsrc"),
            width: None,
            height: None,
            fps: None,
        };
        assert!(matches!(
            open_source(&device, &tools(), None),
            Err(SourceError::DeviceNotFound(_))
        ));
    }

    #[test]
    fn frame_estimates() {
        assert_eq!(expected_frames(Some(10.0), None, 30.0), Some(300));
        assert_eq!(
            expected_frames(
                Some(10.0),
                Some(ClipRange::new(2.0, Some(4.0)).unwrap()),
                25.0
            ),
            Some(50)
        );
        assert_eq!(expected_frames(None, None, 30.0), None);
    }
}
