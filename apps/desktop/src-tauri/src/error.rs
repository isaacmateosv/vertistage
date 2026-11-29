//! The error type returned by every command: a user-facing message.

use serde::{Serialize, Serializer};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandError(String);

impl CommandError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CommandError {}

impl Serialize for CommandError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

macro_rules! impl_from_display {
    ($($t:ty),* $(,)?) => {
        $(impl From<$t> for CommandError {
            fn from(err: $t) -> Self {
                Self(err.to_string())
            }
        })*
    };
}

impl_from_display!(
    vertistage_core::media::MediaError,
    vertistage_core::media::UrlError,
    vertistage_core::media::TimecodeError,
    vertistage_core::profile::ProfileError,
    vertistage_core::batch::BatchError,
    vertistage_core::source::SourceError,
    vertistage_core::detect::DetectError,
    vertistage_core::models::ModelError,
    vertistage_core::export::ExportError,
    vertistage_outputs::OutputError,
    vertistage_outputs::obs::ObsError,
    tauri::Error,
    std::io::Error,
);

pub type CommandResult<T> = Result<T, CommandError>;
