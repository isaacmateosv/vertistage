//! Batch queue data model: `queue.json`, JSON batch manifests and plain URL lists.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::BatchError;
use crate::media::{ClipRange, MediaUrl, parse_timecode};
use crate::profile::Profile;
use crate::schema;

/// Current `queue.json` schema version.
pub const QUEUE_SCHEMA_VERSION: u32 = 1;
/// Current batch manifest schema version.
pub const MANIFEST_SCHEMA_VERSION: u32 = 1;
/// Default output file name template.
pub const DEFAULT_TEMPLATE: &str = "{index:02}_{title}_{aspect}.mp4";

/// Where an item's video comes from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum BatchSource {
    File {
        path: PathBuf,
    },
    /// An online VOD page (resolved with yt-dlp) or a direct media URL.
    Url {
        url: String,
    },
}

impl BatchSource {
    /// Parses user input: anything with an allowlisted `scheme://` is a URL, everything else a
    /// local path.
    pub fn parse(input: &str) -> Result<Self, BatchError> {
        let trimmed = input.trim();
        if trimmed.contains("://")
            || trimmed.starts_with("javascript:")
            || trimmed.starts_with("data:")
        {
            let url = MediaUrl::parse(trimmed).map_err(|e| BatchError::Invalid(e.to_string()))?;
            if url.is_live_protocol() {
                return Err(BatchError::Invalid(format!(
                    "{} is a live stream; batch jobs need recorded videos",
                    url.redacted()
                )));
            }
            Ok(Self::Url {
                url: url.as_str().to_owned(),
            })
        } else if trimmed.is_empty() {
            Err(BatchError::Invalid(String::from("empty input")))
        } else {
            Ok(Self::File {
                path: PathBuf::from(trimmed),
            })
        }
    }

    /// Log- and report-safe description.
    pub fn describe(&self) -> String {
        match self {
            Self::File { path } => path.display().to_string(),
            Self::Url { url } => MediaUrl::parse(url)
                .map_or_else(|_| String::from("<invalid url>"), |u| u.redacted()),
        }
    }
}

/// Per-item lifecycle, persisted after every change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ItemState {
    Pending,
    Probing,
    Downloading {
        progress_pct: f32,
    },
    Processing {
        progress_pct: f32,
        fps: f32,
        eta_sec: Option<f32>,
    },
    Completed {
        output_path: PathBuf,
        duration_sec: f64,
    },
    Failed {
        reason: String,
        attempts: u32,
    },
    Cancelled,
    /// In progress when VertiStage stopped unexpectedly; can be resumed.
    Interrupted,
}

impl ItemState {
    pub fn is_active(&self) -> bool {
        matches!(
            self,
            Self::Probing | Self::Downloading { .. } | Self::Processing { .. }
        )
    }

    pub fn is_finished(&self) -> bool {
        matches!(
            self,
            Self::Completed { .. } | Self::Failed { .. } | Self::Cancelled
        )
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Probing => "probing",
            Self::Downloading { .. } => "downloading",
            Self::Processing { .. } => "processing",
            Self::Completed { .. } => "completed",
            Self::Failed { .. } => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        }
    }
}

/// A profile given by file path or embedded inline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ProfileRef {
    Path(PathBuf),
    Inline(Box<Profile>),
}

impl ProfileRef {
    /// Loads the referenced profile; relative paths resolve against `base`.
    pub fn load(&self, base: &Path) -> Result<Profile, BatchError> {
        match self {
            Self::Inline(profile) => {
                let profile = profile.as_ref().clone().sanitized();
                profile.validate()?;
                Ok(profile)
            }
            Self::Path(path) => {
                let path = if path.is_absolute() {
                    path.clone()
                } else {
                    base.join(path)
                };
                Ok(Profile::load(&path)?)
            }
        }
    }
}

/// One queued export.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BatchItem {
    pub id: String,
    pub source: BatchSource,
    #[serde(default)]
    pub clip: Option<ClipRange>,
    /// Per-item profile override.
    #[serde(default)]
    pub profile: Option<ProfileRef>,
    /// Explicit output name (skips the template).
    #[serde(default)]
    pub output_name: Option<String>,
    /// Title learned while probing (used by the `{title}` token).
    #[serde(default)]
    pub title: Option<String>,
    pub state: ItemState,
    #[serde(default)]
    pub attempts: u32,
}

static ID_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A short unique item id (time-based with a process-local counter).
pub fn new_item_id() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or_default();
    let n = ID_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{millis:x}{:04x}", n & 0xffff)
}

impl BatchItem {
    pub fn new(source: BatchSource, clip: Option<ClipRange>) -> Self {
        Self {
            id: new_item_id(),
            source,
            clip,
            profile: None,
            output_name: None,
            title: None,
            state: ItemState::Pending,
            attempts: 0,
        }
    }
}

/// Queue-wide settings (Pro "Batch Queue Engineering" panel).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase")]
pub struct BatchSettings {
    /// Concurrent exports (`1..=4`); 1 keeps the Neural Engine and encoder uncontended.
    pub max_workers: u8,
    /// Download the next online item while the current one encodes.
    pub prefetch: bool,
    /// Retries for transient (network) failures.
    pub retries: u32,
    /// Base back-off in seconds; doubles per attempt.
    pub backoff_sec: u32,
    /// Output file name template.
    pub template: String,
    /// Hold an OS wake lock while the queue runs.
    pub keep_awake: bool,
    /// Also export a debug-overlay video per item.
    pub debug_overlay: bool,
}

impl Default for BatchSettings {
    fn default() -> Self {
        Self {
            max_workers: 1,
            prefetch: true,
            retries: 2,
            backoff_sec: 5,
            template: String::from(DEFAULT_TEMPLATE),
            keep_awake: true,
            debug_overlay: false,
        }
    }
}

impl BatchSettings {
    #[must_use]
    pub fn sanitized(mut self) -> Self {
        self.max_workers = self.max_workers.clamp(1, 4);
        self.retries = self.retries.min(10);
        self.backoff_sec = self.backoff_sec.clamp(1, 600);
        if self.template.trim().is_empty() {
            self.template = String::from(DEFAULT_TEMPLATE);
        }
        self
    }
}

/// `queue.json`: the persistent queue state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct QueueDocument {
    pub schema_version: u32,
    pub output_dir: PathBuf,
    #[serde(default)]
    pub default_profile: Option<ProfileRef>,
    #[serde(default)]
    pub settings: BatchSettings,
    #[serde(default)]
    pub items: Vec<BatchItem>,
}

impl QueueDocument {
    pub fn new(output_dir: PathBuf) -> Self {
        Self {
            schema_version: QUEUE_SCHEMA_VERSION,
            output_dir,
            default_profile: None,
            settings: BatchSettings::default(),
            items: Vec::new(),
        }
    }

    pub fn from_json(text: &str) -> Result<Self, BatchError> {
        let raw: serde_json::Value =
            serde_json::from_str(text).map_err(|e| BatchError::Invalid(e.to_string()))?;
        let upgraded = schema::upgrade(raw, "queue", QUEUE_SCHEMA_VERSION, &[])?;
        let mut doc: Self =
            serde_json::from_value(upgraded).map_err(|e| BatchError::Invalid(e.to_string()))?;
        doc.settings = doc.settings.sanitized();
        Ok(doc)
    }

    pub fn to_json(&self) -> Result<String, BatchError> {
        serde_json::to_string_pretty(self).map_err(|e| BatchError::Invalid(e.to_string()))
    }

    /// After a crash: items that were mid-flight become [`ItemState::Interrupted`].
    pub fn mark_interrupted(&mut self) -> usize {
        let mut count = 0;
        for item in &mut self.items {
            if item.state.is_active() {
                item.state = ItemState::Interrupted;
                count += 1;
            }
        }
        count
    }

    /// Interrupted items go back to pending (user accepted "resume").
    pub fn resume_interrupted(&mut self) -> usize {
        let mut count = 0;
        for item in &mut self.items {
            if item.state == ItemState::Interrupted {
                item.state = ItemState::Pending;
                count += 1;
            }
        }
        count
    }
}

/// One entry of a JSON batch manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ManifestItem {
    /// File path or URL.
    pub input: String,
    #[serde(default)]
    pub start: Option<String>,
    #[serde(default)]
    pub end: Option<String>,
    #[serde(default)]
    pub profile: Option<ProfileRef>,
    #[serde(default)]
    pub name: Option<String>,
}

/// A JSON batch manifest (`vertistage-cli batch --manifest jobs.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    #[serde(default = "manifest_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub output_dir: Option<PathBuf>,
    #[serde(default)]
    pub profile: Option<ProfileRef>,
    #[serde(default)]
    pub settings: Option<BatchSettings>,
    pub items: Vec<ManifestItem>,
}

fn manifest_version() -> u32 {
    MANIFEST_SCHEMA_VERSION
}

impl Manifest {
    pub fn from_json(text: &str) -> Result<Self, BatchError> {
        let raw: serde_json::Value =
            serde_json::from_str(text).map_err(|e| BatchError::Invalid(e.to_string()))?;
        let upgraded = schema::upgrade(raw, "batch manifest", MANIFEST_SCHEMA_VERSION, &[])?;
        serde_json::from_value(upgraded).map_err(|e| BatchError::Invalid(e.to_string()))
    }

    /// Builds a queue; `output_dir` / `profile` arguments override the manifest's own.
    pub fn into_queue(
        self,
        output_dir: Option<PathBuf>,
        profile: Option<ProfileRef>,
    ) -> Result<QueueDocument, BatchError> {
        let output_dir = output_dir.or(self.output_dir).ok_or_else(|| {
            BatchError::Invalid(String::from(
                "no output directory given (manifest `outputDir` or --output-dir)",
            ))
        })?;
        let mut doc = QueueDocument::new(output_dir);
        doc.default_profile = profile.or(self.profile);
        if let Some(settings) = self.settings {
            doc.settings = settings.sanitized();
        }
        for (i, entry) in self.items.into_iter().enumerate() {
            let source = BatchSource::parse(&entry.input)
                .map_err(|e| BatchError::Invalid(format!("item {}: {e}", i + 1)))?;
            let clip = ClipRange::from_timecodes(entry.start.as_deref(), entry.end.as_deref())
                .map_err(|e| BatchError::Invalid(format!("item {}: {e}", i + 1)))?;
            let mut item = BatchItem::new(source, clip);
            item.profile = entry.profile;
            item.output_name = entry.name;
            doc.items.push(item);
        }
        Ok(doc)
    }
}

/// Parses a URL list: one `URL [START [END]]` or `URL START-END` per line; `#` starts a comment.
/// Drops a trailing comment: `#` starts one at the beginning of a line or after whitespace, so
/// URL fragments and file names such as `Episode#3.mp4` survive.
fn strip_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    bytes
        .iter()
        .enumerate()
        .find(|&(i, &b)| b == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()))
        // `#` is ASCII, so its byte offset is always a char boundary.
        .map_or(line, |(i, _)| &line[..i])
}

pub fn parse_url_list(text: &str) -> Result<Vec<BatchItem>, BatchError> {
    let mut items = Vec::new();
    for (number, raw) in text.lines().enumerate() {
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        let fail = |e: String| BatchError::Invalid(format!("line {}: {e}", number + 1));
        let mut parts = line.split_whitespace();
        let input = parts
            .next()
            .ok_or_else(|| fail(String::from("missing URL")))?;
        let source = BatchSource::parse(input).map_err(|e| fail(e.to_string()))?;
        let rest: Vec<&str> = parts.collect();
        let clip = match rest.as_slice() {
            [] => None,
            [range] if range.contains('-') => {
                let (start, end) = range
                    .split_once('-')
                    .ok_or_else(|| fail(String::from("bad range")))?;
                Some(
                    ClipRange::new(
                        parse_timecode(start).map_err(|e| fail(e.to_string()))?,
                        Some(parse_timecode(end).map_err(|e| fail(e.to_string()))?),
                    )
                    .map_err(|e| fail(e.to_string()))?,
                )
            }
            [start] => {
                ClipRange::from_timecodes(Some(start), None).map_err(|e| fail(e.to_string()))?
            }
            [start, end] => ClipRange::from_timecodes(Some(start), Some(end))
                .map_err(|e| fail(e.to_string()))?,
            _ => return Err(fail(String::from("expected `URL [START [END]]`"))),
        };
        items.push(BatchItem::new(source, clip));
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sources_and_rejects_live_or_unsafe_ones() {
        assert!(matches!(
            BatchSource::parse("/videos/sermon.mp4").unwrap(),
            BatchSource::File { .. }
        ));
        assert!(matches!(
            BatchSource::parse("https://youtu.be/abc").unwrap(),
            BatchSource::Url { .. }
        ));
        assert!(
            BatchSource::parse("rtsp://10.0.0.5/live").is_err(),
            "live streams are not batchable"
        );
        assert!(BatchSource::parse("file:///etc/passwd").is_err());
        assert!(BatchSource::parse("javascript:alert(1)").is_err());
        assert!(BatchSource::parse("   ").is_err());
        let src = BatchSource::parse("https://user:pw@example.com/v.mp4?sig=1").unwrap();
        assert!(!src.describe().contains("pw") && !src.describe().contains("sig"));
    }

    #[test]
    fn parses_url_lists_with_clip_ranges() {
        let text = "\
# Sunday highlights
https://www.youtube.com/watch?v=abc 00:10:00-00:11:00
https://www.youtube.com/watch?v=abc 00:45:00 00:46:30   # second clip, same video
https://vimeo.com/123
/Users/me/Movies/local.mov 1:00
";
        let items = parse_url_list(text).unwrap();
        assert_eq!(items.len(), 4);
        assert_eq!(
            items[0].clip,
            Some(ClipRange::new(600.0, Some(660.0)).unwrap())
        );
        assert_eq!(
            items[1].clip,
            Some(ClipRange::new(2700.0, Some(2790.0)).unwrap())
        );
        assert_eq!(items[2].clip, None);
        assert_eq!(items[3].clip, Some(ClipRange::new(60.0, None).unwrap()));
        assert_ne!(items[0].id, items[1].id);
        assert!(
            parse_url_list("https://e.com/a.mp4 00:05:00-00:01:00").is_err(),
            "end before start"
        );
        assert!(parse_url_list("https://e.com/a.mp4 1 2 3").is_err());
    }

    #[test]
    fn hash_marks_inside_inputs_are_not_comments() {
        let items = parse_url_list(
            "/clips/Episode#3.mov 0:10 # a comment\nhttps://e.com/v.mp4#t=5\n  # only a comment\n",
        )
        .unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(
            items[0].source,
            BatchSource::File {
                path: "/clips/Episode#3.mov".into()
            }
        );
        assert_eq!(items[0].clip, Some(ClipRange::new(10.0, None).unwrap()));
        assert_eq!(
            items[1].source,
            BatchSource::Url {
                url: String::from("https://e.com/v.mp4#t=5")
            }
        );
    }

    #[test]
    fn manifests_build_queues_with_overrides() {
        let manifest = Manifest::from_json(
            r#"{"schemaVersion":1,"outputDir":"/out","profile":"stage.vertistage.json",
                "items":[{"input":"https://youtu.be/x","start":"00:01:00","end":"00:02:00","name":"clip-a"},
                         {"input":"/media/b.mp4","profile":{"name":"Inline","aspect":"4:5"}}]}"#,
        )
        .unwrap();
        let queue = manifest
            .into_queue(Some(PathBuf::from("/override")), None)
            .unwrap();
        assert_eq!(queue.output_dir, PathBuf::from("/override"));
        assert_eq!(
            queue.default_profile,
            Some(ProfileRef::Path(PathBuf::from("stage.vertistage.json")))
        );
        assert_eq!(queue.items[0].output_name.as_deref(), Some("clip-a"));
        assert!(
            matches!(&queue.items[1].profile, Some(ProfileRef::Inline(p)) if p.name == "Inline")
        );
        assert!(
            Manifest::from_json(r#"{"items":[]}"#)
                .unwrap()
                .into_queue(None, None)
                .is_err(),
            "needs an output dir"
        );
        assert!(Manifest::from_json(r#"{"schemaVersion":5,"items":[]}"#).is_err());
    }

    #[test]
    fn queue_round_trips_and_recovers_from_crashes() {
        let mut queue = QueueDocument::new(PathBuf::from("/out"));
        let mut a = BatchItem::new(
            BatchSource::File {
                path: PathBuf::from("/a.mp4"),
            },
            None,
        );
        a.state = ItemState::Processing {
            progress_pct: 40.0,
            fps: 55.0,
            eta_sec: Some(30.0),
        };
        let mut b = BatchItem::new(
            BatchSource::File {
                path: PathBuf::from("/b.mp4"),
            },
            None,
        );
        b.state = ItemState::Completed {
            output_path: PathBuf::from("/out/b.mp4"),
            duration_sec: 60.0,
        };
        queue.items = vec![a, b];
        let mut loaded = QueueDocument::from_json(&queue.to_json().unwrap()).unwrap();
        assert_eq!(loaded, queue);
        assert_eq!(loaded.mark_interrupted(), 1);
        assert_eq!(loaded.items[0].state, ItemState::Interrupted);
        assert_eq!(loaded.resume_interrupted(), 1);
        assert_eq!(loaded.items[0].state, ItemState::Pending);
        assert!(loaded.items[1].state.is_finished());
    }

    #[test]
    fn settings_are_clamped() {
        let s = BatchSettings {
            max_workers: 9,
            retries: 99,
            backoff_sec: 0,
            template: String::from("  "),
            ..BatchSettings::default()
        }
        .sanitized();
        assert_eq!((s.max_workers, s.retries, s.backoff_sec), (4, 10, 1));
        assert_eq!(s.template, DEFAULT_TEMPLATE);
    }
}
