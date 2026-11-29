//! Shared on-disk locations. The CLI, the Docker worker and the desktop app use the same
//! per-user directories (Tauri's `app_data_dir` / `app_cache_dir` for the app identifier), so
//! models, the managed yt-dlp binary and profiles are shared between them.

use std::io;
use std::path::{Path, PathBuf};

/// The desktop app's bundle identifier.
pub const APP_IDENTIFIER: &str = "com.vertistage.studio";
/// Overrides every location (e.g. `/data` inside the Docker worker).
pub const HOME_ENV: &str = "VERTISTAGE_HOME";
/// Marker file in every directory VertiStage creates for itself. The uninstaller only deletes a
/// directory that is named after [`APP_IDENTIFIER`] or carries this marker.
pub const DIR_MARKER: &str = ".vertistage";

/// Per-user application directories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub data: PathBuf,
    pub cache: PathBuf,
}

impl AppPaths {
    /// `$VERTISTAGE_HOME` if set, else the OS data/cache directories for [`APP_IDENTIFIER`].
    pub fn discover() -> Option<Self> {
        if let Some(home) = std::env::var_os(HOME_ENV)
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty())
        {
            return Some(Self {
                cache: home.join("cache"),
                data: home,
            });
        }
        let base = directories::BaseDirs::new()?;
        Some(Self {
            data: base.data_dir().join(APP_IDENTIFIER),
            cache: base.cache_dir().join(APP_IDENTIFIER),
        })
    }

    /// Fixed locations under one root (tests, portable setups).
    pub fn under(root: PathBuf) -> Self {
        Self {
            cache: root.join("cache"),
            data: root,
        }
    }

    pub fn models(&self) -> PathBuf {
        self.data.join("models")
    }

    pub fn model_manifest(&self) -> PathBuf {
        self.models().join("models-manifest.json")
    }

    /// Managed tools (yt-dlp).
    pub fn bin(&self) -> PathBuf {
        self.data.join("bin")
    }

    pub fn profiles(&self) -> PathBuf {
        self.data.join("profiles")
    }

    pub fn queue_file(&self) -> PathBuf {
        self.data.join("queue.json")
    }

    pub fn media_cache(&self) -> PathBuf {
        self.cache.join("media")
    }

    /// Creates the data and cache directories with their ownership marker.
    pub fn ensure(&self) -> io::Result<()> {
        for dir in [&self.data, &self.cache] {
            std::fs::create_dir_all(dir)?;
            let marker = dir.join(DIR_MARKER);
            if !marker.exists() {
                std::fs::write(
                    marker,
                    "Created by VertiStage. VertiStage → Settings → Uninstall removes this folder.\n",
                )?;
            }
        }
        Ok(())
    }

    /// Whether `dir` was created by VertiStage (see [`DIR_MARKER`]).
    pub fn is_marked(dir: &Path) -> bool {
        dir.join(DIR_MARKER).is_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ensure_marks_the_directories() {
        let root = std::env::temp_dir().join(format!("vertistage-paths-{}", std::process::id()));
        let paths = AppPaths::under(root.clone());
        assert!(!AppPaths::is_marked(&root));
        paths.ensure().unwrap();
        assert!(AppPaths::is_marked(&paths.data) && AppPaths::is_marked(&paths.cache));
        paths.ensure().unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn layout_under_a_root() {
        let paths = AppPaths::under(PathBuf::from("/data"));
        assert_eq!(paths.models(), PathBuf::from("/data/models"));
        assert_eq!(paths.bin(), PathBuf::from("/data/bin"));
        assert_eq!(paths.queue_file(), PathBuf::from("/data/queue.json"));
        assert_eq!(paths.media_cache(), PathBuf::from("/data/cache/media"));
    }

    #[test]
    fn discovery_uses_the_app_identifier() {
        if std::env::var_os(HOME_ENV).is_some() {
            return;
        }
        let paths = AppPaths::discover().unwrap();
        assert!(paths.data.ends_with(APP_IDENTIFIER));
        assert!(paths.cache.ends_with(APP_IDENTIFIER));
    }
}
