//! `BatchQueueEngine`: overnight and multi-clip reframing of local files and online VODs.
//!
//! * Mixed jobs: local files, online VOD links (several clip ranges from one video), direct URLs.
//! * Profile inheritance: a queue-wide profile with optional per-item overrides.
//! * Hardware contention control: one export at a time by default (configurable 1–4), with the
//!   next online item downloading while the current one encodes.
//! * Crash resilience: `queue.json` is rewritten atomically on every state change; after a
//!   crash, in-flight items come back as `Interrupted` and can be resumed.
//! * Retries with exponential back-off for transient network failures; broken items are
//!   skipped without stopping the queue.
//! * Collision-free tokenized output names and a final `batch-report.json`.

mod engine;
mod model;
mod naming;
mod report;

use thiserror::Error;

pub use self::engine::{BatchEngine, BatchEvent, BatchRuntime};
pub use self::model::{
    BatchItem, BatchSettings, BatchSource, DEFAULT_TEMPLATE, ItemState, MANIFEST_SCHEMA_VERSION,
    Manifest, ManifestItem, ProfileRef, QUEUE_SCHEMA_VERSION, QueueDocument, new_item_id,
    parse_url_list,
};
pub use self::naming::{
    NameContext, render_template, rfc3339_now, sanitize_file_name, today, unique_path,
};
pub use self::report::{BatchReport, REPORT_FILE, ReportItem};
use crate::profile::ProfileError;
use crate::schema::SchemaError;

#[derive(Debug, Error)]
pub enum BatchError {
    #[error("{0}")]
    Invalid(String),
    #[error(transparent)]
    Schema(#[from] SchemaError),
    #[error(transparent)]
    Profile(#[from] ProfileError),
    #[error("cannot access {}: {source}", .path.display())]
    Io {
        path: std::path::PathBuf,
        source: std::io::Error,
    },
}
