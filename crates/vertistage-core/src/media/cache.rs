//! Temporary media cache for downloaded VOD clips, with a disk-space cap and cleanup.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Default cap: 20 GiB.
pub const DEFAULT_CACHE_CAP: u64 = 20 * 1024 * 1024 * 1024;

/// A directory of cached downloads. File names are hashes of their keys, so URLs never appear
/// on disk.
#[derive(Debug, Clone)]
pub struct MediaCache {
    dir: PathBuf,
    cap_bytes: u64,
}

impl MediaCache {
    pub fn new(dir: PathBuf, cap_bytes: u64) -> io::Result<Self> {
        fs::create_dir_all(&dir)?;
        Ok(Self { dir, cap_bytes })
    }

    /// `<system temp>/vertistage-cache` (desktop builds pass their own app cache directory).
    pub fn default_dir() -> PathBuf {
        std::env::temp_dir().join("vertistage-cache")
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn cap_bytes(&self) -> u64 {
        self.cap_bytes
    }

    /// Stable cache path for a key (e.g. URL + clip range) and extension.
    pub fn path_for(&self, key: &str, extension: &str) -> PathBuf {
        let ext: String = extension
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(8)
            .collect();
        let ext = if ext.is_empty() {
            String::from("bin")
        } else {
            ext
        };
        self.dir
            .join(format!("{:016x}.{ext}", fnv1a64(key.as_bytes())))
    }

    /// Total bytes of regular files in the cache.
    pub fn usage(&self) -> io::Result<u64> {
        Ok(self.entries()?.iter().map(|(_, size, _)| size).sum())
    }

    /// Deletes least-recently-modified files until usage fits the cap, never touching `keep`.
    /// Returns the number of bytes freed.
    pub fn enforce_cap(&self, keep: &[PathBuf]) -> io::Result<u64> {
        let mut entries = self.entries()?;
        let mut usage: u64 = entries.iter().map(|(_, size, _)| size).sum();
        entries.sort_by_key(|(_, _, modified)| *modified);
        let mut freed = 0;
        for (path, size, _) in entries {
            if usage <= self.cap_bytes {
                break;
            }
            if keep.iter().any(|k| k == &path) {
                continue;
            }
            if fs::remove_file(&path).is_ok() {
                usage = usage.saturating_sub(size);
                freed += size;
            }
        }
        Ok(freed)
    }

    /// Removes every cached file (app exit, manual purge).
    pub fn purge(&self) -> io::Result<u64> {
        let mut freed = 0;
        for (path, size, _) in self.entries()? {
            if fs::remove_file(&path).is_ok() {
                freed += size;
            }
        }
        Ok(freed)
    }

    fn entries(&self) -> io::Result<Vec<(PathBuf, u64, SystemTime)>> {
        let mut entries = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            let meta = entry.metadata()?;
            if meta.is_file() {
                entries.push((
                    entry.path(),
                    meta.len(),
                    meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                ));
            }
        }
        Ok(entries)
    }
}

/// FNV-1a 64-bit hash (stable across runs and platforms).
fn fnv1a64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, b| {
        (hash ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn cache(name: &str, cap: u64) -> MediaCache {
        let dir = std::env::temp_dir().join(format!(
            "vertistage-cache-test-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        MediaCache::new(dir, cap).unwrap()
    }

    #[test]
    fn cache_paths_hide_urls_and_are_stable() {
        let c = cache("paths", 100);
        let a = c.path_for("https://youtu.be/secret?token=1|10-20", "mp4");
        assert_eq!(
            a,
            c.path_for("https://youtu.be/secret?token=1|10-20", "mp4")
        );
        assert_ne!(
            a,
            c.path_for("https://youtu.be/secret?token=1|10-30", "mp4")
        );
        let name = a.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.ends_with(".mp4") && !name.contains("youtu"));
        assert!(
            c.path_for("x", "../../etc")
                .to_string_lossy()
                .ends_with(".etc")
        );
        let _ = fs::remove_dir_all(c.dir());
    }

    #[test]
    fn cap_evicts_oldest_files_but_keeps_pinned_ones() {
        let c = cache("cap", 250);
        let paths: Vec<PathBuf> = (0..4)
            .map(|i| c.path_for(&format!("clip{i}"), "mp4"))
            .collect();
        for path in &paths {
            fs::write(path, vec![0u8; 100]).unwrap();
            std::thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(c.usage().unwrap(), 400);
        let freed = c.enforce_cap(&[paths[0].clone()]).unwrap();
        assert_eq!(freed, 200);
        assert!(paths[0].exists(), "pinned file survives");
        assert!(!paths[1].exists() && !paths[2].exists());
        assert!(paths[3].exists());
        assert_eq!(c.purge().unwrap(), 200);
        assert_eq!(c.usage().unwrap(), 0);
        let _ = fs::remove_dir_all(c.dir());
    }
}
