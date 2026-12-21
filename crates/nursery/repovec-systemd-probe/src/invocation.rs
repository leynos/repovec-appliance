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
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_systemd_probe::{ProbeInvocation, ProbeStage};
    /// let call = ProbeInvocation::new(
    ///     ProbeStage::SystemdVerification,
    ///     "systemd-analyze",
    ///     vec!["verify".into()],
    ///     None,
    /// );
    /// assert_eq!(
    ///     call.arguments(),
    ///     &[String::from("verify")],
    ///     "the argument vector is retained"
    /// );
    /// ```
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
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_systemd_probe::{ProbeInvocation, ProbeStage};
    /// let call = ProbeInvocation::new(ProbeStage::QuadletGeneration, "podman", vec![], None);
    /// assert_eq!(
    ///     call.stage(),
    ///     ProbeStage::QuadletGeneration,
    ///     "the probe stage is retained"
    /// );
    /// ```
    #[must_use]
    pub const fn stage(&self) -> ProbeStage { self.stage }

    /// Returns the invoked program.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_systemd_probe::{ProbeInvocation, ProbeStage};
    /// let call = ProbeInvocation::new(
    ///     ProbeStage::SystemdVerification,
    ///     "systemd-analyze",
    ///     vec![],
    ///     None,
    /// );
    /// assert_eq!(
    ///     call.program(),
    ///     "systemd-analyze",
    ///     "the program name is retained"
    /// );
    /// ```
    #[must_use]
    pub fn program(&self) -> &str { &self.program }

    /// Returns the exact argument vector.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_systemd_probe::{ProbeInvocation, ProbeStage};
    /// let call = ProbeInvocation::new(
    ///     ProbeStage::SystemdVerification,
    ///     "systemd-analyze",
    ///     vec!["verify".into(), "demo.service".into()],
    ///     None,
    /// );
    /// assert_eq!(
    ///     call.arguments()[0],
    ///     "verify",
    ///     "the first argument is returned"
    /// );
    /// ```
    #[must_use]
    pub fn arguments(&self) -> &[String] { &self.arguments }

    /// Returns the recorded tool version when available.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_systemd_probe::{ProbeInvocation, ProbeStage};
    /// let call = ProbeInvocation::new(
    ///     ProbeStage::SystemdVerification,
    ///     "systemd-analyze",
    ///     vec![],
    ///     Some("256.1".into()),
    /// );
    /// assert_eq!(
    ///     call.version(),
    ///     Some("256.1"),
    ///     "the available version is returned"
    /// );
    /// ```
    #[must_use]
    pub fn version(&self) -> Option<&str> { self.version.as_deref() }
}
