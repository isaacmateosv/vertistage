//! Native camera capture through nokhwa (AVFoundation on macOS, Media Foundation on Windows,
//! V4L2 on Linux) — webcams, HDMI capture cards (Cam Link, ATEM Mini), Android UVC mode and
//! virtual cameras exposed by phone and DSLR utilities.

use std::time::Duration;

use nokhwa::pixel_format::RgbFormat;
use nokhwa::utils::{
    ApiBackend, CameraFormat, CameraIndex, FrameFormat, RequestedFormat, RequestedFormatType,
    Resolution,
};
use nokhwa::{Camera, NokhwaError, query};

use super::devices::{CaptureDevice, DeviceBackend};
use super::{FrameSource, SourceError};
use crate::frame::{Frame, PixelFormat, frame_len};
use crate::geometry::Size;

fn camera_error(err: NokhwaError) -> SourceError {
    SourceError::Camera(err.to_string())
}

/// Native cameras, as `native:<index>` devices.
pub fn list_cameras() -> Result<Vec<CaptureDevice>, SourceError> {
    let cameras = query(ApiBackend::Auto).map_err(camera_error)?;
    Ok(cameras
        .iter()
        .map(|info| CaptureDevice {
            id: format!("native:{}", info.index().as_string()),
            name: info.human_name(),
            backend: DeviceBackend::Native,
        })
        .collect())
}

/// The name of native camera `index` (as in its `native:<index>` id), if it is connected.
pub fn camera_name(index: &str) -> Option<String> {
    let cameras = query(ApiBackend::Auto).ok()?;
    cameras
        .iter()
        .find(|info| info.index().as_string() == index)
        .map(|info| info.human_name())
}

/// Asks the OS for camera access (shows the macOS permission prompt; immediate elsewhere).
pub fn request_permission(on_complete: impl Fn(bool) + Send + Sync + 'static) {
    nokhwa::nokhwa_initialize(on_complete);
}

/// How long to wait for the user to answer the camera permission prompt.
const PERMISSION_TIMEOUT: Duration = Duration::from_secs(120);

/// Makes sure the OS lets this process use cameras, asking the user when needed (the macOS
/// prompt; immediate elsewhere). Runs on the capture thread, so waiting never blocks the UI.
fn ensure_camera_access() -> Result<(), SourceError> {
    if nokhwa::nokhwa_check() {
        return Ok(());
    }
    let (tx, rx) = std::sync::mpsc::channel();
    request_permission(move |granted| {
        let _ = tx.send(granted);
    });
    match rx.recv_timeout(PERMISSION_TIMEOUT) {
        Ok(true) => Ok(()),
        // Permanent: reconnecting cannot help until the user changes the setting.
        Ok(false) => Err(SourceError::Unsupported(String::from(
            "camera access is off for VertiStage: allow it in System Settings → Privacy & \
             Security → Camera, then start again",
        ))),
        // Also permanent: FFmpeg would wait on the same prompt, and retrying in a loop only
        // stacks prompts. The user answers it and presses Start again.
        Err(_) => Err(SourceError::Unsupported(String::from(
            "macOS is still waiting for camera permission: click Allow in the prompt (or turn \
             VertiStage on in System Settings → Privacy & Security → Camera), then start again",
        ))),
    }
}

/// An open native camera stream.
pub struct CameraSource {
    camera: Camera,
    name: String,
    size: Size,
    fps: f64,
}

impl CameraSource {
    /// Opens `index` (a number or a backend-specific id) at the closest supported mode.
    pub fn open(
        index: &str,
        width: Option<u32>,
        height: Option<u32>,
        fps: Option<u32>,
    ) -> Result<Self, SourceError> {
        ensure_camera_access()?;
        let index = index.parse::<u32>().map_or_else(
            |_| CameraIndex::String(index.to_owned()),
            CameraIndex::Index,
        );
        let request = match (width, height) {
            (Some(w), Some(h)) => RequestedFormatType::Closest(CameraFormat::new(
                Resolution::new(w, h),
                FrameFormat::MJPEG,
                fps.unwrap_or(30),
            )),
            _ => match fps {
                Some(fps) => RequestedFormatType::HighestFrameRate(fps),
                None => RequestedFormatType::AbsoluteHighestResolution,
            },
        };
        let mut camera =
            Camera::new(index, RequestedFormat::new::<RgbFormat>(request)).map_err(camera_error)?;
        camera.open_stream().map_err(camera_error)?;
        let resolution = camera.resolution();
        Ok(Self {
            name: camera.info().human_name(),
            size: Size::new(resolution.width(), resolution.height()),
            fps: f64::from(camera.frame_rate().max(1)),
            camera,
        })
    }
}

impl FrameSource for CameraSource {
    fn describe(&self) -> String {
        self.name.clone()
    }

    fn size(&self) -> Size {
        self.size
    }

    fn fps(&self) -> f64 {
        self.fps
    }

    fn next_frame(&mut self) -> Result<Option<Frame>, SourceError> {
        let buffer = self.camera.frame().map_err(camera_error)?;
        let resolution = buffer.resolution();
        let (w, h) = (resolution.width(), resolution.height());
        let mut data = vec![0u8; frame_len(w, h, PixelFormat::Rgb8)];
        buffer
            .decode_image_to_buffer::<RgbFormat>(&mut data)
            .map_err(camera_error)?;
        Ok(Some(
            Frame::new(w, h, PixelFormat::Rgb8, data, Duration::ZERO)
                .map_err(crate::media::MediaError::from)?,
        ))
    }
}

impl Drop for CameraSource {
    fn drop(&mut self) {
        if let Err(err) = self.camera.stop_stream() {
            tracing::debug!(error = %err, "camera stream did not stop cleanly");
        }
    }
}
