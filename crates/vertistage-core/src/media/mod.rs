//! External media tooling: strict URL validation, FFmpeg/ffprobe (probe, decode, encode),
//! the managed `yt-dlp` resolver and the temporary media cache.
//!
//! Security rules enforced here:
//! * no shell is ever involved — tools run via [`std::process::Command`] with argument arrays,
//! * URLs are validated against a scheme allowlist before reaching any tool, and `--` separates
//!   options from the URL for tools that support it,
//! * session secrets (browser cookies, custom headers) stay in memory and are never logged or
//!   serialized; logged URLs are redacted.

pub mod cache;
pub mod ffmpeg;
pub mod process;
pub mod timecode;
pub mod url;
pub mod ytdlp;

use std::io;
use std::time::Duration;

use thiserror::Error;

pub use self::cache::MediaCache;
pub use self::ffmpeg::{FfmpegTools, MediaInfo, MediaInput};
pub use self::timecode::{ClipRange, TimecodeError, format_seconds, parse_timecode};
pub use self::url::{MediaUrl, UrlError, UrlKind};
use crate::frame::FrameError;

/// Errors from external media tools.
#[derive(Debug, Error)]
pub enum MediaError {
    #[error("{tool} was not found; install it or set {env_var}")]
    ToolNotFound {
        tool: &'static str,
        env_var: &'static str,
    },
    #[error("failed to start {tool}: {source}")]
    Spawn {
        tool: &'static str,
        source: io::Error,
    },
    #[error("{tool} failed: {message}")]
    ToolFailed { tool: &'static str, message: String },
    #[error("{tool} timed out after {timeout:?}")]
    Timeout {
        tool: &'static str,
        timeout: Duration,
    },
    #[error("could not parse {what}: {message}")]
    Parse { what: &'static str, message: String },
    #[error("no video stream found in {0}")]
    NoVideo(String),
    #[error("download verification failed for {what}: expected SHA-256 {expected}, got {actual}")]
    Checksum {
        what: String,
        expected: String,
        actual: String,
    },
    #[error(transparent)]
    Url(#[from] UrlError),
    #[error(transparent)]
    Timecode(#[from] TimecodeError),
    #[error(transparent)]
    Frame(#[from] FrameError),
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("cancelled")]
    Cancelled,
}

impl MediaError {
    /// Whether retrying later might succeed (network hiccups, throttling, expired signed URLs).
    pub fn is_transient(&self) -> bool {
        match self {
            Self::Timeout { .. } => true,
            Self::ToolFailed { message, .. } => is_transient_message(message),
            Self::Io(err) => matches!(
                err.kind(),
                io::ErrorKind::TimedOut
                    | io::ErrorKind::ConnectionReset
                    | io::ErrorKind::ConnectionAborted
                    | io::ErrorKind::Interrupted
                    | io::ErrorKind::BrokenPipe
            ),
            _ => false,
        }
    }
}

/// Heuristic classification of tool error output as a transient network failure.
pub fn is_transient_message(message: &str) -> bool {
    const TRANSIENT: [&str; 16] = [
        "timed out",
        "timeout",
        "connection reset",
        "connection refused",
        "temporary failure",
        "network is unreachable",
        "http error 403",
        "http error 410",
        "http error 429",
        "http error 500",
        "http error 502",
        "http error 503",
        "http error 504",
        "server returned 5",
        "server returned 403",
        "unable to download",
    ];
    let lower = message.to_ascii_lowercase();
    TRANSIENT.iter().any(|needle| lower.contains(needle))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_transient_failures() {
        assert!(is_transient_message(
            "ERROR: unable to download video data: HTTP Error 503: Service Unavailable"
        ));
        assert!(is_transient_message("Connection reset by peer"));
        assert!(is_transient_message(
            "Server returned 403 Forbidden (access denied)"
        ));
        assert!(!is_transient_message(
            "ERROR: Unsupported URL: https://example.com"
        ));
        assert!(!is_transient_message(
            "Invalid data found when processing input"
        ));
        assert!(
            MediaError::Timeout {
                tool: "ffmpeg",
                timeout: Duration::from_secs(1)
            }
            .is_transient()
        );
        assert!(!MediaError::NoVideo(String::from("x")).is_transient());
    }
}
