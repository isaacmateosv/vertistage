//! ONNX Runtime detector backend (`ort`).
//!
//! One process-wide ONNX Runtime environment is created lazily. Sessions register the hardware
//! execution providers for the requested [`ExecutionProvider`]; ONNX Runtime falls back to the
//! CPU provider when none of them initialise.
//!
//! On Intel macOS no prebuilt ONNX Runtime exists, so `libonnxruntime.dylib` (>= 1.17) is
//! loaded at runtime — see [`set_runtime_library`] and the `VERTISTAGE_ORT_DYLIB` variable.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use ort::environment::Environment;
use ort::ep::ExecutionProviderDispatch;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::TensorRef;

use super::letterbox::Preprocessor;
use super::postprocess::{OutputLayout, decode, nms};
use super::{
    DetectError, Detection, Detector, DetectorSettings, ExecutionProvider, ModelFamily,
    mask_to_zone,
};
use crate::frame::Frame;
use crate::geometry::PixelRect;

static ENVIRONMENT: OnceLock<Result<Environment, String>> = OnceLock::new();
static RUNTIME_LIBRARY: OnceLock<PathBuf> = OnceLock::new();

/// Sets the ONNX Runtime shared library to load on builds that load it dynamically (Intel
/// macOS). Must be called before the first detector is created; returns `false` if a path was
/// already set. Other builds link ONNX Runtime statically and ignore the path.
pub fn set_runtime_library(path: PathBuf) -> bool {
    RUNTIME_LIBRARY.set(path).is_ok()
}

fn environment() -> Result<Environment, DetectError> {
    ENVIRONMENT
        .get_or_init(build_environment)
        .clone()
        .map_err(DetectError::RuntimeUnavailable)
}

#[cfg(not(all(target_os = "macos", target_arch = "x86_64")))]
fn build_environment() -> Result<Environment, String> {
    ort::init()
        .with_name("vertistage")
        .build()
        .map_err(|err| err.to_string())
}

#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
fn build_environment() -> Result<Environment, String> {
    let path = runtime_library_path().ok_or_else(|| {
        String::from(
            "libonnxruntime.dylib (ONNX Runtime >= 1.17, x86_64) was not found; place it next to \
             the executable or set VERTISTAGE_ORT_DYLIB",
        )
    })?;
    tracing::info!(path = %path.display(), "loading ONNX Runtime dynamically");
    ort::init_from(&path)
        .map_err(|err| err.to_string())?
        .with_name("vertistage")
        .build()
        .map_err(|err| err.to_string())
}

/// Search order: explicit path, `VERTISTAGE_ORT_DYLIB`, `ORT_DYLIB_PATH`, next to the executable
/// (and the app bundle's Frameworks/Resources), then MacPorts and Homebrew prefixes.
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
fn runtime_library_path() -> Option<PathBuf> {
    if let Some(path) = RUNTIME_LIBRARY.get() {
        return Some(path.clone());
    }
    let mut candidates: Vec<PathBuf> = ["VERTISTAGE_ORT_DYLIB", "ORT_DYLIB_PATH"]
        .iter()
        .filter_map(|var| std::env::var_os(var).map(PathBuf::from))
        .collect();
    if let Some(dir) = std::env::current_exe()
        .ok()
        .as_deref()
        .and_then(Path::parent)
    {
        candidates.push(dir.join("libonnxruntime.dylib"));
        candidates.push(dir.join("../Frameworks/libonnxruntime.dylib"));
        candidates.push(dir.join("../Resources/libonnxruntime.dylib"));
    }
    candidates.push(PathBuf::from("/opt/local/lib/libonnxruntime.dylib"));
    candidates.push(PathBuf::from("/usr/local/lib/libonnxruntime.dylib"));
    candidates.into_iter().find(|path| path.is_file())
}

/// Options for creating an [`OnnxDetector`].
#[derive(Debug, Clone, PartialEq)]
pub struct OnnxOptions {
    pub execution_provider: ExecutionProvider,
    /// Input size for models with a dynamic input shape.
    pub input_size: u32,
    /// Intra-op threads; `0` lets ONNX Runtime decide.
    pub intra_threads: usize,
    /// Where CoreML may cache compiled models (speeds up subsequent launches).
    pub model_cache_dir: Option<PathBuf>,
    /// Pre- and post-processing convention of the model.
    pub family: ModelFamily,
}

impl Default for OnnxOptions {
    fn default() -> Self {
        Self {
            execution_provider: ExecutionProvider::Auto,
            input_size: 320,
            intra_threads: 0,
            model_cache_dir: None,
            family: ModelFamily::Yolo,
        }
    }
}

impl OnnxOptions {
    pub fn from_settings(settings: &DetectorSettings) -> Self {
        Self {
            execution_provider: settings.execution_provider,
            input_size: settings.input_size,
            ..Self::default()
        }
    }
}

/// A YOLO-family person detector running on ONNX Runtime.
pub struct OnnxDetector {
    session: Session,
    input_name: String,
    output_name: String,
    input_size: u32,
    fixed_input: bool,
    preprocessor: Preprocessor,
    family: ModelFamily,
    name: String,
}

impl std::fmt::Debug for OnnxDetector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OnnxDetector")
            .field("name", &self.name)
            .field("input_size", &self.input_size)
            .field("fixed_input", &self.fixed_input)
            .finish_non_exhaustive()
    }
}

fn load_error(path: &Path, err: impl std::fmt::Display) -> DetectError {
    DetectError::ModelLoad {
        path: path.to_path_buf(),
        message: err.to_string(),
    }
}

fn dispatches(options: &OnnxOptions) -> Vec<ExecutionProviderDispatch> {
    options
        .execution_provider
        .candidates()
        .into_iter()
        .filter_map(|provider| dispatch(provider, options))
        .collect()
}

fn dispatch(
    provider: ExecutionProvider,
    options: &OnnxOptions,
) -> Option<ExecutionProviderDispatch> {
    // Only one of the cfg-gated arms exists on any given target.
    let _ = options;
    match provider {
        #[cfg(target_os = "macos")]
        ExecutionProvider::CoreMl | ExecutionProvider::Metal => {
            use ort::ep::coreml::{ComputeUnits, ModelFormat};
            let units = if provider == ExecutionProvider::Metal {
                ComputeUnits::CPUAndGPU
            } else {
                ComputeUnits::All
            };
            let mut coreml = ort::ep::CoreML::default()
                .with_compute_units(units)
                .with_model_format(ModelFormat::MLProgram);
            if let Some(dir) = &options.model_cache_dir {
                coreml = coreml.with_model_cache_dir(dir.display());
            }
            Some(coreml.build())
        }
        #[cfg(target_os = "windows")]
        ExecutionProvider::DirectMl => Some(ort::ep::DirectML::default().build()),
        #[cfg(feature = "cuda")]
        ExecutionProvider::Cuda => Some(ort::ep::CUDA::default().build()),
        #[cfg(feature = "openvino")]
        ExecutionProvider::OpenVino => Some(ort::ep::OpenVINO::default().build()),
        _ => None,
    }
}

impl OnnxDetector {
    /// Loads a model and prepares a session on the preferred execution provider.
    pub fn load(model: &Path, options: &OnnxOptions) -> Result<Self, DetectError> {
        if !model.is_file() {
            return Err(DetectError::ModelNotFound(model.to_path_buf()));
        }
        let environment = environment()?;
        let mut builder = Session::builder(&environment)
            .map_err(|err| load_error(model, err))?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|err| load_error(model, err))?
            .with_execution_providers(dispatches(options))
            .map_err(|err| load_error(model, err))?;
        if options.intra_threads > 0 {
            builder = builder
                .with_intra_threads(options.intra_threads)
                .map_err(|err| load_error(model, err))?;
        }
        let session = builder
            .commit_from_file(model)
            .map_err(|err| load_error(model, err))?;

        let input = session
            .inputs()
            .first()
            .ok_or_else(|| load_error(model, "model has no inputs"))?;
        let output = session
            .outputs()
            .first()
            .ok_or_else(|| load_error(model, "model has no outputs"))?;
        let input_name = input.name().to_owned();
        let output_name = output.name().to_owned();
        // `[1, 3, H, W]` with a fixed square H = W overrides the configured size.
        let static_side = input
            .dtype()
            .tensor_shape()
            .and_then(|shape| match &shape[..] {
                [_, 3, h, w] if *h > 0 && h == w => u32::try_from(*h).ok(),
                _ => None,
            });
        let (input_size, fixed_input) = match static_side {
            Some(side) => (side, true),
            None => (options.input_size.max(32) / 32 * 32, false),
        };

        let file = model.file_name().map_or_else(
            || model.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let name = format!("{file} ({})", options.execution_provider.label());
        tracing::info!(model = %model.display(), input_size, fixed_input, provider = options.execution_provider.label(), "loaded detector");
        Ok(Self {
            session,
            input_name,
            output_name,
            input_size,
            fixed_input,
            preprocessor: Preprocessor::for_family(options.family),
            family: options.family,
            name,
        })
    }

    /// The square input side the model runs at.
    pub fn input_size(&self) -> u32 {
        self.input_size
    }

    /// Name of the model's image input tensor.
    pub fn input_name(&self) -> &str {
        &self.input_name
    }
}

impl Detector for OnnxDetector {
    fn name(&self) -> &str {
        &self.name
    }

    fn detect(
        &mut self,
        frame: &Frame,
        roi: PixelRect,
        settings: &DetectorSettings,
    ) -> Result<Vec<Detection>, DetectError> {
        let side = if self.fixed_input {
            self.input_size
        } else {
            settings.input_size.max(32) / 32 * 32
        };
        let Self {
            session,
            preprocessor,
            output_name,
            family,
            ..
        } = self;
        let (letterbox, tensor) = preprocessor.run(frame, roi, side)?;
        let s = side as usize;
        let input = TensorRef::from_array_view(([1usize, 3, s, s], tensor))
            .map_err(|err| DetectError::Inference(err.to_string()))?;
        let outputs = session
            .run(ort::inputs![input])
            .map_err(|err| DetectError::Inference(err.to_string()))?;
        let value = outputs
            .get(output_name.as_str())
            .ok_or_else(|| DetectError::Inference(format!("missing output {output_name}")))?;
        let (shape, data) = value
            .try_extract_tensor::<f32>()
            .map_err(|err| DetectError::Inference(err.to_string()))?;
        let layout = match family {
            ModelFamily::Yolo => OutputLayout::infer(&shape[..], side)?,
            ModelFamily::Yolox => OutputLayout::yolox(&shape[..], side)?,
        };
        let raw = decode(data, layout, settings)?;

        let mut detections: Vec<Detection> = nms(raw, settings.nms_iou, settings.max_detections)
            .into_iter()
            .map(|d| Detection {
                bbox: letterbox
                    .unmap(d.bbox)
                    .translate(roi.x as f32, roi.y as f32)
                    .clip_to(roi),
                ..d
            })
            .collect();
        mask_to_zone(&mut detections, roi);
        Ok(detections)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_model_is_reported_before_touching_the_runtime() {
        let err = OnnxDetector::load(
            Path::new("/definitely/not/here.onnx"),
            &OnnxOptions::default(),
        )
        .unwrap_err();
        assert!(matches!(err, DetectError::ModelNotFound(_)));
    }

    #[test]
    fn provider_dispatch_matches_compiled_providers() {
        let options = OnnxOptions::default();
        for provider in ExecutionProvider::ALL {
            let count = provider
                .candidates()
                .into_iter()
                .filter_map(|p| dispatch(p, &options))
                .count();
            assert_eq!(count, provider.candidates().len(), "{provider:?}");
        }
    }

    /// Real inference smoke test, enabled by pointing `VERTISTAGE_TEST_MODEL` at a YOLO `.onnx`
    /// (and, on Intel macOS, `VERTISTAGE_ORT_DYLIB` at an ONNX Runtime dylib).
    #[test]
    fn runs_a_real_model_when_configured() {
        let Some(model) = std::env::var_os("VERTISTAGE_TEST_MODEL").map(PathBuf::from) else {
            eprintln!("skipped: VERTISTAGE_TEST_MODEL not set");
            return;
        };
        let mut detector = OnnxDetector::load(&model, &OnnxOptions::default()).unwrap();
        let frame = Frame::solid(
            1280,
            720,
            crate::frame::PixelFormat::Rgb8,
            [90, 90, 90],
            std::time::Duration::ZERO,
        )
        .unwrap();
        let roi = PixelRect::new(0, 0, 1280, 720);
        let detections = detector
            .detect(&frame, roi, &DetectorSettings::default())
            .unwrap();
        assert!(detections.iter().all(|d| d.bbox.is_valid()));
    }

    /// YOLOX end-to-end check on a real photo, enabled with `VERTISTAGE_TEST_YOLOX` (a YOLOX
    /// `.onnx`), `VERTISTAGE_TEST_RGB` (raw RGB24 pixels) and `VERTISTAGE_TEST_RGB_SIZE`
    /// (`WIDTHxHEIGHT`). It prints what it finds so a person can compare it with the photo.
    #[test]
    fn runs_yolox_on_a_photo_when_configured() {
        let (Some(model), Some(rgb), Some(size)) = (
            std::env::var_os("VERTISTAGE_TEST_YOLOX").map(PathBuf::from),
            std::env::var_os("VERTISTAGE_TEST_RGB").map(PathBuf::from),
            std::env::var("VERTISTAGE_TEST_RGB_SIZE").ok(),
        ) else {
            eprintln!("skipped: VERTISTAGE_TEST_YOLOX / VERTISTAGE_TEST_RGB not set");
            return;
        };
        let (w, h) = size.split_once('x').unwrap();
        let (w, h): (u32, u32) = (w.parse().unwrap(), h.parse().unwrap());
        let options = OnnxOptions {
            family: ModelFamily::Yolox,
            input_size: 416,
            ..OnnxOptions::default()
        };
        let mut detector = OnnxDetector::load(&model, &options).unwrap();
        let pixels = std::fs::read(rgb).unwrap();
        let frame = Frame::new(
            w,
            h,
            crate::frame::PixelFormat::Rgb8,
            pixels,
            std::time::Duration::ZERO,
        )
        .unwrap();
        let all = DetectorSettings {
            classes: Vec::new(),
            ..DetectorSettings::default()
        };
        let detections = detector
            .detect(&frame, PixelRect::new(0, 0, w, h), &all)
            .unwrap();
        for d in &detections {
            eprintln!("class {} score {:.2} box {:?}", d.class_id, d.score, d.bbox);
        }
        assert!(!detections.is_empty(), "YOLOX found nothing in the photo");
    }
}
