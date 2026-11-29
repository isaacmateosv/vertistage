//! Verified HTTPS downloads (managed yt-dlp binary, ONNX models).

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};
use thiserror::Error;

/// User agent for every request (no personal information).
pub const USER_AGENT: &str = concat!("VertiStage/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Error)]
pub enum DownloadError {
    #[error("only https:// downloads are allowed, got {0}")]
    InsecureUrl(String),
    #[error("download failed: {0}")]
    Http(String),
    #[error("download exceeded the {limit} byte limit")]
    TooLarge { limit: u64 },
    #[error("SHA-256 mismatch for {what}: expected {expected}, got {actual}")]
    Checksum {
        what: String,
        expected: String,
        actual: String,
    },
    #[error("download cancelled")]
    Cancelled,
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
}

/// Fetches a small text resource (checksum lists, manifests) over HTTPS.
pub fn fetch_text(url: &str, limit: u64) -> Result<String, DownloadError> {
    let mut reader = open(url)?;
    let mut bytes = Vec::new();
    reader.by_ref().take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(DownloadError::TooLarge { limit });
    }
    String::from_utf8(bytes).map_err(|e| DownloadError::Http(e.to_string()))
}

/// Streams `url` to `dest`, hashing as it goes. The file only appears at `dest` (atomic rename)
/// when the SHA-256 matches `expected_sha256` (if given). Returns the hex digest.
pub fn download_verified(
    url: &str,
    dest: &Path,
    expected_sha256: Option<&str>,
    limit: u64,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> Result<String, DownloadError> {
    let mut reader = open(url)?;
    let dir = dest
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    fs::create_dir_all(&dir)?;
    let temp = dir.join(format!(
        ".{}.download-{}",
        dest.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        std::process::id()
    ));
    let result = (|| {
        let mut file = File::create(&temp)?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; 256 * 1024];
        let mut total = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(DownloadError::Cancelled);
            }
            let n = reader.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > limit {
                return Err(DownloadError::TooLarge { limit });
            }
            hasher.update(&buffer[..n]);
            file.write_all(&buffer[..n])?;
            progress(total);
        }
        file.sync_all()?;
        let actual = hex(&hasher.finalize());
        if let Some(expected) = expected_sha256
            && !expected.eq_ignore_ascii_case(&actual)
        {
            return Err(DownloadError::Checksum {
                what: url.to_owned(),
                expected: expected.to_owned(),
                actual,
            });
        }
        fs::rename(&temp, dest)?;
        Ok(actual)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// SHA-256 of a file, as lowercase hex.
pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(hex(&hasher.finalize()))
}

/// Looks up `file_name` in a `sha256sum`-style list (`<hex>  <name>` per line).
pub fn checksum_for(list: &str, file_name: &str) -> Option<String> {
    list.lines().find_map(|line| {
        let (hash, name) = line.trim().split_once(char::is_whitespace)?;
        let name = name.trim().trim_start_matches('*');
        (name == file_name && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()))
            .then(|| hash.to_ascii_lowercase())
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn open(url: &str) -> Result<impl Read, DownloadError> {
    if !url.starts_with("https://") {
        return Err(DownloadError::InsecureUrl(url.to_owned()));
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .user_agent(USER_AGENT)
        .build()
        .into();
    let response = agent
        .get(url)
        .call()
        .map_err(|e| DownloadError::Http(e.to_string()))?;
    Ok(response.into_body().into_reader())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_checksum_lists() {
        let list = "\
3f2a0f8d4b1e2c7a9d6e5f4a3b2c1d0e9f8a7b6c5d4e3f2a1b0c9d8e7f6a5b4c  yt-dlp_macos
aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa *yt-dlp.exe
short  yt-dlp_linux
";
        assert_eq!(
            checksum_for(list, "yt-dlp_macos").as_deref(),
            Some("3f2a0f8d4b1e2c7a9d6e5f4a3b2c1d0e9f8a7b6c5d4e3f2a1b0c9d8e7f6a5b4c")
        );
        assert_eq!(checksum_for(list, "yt-dlp.exe").map(|h| h.len()), Some(64));
        assert_eq!(
            checksum_for(list, "yt-dlp_linux"),
            None,
            "malformed hashes are ignored"
        );
        assert_eq!(checksum_for(list, "yt-dlp"), None);
    }

    #[test]
    fn refuses_plain_http() {
        let cancel = AtomicBool::new(false);
        let err = download_verified(
            "http://example.com/x",
            Path::new("x"),
            None,
            10,
            &cancel,
            |_| {},
        )
        .unwrap_err();
        assert!(matches!(err, DownloadError::InsecureUrl(_)));
        assert!(matches!(
            fetch_text("ftp://example.com/x", 10),
            Err(DownloadError::InsecureUrl(_))
        ));
    }

    #[test]
    fn hashes_files() {
        let path = std::env::temp_dir().join(format!("vertistage-sha-{}", std::process::id()));
        fs::write(&path, b"abc").unwrap();
        assert_eq!(
            sha256_file(&path).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let _ = fs::remove_file(&path);
    }
}
