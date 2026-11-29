//! Process-level telemetry test for the daemon's `RUST_LOG` filter.
//!
//! The test-only `repovec-mcpd-telemetry-probe` binary installs the same
//! formatting subscriber as the daemon, which writes to standard output. Each
//! scenario drives one endpoint event and asserts the event and its bounded
//! fields in the child's collected output, so the filter is exercised as an
//! operator would use it.

#![expect(
    clippy::panic_in_result_fn,
    reason = "test bodies and behavioural steps assert inside fallible functions"
)]

use std::{
    io::{BufRead, BufReader},
    net::SocketAddr,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

/// Forwards a child's output lines to the test channel until it closes.
fn forward_lines(reader: impl BufRead, sender: &mpsc::UnboundedSender<String>) {
    for line in reader.lines().map_while(Result::ok) {
        if sender.send(strip_ansi(&line)).is_err() {
            break;
        }
    }
}

use camino::{Utf8Path, Utf8PathBuf};
use cap_std::{ambient_authority, fs_utf8::Dir};
use pretty_assertions::assert_eq;
use repovec_mcpd_test_support::{
    HarnessError,
    HarnessResult,
    at,
    content_type,
    requests::{ModernCall, modern_call},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio::sync::mpsc;

/// Kills and reaps a probe child when it goes out of scope.
struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) { stop_child(&mut self.0); }
}

/// Kills and reaps one child, ignoring an already-finished process.
fn stop_child(child: &mut Child) {
    if child.kill().is_err() {
        // The probe already exited.
    }
    if child.wait().is_err() {
        // The probe could not be reaped.
    }
}

/// A running telemetry probe and its collected output.
struct Probe {
    /// The probe process, cleaned up even when readiness fails.
    child: ChildGuard,
    /// The address the probe listens on, once it reports readiness.
    address: Option<SocketAddr>,
    /// Standard-output lines as the probe writes them.
    output: mpsc::UnboundedReceiver<String>,
    /// Lines already received, with terminal escape sequences removed.
    logs: Vec<String>,
}

impl Probe {
    /// Starts the probe in the given mode with `RUST_LOG` set for the child.
    async fn start(mode: &str) -> HarnessResult<Self> {
        let mut command = Command::new(env!("CARGO_BIN_EXE_repovec-mcpd-telemetry-probe"));
        command.arg(mode).env("RUST_LOG", "repovec_mcpd=debug");
        let mut probe = Self::spawn(&mut command)?;
        probe.await_ready().await?;
        Ok(probe)
    }

    /// Spawns `command` with a piped standard output and a reaping guard.
    fn spawn(command: &mut Command) -> HarnessResult<Self> {
        let mut child = ChildGuard(
            command
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|error| HarnessError::Serve(format!("the probe should start: {error}")))?,
        );
        let stdout =
            child.0.stdout.take().ok_or_else(|| {
                HarnessError::MissingValue("the probe's standard output".to_owned())
            })?;

        let (output_sender, output) = mpsc::unbounded_channel();
        thread::spawn(move || forward_lines(BufReader::new(stdout), &output_sender));
        Ok(Self {
            child,
            address: None,
            output,
            logs: Vec::new(),
        })
    }

    /// Waits for the readiness line and records the bound address.
    async fn await_ready(&mut self) -> HarnessResult<()> {
        let line = tokio::time::timeout(Duration::from_secs(10), self.output.recv())
            .await
            .map_err(|_| HarnessError::Timeout("the probe's readiness line".to_owned()))?
            .ok_or_else(|| HarnessError::NotReady)?;
        let address = line
            .parse()
            .map_err(|error| HarnessError::MissingValue(format!("the probe's address: {error}")))?;
        self.address = Some(address);
        Ok(())
    }

    /// Returns the `/mcp` URL once readiness has been observed.
    fn url(&self) -> HarnessResult<String> {
        let address = self
            .address
            .ok_or_else(|| HarnessError::MissingValue("the probe's address".to_owned()))?;
        Ok(format!("http://{address}/mcp"))
    }

    /// Waits until a collected line contains `needle`.
    async fn wait_for(&mut self, needle: &str) -> HarnessResult<()> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if self.logs.iter().any(|line| line.contains(needle)) {
                return Ok(());
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(HarnessError::Timeout(format!("the probe log {needle}")));
            }
            match tokio::time::timeout(remaining, self.output.recv()).await {
                Ok(Some(line)) => self.logs.push(line),
                Ok(None) => {
                    return Err(HarnessError::MissingValue(format!(
                        "the probe log line {needle}"
                    )));
                }
                Err(_) => return Err(HarnessError::Timeout(format!("the probe log {needle}"))),
            }
        }
    }

    /// Stops the probe and returns its collected output.
    async fn finish(mut self) -> HarnessResult<String> {
        stop_child(&mut self.child.0);
        while let Ok(Some(line)) =
            tokio::time::timeout(Duration::from_secs(2), self.output.recv()).await
        {
            self.logs.push(line);
        }
        Ok(self.logs.join("\n"))
    }
}

/// Skips one CSI sequence after its `[` introducer.
fn skip_csi(chars: &mut impl Iterator<Item = char>) {
    for next in chars {
        if next.is_ascii_alphabetic() {
            return;
        }
    }
}

/// Removes ANSI CSI sequences from one captured line.
fn strip_ansi(line: &str) -> String {
    let mut result = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(ch) = chars.next() {
        if ch != '\u{1b}' {
            result.push(ch);
            continue;
        }
        if chars.next() == Some('[') {
            skip_csi(&mut chars);
        }
    }
    result
}

#[tokio::test]
async fn rust_log_exposes_a_dropped_progress_update() -> HarnessResult<()> {
    let mut probe = Probe::start("progress").await?;
    let url = probe.url()?;
    let response = modern_call(&reqwest::Client::new(), &url, ModernCall::new(1, "echo"))
        .send()
        .await?;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "the probe serves the call"
    );
    let body: Value = response.json().await?;
    assert_eq!(
        at(&body, "/result/isError")?,
        json!(false),
        "dropping the progress update is not an error"
    );

    probe.wait_for("mcp_progress_dropped").await?;
    let logs = probe.finish().await?;
    assert!(
        logs.contains("has_token=false"),
        "the dropped-progress event carries its bounded field:\n{logs}"
    );
    Ok(())
}

#[tokio::test]
async fn rust_log_exposes_cancellation_propagation() -> HarnessResult<()> {
    let mut probe = Probe::start("cancellation").await?;
    let url = probe.url()?;
    let mut response = modern_call(
        &reqwest::Client::new(),
        &url,
        ModernCall::new(2, "echo").with_progress(),
    )
    .send()
    .await?;
    assert_eq!(
        content_type(&response),
        "text/event-stream",
        "a progress token keeps the response open until cancellation"
    );
    let first = tokio::time::timeout(Duration::from_secs(5), response.chunk())
        .await
        .map_err(|_| HarnessError::Timeout("the first SSE event".to_owned()))??
        .ok_or_else(|| HarnessError::MissingValue("the first SSE chunk".to_owned()))?;
    assert!(!first.is_empty(), "the first chunk is not empty");
    drop(response);

    probe.wait_for("mcp_cancellation_propagated").await?;
    let logs = probe.finish().await?;
    assert!(
        logs.contains("cancelled=true"),
        "the cancellation event records that it fired:\n{logs}"
    );
    assert!(
        logs.contains("delivered=true"),
        "the cancellation event records delivery:\n{logs}"
    );
    Ok(())
}

/// Returns the repository root.
fn repository_root() -> Utf8PathBuf {
    Utf8Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

#[tokio::test]
async fn a_live_probe_is_reaped_when_readiness_fails() -> HarnessResult<()> {
    assert!(
        Dir::open_ambient_dir("/proc/self", ambient_authority()).is_ok(),
        "the test requires process inspection through /proc"
    );
    let target = Dir::open_ambient_dir(repository_root().join("target"), ambient_authority())
        .map_err(HarnessError::Io)?;
    let prefix = format!("probe-child-{}", std::process::id());
    let marker = format!("{prefix}.pid");
    let go = format!("{prefix}.go");
    let marker_relative = Utf8Path::new(&marker);
    let go_relative = Utf8Path::new(&go);
    for name in [marker_relative, go_relative] {
        if target.remove_file(name).is_err() {
            // No stale file from an earlier run.
        }
    }
    let marker_path = repository_root().join("target").join(&marker);
    let go_path = repository_root().join("target").join(&go);

    let mut command = Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(concat!(
            "printf '%d' $$ > \"$1\"; ",
            "while [ ! -e \"$2\" ]; do sleep 0.05; done; ",
            "printf 'not-an-address\\n'; exec sleep 30"
        ))
        .arg("sh")
        .arg(&marker_path)
        .arg(&go_path);
    let mut probe = Probe::spawn(&mut command)?;

    let pid = wait_for_pid(&target, marker_relative).await?;
    assert!(
        Dir::open_ambient_dir(format!("/proc/{pid}"), ambient_authority()).is_ok(),
        "the child is observable while it is alive"
    );
    target.write(go_relative, "").map_err(HarnessError::Io)?;
    let result = probe.await_ready().await;
    drop(probe);
    if target.remove_file(marker_relative).is_err() {
        // The marker was already removed.
    }
    if target.remove_file(go_relative).is_err() {
        // The go file was already removed.
    }
    assert!(
        result.is_err(),
        "the invalid readiness line must fail the start"
    );

    match Dir::open_ambient_dir(format!("/proc/{pid}"), ambient_authority()) {
        Ok(_) => Err(HarnessError::Serve(
            "the cleanup guard left the child running".to_owned(),
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(HarnessError::Io(error)),
    }
}

/// Waits for the child to publish its pid.
async fn wait_for_pid(target: &Dir, marker: &Utf8Path) -> HarnessResult<String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(pid) = target.read_to_string(marker)
            && !pid.trim().is_empty()
        {
            return Ok(pid.trim().to_owned());
        }
        if Instant::now() >= deadline {
            return Err(HarnessError::Timeout("the probe's pid".to_owned()));
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
