use std::path::PathBuf;
use std::process::Command;

fn main() {
    link_clang_runtime();
    tauri_build::build();
}

/// ONNX Runtime's prebuilt static library for Apple Silicon (with the CoreML provider) uses
/// Objective-C `@available` checks, which call `___isPlatformVersionAtLeast` from clang's
/// compiler-rt. rustc does not link compiler-rt, so add Xcode's `libclang_rt.osx.a`. Intel
/// macOS loads ONNX Runtime as a dylib at runtime and needs nothing here.
fn link_clang_runtime() {
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if os != "macos" || arch != "aarch64" {
        return;
    }
    let resource_dir = match Command::new("clang").arg("--print-resource-dir").output() {
        Ok(output) if output.status.success() => {
            PathBuf::from(String::from_utf8_lossy(&output.stdout).trim())
        }
        _ => {
            println!("cargo:warning=clang --print-resource-dir failed; compiler-rt not linked");
            return;
        }
    };
    let runtime = resource_dir
        .join("lib")
        .join("darwin")
        .join("libclang_rt.osx.a");
    if runtime.is_file() {
        println!("cargo:rustc-link-arg={}", runtime.display());
    } else {
        println!(
            "cargo:warning={} not found; compiler-rt not linked",
            runtime.display()
        );
    }
}
