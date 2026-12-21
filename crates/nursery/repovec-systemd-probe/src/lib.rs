//! Interfaces for evidence-producing Podman and systemd consumer probes.
//!
//! This crate is in the repovec nursery. It models source artefacts, generated
//! units, raw external-tool evidence, and the ports implemented by concrete
//! Podman-generator and `systemd-analyze verify` adapters.
//!
//! # Verify a generated unit
//!
//! A test adapter can supply evidence without invoking a live service manager.
//! The verifier below simulates a failed check after successful generation.
//!
//! ```
//! use std::convert::Infallible;
//!
//! use repovec_systemd_probe::*;
//! use repovec_unit_contract::ArtefactId;
//!
//! struct Fixture;
//! impl QuadletGenerator for Fixture {
//!     type Error = Infallible;
//!     fn generate(&self, inputs: &[QuadletSource<'_>]) -> Result<GenerationReport, Self::Error> {
//!         assert_eq!(inputs[0].id().as_str(), "demo.container");
//!         assert!(inputs[0].expose_contents().contains("Image="));
//!         let invocation = ProbeInvocation::new(
//!             ProbeStage::QuadletGeneration,
//!             "generator",
//!             vec![],
//!             Some("1".into()),
//!         );
//!         let output = ProbeOutput::new(Some(0), vec![], vec![]);
//!         assert!(output.succeeded());
//!         let unit = GeneratedUnit::new("demo.service", "[Service]");
//!         Ok(GenerationReport::new(
//!             vec![unit],
//!             ToolEvidence::new(invocation, output),
//!             vec![],
//!         ))
//!     }
//! }
//!
//! impl SystemdVerifier for Fixture {
//!     type Error = Infallible;
//!     fn verify(
//!         &self,
//!         inputs: &[NativeUnitSource<'_>],
//!     ) -> Result<VerificationReport, Self::Error> {
//!         assert_eq!(inputs[0].id().as_str(), "demo.service");
//!         assert_eq!(inputs[0].expose_contents(), "[Service]");
//!         let invocation = ProbeInvocation::new(
//!             ProbeStage::SystemdVerification,
//!             "systemd-analyze",
//!             vec!["verify".into()],
//!             None,
//!         );
//!         let output = ProbeOutput::new(Some(1), vec![], b"missing command".to_vec());
//!         Ok(VerificationReport::new(
//!             ToolEvidence::new(invocation, output),
//!             vec![],
//!         ))
//!     }
//! }
//!
//! let id = ArtefactId::new("demo.container");
//! let input = QuadletSource::new(&id, "[Container]\nImage=example/demo");
//! let generated = Fixture.generate(&[input])?;
//! assert!(generated.is_valid());
//! assert!(generated.diagnostics().is_empty());
//! assert_eq!(generated.evidence().version(), Some("1"));
//! let unit = &generated.units()[0];
//! let native_id = ArtefactId::new(unit.name());
//! let native = NativeUnitSource::new(&native_id, unit.expose_contents());
//! let checked = Fixture.verify(&[native])?;
//! assert!(!checked.is_valid());
//! assert!(checked.diagnostics().is_empty());
//! let evidence = checked.evidence();
//! assert_eq!(evidence.stage(), ProbeStage::SystemdVerification);
//! assert_eq!(evidence.program(), "systemd-analyze");
//! assert_eq!(evidence.arguments(), &["verify"]);
//! assert_eq!(evidence.invocation().version(), None);
//! assert_eq!(evidence.invocation().stage(), evidence.stage());
//! assert_eq!(evidence.output().status_code(), Some(1));
//! assert_eq!(evidence.status_code(), Some(1));
//! assert!(!evidence.succeeded());
//! assert!(evidence.expose_stdout().is_empty());
//! assert_eq!(evidence.expose_stderr(), b"missing command");
//! assert_eq!(evidence.output().expose_stdout(), evidence.expose_stdout());
//! assert_eq!(evidence.output().expose_stderr(), evidence.expose_stderr());
//! # Ok::<(), Infallible>(())
//! ```

use std::fmt;

use repovec_unit_contract::{Diagnostic, Severity};

mod invocation;
mod sources;
pub use invocation::ProbeInvocation;
pub use sources::{NativeUnitSource, QuadletSource};

/// A native unit emitted by a generator.
#[derive(Clone, Eq, PartialEq)]
pub struct GeneratedUnit {
    name: String,
    contents: String,
}

impl GeneratedUnit {
    /// Creates a generated unit.
    #[must_use]
    pub fn new(name: impl Into<String>, contents: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            contents: contents.into(),
        }
    }

    /// Returns the generated unit name.
    #[must_use]
    pub fn name(&self) -> &str { &self.name }

    /// Explicitly exposes generated unit contents for verification.
    #[must_use]
    pub fn expose_contents(&self) -> &str { &self.contents }
}

impl fmt::Debug for GeneratedUnit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GeneratedUnit")
            .field("name", &self.name)
            .field("contents_len", &self.contents.len())
            .finish()
    }
}

/// Identifies the external-consumer stage that produced evidence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProbeStage {
    /// Podman converted Quadlet documents into native units.
    QuadletGeneration,
    /// Systemd verified native unit files.
    SystemdVerification,
}

/// Captures process status and raw output buffers.
#[derive(Clone, Eq, PartialEq)]
pub struct ProbeOutput {
    status_code: Option<i32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl ProbeOutput {
    /// Creates process output evidence.
    #[must_use]
    pub const fn new(status_code: Option<i32>, stdout: Vec<u8>, stderr: Vec<u8>) -> Self {
        Self {
            status_code,
            stdout,
            stderr,
        }
    }

    /// Returns the process status code, or `None` after signal termination.
    #[must_use]
    pub const fn status_code(&self) -> Option<i32> { self.status_code }

    /// Explicitly exposes standard output bytes.
    #[must_use]
    pub fn expose_stdout(&self) -> &[u8] { &self.stdout }

    /// Explicitly exposes standard error bytes.
    #[must_use]
    pub fn expose_stderr(&self) -> &[u8] { &self.stderr }

    /// Returns whether the invocation exited successfully.
    #[must_use]
    pub fn succeeded(&self) -> bool { self.status_code == Some(0) }
}

impl fmt::Debug for ProbeOutput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProbeOutput")
            .field("status_code", &self.status_code)
            .field("stdout_len", &self.stdout.len())
            .field("stderr_len", &self.stderr.len())
            .finish()
    }
}

/// Raw invocation evidence retained for audit and diagnostics.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolEvidence {
    invocation: ProbeInvocation,
    output: ProbeOutput,
}

impl ToolEvidence {
    /// Creates an evidence record from one completed tool invocation.
    #[must_use]
    pub const fn new(invocation: ProbeInvocation, output: ProbeOutput) -> Self {
        Self { invocation, output }
    }

    /// Returns the invocation metadata.
    #[must_use]
    pub const fn invocation(&self) -> &ProbeInvocation { &self.invocation }

    /// Returns the raw process output container.
    #[must_use]
    pub const fn output(&self) -> &ProbeOutput { &self.output }

    /// Returns the probe stage.
    #[must_use]
    pub const fn stage(&self) -> ProbeStage { self.invocation.stage() }

    /// Returns the invoked program.
    #[must_use]
    pub fn program(&self) -> &str { self.invocation.program() }

    /// Returns the exact argument vector.
    #[must_use]
    pub fn arguments(&self) -> &[String] { self.invocation.arguments() }

    /// Returns the recorded tool version when available.
    #[must_use]
    pub fn version(&self) -> Option<&str> { self.invocation.version() }

    /// Returns the process status code, or `None` after signal termination.
    #[must_use]
    pub const fn status_code(&self) -> Option<i32> { self.output.status_code() }

    /// Explicitly exposes standard output bytes.
    #[must_use]
    pub fn expose_stdout(&self) -> &[u8] { self.output.expose_stdout() }

    /// Explicitly exposes standard error bytes.
    #[must_use]
    pub fn expose_stderr(&self) -> &[u8] { self.output.expose_stderr() }

    /// Returns whether the invocation exited successfully.
    #[must_use]
    pub fn succeeded(&self) -> bool { self.output.succeeded() }
}

/// Result of passing Quadlet sources through a generator.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GenerationReport {
    units: Vec<GeneratedUnit>,
    evidence: ToolEvidence,
    diagnostics: Vec<Diagnostic>,
}

impl GenerationReport {
    /// Creates a Quadlet generation report.
    #[must_use]
    pub const fn new(
        units: Vec<GeneratedUnit>,
        evidence: ToolEvidence,
        diagnostics: Vec<Diagnostic>,
    ) -> Self {
        Self {
            units,
            evidence,
            diagnostics,
        }
    }

    /// Returns generated native units.
    #[must_use]
    pub fn units(&self) -> &[GeneratedUnit] { &self.units }

    /// Returns invocation evidence.
    #[must_use]
    pub const fn evidence(&self) -> &ToolEvidence { &self.evidence }

    /// Returns diagnostics derived from the invocation.
    #[must_use]
    pub fn diagnostics(&self) -> &[Diagnostic] { &self.diagnostics }

    /// Returns whether generation succeeded without error diagnostics.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.evidence.succeeded() && diagnostics_are_valid(&self.diagnostics)
    }
}

/// Result of passing native units through systemd verification.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VerificationReport {
    evidence: ToolEvidence,
    diagnostics: Vec<Diagnostic>,
}

impl VerificationReport {
    /// Creates a systemd verification report.
    #[must_use]
    pub const fn new(evidence: ToolEvidence, diagnostics: Vec<Diagnostic>) -> Self {
        Self {
            evidence,
            diagnostics,
        }
    }

    /// Returns invocation evidence.
    #[must_use]
    pub const fn evidence(&self) -> &ToolEvidence { &self.evidence }

    /// Returns diagnostics derived from the invocation.
    #[must_use]
    pub fn diagnostics(&self) -> &[Diagnostic] { &self.diagnostics }

    /// Returns whether verification succeeded without error diagnostics.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.evidence.succeeded() && diagnostics_are_valid(&self.diagnostics)
    }
}

fn diagnostics_are_valid(diagnostics: &[Diagnostic]) -> bool {
    diagnostics
        .iter()
        .all(|diagnostic| diagnostic.severity() != Severity::Error)
}

/// Generates native units from caller-supplied Quadlet sources.
///
/// The input type prevents native systemd units from being passed to this
/// adapter.
///
/// ```compile_fail
/// use repovec_systemd_probe::{NativeUnitSource, QuadletGenerator};
///
/// fn cannot_generate_native_units(
///     generator: &impl QuadletGenerator,
///     units: &[NativeUnitSource<'_>],
/// ) {
///     let _ = generator.generate(units);
/// }
/// ```
pub trait QuadletGenerator {
    /// Error returned before a generation report can be produced.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Runs the generator without performing ambient source discovery.
    ///
    /// # Errors
    ///
    /// Returns the adapter error when the generator cannot be invoked or its
    /// evidence cannot be collected.
    fn generate(&self, sources: &[QuadletSource<'_>]) -> Result<GenerationReport, Self::Error>;
}

/// Verifies caller-supplied native units with a systemd consumer.
///
/// The input type prevents Quadlet documents from being passed to this
/// adapter.
///
/// ```compile_fail
/// use repovec_systemd_probe::{QuadletSource, SystemdVerifier};
///
/// fn cannot_verify_quadlet(
///     verifier: &impl SystemdVerifier,
///     sources: &[QuadletSource<'_>],
/// ) {
///     let _ = verifier.verify(sources);
/// }
/// ```
pub trait SystemdVerifier {
    /// Error returned before a verification report can be produced.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Runs verification without performing ambient source discovery.
    ///
    /// # Errors
    ///
    /// Returns the adapter error when the verifier cannot be invoked or its
    /// evidence cannot be collected.
    fn verify(&self, units: &[NativeUnitSource<'_>]) -> Result<VerificationReport, Self::Error>;
}

#[cfg(test)]
mod tests;
