//! ONNX Runtime execution-provider selection.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Hardware backend for inference. `Auto` picks the best provider compiled into this build and
/// silently falls back to the CPU when a provider fails to initialise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
pub enum ExecutionProvider {
    #[default]
    #[serde(rename = "auto")]
    Auto,
    /// Apple CoreML: Neural Engine, GPU and CPU.
    #[serde(rename = "coreml")]
    CoreMl,
    /// CoreML restricted to the GPU (Metal) and CPU.
    #[serde(rename = "metal")]
    Metal,
    /// Windows DirectML (any DirectX 12 GPU).
    #[serde(rename = "directml")]
    DirectMl,
    /// NVIDIA CUDA (with TensorRT where available).
    #[serde(rename = "cuda")]
    Cuda,
    /// Intel OpenVINO.
    #[serde(rename = "openvino")]
    OpenVino,
    #[serde(rename = "cpu")]
    Cpu,
}

impl ExecutionProvider {
    pub const ALL: [Self; 7] = [
        Self::Auto,
        Self::CoreMl,
        Self::Metal,
        Self::DirectMl,
        Self::Cuda,
        Self::OpenVino,
        Self::Cpu,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::CoreMl => "CoreML (Neural Engine)",
            Self::Metal => "Metal (CoreML GPU)",
            Self::DirectMl => "DirectML",
            Self::Cuda => "CUDA",
            Self::OpenVino => "OpenVINO",
            Self::Cpu => "CPU",
        }
    }

    /// Whether this build can use the provider on the OS it targets.
    pub const fn is_compiled(self) -> bool {
        match self {
            Self::Auto | Self::Cpu => cfg!(feature = "onnx"),
            Self::CoreMl | Self::Metal => cfg!(all(feature = "onnx", target_os = "macos")),
            Self::DirectMl => cfg!(all(feature = "onnx", target_os = "windows")),
            Self::Cuda => cfg!(feature = "cuda"),
            Self::OpenVino => cfg!(feature = "openvino"),
        }
    }

    /// Hardware providers to register for this preference, best first. The CPU provider is
    /// always the implicit final fallback, so it never appears here.
    pub fn candidates(self) -> Vec<Self> {
        match self {
            Self::Auto => [Self::Cuda, Self::CoreMl, Self::DirectMl, Self::OpenVino]
                .into_iter()
                .filter(|p| p.is_compiled())
                .collect(),
            Self::Cpu => Vec::new(),
            other if other.is_compiled() => vec![other],
            _ => Vec::new(),
        }
    }

    /// Providers a user can pick on this build (for the Pro panel).
    pub fn available() -> Vec<Self> {
        Self::ALL.into_iter().filter(|p| p.is_compiled()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_with_stable_names() {
        let names: Vec<String> = ExecutionProvider::ALL
            .iter()
            .map(|p| serde_json::to_string(p).unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "\"auto\"",
                "\"coreml\"",
                "\"metal\"",
                "\"directml\"",
                "\"cuda\"",
                "\"openvino\"",
                "\"cpu\""
            ]
        );
    }

    #[test]
    fn candidates_never_include_cpu_or_missing_providers() {
        for p in ExecutionProvider::ALL {
            for c in p.candidates() {
                assert_ne!(c, ExecutionProvider::Cpu);
                assert_ne!(c, ExecutionProvider::Auto);
                assert!(c.is_compiled(), "{c:?} offered but not compiled");
            }
        }
    }

    #[cfg(all(feature = "onnx", target_os = "macos"))]
    #[test]
    fn macos_auto_prefers_coreml() {
        assert_eq!(
            ExecutionProvider::Auto.candidates().first(),
            Some(&ExecutionProvider::CoreMl)
        );
        assert!(!ExecutionProvider::DirectMl.is_compiled());
    }
}
