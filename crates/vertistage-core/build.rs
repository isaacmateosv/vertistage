//! Embeds build provenance (git revision, target triple, cargo profile) so the CLI's `--version`
//! and the desktop About window can report exactly which build is running.
//!
//! Set `VERTISTAGE_GIT_SHA` to override the revision (e.g. Docker builds without `.git`).

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=VERTISTAGE_GIT_SHA");

    let git_sha = env::var("VERTISTAGE_GIT_SHA")
        .ok()
        .map(|sha| sha.trim().to_owned())
        .filter(|sha| !sha.is_empty())
        .or_else(|| git(&["rev-parse", "--short=8", "HEAD"]))
        .unwrap_or_else(|| String::from("unknown"));

    for path in git_watch_paths() {
        println!("cargo:rerun-if-changed={}", path.display());
    }

    let target = env::var("TARGET").unwrap_or_else(|_| String::from("unknown"));
    let profile = env::var("PROFILE").unwrap_or_else(|_| String::from("unknown"));
    println!("cargo:rustc-env=VERTISTAGE_GIT_SHA={git_sha}");
    println!("cargo:rustc-env=VERTISTAGE_TARGET={target}");
    println!("cargo:rustc-env=VERTISTAGE_PROFILE={profile}");
}

/// Runs `git` with an explicit argument list and returns trimmed stdout on success.
fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// Files and directories whose modification means HEAD moved. Only existing paths are returned:
/// a missing path would make cargo rerun this script on every build.
fn git_watch_paths() -> Vec<PathBuf> {
    let mut candidates = vec![
        git(&["rev-parse", "--git-path", "HEAD"]),
        git(&["rev-parse", "--git-path", "packed-refs"]),
        git(&["rev-parse", "--git-path", "refs/heads"]),
    ];
    if let Some(branch_ref) = git(&["symbolic-ref", "-q", "HEAD"]) {
        candidates.push(git(&["rev-parse", "--git-path", &branch_ref]));
    }
    candidates
        .into_iter()
        .flatten()
        .map(PathBuf::from)
        .filter(|path| path.exists())
        .collect()
}
