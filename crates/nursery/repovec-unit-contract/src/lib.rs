//! Parser-neutral interfaces for validating systemd and Quadlet contracts.
//!
//! This crate is in the repovec nursery. It defines source-aware unit views,
//! validation rules, and structured diagnostics without choosing a parser,
//! renderer, or product policy.
//!
//! # Collect a finding
//!
//! ```
//! use repovec_unit_contract::*;
//! let id = ArtefactId::new("demo.service");
//! assert_eq!(id.as_str(), "demo.service");
//! let span = SourceSpan::new(0, 7).expect("ordered span");
//! let source = OccurrenceSource::new(SourceOrigin::DropIn).with_span(span);
//! assert_eq!(source.origin(), SourceOrigin::DropIn);
//! assert_eq!(source.span(), Some(span));
//! let item = DirectiveOccurrence::new(
//!     "Service",
//!     "ExecStart",
//!     DirectiveValue::new("/bin/sh", "/bin/sh"),
//!     source,
//! );
//! assert_eq!(item.section(), "Service");
//! assert_eq!(item.directive(), "ExecStart");
//! assert_eq!(item.span(), Some(span));
//! assert_eq!(item.origin(), SourceOrigin::DropIn);
//! let mut report = ValidationReport::new();
//! let finding =
//!     Diagnostic::new("command", Severity::Warning, "check command", id.clone()).with_span(span);
//! report.emit(finding);
//! assert!(report.is_valid());
//! assert_eq!(report.diagnostics().len(), 1);
//! let findings = report.into_diagnostics();
//! assert_eq!(findings[0].code(), "command");
//! assert_eq!(findings[0].severity(), Severity::Warning);
//! assert_eq!(findings[0].artefact(), &id);
//! assert_eq!(findings[0].span(), item.span());
//! assert_eq!(findings[0].sensitivity(), Sensitivity::Public);
//! assert_eq!(findings[0].message(), "check command");
//! ```

mod diagnostic;
mod location;
mod source;

pub use diagnostic::{Diagnostic, Sensitivity, Severity};
pub use location::{ArtefactId, OccurrenceSource, SourceOrigin, SourceSpan};
pub use source::{DirectiveOccurrence, DirectiveValue, UnitView};

/// Receives structured diagnostics from validation rules.
pub trait DiagnosticSink {
    /// Records one diagnostic.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// let mut report = ValidationReport::new();
    /// report.emit(Diagnostic::new(
    ///     "missing",
    ///     Severity::Error,
    ///     "no command",
    ///     ArtefactId::new("demo"),
    /// ));
    /// assert!(!report.is_valid());
    /// ```
    fn emit(&mut self, diagnostic: Diagnostic);
}

/// Checks one aspect of an artefact contract.
pub trait Rule {
    /// Evaluates the rule and emits zero or more diagnostics.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::{
    ///     ArtefactId,
    ///     Diagnostic,
    ///     DiagnosticSink,
    ///     DirectiveOccurrence,
    ///     Rule,
    ///     Severity,
    ///     UnitView,
    /// };
    ///
    /// struct EmptyUnit;
    /// impl UnitView for EmptyUnit {
    ///     fn occurrences<'view>(
    ///         &'view self,
    ///         _section: &str,
    ///         _directive: &str,
    ///     ) -> Box<dyn Iterator<Item = DirectiveOccurrence<'view>> + 'view> {
    ///         Box::new(std::iter::empty())
    ///     }
    /// }
    ///
    /// struct WarnWhenChecked;
    /// impl Rule for WarnWhenChecked {
    ///     fn check(
    ///         &self,
    ///         artefact: &ArtefactId,
    ///         _unit: &dyn UnitView,
    ///         diagnostics: &mut dyn DiagnosticSink,
    ///     ) {
    ///         diagnostics.emit(Diagnostic::new(
    ///             "example.checked",
    ///             Severity::Note,
    ///             "unit was checked",
    ///             artefact.clone(),
    ///         ));
    ///     }
    /// }
    ///
    /// let artefact = ArtefactId::new("worker.service");
    /// let mut report = repovec_unit_contract::ValidationReport::new();
    /// WarnWhenChecked.check(&artefact, &EmptyUnit, &mut report);
    /// assert_eq!(report.diagnostics().len(), 1, "the rule emits its note");
    /// ```
    fn check(
        &self,
        artefact: &ArtefactId,
        unit: &dyn UnitView,
        diagnostics: &mut dyn DiagnosticSink,
    );
}

/// Accumulated diagnostics for one validation pass.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ValidationReport {
    diagnostics: Vec<Diagnostic>,
}

impl ValidationReport {
    /// Creates an empty validation report.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// assert!(ValidationReport::new().is_valid());
    /// ```
    #[must_use]
    pub const fn new() -> Self {
        Self {
            diagnostics: Vec::new(),
        }
    }

    /// Returns all diagnostics in emission order.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// let mut report = ValidationReport::new();
    /// report.emit(Diagnostic::new(
    ///     "missing",
    ///     Severity::Error,
    ///     "no command",
    ///     ArtefactId::new("demo"),
    /// ));
    /// assert_eq!(report.diagnostics()[0].code(), "missing");
    /// ```
    #[must_use]
    pub fn diagnostics(&self) -> &[Diagnostic] { &self.diagnostics }

    /// Consumes the report and returns its diagnostics.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// let mut report = ValidationReport::new();
    /// report.emit(Diagnostic::new(
    ///     "missing",
    ///     Severity::Error,
    ///     "no command",
    ///     ArtefactId::new("demo"),
    /// ));
    /// let findings = report.into_diagnostics();
    /// assert_eq!(findings.len(), 1);
    /// ```
    #[must_use]
    pub fn into_diagnostics(self) -> Vec<Diagnostic> { self.diagnostics }

    /// Returns whether the report contains no error-severity diagnostics.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// let mut report = ValidationReport::new();
    /// report.emit(Diagnostic::new(
    ///     "missing",
    ///     Severity::Error,
    ///     "no command",
    ///     ArtefactId::new("demo"),
    /// ));
    /// assert!(!report.is_valid());
    /// ```
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.diagnostics
            .iter()
            .all(|diagnostic| diagnostic.severity() != Severity::Error)
    }
}

impl DiagnosticSink for ValidationReport {
    fn emit(&mut self, diagnostic: Diagnostic) { self.diagnostics.push(diagnostic); }
}

/// Evaluates rules in order and returns all emitted diagnostics.
///
/// # Examples
///
/// ```
/// use repovec_unit_contract::{
///     ArtefactId,
///     Diagnostic,
///     DiagnosticSink,
///     DirectiveOccurrence,
///     Rule,
///     Severity,
///     UnitView,
///     validate,
/// };
///
/// struct EmptyUnit;
/// impl UnitView for EmptyUnit {
///     fn occurrences<'view>(
///         &'view self,
///         _section: &str,
///         _directive: &str,
///     ) -> Box<dyn Iterator<Item = DirectiveOccurrence<'view>> + 'view> {
///         Box::new(std::iter::empty())
///     }
/// }
///
/// struct RequireSource;
/// impl Rule for RequireSource {
///     fn check(
///         &self,
///         artefact: &ArtefactId,
///         _unit: &dyn UnitView,
///         diagnostics: &mut dyn DiagnosticSink,
///     ) {
///         diagnostics.emit(Diagnostic::new(
///             "example.source-required",
///             Severity::Warning,
///             "no source directives were supplied",
///             artefact.clone(),
///         ));
///     }
/// }
///
/// let artefact = ArtefactId::new("worker.service");
/// let report = validate(&artefact, &EmptyUnit, &[&RequireSource]);
/// assert!(report.is_valid(), "warnings do not invalidate a report");
/// assert_eq!(
///     report.diagnostics().len(),
///     1,
///     "the rule's warning is retained"
/// );
/// ```
#[must_use]
pub fn validate(
    artefact: &ArtefactId,
    unit: &dyn UnitView,
    rules: &[&dyn Rule],
) -> ValidationReport {
    let mut report = ValidationReport::new();
    for rule in rules {
        rule.check(artefact, unit, &mut report);
    }
    report
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
