//! Safe invocation metadata for external consumer probes.

use std::fmt;

use super::ProbeStage;

/// Describes one external consumer-probe invocation.
///
/// Debug output omits the program and arguments because arguments may contain
/// credentials or other sensitive values. The explicit accessors retain the
/// metadata needed by a probe adapter.
///
/// ```
/// use repovec_systemd_probe::{ProbeInvocation, ProbeStage};
///
/// let invocation = ProbeInvocation::new(
///     ProbeStage::SystemdVerification,
///     "systemd-analyze",
///     vec![String::from("verify"), String::from("demo.service")],
///     Some(String::from("256.1")),
/// );
/// assert_eq!(
///     invocation.program(),
///     "systemd-analyze",
///     "program metadata remains explicitly accessible"
/// );
/// assert_eq!(
///     invocation.arguments().len(),
///     2,
///     "argument metadata remains explicitly accessible"
/// );
/// ```
#[derive(Clone, Eq, PartialEq)]
pub struct ProbeInvocation {
    stage: ProbeStage,
    program: String,
    arguments: Vec<String>,
    version: Option<String>,
}

impl fmt::Debug for ProbeInvocation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProbeInvocation")
            .field("stage", &self.stage)
            .field("version", &self.version)
            .finish()
    }
}

impl ProbeInvocation {
    /// Creates probe invocation metadata.
    #[must_use]
    pub fn new(
        stage: ProbeStage,
        program: impl Into<String>,
        arguments: Vec<String>,
        version: Option<String>,
    ) -> Self {
        Self {
            stage,
            program: program.into(),
            arguments,
            version,
        }
    }

    /// Returns the probe stage.
    #[must_use]
    pub const fn stage(&self) -> ProbeStage { self.stage }

    /// Returns the invoked program.
    #[must_use]
    pub fn program(&self) -> &str { &self.program }

    /// Returns the exact argument vector.
    #[must_use]
    pub fn arguments(&self) -> &[String] { &self.arguments }

    /// Returns the recorded tool version when available.
    #[must_use]
    pub fn version(&self) -> Option<&str> { self.version.as_deref() }
}
