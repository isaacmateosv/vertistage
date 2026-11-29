//! Strict validation and classification of user-supplied media URLs.

use std::fmt;

use thiserror::Error;
use url::Url;

/// The only schemes VertiStage hands to FFmpeg or yt-dlp.
pub const ALLOWED_SCHEMES: [&str; 7] = ["http", "https", "rtsp", "rtsps", "srt", "rtmp", "rtmps"];
const MAX_URL_LEN: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum UrlError {
    #[error("the link is empty")]
    Empty,
    #[error("the link is longer than {MAX_URL_LEN} characters")]
    TooLong,
    #[error("the link contains spaces or control characters")]
    InvalidCharacters,
    #[error("not a valid link: {0}")]
    Malformed(String),
    #[error(
        "links starting with `{0}:` are not allowed (use http, https, rtsp, rtsps, srt, rtmp or rtmps)"
    )]
    SchemeNotAllowed(String),
    #[error("the link has no host")]
    MissingHost,
}

/// What kind of media a URL points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UrlKind {
    /// A media file served over HTTP(S) (`.mp4`, `.mov`, `.webm`, `.mkv`, …).
    DirectFile,
    /// HLS playlist (`.m3u8`).
    Hls,
    /// MPEG-DASH manifest (`.mpd`).
    Dash,
    /// RTSP / SRT / RTMP stream.
    Stream,
    /// Any other web page (YouTube, Twitch, Vimeo, …): resolved through yt-dlp.
    Page,
}

/// A validated media URL. Construct with [`MediaUrl::parse`].
#[derive(Clone, PartialEq, Eq)]
pub struct MediaUrl {
    url: Url,
}

impl fmt::Debug for MediaUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never print credentials or signed query strings.
        f.debug_tuple("MediaUrl").field(&self.redacted()).finish()
    }
}

impl fmt::Display for MediaUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.redacted())
    }
}

impl MediaUrl {
    /// Validates user input: allowlisted scheme, a host (except SRT listeners), no whitespace or
    /// control characters, bounded length.
    pub fn parse(input: &str) -> Result<Self, UrlError> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(UrlError::Empty);
        }
        if trimmed.len() > MAX_URL_LEN {
            return Err(UrlError::TooLong);
        }
        if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(UrlError::InvalidCharacters);
        }
        // FFmpeg accepts host-less SRT listeners (`srt://:9000`); WHATWG parsing needs a host.
        let normalized;
        let hostless_srt = trimmed
            .get(..7)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("srt://:"));
        let trimmed = if hostless_srt {
            normalized = format!("srt://0.0.0.0:{}", &trimmed[7..]);
            normalized.as_str()
        } else {
            trimmed
        };
        let mut url = Url::parse(trimmed).map_err(|err| match trimmed.split_once(':') {
            Some((scheme, _))
                if !scheme.is_empty()
                    && !scheme.contains('/')
                    && !ALLOWED_SCHEMES.contains(&scheme.to_ascii_lowercase().as_str()) =>
            {
                UrlError::SchemeNotAllowed(scheme.to_ascii_lowercase())
            }
            _ => UrlError::Malformed(err.to_string()),
        })?;
        let scheme = url.scheme().to_ascii_lowercase();
        if !ALLOWED_SCHEMES.contains(&scheme.as_str()) {
            return Err(UrlError::SchemeNotAllowed(scheme));
        }
        let has_host = url.host_str().is_some_and(|h| !h.is_empty());
        let srt_listener = scheme == "srt"
            && url
                .query_pairs()
                .any(|(k, v)| k == "mode" && v == "listener");
        if !has_host && !srt_listener {
            return Err(UrlError::MissingHost);
        }
        // Without a host, the only meaningful SRT mode is "listen on this port".
        if hostless_srt && !url.query_pairs().any(|(k, _)| k == "mode") {
            url.query_pairs_mut().append_pair("mode", "listener");
        }
        Ok(Self { url })
    }

    /// The full URL, for passing to tools. Never log this; use [`redacted`](Self::redacted).
    pub fn as_str(&self) -> &str {
        self.url.as_str()
    }

    pub fn scheme(&self) -> &str {
        self.url.scheme()
    }

    pub fn host(&self) -> &str {
        self.url.host_str().unwrap_or_default()
    }

    /// Safe for logs and reports: no credentials, no query string or fragment.
    pub fn redacted(&self) -> String {
        let mut shown = self.url.clone();
        let _ = shown.set_username("");
        let _ = shown.set_password(None);
        let had_query = shown.query().is_some_and(|q| !q.is_empty());
        shown.set_query(None);
        shown.set_fragment(None);
        let mut text = shown.to_string();
        if had_query {
            text.push_str("?…");
        }
        text
    }

    pub fn has_credentials(&self) -> bool {
        !self.url.username().is_empty() || self.url.password().is_some()
    }

    pub fn kind(&self) -> UrlKind {
        match self.url.scheme() {
            "rtsp" | "rtsps" | "srt" | "rtmp" | "rtmps" => return UrlKind::Stream,
            _ => {}
        }
        let path = self.url.path().to_ascii_lowercase();
        let extension = path
            .rsplit_once('.')
            .map(|(_, ext)| ext)
            .unwrap_or_default();
        match extension {
            "m3u8" => UrlKind::Hls,
            "mpd" => UrlKind::Dash,
            "mp4" | "m4v" | "mov" | "webm" | "mkv" | "ts" | "flv" | "avi" | "mpg" | "mpeg" => {
                UrlKind::DirectFile
            }
            _ => UrlKind::Page,
        }
    }

    /// Pages must be resolved through yt-dlp before FFmpeg can read them.
    pub fn needs_resolver(&self) -> bool {
        self.kind() == UrlKind::Page
    }

    /// Network streams that are inherently live.
    pub fn is_live_protocol(&self) -> bool {
        self.kind() == UrlKind::Stream
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_supported_links() {
        for ok in [
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "http://cdn.example.com/video.mp4",
            "rtsp://user:secret@192.168.1.20:554/stream1",
            "srt://192.168.1.30:9710?mode=caller&latency=20",
            "srt://:9000?mode=listener",
            "rtmps://live.example.com/app/key",
            "  https://example.com/live/index.m3u8  ",
        ] {
            assert!(MediaUrl::parse(ok).is_ok(), "{ok}");
        }
    }

    #[test]
    fn hostless_srt_listens() {
        assert_eq!(
            MediaUrl::parse("srt://:9000").unwrap().as_str(),
            "srt://0.0.0.0:9000?mode=listener"
        );
        assert_eq!(
            MediaUrl::parse("srt://:9000?latency=120000")
                .unwrap()
                .as_str(),
            "srt://0.0.0.0:9000?latency=120000&mode=listener"
        );
        assert_eq!(
            MediaUrl::parse("srt://:9000?mode=listener")
                .unwrap()
                .as_str(),
            "srt://0.0.0.0:9000?mode=listener"
        );
        assert!(
            !MediaUrl::parse("srt://10.0.0.5:9000")
                .unwrap()
                .as_str()
                .contains("mode="),
            "callers keep FFmpeg's default mode"
        );
    }

    #[test]
    fn rejects_dangerous_or_malformed_links() {
        type Check = fn(&UrlError) -> bool;
        let cases: [(&str, Check); 9] = [
            (
                "file:///etc/passwd",
                |e| matches!(e, UrlError::SchemeNotAllowed(s) if s == "file"),
            ),
            (
                "javascript:alert(1)",
                |e| matches!(e, UrlError::SchemeNotAllowed(s) if s == "javascript"),
            ),
            ("data:text/html,<script>", |e| {
                matches!(e, UrlError::SchemeNotAllowed(_))
            }),
            ("ftp://example.com/a.mp4", |e| {
                matches!(e, UrlError::SchemeNotAllowed(_))
            }),
            ("concat:a.mp4|b.mp4", |e| {
                matches!(e, UrlError::SchemeNotAllowed(_))
            }),
            ("https://exa mple.com", |e| {
                matches!(e, UrlError::InvalidCharacters)
            }),
            ("https://example.com/\nmalicious", |e| {
                matches!(e, UrlError::InvalidCharacters)
            }),
            ("", |e| matches!(e, UrlError::Empty)),
            ("srt://?mode=caller", |e| matches!(e, UrlError::MissingHost)),
        ];
        for (input, expected) in cases {
            let err = MediaUrl::parse(input).unwrap_err();
            assert!(expected(&err), "{input:?} → {err:?}");
        }
        assert!(matches!(
            MediaUrl::parse("-i /etc/passwd"),
            Err(UrlError::InvalidCharacters)
        ));
        assert!(matches!(
            MediaUrl::parse("--exec=rm"),
            Err(UrlError::Malformed(_))
        ));
        assert!(matches!(
            MediaUrl::parse(&format!("https://e.com/{}", "a".repeat(5000))),
            Err(UrlError::TooLong)
        ));
    }

    #[test]
    fn classifies_links() {
        let kind = |s: &str| MediaUrl::parse(s).unwrap().kind();
        assert_eq!(
            kind("https://cdn.example.com/clip.MP4"),
            UrlKind::DirectFile
        );
        assert_eq!(
            kind("https://example.com/live/index.m3u8?token=abc"),
            UrlKind::Hls
        );
        assert_eq!(kind("https://example.com/manifest.mpd"), UrlKind::Dash);
        assert_eq!(kind("rtmp://example.com/live"), UrlKind::Stream);
        assert_eq!(kind("https://www.twitch.tv/somechannel"), UrlKind::Page);
        assert!(
            MediaUrl::parse("https://youtu.be/abc")
                .unwrap()
                .needs_resolver()
        );
        assert!(
            MediaUrl::parse("srt://10.0.0.2:9000")
                .unwrap()
                .is_live_protocol()
        );
    }

    #[test]
    fn redaction_hides_credentials_and_signatures() {
        let url = MediaUrl::parse("rtsp://admin:hunter2@10.0.0.5/live?token=s3cret#frag").unwrap();
        let shown = url.redacted();
        assert!(
            !shown.contains("hunter2") && !shown.contains("admin") && !shown.contains("s3cret")
        );
        assert!(shown.starts_with("rtsp://10.0.0.5/live"));
        assert!(url.has_credentials());
        assert_eq!(format!("{url:?}"), format!("MediaUrl({shown:?})"));
        assert_eq!(
            MediaUrl::parse("https://e.com/a.mp4").unwrap().redacted(),
            "https://e.com/a.mp4"
        );
    }
}
