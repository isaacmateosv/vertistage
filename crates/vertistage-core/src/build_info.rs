//! Compile-time build provenance shared by the CLI, the desktop app and batch reports.

use serde::Serialize;

/// Provenance of a VertiStage build, embedded at compile time by `build.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildInfo {
    /// Workspace semantic version (every VertiStage crate shares one version).
    pub version: &'static str,
    /// Short git revision, or `"unknown"` when built outside a git checkout.
    pub git_sha: &'static str,
    /// Rust target triple the binary was compiled for, e.g. `aarch64-apple-darwin`.
    pub target: &'static str,
    /// Cargo profile the binary was compiled with (`debug` or `release`).
    pub profile: &'static str,
}

impl BuildInfo {
    /// Whether the build carries a real git revision.
    pub fn has_git_revision(&self) -> bool {
        self.git_sha != "unknown"
    }
}

/// Provenance of the running build.
pub const BUILD_INFO: BuildInfo = BuildInfo {
    version: env!("CARGO_PKG_VERSION"),
    git_sha: env!("VERTISTAGE_GIT_SHA"),
    target: env!("VERTISTAGE_TARGET"),
    profile: env!("VERTISTAGE_PROFILE"),
};

/// One-line version string, e.g. `0.1.0 (1a2b3c4d aarch64-apple-darwin release)`.
pub const VERSION_LINE: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    " (",
    env!("VERTISTAGE_GIT_SHA"),
    " ",
    env!("VERTISTAGE_TARGET"),
    " ",
    env!("VERTISTAGE_PROFILE"),
    ")"
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_major_minor_patch() {
        let release = BUILD_INFO.version.split(['-', '+']).next().unwrap();
        let parts: Vec<&str> = release.split('.').collect();
        assert_eq!(
            parts.len(),
            3,
            "expected MAJOR.MINOR.PATCH, got {}",
            BUILD_INFO.version
        );
        for part in parts {
            assert!(
                part.parse::<u64>().is_ok(),
                "non-numeric version component {part:?}"
            );
        }
    }

    #[test]
    fn version_line_mentions_every_field() {
        for field in [
            BUILD_INFO.version,
            BUILD_INFO.git_sha,
            BUILD_INFO.target,
            BUILD_INFO.profile,
        ] {
            assert!(!field.is_empty());
            assert!(
                VERSION_LINE.contains(field),
                "{VERSION_LINE:?} lacks {field:?}"
            );
        }
    }

    #[test]
    fn git_revision_flag_matches_sha() {
        assert_eq!(
            BUILD_INFO.has_git_revision(),
            BUILD_INFO.git_sha != "unknown"
        );
    }

    #[test]
    fn serializes_camel_case_for_the_ui() {
        let json = serde_json::to_value(BUILD_INFO).unwrap();
        assert_eq!(json["version"], BUILD_INFO.version);
        assert_eq!(json["gitSha"], BUILD_INFO.git_sha);
        assert_eq!(json["target"], BUILD_INFO.target);
        assert_eq!(json["profile"], BUILD_INFO.profile);
    }
}
