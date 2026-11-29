//! Output file naming: tokenized templates, cross-platform sanitization and collision-free
//! de-duplication (`_1`, `_2`, …) so outputs never silently overwrite each other.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::geometry::AspectRatio;

/// Longest file stem we produce, in bytes (well below every filesystem's 255-byte limit).
const MAX_STEM_BYTES: usize = 150;
const WINDOWS_RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Values available to a template.
#[derive(Debug, Clone)]
pub struct NameContext<'a> {
    /// 1-based position in the queue.
    pub index: usize,
    pub title: &'a str,
    pub aspect: AspectRatio,
    pub profile: &'a str,
    /// File stem of a local source.
    pub source: &'a str,
    pub start_sec: Option<f64>,
    pub end_sec: Option<f64>,
    pub id: &'a str,
    /// `YYYY-MM-DD`.
    pub date: String,
}

/// Renders a template such as `{index:02}_{title}_{aspect}.mp4`. Tokens: `{index}`,
/// `{index:0N}`, `{title}`, `{aspect}` (e.g. `9x16`), `{profile}`, `{source}`, `{start}`,
/// `{end}` (seconds), `{date}`, `{id}`. Unknown tokens are kept literally. The result is
/// sanitized and always ends in `.mp4`.
pub fn render_template(template: &str, ctx: &NameContext<'_>) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push_str(&rest[open..]);
            rest = "";
            break;
        };
        let token = &after[..close];
        match expand(token, ctx) {
            Some(value) => out.push_str(&value),
            None => {
                out.push('{');
                out.push_str(token);
                out.push('}');
            }
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    sanitize_file_name(&out)
}

fn expand(token: &str, ctx: &NameContext<'_>) -> Option<String> {
    let (name, spec) = token
        .split_once(':')
        .map_or((token, None), |(n, s)| (n, Some(s)));
    let secs =
        |v: Option<f64>| v.map_or_else(String::new, |s| format!("{}", s.max(0.0).round() as u64));
    Some(match name {
        "index" => match spec
            .and_then(|s| s.strip_prefix('0'))
            .and_then(|w| w.parse::<usize>().ok())
        {
            Some(width) => format!("{:0width$}", ctx.index, width = width.min(9)),
            None => ctx.index.to_string(),
        },
        "title" => ctx.title.to_owned(),
        "aspect" => ctx.aspect.label().replace(':', "x"),
        "profile" => ctx.profile.to_owned(),
        "source" => ctx.source.to_owned(),
        "start" => secs(ctx.start_sec),
        "end" => secs(ctx.end_sec),
        "date" => ctx.date.clone(),
        "id" => ctx.id.to_owned(),
        _ => return None,
    })
}

/// Makes a name safe on macOS, Windows and Linux: no path separators, reserved characters,
/// control characters, reserved device names, trailing dots/spaces or over-long stems.
pub fn sanitize_file_name(name: &str) -> String {
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, ext))
            if !stem.is_empty()
                && !ext.is_empty()
                && ext.len() <= 5
                && ext.chars().all(|c| c.is_ascii_alphanumeric()) =>
        {
            (stem, ext.to_ascii_lowercase())
        }
        _ => (name, String::from("mp4")),
    };
    let mut cleaned = String::with_capacity(stem.len());
    let mut last_was_sep = false;
    for c in stem.chars() {
        let mapped = if c.is_control()
            || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            || c.is_whitespace()
        {
            '_'
        } else {
            c
        };
        if mapped == '_' {
            if !last_was_sep {
                cleaned.push('_');
            }
            last_was_sep = true;
        } else {
            cleaned.push(mapped);
            last_was_sep = false;
        }
    }
    let mut stem = cleaned
        .trim_matches(|c: char| c == '.' || c == '_' || c == ' ' || c == '-')
        .to_owned();
    if stem.len() > MAX_STEM_BYTES {
        let mut cut = MAX_STEM_BYTES;
        while !stem.is_char_boundary(cut) {
            cut -= 1;
        }
        stem.truncate(cut);
        stem = stem.trim_end_matches(['.', '_', ' ', '-']).to_owned();
    }
    if stem.is_empty() {
        stem = String::from("untitled");
    }
    let base = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    if WINDOWS_RESERVED.contains(&base.as_str()) {
        stem.insert(0, '_');
    }
    let extension = if extension == "mp4" || extension == "mov" || extension == "m4v" {
        extension
    } else {
        String::from("mp4")
    };
    format!("{stem}.{extension}")
}

/// A path in `dir` for `file_name` that neither exists on disk nor appears in `taken`, adding
/// `_1`, `_2`, … before the extension as needed.
pub fn unique_path(dir: &Path, file_name: &str, taken: &HashSet<PathBuf>) -> PathBuf {
    let candidate = dir.join(file_name);
    if !candidate.exists() && !taken.contains(&candidate) {
        return candidate;
    }
    let (stem, ext) = file_name.rsplit_once('.').unwrap_or((file_name, "mp4"));
    (1u32..)
        .map(|n| dir.join(format!("{stem}_{n}.{ext}")))
        .find(|p| !p.exists() && !taken.contains(p))
        .unwrap_or(candidate)
}

/// Today's UTC date as `YYYY-MM-DD`.
pub fn today() -> String {
    let (y, m, d, ..) = civil_now();
    format!("{y:04}-{m:02}-{d:02}")
}

/// Current UTC time as RFC 3339 (`2026-11-27T23:59:59Z`).
pub fn rfc3339_now() -> String {
    let (y, mo, d, h, mi, s) = civil_now();
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

fn civil_now() -> (i64, u32, u32, u32, u32, u32) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default();
    civil_from_unix(secs)
}

/// UTC civil date/time from Unix seconds (Howard Hinnant's algorithm).
fn civil_from_unix(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (
        year,
        month,
        day,
        (rem / 3600) as u32,
        ((rem % 3600) / 60) as u32,
        (rem % 60) as u32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx<'a>(title: &'a str) -> NameContext<'a> {
        NameContext {
            index: 3,
            title,
            aspect: AspectRatio::Portrait9x16,
            profile: "Stage Speaker",
            source: "sermon",
            start_sec: Some(600.4),
            end_sec: Some(660.0),
            id: "abc123",
            date: String::from("2026-11-27"),
        }
    }

    #[test]
    fn renders_the_default_template() {
        assert_eq!(
            render_template(
                "{index:02}_{title}_{aspect}.mp4",
                &ctx("Sunday Service — Live")
            ),
            "03_Sunday_Service_—_Live_9x16.mp4"
        );
        assert_eq!(
            render_template("{date}-{profile}-{start}-{end}", &ctx("x")),
            "2026-11-27-Stage_Speaker-600-660.mp4"
        );
        assert_eq!(
            render_template("{unknown}_{index}", &ctx("x")),
            "{unknown}_3.mp4"
        );
        assert_eq!(render_template("{title", &ctx("x")), "{title.mp4");
    }

    #[test]
    fn sanitizes_hostile_titles() {
        assert_eq!(sanitize_file_name("../../etc/passwd"), "etc_passwd.mp4");
        assert_eq!(
            sanitize_file_name("a<b>c:d\"e|f?g*h\\i.mp4"),
            "a_b_c_d_e_f_g_h_i.mp4"
        );
        assert_eq!(sanitize_file_name("CON.mp4"), "_CON.mp4");
        assert_eq!(sanitize_file_name("nul"), "_nul.mp4");
        assert_eq!(sanitize_file_name("trailing dots... "), "trailing_dots.mp4");
        assert_eq!(sanitize_file_name("\u{0}\u{1b}[31m"), "[31m.mp4");
        assert_eq!(sanitize_file_name(""), "untitled.mp4");
        assert_eq!(
            sanitize_file_name("clip.exe"),
            "clip.mp4",
            "only video extensions survive"
        );
        let long = sanitize_file_name(&"é".repeat(200));
        assert!(long.len() <= MAX_STEM_BYTES + 4 && long.ends_with(".mp4"));
    }

    #[test]
    fn deduplicates_against_disk_and_planned_names() {
        let dir = std::env::temp_dir().join(format!("vertistage-naming-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("clip.mp4"), b"x").unwrap();
        let mut taken = HashSet::new();
        let first = unique_path(&dir, "clip.mp4", &taken);
        assert_eq!(first, dir.join("clip_1.mp4"));
        taken.insert(first);
        assert_eq!(
            unique_path(&dir, "clip.mp4", &taken),
            dir.join("clip_2.mp4")
        );
        assert_eq!(
            unique_path(&dir, "other.mp4", &taken),
            dir.join("other.mp4")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn civil_dates() {
        assert_eq!(civil_from_unix(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(civil_from_unix(1_795_910_399), (2026, 11, 28, 23, 59, 59));
        assert_eq!(civil_from_unix(951_782_400), (2000, 2, 29, 0, 0, 0));
        assert_eq!(today().len(), 10);
        assert!(rfc3339_now().ends_with('Z'));
    }
}
