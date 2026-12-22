//! Structured validation diagnostics with redacted secret-derived messages.

use std::fmt;

use crate::{ArtefactId, SourceSpan};

/// Describes the effect of one diagnostic on validation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Severity {
    /// Informative context that does not invalidate the artefact.
    Note,
    /// A concern that does not invalidate the artefact.
    Warning,
    /// A contract violation that invalidates the artefact.
    Error,
}

/// Classifies whether diagnostic context may contain secret-derived material.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Sensitivity {
    /// The diagnostic may be rendered through ordinary output channels.
    Public,
    /// Renderers must preserve redaction and restricted handling.
    Secret,
}

/// A structured finding produced while validating an artefact.
#[derive(Clone, Eq, PartialEq)]
pub struct Diagnostic {
    code: &'static str,
    severity: Severity,
    message: String,
    artefact: ArtefactId,
    span: Option<SourceSpan>,
    sensitivity: Sensitivity,
}

impl fmt::Debug for Diagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Diagnostic")
            .field("code", &self.code)
            .field("severity", &self.severity)
            .field("message", &self.message())
            .field("artefact", &self.artefact)
            .field("span", &self.span)
            .field("sensitivity", &self.sensitivity)
            .finish()
    }
}

impl Diagnostic {
    /// Creates a public diagnostic without a source span.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::{ArtefactId, Diagnostic, Severity};
    ///
    /// let diagnostic = Diagnostic::new(
    ///     "unit.missing-setting",
    ///     Severity::Warning,
    ///     "Restart policy is not set",
    ///     ArtefactId::new("worker.service"),
    /// );
    /// assert_eq!(
    ///     diagnostic.message(),
    ///     "Restart policy is not set",
    ///     "public messages remain readable"
    /// );
    /// ```
    #[must_use]
    pub fn new(
        code: &'static str,
        severity: Severity,
        message: impl Into<String>,
        artefact: ArtefactId,
    ) -> Self {
        Self {
            code,
            severity,
            message: message.into(),
            artefact,
            span: None,
            sensitivity: Sensitivity::Public,
        }
    }

    /// Attaches a source span.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// let id = ArtefactId::new("demo.service");
    /// let finding = Diagnostic::new("missing", Severity::Warning, "no command", id.clone());
    /// let span = SourceSpan::new(0, 4).expect("ordered offsets");
    /// assert_eq!(
    ///     finding.with_span(span).span(),
    ///     Some(span),
    ///     "the finding retains its assigned span"
    /// );
    /// ```
    #[must_use]
    pub const fn with_span(mut self, span: SourceSpan) -> Self {
        self.span = Some(span);
        self
    }

    /// Marks the diagnostic as secret-derived so output accessors redact it.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::{ArtefactId, Diagnostic, Severity};
    ///
    /// let diagnostic = Diagnostic::new(
    ///     "unit.credential",
    ///     Severity::Error,
    ///     "credential value was rejected",
    ///     ArtefactId::new("worker.service"),
    /// )
    /// .secret();
    /// assert_eq!(
    ///     diagnostic.message(),
    ///     "REDACTED",
    ///     "secret messages are redacted"
    /// );
    /// ```
    #[must_use]
    pub const fn secret(mut self) -> Self {
        self.sensitivity = Sensitivity::Secret;
        self
    }

    /// Returns the stable diagnostic code.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// let id = ArtefactId::new("demo.service");
    /// let finding = Diagnostic::new("missing", Severity::Warning, "no command", id.clone());
    /// assert_eq!(finding.code(), "missing", "the rule code is stable");
    /// ```
    #[must_use]
    pub const fn code(&self) -> &'static str { self.code }

    /// Returns the diagnostic severity.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// let id = ArtefactId::new("demo.service");
    /// let finding = Diagnostic::new("missing", Severity::Warning, "no command", id.clone());
    /// assert_eq!(
    ///     finding.severity(),
    ///     Severity::Warning,
    ///     "the warning level is retained"
    /// );
    /// ```
    #[must_use]
    pub const fn severity(&self) -> Severity { self.severity }

    /// Returns a message safe for output through any renderer.
    ///
    /// Secret-derived messages return `"REDACTED"`. The unredacted message is
    /// never exposed through this public accessor.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::{ArtefactId, Diagnostic, Severity};
    ///
    /// let diagnostic = Diagnostic::new(
    ///     "unit.credential",
    ///     Severity::Error,
    ///     "token=private-value",
    ///     ArtefactId::new("worker.service"),
    /// )
    /// .secret();
    /// assert_eq!(
    ///     diagnostic.message(),
    ///     "REDACTED",
    ///     "renderers receive no secret text"
    /// );
    /// ```
    ///
    /// Direct access to the stored field is rejected at compile time:
    ///
    /// ```compile_fail
    /// use repovec_unit_contract::{ArtefactId, Diagnostic, Severity};
    ///
    /// let diagnostic = Diagnostic::new(
    ///     "unit.credential",
    ///     Severity::Error,
    ///     "token=private-value",
    ///     ArtefactId::new("worker.service"),
    /// ).secret();
    /// let raw = diagnostic.message;
    /// ```
    #[must_use]
    pub fn message(&self) -> &str {
        match self.sensitivity {
            Sensitivity::Public => &self.message,
            Sensitivity::Secret => "REDACTED",
        }
    }

    /// Returns the artefact identity.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// let id = ArtefactId::new("demo.service");
    /// let finding = Diagnostic::new("missing", Severity::Warning, "no command", id.clone());
    /// assert_eq!(
    ///     finding.artefact(),
    ///     &id,
    ///     "the finding identifies its artefact"
    /// );
    /// ```
    #[must_use]
    pub const fn artefact(&self) -> &ArtefactId { &self.artefact }

    /// Returns the source span when one is available.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// let id = ArtefactId::new("demo.service");
    /// let finding = Diagnostic::new("missing", Severity::Warning, "no command", id.clone());
    /// assert_eq!(finding.span(), None, "no span is inferred");
    /// ```
    #[must_use]
    pub const fn span(&self) -> Option<SourceSpan> { self.span }

    /// Returns the diagnostic sensitivity.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// let id = ArtefactId::new("demo.service");
    /// let finding = Diagnostic::new("missing", Severity::Warning, "no command", id.clone());
    /// assert_eq!(
    ///     finding.sensitivity(),
    ///     Sensitivity::Public,
    ///     "the message defaults to public"
    /// );
    /// ```
    #[must_use]
    pub const fn sensitivity(&self) -> Sensitivity { self.sensitivity }
}
