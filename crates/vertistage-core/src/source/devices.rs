//! Capture-device discovery: native cameras (when built with the `camera` feature) plus the
//! devices FFmpeg sees through AVFoundation (macOS), DirectShow (Windows) or V4L2 (Linux).
//! Virtual cameras (Canon EOS Webcam Utility, Camo, EpocCam, Iriun, DroidCam, OBS Virtual
//! Camera) and Continuity Camera appear here like any other device.

use std::time::Duration;

use serde::Serialize;

use crate::media::ffmpeg::{DeviceInput, FfmpegTools, MediaInput};
use crate::media::process::run_with_timeout;

/// Which backend opens a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceBackend {
    /// nokhwa (AVFoundation / Media Foundation / V4L2 directly).
    Native,
    /// FFmpeg device demuxer.
    Ffmpeg,
}

/// A capture device. `id` is stable for the session and used in [`super::SourceSpec::Camera`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureDevice {
    /// `native:<index>` or `ffmpeg:<demuxer>:<device>`.
    pub id: String,
    pub name: String,
    pub backend: DeviceBackend,
}

impl CaptureDevice {
    /// The FFmpeg input for `ffmpeg:` devices.
    pub fn ffmpeg_input(
        &self,
        fps: Option<f64>,
        size: Option<crate::geometry::Size>,
    ) -> Option<MediaInput> {
        let rest = self.id.strip_prefix("ffmpeg:")?;
        let (demuxer, device) = rest.split_once(':')?;
        let demuxer = match demuxer {
            "avfoundation" => "avfoundation",
            "dshow" => "dshow",
            "v4l2" => "v4l2",
            _ => return None,
        };
        Some(MediaInput::Device(DeviceInput {
            demuxer,
            device: device.to_owned(),
            framerate: fps,
            size,
        }))
    }
}

/// Lists every capture device found. Native devices come first; FFmpeg devices with the same
/// name are skipped to avoid duplicates.
pub fn list_capture_devices(tools: Option<&FfmpegTools>) -> Vec<CaptureDevice> {
    let mut devices = native_devices();
    if let Some(tools) = tools {
        for device in ffmpeg_devices(tools) {
            if !devices
                .iter()
                .any(|d| d.name.eq_ignore_ascii_case(&device.name))
            {
                devices.push(device);
            }
        }
    }
    devices
}

#[cfg(feature = "camera")]
fn native_devices() -> Vec<CaptureDevice> {
    match super::camera::list_cameras() {
        Ok(cameras) => cameras,
        Err(err) => {
            tracing::warn!(error = %err, "native camera enumeration failed");
            Vec::new()
        }
    }
}

#[cfg(not(feature = "camera"))]
fn native_devices() -> Vec<CaptureDevice> {
    Vec::new()
}

/// Devices visible to FFmpeg on this OS.
pub fn ffmpeg_devices(tools: &FfmpegTools) -> Vec<CaptureDevice> {
    if cfg!(target_os = "linux") {
        return v4l2_devices();
    }
    let args: &[&str] = if cfg!(target_os = "macos") {
        &[
            "-hide_banner",
            "-f",
            "avfoundation",
            "-list_devices",
            "true",
            "-i",
            "",
        ]
    } else if cfg!(target_os = "windows") {
        &[
            "-hide_banner",
            "-list_devices",
            "true",
            "-f",
            "dshow",
            "-i",
            "dummy",
        ]
    } else {
        return Vec::new();
    };
    // Listing "fails" by design (no input is opened); the device list is on stderr.
    match run_with_timeout(
        tools.ffmpeg_command().args(args),
        "ffmpeg",
        Duration::from_secs(10),
    ) {
        Ok(output) => {
            let text = String::from_utf8_lossy(&output.stderr);
            if cfg!(target_os = "macos") {
                parse_avfoundation(&text)
            } else {
                parse_dshow(&text)
            }
        }
        Err(err) => {
            tracing::warn!(error = %err, "ffmpeg device listing failed");
            Vec::new()
        }
    }
}

/// Parses `ffmpeg -f avfoundation -list_devices true -i ""` output (video devices only, screen
/// capture excluded).
pub fn parse_avfoundation(text: &str) -> Vec<CaptureDevice> {
    let mut in_video = false;
    let mut devices = Vec::new();
    for line in text.lines() {
        let Some((_, message)) = line.split_once("] ") else {
            continue;
        };
        if message.contains("AVFoundation video devices") {
            in_video = true;
            continue;
        }
        if message.contains("AVFoundation audio devices") {
            in_video = false;
            continue;
        }
        if !in_video {
            continue;
        }
        let Some(rest) = message.strip_prefix('[') else {
            continue;
        };
        let Some((index, name)) = rest.split_once("] ") else {
            continue;
        };
        if index.parse::<u32>().is_ok() && !name.starts_with("Capture screen") {
            // FFmpeg 8+ appends `  [uid:…]`; without stripping it the native twin of the
            // same camera is not recognised and every device is listed twice.
            let name = match name.rsplit_once("[uid:") {
                Some((base, uid)) if uid.trim_end().ends_with(']') => base,
                _ => name,
            };
            devices.push(CaptureDevice {
                id: format!("ffmpeg:avfoundation:{index}"),
                name: name.trim().to_owned(),
                backend: DeviceBackend::Ffmpeg,
            });
        }
    }
    devices
}

/// Parses `ffmpeg -list_devices true -f dshow -i dummy` output (video devices only).
pub fn parse_dshow(text: &str) -> Vec<CaptureDevice> {
    text.lines()
        .filter(|line| line.trim_end().ends_with("(video)"))
        .filter_map(|line| {
            let start = line.find('"')? + 1;
            let end = start + line[start..].find('"')?;
            let name = &line[start..end];
            (!name.is_empty()).then(|| CaptureDevice {
                id: format!("ffmpeg:dshow:video={name}"),
                name: name.to_owned(),
                backend: DeviceBackend::Ffmpeg,
            })
        })
        .collect()
}

/// `/dev/videoN` capture nodes with names from sysfs.
fn v4l2_devices() -> Vec<CaptureDevice> {
    let Ok(entries) = std::fs::read_dir("/sys/class/video4linux") else {
        return Vec::new();
    };
    let mut devices: Vec<CaptureDevice> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let node = entry.file_name().to_string_lossy().into_owned();
            node.starts_with("video").then_some(())?;
            let name = std::fs::read_to_string(entry.path().join("name"))
                .map(|n| n.trim().to_owned())
                .unwrap_or_else(|_| node.clone());
            Some(CaptureDevice {
                id: format!("ffmpeg:v4l2:/dev/{node}"),
                name,
                backend: DeviceBackend::Ffmpeg,
            })
        })
        .collect();
    devices.sort_by(|a, b| a.id.cmp(&b.id));
    devices
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_avfoundation_listing() {
        let text = "\
[AVFoundation indev @ 0x7fa1] AVFoundation video devices:
[AVFoundation indev @ 0x7fa1] [0] FaceTime HD Camera
[AVFoundation indev @ 0x7fa1] [1] EOS Webcam Utility
[AVFoundation indev @ 0x7fa1] [2] iPhone Camera
[AVFoundation indev @ 0x7fa1] [3] Capture screen 0
[AVFoundation indev @ 0x7fa1] AVFoundation audio devices:
[AVFoundation indev @ 0x7fa1] [0] MacBook Pro Microphone
: Input/output error";
        let devices = parse_avfoundation(text);
        let names: Vec<&str> = devices.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(
            names,
            ["FaceTime HD Camera", "EOS Webcam Utility", "iPhone Camera"]
        );
        assert_eq!(devices[1].id, "ffmpeg:avfoundation:1");
        // FFmpeg 8+ listing format.
        let with_uid = parse_avfoundation(
            "[AVFoundation indev @ 0x78] AVFoundation video devices:
[AVFoundation indev @ 0x78] [0] Webcam Plus  [uid:E33667AA-5460-4E95-B74D-C236198C2B3F]
[AVFoundation indev @ 0x78] [1] Capture screen 0
[AVFoundation indev @ 0x78] AVFoundation audio devices:",
        );
        assert_eq!(with_uid.len(), 1);
        assert_eq!(with_uid[0].name, "Webcam Plus");
        assert_eq!(with_uid[0].id, "ffmpeg:avfoundation:0");
        let input = devices[1].ffmpeg_input(Some(30.0), None).unwrap();
        assert!(
            matches!(input, MediaInput::Device(DeviceInput { demuxer: "avfoundation", ref device, framerate: Some(fps), .. }) if device == "1" && fps == 30.0)
        );
    }

    #[test]
    fn parses_dshow_listing() {
        let text = "\
[dshow @ 000001] \"Integrated Camera\" (video)
[dshow @ 000001]   Alternative name \"@device_pnp_\\\\?\\usb#vid_04f2\"
[dshow @ 000001] \"OBS Virtual Camera\" (video)
[dshow @ 000001] \"Microphone (Realtek)\" (audio)";
        let devices = parse_dshow(text);
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].id, "ffmpeg:dshow:video=Integrated Camera");
        assert_eq!(devices[1].name, "OBS Virtual Camera");
    }

    #[test]
    fn rejects_unknown_device_ids() {
        let device = CaptureDevice {
            id: String::from("ffmpeg:lavfi:testsrc"),
            name: String::from("x"),
            backend: DeviceBackend::Ffmpeg,
        };
        assert!(
            device.ffmpeg_input(None, None).is_none(),
            "only real capture demuxers are allowed"
        );
    }
}
