//! Timecodes (`HH:MM:SS.mmm`) and In/Out clip ranges.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Error)]
pub enum TimecodeError {
    #[error("invalid timecode {0:?}; use SS, MM:SS or HH:MM:SS with optional .mmm")]
    Invalid(String),
    #[error("clip start ({start:.3}s) must be before its end ({end:.3}s)")]
    EmptyRange { start: f64, end: f64 },
    #[error("clip times must be finite and not negative")]
    Negative,
}

/// Parses `SS`, `SS.mmm`, `MM:SS(.mmm)` or `HH:MM:SS(.mmm)` into seconds.
pub fn parse_timecode(text: &str) -> Result<f64, TimecodeError> {
    let invalid = || TimecodeError::Invalid(text.to_owned());
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > 32 {
        return Err(invalid());
    }
    let parts: Vec<&str> = trimmed.split(':').collect();
    if parts.len() > 3 {
        return Err(invalid());
    }
    let mut seconds = 0.0;
    for (i, part) in parts.iter().enumerate() {
        let is_last = i + 1 == parts.len();
        let valid_chars = part
            .chars()
            .all(|c| c.is_ascii_digit() || (is_last && c == '.'));
        if part.is_empty() || !valid_chars || part.matches('.').count() > 1 {
            return Err(invalid());
        }
        let value: f64 = part.parse().map_err(|_| invalid())?;
        // Minutes and seconds after a colon must stay below 60.
        if i > 0 && value >= 60.0 {
            return Err(invalid());
        }
        seconds = seconds * 60.0 + value;
    }
    if seconds.is_finite() {
        Ok(seconds)
    } else {
        Err(invalid())
    }
}

/// Formats seconds as `HH:MM:SS.mmm`.
pub fn format_timecode(seconds: f64) -> String {
    let total_ms = (seconds.max(0.0) * 1000.0).round() as u64;
    let (h, rem) = (total_ms / 3_600_000, total_ms % 3_600_000);
    let (m, rem) = (rem / 60_000, rem % 60_000);
    format!("{h:02}:{m:02}:{:02}.{:03}", rem / 1000, rem % 1000)
}

/// Seconds with millisecond precision, as passed to `-ss` / `-t`.
pub fn format_seconds(seconds: f64) -> String {
    format!("{:.3}", seconds.max(0.0))
}

/// An In/Out trim range in seconds; `end_sec = None` runs to the end of the media.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ClipRange {
    pub start_sec: f64,
    pub end_sec: Option<f64>,
}

impl ClipRange {
    pub fn new(start_sec: f64, end_sec: Option<f64>) -> Result<Self, TimecodeError> {
        let range = Self { start_sec, end_sec };
        range.validate()?;
        Ok(range)
    }

    /// Parses optional `--start` / `--end` timecodes.
    pub fn from_timecodes(
        start: Option<&str>,
        end: Option<&str>,
    ) -> Result<Option<Self>, TimecodeError> {
        if start.is_none() && end.is_none() {
            return Ok(None);
        }
        let start_sec = start.map(parse_timecode).transpose()?.unwrap_or(0.0);
        let end_sec = end.map(parse_timecode).transpose()?;
        Self::new(start_sec, end_sec).map(Some)
    }

    pub fn validate(&self) -> Result<(), TimecodeError> {
        if !self.start_sec.is_finite() || self.start_sec < 0.0 {
            return Err(TimecodeError::Negative);
        }
        if let Some(end) = self.end_sec {
            if !end.is_finite() || end < 0.0 {
                return Err(TimecodeError::Negative);
            }
            if end <= self.start_sec {
                return Err(TimecodeError::EmptyRange {
                    start: self.start_sec,
                    end,
                });
            }
        }
        Ok(())
    }

    /// Clip length when the end is known.
    pub fn duration(&self) -> Option<f64> {
        self.end_sec.map(|end| end - self.start_sec)
    }

    /// Effective length within media of `media_duration` seconds.
    pub fn effective_duration(&self, media_duration: Option<f64>) -> Option<f64> {
        let end = match (self.end_sec, media_duration) {
            (Some(end), Some(total)) => end.min(total),
            (Some(end), None) => end,
            (None, Some(total)) => total,
            (None, None) => return None,
        };
        Some((end - self.start_sec).max(0.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_timecode_forms() {
        assert_eq!(parse_timecode("90").unwrap(), 90.0);
        assert_eq!(parse_timecode("1:30").unwrap(), 90.0);
        assert_eq!(parse_timecode("01:02:03").unwrap(), 3723.0);
        assert!((parse_timecode("00:00:01.250").unwrap() - 1.25).abs() < 1e-9);
        assert!((parse_timecode(" 2.5 ").unwrap() - 2.5).abs() < 1e-9);
    }

    #[test]
    fn rejects_malformed_timecodes() {
        for bad in [
            "",
            "abc",
            "1:2:3:4",
            "00:61",
            "-5",
            "1.2.3",
            "1:",
            ":30",
            "1e3",
            "00:00:01;12",
        ] {
            assert!(parse_timecode(bad).is_err(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn formats_round_trip() {
        assert_eq!(format_timecode(3723.25), "01:02:03.250");
        assert_eq!(format_timecode(-4.0), "00:00:00.000");
        assert_eq!(parse_timecode(&format_timecode(5025.5)).unwrap(), 5025.5);
        assert_eq!(format_seconds(1.23456), "1.235");
    }

    #[test]
    fn clip_ranges_validate_and_measure() {
        let clip = ClipRange::from_timecodes(Some("00:10:00"), Some("00:11:00"))
            .unwrap()
            .unwrap();
        assert_eq!(clip.duration(), Some(60.0));
        assert_eq!(clip.effective_duration(Some(630.0)), Some(30.0));
        assert!(ClipRange::from_timecodes(None, None).unwrap().is_none());
        let open = ClipRange::from_timecodes(Some("30"), None)
            .unwrap()
            .unwrap();
        assert_eq!(open.effective_duration(Some(100.0)), Some(70.0));
        assert!(matches!(
            ClipRange::new(10.0, Some(5.0)),
            Err(TimecodeError::EmptyRange { .. })
        ));
        assert!(matches!(
            ClipRange::new(f64::NAN, None),
            Err(TimecodeError::Negative)
        ));
    }
}
