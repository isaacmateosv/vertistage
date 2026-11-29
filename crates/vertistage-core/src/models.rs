//! Detector models: a local model store with SHA-256 verification, an optional manifest (as
//! produced by `docker/model-forge`) for one-click downloads, and the detector factory.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::detect::{DetectError, Detector, DetectorSettings, FixedFramingDetector, ModelFamily};
use crate::net::{self, DownloadError};
use crate::schema::{self, SchemaError};

/// Current manifest schema version.
pub const MANIFEST_SCHEMA_VERSION: u32 = 1;
/// Model id selecting fixed framing (no AI detector).
pub const FIXED_FRAMING_MODEL: &str = "none";
/// Built-in model new profiles use; until it is downloaded they fall back to fixed framing.
pub const DEFAULT_MODEL: &str = "yolox-nano";
const MAX_MODEL_BYTES: u64 = 512 * 1024 * 1024;

/// One downloadable model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelEntry {
    /// Id used in profiles (`detector.model`), e.g. `yolox-nano`.
    pub id: String,
    /// File name inside the model store.
    pub file: String,
    /// Lowercase hex SHA-256 of the file.
    pub sha256: String,
    /// HTTPS download location, if the model may be fetched automatically.
    #[serde(default)]
    pub url: Option<String>,
    pub input_size: u32,
    #[serde(default)]
    pub precision: String,
    /// SPDX license of the weights (shown before downloading).
    pub license: String,
    #[serde(default)]
    pub description: String,
    /// Pre- and post-processing convention (`yolo` unless stated).
    #[serde(default)]
    pub family: ModelFamily,
    /// Download size in bytes, for progress display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
}

/// `models-manifest.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelManifest {
    pub schema_version: u32,
    pub models: Vec<ModelEntry>,
}

#[derive(Debug, Error)]
pub enum ModelError {
    #[error(
        "model {0:?} is not installed; import an .onnx file or download it from the model manager"
    )]
    NotInstalled(String),
    #[error(
        "model {id} failed verification (expected SHA-256 {expected}, got {actual}); delete it and download again"
    )]
    Corrupt {
        id: String,
        expected: String,
        actual: String,
    },
    #[error("model {0:?} has no download location")]
    NotDownloadable(String),
    #[error("invalid model manifest: {0}")]
    Manifest(String),
    #[error(transparent)]
    Schema(#[from] SchemaError),
    #[error(transparent)]
    Download(#[from] DownloadError),
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
}

impl ModelManifest {
    pub fn from_json(text: &str) -> Result<Self, ModelError> {
        let raw: serde_json::Value =
            serde_json::from_str(text).map_err(|e| ModelError::Manifest(e.to_string()))?;
        let upgraded = schema::upgrade(raw, "model manifest", MANIFEST_SCHEMA_VERSION, &[])?;
        let manifest: Self =
            serde_json::from_value(upgraded).map_err(|e| ModelError::Manifest(e.to_string()))?;
        for entry in &manifest.models {
            let valid_hash =
                entry.sha256.len() == 64 && entry.sha256.chars().all(|c| c.is_ascii_hexdigit());
            let valid_file = !entry.file.is_empty()
                && !entry.file.contains(['/', '\\'])
                && !entry.file.starts_with('.');
            if !valid_hash
                || !valid_file
                || entry
                    .url
                    .as_deref()
                    .is_some_and(|u| !u.starts_with("https://"))
            {
                return Err(ModelError::Manifest(format!(
                    "invalid entry {:?}",
                    entry.id
                )));
            }
        }
        Ok(manifest)
    }

    pub fn find(&self, id: &str) -> Option<&ModelEntry> {
        self.models.iter().find(|m| m.id == id)
    }

    /// Models VertiStage can download in one click: Megvii's official YOLOX releases
    /// (Apache-2.0), pinned by SHA-256. User manifests may add more.
    pub fn builtin() -> Self {
        const RELEASE: &str =
            "https://github.com/Megvii-BaseDetection/YOLOX/releases/download/0.1.1rc0";
        let entry =
            |id: &str, file: &str, sha256: &str, bytes: u64, description: &str| ModelEntry {
                id: id.to_owned(),
                file: file.to_owned(),
                sha256: sha256.to_owned(),
                url: Some(format!("{RELEASE}/{file}")),
                input_size: 416,
                precision: String::from("fp32"),
                license: String::from("Apache-2.0"),
                description: description.to_owned(),
                family: ModelFamily::Yolox,
                bytes: Some(bytes),
            };
        Self {
            schema_version: MANIFEST_SCHEMA_VERSION,
            models: vec![
                entry(
                    DEFAULT_MODEL,
                    "yolox_nano.onnx",
                    "c789161ed43c8269fcd4e67c67eeeb4e80c622da2eb296a20bc6007bd18a0b7d",
                    3_659_407,
                    "YOLOX-Nano by Megvii: 3.7 MB, fast enough for live tracking on any computer.",
                ),
                entry(
                    "yolox-tiny",
                    "yolox_tiny.onnx",
                    "427cc366d34e27ff7a03e2899b5e3671425c262ea2291f88bb942bc1cc70b0f7",
                    20_219_662,
                    "YOLOX-Tiny by Megvii: 20 MB, more accurate; best on Apple Silicon or a GPU.",
                ),
            ],
        }
    }
}

/// An installed model.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledModel {
    pub id: String,
    pub path: PathBuf,
    pub bytes: u64,
}

/// The directory holding `.onnx` models.
#[derive(Debug, Clone)]
pub struct ModelStore {
    dir: PathBuf,
    manifest: Option<ModelManifest>,
}

impl ModelStore {
    pub fn new(dir: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(&dir)?;
        Ok(Self {
            dir,
            manifest: Some(ModelManifest::builtin()),
        })
    }

    /// Adds a user manifest's models to the built-in ones; an entry with a built-in id
    /// replaces it.
    #[must_use]
    pub fn with_manifest(mut self, manifest: ModelManifest) -> Self {
        let mut merged = self.manifest.take().unwrap_or_else(ModelManifest::builtin);
        for entry in manifest.models {
            merged.models.retain(|m| m.id != entry.id);
            merged.models.push(entry);
        }
        self.manifest = Some(merged);
        self
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn manifest(&self) -> Option<&ModelManifest> {
        self.manifest.as_ref()
    }

    /// Resolves a profile's model reference: an existing `.onnx` path, a manifest id (verified
    /// against its SHA-256 once per process), or `<store>/<id>.onnx`.
    pub fn resolve(&self, model: &str) -> Result<PathBuf, ModelError> {
        let as_path = Path::new(model);
        if as_path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("onnx"))
            && as_path.is_file()
        {
            return Ok(as_path.to_path_buf());
        }
        if let Some(entry) = self.manifest.as_ref().and_then(|m| m.find(model)) {
            let path = self.dir.join(&entry.file);
            if !path.is_file() {
                return Err(ModelError::NotInstalled(model.to_owned()));
            }
            let actual = net::sha256_file(&path)?;
            if !actual.eq_ignore_ascii_case(&entry.sha256) {
                return Err(ModelError::Corrupt {
                    id: model.to_owned(),
                    expected: entry.sha256.clone(),
                    actual,
                });
            }
            return Ok(path);
        }
        let safe_id = !model.is_empty()
            && model
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            && !model.starts_with('.');
        let candidate = self.dir.join(format!("{model}.onnx"));
        if safe_id && candidate.is_file() {
            return Ok(candidate);
        }
        Err(ModelError::NotInstalled(model.to_owned()))
    }

    /// Downloads a manifest model, verifying its SHA-256 before it becomes visible.
    pub fn fetch(
        &self,
        id: &str,
        cancel: &AtomicBool,
        progress: impl FnMut(u64),
    ) -> Result<PathBuf, ModelError> {
        let entry = self
            .manifest
            .as_ref()
            .and_then(|m| m.find(id))
            .ok_or_else(|| ModelError::NotInstalled(id.to_owned()))?;
        let url = entry
            .url
            .as_deref()
            .ok_or_else(|| ModelError::NotDownloadable(id.to_owned()))?;
        let path = self.dir.join(&entry.file);
        net::download_verified(
            url,
            &path,
            Some(&entry.sha256),
            MAX_MODEL_BYTES,
            cancel,
            progress,
        )?;
        Ok(path)
    }

    /// Copies an `.onnx` file into the store.
    pub fn import(&self, source: &Path) -> Result<PathBuf, ModelError> {
        let name = source
            .file_name()
            .ok_or_else(|| ModelError::NotInstalled(source.display().to_string()))?;
        let target = self.dir.join(name);
        fs::copy(source, &target)?;
        Ok(target)
    }

    /// Installed `.onnx` files.
    pub fn installed(&self) -> io::Result<Vec<InstalledModel>> {
        let mut models: Vec<InstalledModel> = fs::read_dir(&self.dir)?
            .filter_map(Result::ok)
            .filter(|e| {
                e.path()
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("onnx"))
            })
            .filter_map(|e| {
                let path = e.path();
                let bytes = e.metadata().ok()?.len();
                let id = self
                    .manifest
                    .as_ref()
                    .and_then(|m| {
                        m.models
                            .iter()
                            .find(|m| path.file_name().is_some_and(|f| f == m.file.as_str()))
                    })
                    .map_or_else(
                        || {
                            path.file_stem()
                                .map(|s| s.to_string_lossy().into_owned())
                                .unwrap_or_default()
                        },
                        |m| m.id.clone(),
                    );
                Some(InstalledModel { id, path, bytes })
            })
            .collect();
        models.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(models)
    }
}

/// Creates the detector a profile asks for: [`FIXED_FRAMING_MODEL`] gives fixed framing (no
/// AI); anything else is an ONNX model resolved through the store. Detection models are
/// bring-your-own, so a model that is not installed falls back to fixed framing with a warning:
/// exports, batches and live output keep working until one is imported. A corrupt model or a
/// runtime that fails to load it is still an error.
pub fn create_detector(
    settings: &DetectorSettings,
    store: &ModelStore,
) -> Result<Box<dyn Detector>, DetectError> {
    if settings.model == FIXED_FRAMING_MODEL {
        return Ok(Box::new(FixedFramingDetector));
    }
    let path = match store.resolve(&settings.model) {
        Ok(path) => path,
        Err(ModelError::NotInstalled(model)) => {
            tracing::warn!(%model, "detection model not installed; using fixed framing");
            return Ok(Box::new(FixedFramingDetector));
        }
        Err(err) => return Err(DetectError::RuntimeUnavailable(err.to_string())),
    };
    let family = store
        .manifest()
        .and_then(|m| m.find(&settings.model))
        .map_or_else(|| ModelFamily::guess(&path), |entry| entry.family);
    onnx_detector(&path, settings, family)
}

#[cfg(feature = "onnx")]
fn onnx_detector(
    path: &Path,
    settings: &DetectorSettings,
    family: ModelFamily,
) -> Result<Box<dyn Detector>, DetectError> {
    let options = crate::detect::OnnxOptions {
        family,
        ..crate::detect::OnnxOptions::from_settings(settings)
    };
    Ok(Box::new(crate::detect::OnnxDetector::load(path, &options)?))
}

#[cfg(not(feature = "onnx"))]
fn onnx_detector(
    _path: &Path,
    _settings: &DetectorSettings,
    _family: ModelFamily,
) -> Result<Box<dyn Detector>, DetectError> {
    Err(DetectError::RuntimeUnavailable(String::from(
        "this build has no ONNX Runtime support",
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    fn store(name: &str) -> ModelStore {
        let dir =
            std::env::temp_dir().join(format!("vertistage-models-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        ModelStore::new(dir).unwrap()
    }

    fn manifest(file: &str, sha: &str) -> ModelManifest {
        ModelManifest::from_json(&format!(
            r#"{{"schemaVersion":1,"models":[{{"id":"tiny","file":"{file}","sha256":"{sha}","inputSize":320,"license":"Apache-2.0"}}]}}"#
        ))
        .unwrap()
    }

    #[test]
    fn verifies_manifest_models_before_use() {
        let s = store("verify").with_manifest(manifest("tiny.onnx", HASH));
        assert!(matches!(
            s.resolve("tiny"),
            Err(ModelError::NotInstalled(_))
        ));
        fs::write(s.dir().join("tiny.onnx"), b"abc").unwrap();
        assert_eq!(s.resolve("tiny").unwrap(), s.dir().join("tiny.onnx"));
        fs::write(s.dir().join("tiny.onnx"), b"tampered").unwrap();
        assert!(matches!(s.resolve("tiny"), Err(ModelError::Corrupt { .. })));
        assert!(matches!(
            s.fetch("tiny", &AtomicBool::new(false), |_| {}),
            Err(ModelError::NotDownloadable(_))
        ));
        let _ = fs::remove_dir_all(s.dir());
    }

    #[test]
    fn resolves_plain_files_and_rejects_traversal() {
        let s = store("plain");
        fs::write(s.dir().join("custom.onnx"), b"x").unwrap();
        assert_eq!(s.resolve("custom").unwrap(), s.dir().join("custom.onnx"));
        assert!(s.resolve("../custom").is_err());
        let explicit = s.dir().join("custom.onnx");
        assert_eq!(s.resolve(&explicit.to_string_lossy()).unwrap(), explicit);
        assert_eq!(s.installed().unwrap().len(), 1);
        let _ = fs::remove_dir_all(s.dir());
    }

    #[test]
    fn rejects_unsafe_manifests() {
        let bad = |file: &str, sha: &str, url: &str| {
            ModelManifest::from_json(&format!(
                r#"{{"schemaVersion":1,"models":[{{"id":"m","file":"{file}","sha256":"{sha}","url":"{url}","inputSize":320,"license":"x"}}]}}"#
            ))
        };
        assert!(bad("../evil.onnx", HASH, "https://e.com/m.onnx").is_err());
        assert!(bad("m.onnx", "nothex", "https://e.com/m.onnx").is_err());
        assert!(bad("m.onnx", HASH, "http://e.com/m.onnx").is_err());
        assert!(bad("m.onnx", HASH, "https://e.com/m.onnx").is_ok());
    }

    #[test]
    fn builtin_catalog_is_valid_and_merges_with_user_manifests() {
        let builtin = ModelManifest::builtin();
        let json = serde_json::to_string(&builtin).unwrap();
        assert_eq!(ModelManifest::from_json(&json).unwrap(), builtin);
        assert!(builtin.find(DEFAULT_MODEL).is_some());
        for m in &builtin.models {
            assert_eq!(
                (m.family, m.license.as_str()),
                (ModelFamily::Yolox, "Apache-2.0")
            );
            assert!(
                m.url
                    .as_deref()
                    .is_some_and(|u| u.starts_with("https://") && u.ends_with(&m.file))
            );
        }
        let mut custom = builtin.models[1].clone();
        custom.description = String::from("mine");
        let extra = ModelEntry {
            id: String::from("extra"),
            ..custom.clone()
        };
        let s = store("catalog").with_manifest(ModelManifest {
            schema_version: MANIFEST_SCHEMA_VERSION,
            models: vec![custom, extra],
        });
        let manifest = s.manifest().unwrap();
        assert!(manifest.find(DEFAULT_MODEL).is_some(), "built-ins stay");
        assert_eq!(manifest.find("yolox-tiny").unwrap().description, "mine");
        assert!(manifest.find("extra").is_some());
        let _ = fs::remove_dir_all(s.dir());
    }

    #[test]
    fn fixed_framing_needs_no_model() {
        let s = store("fixed");
        let settings = DetectorSettings {
            model: String::from(FIXED_FRAMING_MODEL),
            ..DetectorSettings::default()
        };
        assert!(create_detector(&settings, &s).is_ok());
        // Bring-your-own models: a missing one falls back to fixed framing instead of failing.
        let missing = DetectorSettings {
            model: String::from("not-installed"),
            ..DetectorSettings::default()
        };
        let detector = create_detector(&missing, &s).unwrap();
        assert_eq!(detector.name(), FixedFramingDetector.name());
        let _ = fs::remove_dir_all(s.dir());
    }
}
