//! Child-process helpers: kill-on-drop guards, bounded stderr capture and timeouts.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::MediaError;

/// Owns a child process and kills + reaps it on drop, so errors or panics never leave orphaned
/// FFmpeg / yt-dlp processes behind.
#[derive(Debug)]
pub struct ChildGuard {
    child: Option<Child>,
    tool: &'static str,
}

impl ChildGuard {
    pub fn new(child: Child, tool: &'static str) -> Self {
        Self {
            child: Some(child),
            tool,
        }
    }

    /// A guard that owns no process (e.g. after the real child has been waited for).
    pub fn empty(tool: &'static str) -> Self {
        Self { child: None, tool }
    }

    pub fn tool(&self) -> &'static str {
        self.tool
    }

    /// Mutable access to the child (to take its pipes).
    pub fn child_mut(&mut self) -> Option<&mut Child> {
        self.child.as_mut()
    }

    /// Whether the process has already exited (without blocking).
    pub fn try_status(&mut self) -> Option<ExitStatus> {
        self.child
            .as_mut()
            .and_then(|c| c.try_wait().ok().flatten())
    }

    /// Waits for normal exit and disarms the guard.
    pub fn wait(mut self) -> std::io::Result<ExitStatus> {
        match self.child.take() {
            Some(mut child) => child.wait(),
            None => Err(std::io::Error::other("process already reaped")),
        }
    }

    /// Kills the process now (idempotent).
    pub fn kill(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Collects the last `max_lines` lines of a stream on a background thread.
#[derive(Debug)]
pub struct TailCollector {
    handle: Option<JoinHandle<Vec<String>>>,
}

impl TailCollector {
    pub fn spawn<R: Read + Send + 'static>(reader: R, max_lines: usize) -> Self {
        let handle = thread::Builder::new()
            .name(String::from("vertistage-stderr"))
            .spawn(move || {
                let mut lines = VecDeque::with_capacity(max_lines);
                for line in BufReader::new(reader).lines() {
                    let Ok(line) = line else { break };
                    if lines.len() == max_lines {
                        lines.pop_front();
                    }
                    lines.push_back(line);
                }
                lines.into_iter().collect()
            })
            .ok();
        Self { handle }
    }

    /// Waits for the stream to close and returns the collected lines.
    pub fn finish(mut self) -> Vec<String> {
        self.handle
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_default()
    }

    /// The collected lines joined into one message (trimmed).
    pub fn message(self) -> String {
        self.finish().join("\n").trim().to_owned()
    }
}

/// Runs a command to completion with a timeout, capturing stdout and stderr.
pub fn run_with_timeout(
    command: &mut Command,
    tool: &'static str,
    timeout: Duration,
) -> Result<Output, MediaError> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = command
        .spawn()
        .map_err(|source| MediaError::Spawn { tool, source })?;
    let mut guard = ChildGuard::new(child, tool);
    let child = guard.child_mut().ok_or_else(|| MediaError::ToolFailed {
        tool,
        message: String::from("no process"),
    })?;
    let stdout = child.stdout.take().map(read_all_in_background);
    let stderr = child.stderr.take().map(read_all_in_background);

    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = guard.try_status() {
            break status;
        }
        if Instant::now() >= deadline {
            guard.kill();
            return Err(MediaError::Timeout { tool, timeout });
        }
        thread::sleep(Duration::from_millis(20));
    };
    guard.kill();
    let collect =
        |h: Option<JoinHandle<Vec<u8>>>| h.and_then(|h| h.join().ok()).unwrap_or_default();
    Ok(Output {
        status,
        stdout: collect(stdout),
        stderr: collect(stderr),
    })
}

fn read_all_in_background<R: Read + Send + 'static>(mut reader: R) -> JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut buffer = Vec::new();
        let _ = reader.read_to_end(&mut buffer);
        buffer
    })
}

/// Last non-empty lines of tool output, for error messages.
pub fn tail_text(bytes: &[u8], max_lines: usize) -> String {
    let text = String::from_utf8_lossy(bytes);
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    lines[lines.len().saturating_sub(max_lines)..].join("\n")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn captures_output_of_quick_commands() {
        let output = run_with_timeout(
            Command::new("sh").args(["-c", "echo out; echo err >&2"]),
            "sh",
            Duration::from_secs(5),
        )
        .unwrap();
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "out");
        assert_eq!(tail_text(&output.stderr, 5), "err");
    }

    #[test]
    fn kills_commands_that_overrun() {
        let started = Instant::now();
        let err = run_with_timeout(
            Command::new("sleep").arg("5"),
            "sleep",
            Duration::from_millis(200),
        )
        .unwrap_err();
        assert!(matches!(err, MediaError::Timeout { .. }));
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn missing_tools_report_spawn_errors() {
        let err = run_with_timeout(
            &mut Command::new("/definitely/missing/tool"),
            "tool",
            Duration::from_secs(1),
        )
        .unwrap_err();
        assert!(matches!(err, MediaError::Spawn { .. }));
    }

    #[test]
    fn tail_keeps_the_last_lines() {
        assert_eq!(tail_text(b"a\n\nb\nc\n", 2), "b\nc");
    }
}
