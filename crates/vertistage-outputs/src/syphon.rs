//! Syphon server (macOS): publishes the vertical output as a shared Metal / IOSurface texture
//! that OBS ("Syphon Client" source), Resolume, MadMapper and friends read without copies.
//!
//! `Syphon.framework` is loaded at runtime — from `VertiStage.app/Contents/Frameworks`,
//! `VERTISTAGE_SYPHON_FRAMEWORK` or the system framework folders — so builds never link against
//! it. Bundle a framework built from Syphon-Framework commit `71351d4` (PR #103) or newer: older
//! builds publish blank frames to OBS 32's Metal renderer (see `scripts/build-syphon.sh`).

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;

use objc2::msg_send;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject, ProtocolObject};
use objc2_foundation::{NSBundle, NSPoint, NSRect, NSSize, NSString};
use objc2_metal::{
    MTLCommandBuffer, MTLCommandQueue, MTLCreateSystemDefaultDevice, MTLDevice, MTLOrigin,
    MTLPixelFormat, MTLRegion, MTLSize, MTLTexture, MTLTextureDescriptor, MTLTextureUsage,
};
use thiserror::Error;
use vertistage_core::frame::{Frame, PixelFormat};
use vertistage_core::live::{FrameSink, SinkError};

/// Default Syphon server name shown in OBS.
pub const DEFAULT_SERVER_NAME: &str = "VertiStage Live";
/// Environment variable pointing at a `Syphon.framework` directory.
pub const FRAMEWORK_ENV: &str = "VERTISTAGE_SYPHON_FRAMEWORK";

#[derive(Debug, Error)]
pub enum SyphonError {
    #[error(
        "Syphon.framework was not found (bundle it in the app's Frameworks folder or set {FRAMEWORK_ENV})"
    )]
    FrameworkMissing,
    #[error("no Metal device is available")]
    NoMetalDevice,
    #[error("Syphon server could not be created")]
    ServerFailed,
    #[error("Metal texture allocation failed for {0}×{1}")]
    TextureFailed(u32, u32),
}

/// Candidate framework locations, most specific first.
fn framework_candidates() -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = std::env::var_os(FRAMEWORK_ENV)
        .map(PathBuf::from)
        .into_iter()
        .collect();
    if let Some(exe_dir) = std::env::current_exe()
        .ok()
        .as_deref()
        .and_then(Path::parent)
    {
        candidates.push(exe_dir.join("../Frameworks/Syphon.framework"));
        candidates.push(exe_dir.join("Syphon.framework"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        candidates.push(PathBuf::from(home).join("Library/Frameworks/Syphon.framework"));
    }
    candidates.push(PathBuf::from("/Library/Frameworks/Syphon.framework"));
    candidates
}

fn server_class() -> Option<&'static AnyClass> {
    AnyClass::get(c"SyphonMetalServer")
}

/// Loads Syphon.framework (once) and returns whether `SyphonMetalServer` is available.
pub fn load_framework() -> bool {
    if server_class().is_some() {
        return true;
    }
    for path in framework_candidates() {
        if !path.is_dir() {
            continue;
        }
        let loaded = autoreleasepool(|_| {
            NSBundle::bundleWithPath(&NSString::from_str(&path.to_string_lossy())).is_some_and(
                |bundle| {
                    // SAFETY: loading a framework bundle found on disk; Syphon has no load-time
                    // side effects beyond registering its Objective-C classes.
                    unsafe { bundle.load() }
                },
            )
        });
        if loaded && server_class().is_some() {
            tracing::info!(path = %path.display(), "loaded Syphon.framework");
            return true;
        }
    }
    false
}

/// A retained Metal texture.
type Texture = Retained<ProtocolObject<dyn MTLTexture>>;

/// A Syphon server publishing every frame it receives.
pub struct SyphonSink {
    name: String,
    server: Retained<AnyObject>,
    device: Retained<ProtocolObject<dyn MTLDevice>>,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    texture: Option<(Texture, u32, u32)>,
    scratch: Vec<u8>,
}

// SAFETY: the sink owns its Syphon server and Metal objects exclusively; Metal devices, queues
// and textures are thread-safe, and the server is only ever messaged by whichever single thread
// currently owns the sink (moving the sink between threads is allowed, sharing it is not).
unsafe impl Send for SyphonSink {}

impl SyphonSink {
    /// Starts a Syphon server called `name` on the system Metal device.
    pub fn new(name: &str) -> Result<Self, SyphonError> {
        if !load_framework() {
            return Err(SyphonError::FrameworkMissing);
        }
        let class = server_class().ok_or(SyphonError::FrameworkMissing)?;
        let device = MTLCreateSystemDefaultDevice().ok_or(SyphonError::NoMetalDevice)?;
        let queue = device.newCommandQueue().ok_or(SyphonError::NoMetalDevice)?;
        let server_name = NSString::from_str(name);
        let nil: Option<&AnyObject> = None;
        // SAFETY: `-[SyphonMetalServer initWithName:device:options:]` takes an NSString, an
        // `id<MTLDevice>` and an optional NSDictionary; the argument types match and the
        // allocated object is consumed by the init call.
        let server: Option<Retained<AnyObject>> = unsafe {
            msg_send![msg_send![class, alloc], initWithName: &*server_name, device: &*device, options: nil]
        };
        let server = server.ok_or(SyphonError::ServerFailed)?;
        tracing::info!(name, "Syphon server started");
        Ok(Self {
            name: format!("Syphon \"{name}\""),
            server,
            device,
            queue,
            texture: None,
            scratch: Vec::new(),
        })
    }

    fn texture_for(&mut self, width: u32, height: u32) -> Result<Texture, SyphonError> {
        let reusable = self
            .texture
            .as_ref()
            .is_some_and(|(_, w, h)| *w == width && *h == height);
        if !reusable {
            // SAFETY: plain descriptor factory call with valid dimensions.
            let descriptor = unsafe {
                MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                    MTLPixelFormat::BGRA8Unorm,
                    width as usize,
                    height as usize,
                    false,
                )
            };
            descriptor.setUsage(MTLTextureUsage::ShaderRead);
            let texture = self
                .device
                .newTextureWithDescriptor(&descriptor)
                .ok_or(SyphonError::TextureFailed(width, height))?;
            self.texture = Some((texture, width, height));
        }
        self.texture
            .as_ref()
            .map(|(t, _, _)| t.clone())
            .ok_or(SyphonError::TextureFailed(width, height))
    }

    fn publish(&mut self, frame: &Frame) -> Result<(), SinkError> {
        let (width, height) = (frame.width(), frame.height());
        let stride = width as usize * 4;
        let pixels: Vec<u8> = if frame.format() == PixelFormat::Bgra8 {
            frame.data().to_vec()
        } else {
            let (r, g, b) = frame.format().rgb_offsets();
            let bpp = frame.format().bytes_per_pixel();
            let mut out = std::mem::take(&mut self.scratch);
            out.clear();
            out.reserve(stride * height as usize);
            for px in frame.data().chunks_exact(bpp) {
                out.extend_from_slice(&[px[b], px[g], px[r], 255]);
            }
            out
        };
        let result = autoreleasepool(|_| -> Result<(), SinkError> {
            let texture = self
                .texture_for(width, height)
                .map_err(|e| SinkError::Failed(e.to_string()))?;
            let region = MTLRegion {
                origin: MTLOrigin { x: 0, y: 0, z: 0 },
                size: MTLSize {
                    width: width as usize,
                    height: height as usize,
                    depth: 1,
                },
            };
            let bytes = NonNull::new(pixels.as_ptr().cast_mut().cast::<c_void>())
                .ok_or_else(|| SinkError::Failed(String::from("empty frame")))?;
            // SAFETY: `pixels` holds `stride × height` BGRA bytes matching the texture's size
            // and format, and outlives this synchronous copy.
            unsafe {
                texture.replaceRegion_mipmapLevel_withBytes_bytesPerRow(region, 0, bytes, stride)
            };
            let command_buffer = self
                .queue
                .commandBuffer()
                .ok_or_else(|| SinkError::Failed(String::from("no Metal command buffer")))?;
            let rect = NSRect::new(
                NSPoint::new(0.0, 0.0),
                NSSize::new(f64::from(width), f64::from(height)),
            );
            // SAFETY: `-[SyphonMetalServer publishFrameTexture:onCommandBuffer:imageRegion:flipped:]`
            // takes `id<MTLTexture>`, `id<MTLCommandBuffer>`, NSRect and BOOL, exactly as passed.
            let () = unsafe {
                msg_send![&*self.server, publishFrameTexture: &*texture, onCommandBuffer: &*command_buffer, imageRegion: rect, flipped: false]
            };
            command_buffer.commit();
            Ok(())
        });
        if frame.format() != PixelFormat::Bgra8 {
            self.scratch = pixels;
        }
        result
    }
}

impl FrameSink for SyphonSink {
    fn name(&self) -> &str {
        &self.name
    }

    fn send(&mut self, frame: &Frame) -> Result<(), SinkError> {
        self.publish(frame)
    }

    fn close(&mut self) {
        // SAFETY: `-[SyphonServer stop]` takes no arguments and may be called more than once.
        let () = unsafe { msg_send![&*self.server, stop] };
    }
}

impl Drop for SyphonSink {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn publishes_or_reports_a_missing_framework() {
        match SyphonSink::new("VertiStage Test") {
            Ok(mut sink) => {
                let frame =
                    Frame::solid(108, 192, PixelFormat::Rgb8, [10, 200, 30], Duration::ZERO)
                        .unwrap();
                for _ in 0..3 {
                    sink.send(&frame).unwrap();
                }
                sink.close();
            }
            Err(SyphonError::FrameworkMissing) => {
                eprintln!("skipped publish: Syphon.framework not installed")
            }
            Err(other) => panic!("unexpected Syphon error: {other}"),
        }
    }

    #[test]
    fn candidates_include_the_app_bundle() {
        assert!(
            framework_candidates()
                .iter()
                .any(|p| p.ends_with("Frameworks/Syphon.framework"))
        );
    }
}
