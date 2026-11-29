//! Versioning for persisted JSON documents (profiles, queue state, batch manifests).
//!
//! Every document carries a top-level `schemaVersion`. Loading parses into a JSON value first,
//! runs the migration chain up to the current version, and only then deserializes into the
//! typed struct — so old files keep loading and files from newer builds fail with a clear
//! message instead of losing data silently.

use serde_json::{Map, Value};
use thiserror::Error;

/// Field holding the schema version in every persisted document.
pub const VERSION_FIELD: &str = "schemaVersion";

/// One migration step: upgrades a document from version `n` to `n + 1` in place.
pub type Migration = fn(&mut Map<String, Value>) -> Result<(), SchemaError>;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SchemaError {
    #[error("{kind} file is not a JSON object")]
    NotAnObject { kind: &'static str },
    #[error("{kind} `schemaVersion` must be a positive integer")]
    InvalidVersion { kind: &'static str },
    #[error(
        "{kind} schema version {found} is newer than this VertiStage build supports ({supported}); please update VertiStage"
    )]
    FutureVersion {
        kind: &'static str,
        found: u64,
        supported: u32,
    },
    #[error("{kind} migration from version {from} failed: {reason}")]
    Migration {
        kind: &'static str,
        from: u64,
        reason: String,
    },
}

/// Upgrades `document` to `current`. `migrations[i]` upgrades version `i + 1` to `i + 2`, so a
/// schema at version `n` needs `n - 1` migrations. A missing version is treated as version 1.
pub fn upgrade(
    mut document: Value,
    kind: &'static str,
    current: u32,
    migrations: &[Migration],
) -> Result<Value, SchemaError> {
    let object = document
        .as_object_mut()
        .ok_or(SchemaError::NotAnObject { kind })?;
    let mut version = match object.get(VERSION_FIELD) {
        None => 1,
        Some(value) => value
            .as_u64()
            .filter(|v| *v >= 1)
            .ok_or(SchemaError::InvalidVersion { kind })?,
    };
    if version > u64::from(current) {
        return Err(SchemaError::FutureVersion {
            kind,
            found: version,
            supported: current,
        });
    }
    while version < u64::from(current) {
        let step = usize::try_from(version - 1)
            .ok()
            .and_then(|i| migrations.get(i))
            .ok_or_else(|| SchemaError::Migration {
                kind,
                from: version,
                reason: String::from("no migration registered"),
            })?;
        step(object)?;
        version += 1;
    }
    object.insert(String::from(VERSION_FIELD), Value::from(current));
    Ok(document)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn rename_zone(doc: &mut Map<String, Value>) -> Result<(), SchemaError> {
        if let Some(zone) = doc.remove("zone") {
            doc.insert(String::from("redZone"), zone);
        }
        Ok(())
    }

    #[test]
    fn missing_version_means_version_one() {
        let doc = upgrade(json!({"name": "x"}), "profile", 1, &[]).unwrap();
        assert_eq!(doc[VERSION_FIELD], 1);
    }

    #[test]
    fn runs_the_migration_chain() {
        let doc = upgrade(
            json!({"schemaVersion": 1, "zone": [1]}),
            "profile",
            2,
            &[rename_zone],
        )
        .unwrap();
        assert_eq!(doc, json!({"schemaVersion": 2, "redZone": [1]}));
    }

    #[test]
    fn rejects_future_and_malformed_versions() {
        assert!(matches!(
            upgrade(json!({"schemaVersion": 9}), "queue", 1, &[]),
            Err(SchemaError::FutureVersion { found: 9, .. })
        ));
        assert!(matches!(
            upgrade(json!({"schemaVersion": "1"}), "queue", 1, &[]),
            Err(SchemaError::InvalidVersion { .. })
        ));
        assert!(matches!(
            upgrade(json!({"schemaVersion": 0}), "queue", 1, &[]),
            Err(SchemaError::InvalidVersion { .. })
        ));
        assert!(matches!(
            upgrade(json!([1, 2]), "queue", 1, &[]),
            Err(SchemaError::NotAnObject { .. })
        ));
        assert!(matches!(
            upgrade(json!({"schemaVersion": 1}), "queue", 3, &[rename_zone]),
            Err(SchemaError::Migration { from: 2, .. })
        ));
    }
}
