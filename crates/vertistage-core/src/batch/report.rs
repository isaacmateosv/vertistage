//! `batch-report.json`: the summary written into the output directory when a queue finishes.

use std::path::{Path, PathBuf};

use serde::Serialize;

use super::model::{ItemState, QueueDocument};
use super::naming::rfc3339_now;
use crate::fsutil::write_atomic;
use crate::media::ClipRange;

pub const REPORT_FILE: &str = "batch-report.json";
pub const REPORT_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportItem {
    pub index: usize,
    pub id: String,
    /// Redacted source (no credentials or signed query strings).
    pub source: String,
    pub clip: Option<ClipRange>,
    pub title: Option<String>,
    pub status: &'static str,
    pub output: Option<PathBuf>,
    pub duration_sec: Option<f64>,
    pub error: Option<String>,
    pub attempts: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchReport {
    pub schema_version: u32,
    pub generated_at: String,
    pub output_dir: PathBuf,
    pub total: usize,
    pub completed: usize,
    pub failed: usize,
    pub cancelled: usize,
    pub remaining: usize,
    pub elapsed_sec: f64,
    pub items: Vec<ReportItem>,
}

impl BatchReport {
    pub fn from_queue(queue: &QueueDocument, elapsed_sec: f64) -> Self {
        let items: Vec<ReportItem> = queue
            .items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let (output, duration_sec, error) = match &item.state {
                    ItemState::Completed {
                        output_path,
                        duration_sec,
                    } => (Some(output_path.clone()), Some(*duration_sec), None),
                    ItemState::Failed { reason, .. } => (None, None, Some(reason.clone())),
                    _ => (None, None, None),
                };
                ReportItem {
                    index: i + 1,
                    id: item.id.clone(),
                    source: item.source.describe(),
                    clip: item.clip,
                    title: item.title.clone(),
                    status: item.state.label(),
                    output,
                    duration_sec,
                    error,
                    attempts: item.attempts,
                }
            })
            .collect();
        let count = |label: &str| items.iter().filter(|i| i.status == label).count();
        let (completed, failed, cancelled) =
            (count("completed"), count("failed"), count("cancelled"));
        Self {
            schema_version: REPORT_SCHEMA_VERSION,
            generated_at: rfc3339_now(),
            output_dir: queue.output_dir.clone(),
            total: items.len(),
            completed,
            failed,
            cancelled,
            remaining: items.len() - completed - failed - cancelled,
            elapsed_sec,
            items,
        }
    }

    /// One-line summary for notifications, e.g. `4/5 clips exported • 1 failed`.
    pub fn headline(&self) -> String {
        let mut text = format!("{}/{} clips exported", self.completed, self.total);
        if self.failed > 0 {
            text.push_str(&format!(" • {} failed", self.failed));
        }
        if self.cancelled > 0 {
            text.push_str(&format!(" • {} cancelled", self.cancelled));
        }
        text
    }

    /// Writes `batch-report.json` into `dir` atomically.
    pub fn write(&self, dir: &Path) -> std::io::Result<PathBuf> {
        let path = dir.join(REPORT_FILE);
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        write_atomic(&path, &json)?;
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::batch::model::{BatchItem, BatchSource};

    #[test]
    fn summarizes_and_redacts() {
        let mut queue = QueueDocument::new(PathBuf::from("/out"));
        let mut ok = BatchItem::new(
            BatchSource::Url {
                url: String::from("https://u:secret@example.com/a.mp4?sig=x"),
            },
            None,
        );
        ok.state = ItemState::Completed {
            output_path: PathBuf::from("/out/01.mp4"),
            duration_sec: 60.0,
        };
        let mut bad = BatchItem::new(
            BatchSource::File {
                path: PathBuf::from("/in/b.mp4"),
            },
            None,
        );
        bad.state = ItemState::Failed {
            reason: String::from("no video stream"),
            attempts: 1,
        };
        queue.items = vec![
            ok,
            bad,
            BatchItem::new(
                BatchSource::File {
                    path: PathBuf::from("/in/c.mp4"),
                },
                None,
            ),
        ];
        let report = BatchReport::from_queue(&queue, 12.5);
        assert_eq!(
            (
                report.total,
                report.completed,
                report.failed,
                report.remaining
            ),
            (3, 1, 1, 1)
        );
        assert_eq!(report.headline(), "1/3 clips exported • 1 failed");
        let json = serde_json::to_string(&report).unwrap();
        assert!(!json.contains("secret") && !json.contains("sig=x"));
        assert_eq!(report.items[1].error.as_deref(), Some("no video stream"));
    }
}
