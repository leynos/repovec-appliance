//! Probe-process protocol for the process-level lifecycle workflow test.
//!
//! This helper owns the probe command-line step description, the secret-free
//! JSON report types, and the process spawn that runs one lifecycle step in a
//! fresh operating-system process. Keeping it here lets the integration test
//! stay focused on the workflow sequence and its assertions.

use std::{
    error::Error,
    io::Write,
    process::{Command, Stdio},
};

use camino::Utf8Path;
use repovec_test_helpers::github_token_workflow::{CLIENT_ID, require};
use serde_json::Value;

/// Path of the probe binary built for this package.
const PROBE: &str = env!("CARGO_BIN_EXE_repovecd-token-lifecycle-probe");

/// Assertion label attached to one probe report check.
#[derive(Clone, Copy)]
pub struct Label<'a>(&'a str);

impl<'a> Label<'a> {
    /// Builds a label for probe report diagnostics.
    pub const fn new(text: &'a str) -> Self { Self(text) }

    /// Returns the underlying diagnostic text.
    pub const fn as_str(self) -> &'a str { self.0 }
}

/// Loopback origin passed to one probe process.
#[derive(Clone, Copy)]
pub struct Origin<'a>(&'a str);

impl<'a> Origin<'a> {
    /// Builds an origin argument for one probe process.
    pub const fn new(text: &'a str) -> Self { Self(text) }

    /// Returns the origin text.
    pub const fn as_str(self) -> &'a str { self.0 }
}

/// JSON field name read from a probe report.
#[derive(Clone, Copy)]
enum Field {
    /// Outcome field.
    Outcome,
    /// Failure category field.
    Category,
    /// Generation field.
    Generation,
    /// Status field.
    Status,
}

impl Field {
    /// Returns the JSON field name.
    const fn name(self) -> &'static str {
        match self {
            Self::Outcome => "outcome",
            Self::Category => "category",
            Self::Generation => "generation",
            Self::Status => "status",
        }
    }
}

/// One probe step's input parameters.
pub struct Step<'a> {
    /// Wall-clock observation in Unix seconds.
    pub now: i64,
    /// Whether the invocation may present the device-login prompt.
    pub is_interactive: bool,
    /// Access-token sentinel the step expects to release, if any.
    pub expected_secret: Option<&'a str>,
}

/// Outcome reported by one probe process.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    /// The invocation released a credential.
    Released,
    /// The invocation failed with a stable category.
    Error,
}

/// Stored credential status reported after one probe step.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    /// A ready credential is stored.
    Ready,
    /// A rejected credential awaits device-flow reauthentication.
    NeedsDeviceFlow,
}

/// Parsed secret-free report from one probe process.
pub struct Report {
    /// Outcome kind.
    pub outcome: Outcome,
    /// Stable failure category for an error outcome.
    pub category: Option<String>,
    /// Released credential generation, if any.
    pub generation: Option<String>,
    /// Number of device-login prompts presented.
    pub prompts: u32,
    /// Whether the released token matched the expected sentinel.
    pub secret_matched: Option<bool>,
    /// Stored credential status after the invocation.
    pub status: Status,
}

impl Report {
    /// Parses the probe's standard-output JSON report.
    pub fn parse(bytes: &[u8]) -> Result<Self, Box<dyn Error>> {
        let value: Value = serde_json::from_slice(bytes)?;
        Ok(Self {
            outcome: Outcome::parse(string_field(&value, Field::Outcome)?.as_str())?,
            category: optional_string_field(&value, Field::Category)?,
            generation: optional_string_field(&value, Field::Generation)?,
            prompts: value
                .get("prompts")
                .and_then(Value::as_u64)
                .and_then(|count| u32::try_from(count).ok())
                .ok_or("probe report missing prompts count")?,
            secret_matched: value.get("secret_matched").and_then(Value::as_bool),
            status: Status::parse(string_field(&value, Field::Status)?.as_str())?,
        })
    }
}

impl Outcome {
    /// Parses an outcome label from the probe protocol.
    pub fn parse(label: &str) -> Result<Self, Box<dyn Error>> {
        match label {
            "released" => Ok(Self::Released),
            "error" => Ok(Self::Error),
            other => Err(format!("unknown probe outcome {other:?}").into()),
        }
    }
}

impl Status {
    /// Parses a stored-status label from the probe protocol.
    pub fn parse(label: &str) -> Result<Self, Box<dyn Error>> {
        match label {
            "ready" => Ok(Self::Ready),
            "needs_device_flow" => Ok(Self::NeedsDeviceFlow),
            other => Err(format!("unexpected probe status {other:?}").into()),
        }
    }
}

/// Reads a required string field from a probe report.
fn string_field(value: &Value, field: Field) -> Result<String, Box<dyn Error>> {
    optional_string_field(value, field)?
        .ok_or_else(|| format!("probe report missing {}", field.name()).into())
}

/// Reads an optional string field from a probe report.
fn optional_string_field(value: &Value, field: Field) -> Result<Option<String>, Box<dyn Error>> {
    match value.get(field.name()) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(format!("probe report field {} is not a string", field.name()).into()),
    }
}

/// Runs one probe process against the store and loopback origin.
pub fn run_probe(
    root: &Utf8Path,
    origin: Origin<'_>,
    step: &Step<'_>,
) -> Result<Report, Box<dyn Error>> {
    let mut command = Command::new(PROBE);
    command
        .arg("--root")
        .arg(root.as_str())
        .arg("--origin")
        .arg(origin.as_str())
        .arg("--now")
        .arg(step.now.to_string())
        .arg("--client-id")
        .arg(CLIENT_ID)
        .arg("--scope")
        .arg("repo")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if step.is_interactive {
        command.arg("--interactive");
    }
    if let Some(secret) = step.expected_secret {
        command.arg("--expect-secret").arg(secret);
    }
    let mut child = command.spawn()?;
    let stdin = child.stdin.take();
    drop(stdin);
    let mut output = child.wait_with_output()?;
    if !output.status.success() {
        writeln!(
            std::io::stderr().lock(),
            "probe stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        )?;
        return Err(format!("probe exited with {}", output.status).into());
    }
    let trailing = output.stdout.last().copied();
    if trailing == Some(b'\n') {
        output.stdout.pop();
    }
    Report::parse(&output.stdout)
}

/// Requirements for one released probe report.
pub struct ReleaseExpectation<'a> {
    /// Diagnostic label for this report.
    pub label: Label<'a>,
    /// Expected stored status.
    pub status: Status,
    /// Generation the release must preserve, when checking a validation.
    pub expected_generation: Option<&'a str>,
}

/// Requires a released report with the expected status, generation, and token.
pub fn require_released(
    report: &Report,
    expectation: &ReleaseExpectation<'_>,
) -> Result<String, Box<dyn Error>> {
    let label = expectation.label.as_str();
    require(
        report.outcome == Outcome::Released,
        &format!("{label}: expected a release"),
    )?;
    require(
        report.status == expectation.status,
        &format!(
            "{label}: expected status {:?}, got {:?}",
            expectation.status, report.status
        ),
    )?;
    require(
        report.secret_matched == Some(true),
        &format!("{label}: released token did not match the expected sentinel"),
    )?;
    let generation = report
        .generation
        .as_deref()
        .ok_or_else(|| format!("{label}: release did not report a generation"))?;
    if let Some(expected) = expectation.expected_generation {
        require(
            generation == expected,
            &format!("{label}: expected generation {expected}, got {generation}"),
        )?;
    }
    Ok(generation.to_owned())
}
