//! End-to-end smoke tests that run the real `vertistage-cli` binary.

use std::process::{Command, Output};

fn run_cli(args: &[&str]) -> std::io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_vertistage-cli"))
        .args(args)
        .output()
}

#[test]
fn info_json_reports_build_and_supported_outputs() {
    let output = run_cli(&["info", "--json"]).expect("spawn vertistage-cli");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let json: serde_json::Value = serde_json::from_slice(&output.stdout).expect("valid JSON");
    assert_eq!(json["build"]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(json["os"], std::env::consts::OS);

    let preferred = json["preferredOutput"]
        .as_str()
        .expect("preferredOutput is a string");
    let supported = json["supportedOutputs"]
        .as_array()
        .expect("supportedOutputs is an array");
    assert!(
        supported.iter().any(|kind| kind == preferred),
        "preferred output {preferred} missing from {supported:?}"
    );
    assert!(
        supported.iter().any(|kind| kind == "srt"),
        "local SRT must be available everywhere"
    );
}

#[test]
fn info_text_is_human_readable() {
    let output = run_cli(&["info"]).expect("spawn vertistage-cli");
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).expect("UTF-8 output");
    assert!(text.starts_with("VertiStage "), "unexpected output: {text}");
    assert!(text.contains("obs output"));
}

#[test]
fn version_flag_reports_workspace_version() {
    let output = run_cli(&["--version"]).expect("spawn vertistage-cli");
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).expect("UTF-8 output");
    assert!(
        text.starts_with("vertistage-cli "),
        "unexpected output: {text}"
    );
    assert!(text.contains(env!("CARGO_PKG_VERSION")));
}

#[test]
fn unknown_subcommand_is_a_usage_error() {
    let output = run_cli(&["definitely-not-a-subcommand"]).expect("spawn vertistage-cli");
    assert_eq!(
        output.status.code(),
        Some(2),
        "clap reports usage errors with exit code 2"
    );
}
