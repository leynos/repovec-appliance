//! Source identities and ordered unit directive views.

use std::{borrow::Cow, fmt};

/// Identifies one source or generated artefact under validation.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ArtefactId(String);

impl ArtefactId {
    /// Creates an artefact identifier.
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self { Self(value.into()) }

    /// Returns the identifier text.
    #[must_use]
    pub fn as_str(&self) -> &str { &self.0 }
}

/// Identifies a half-open byte range in an artefact.
///
/// A span includes its start offset and excludes its end offset.
///
/// # Examples
///
/// ```
/// use repovec_unit_contract::SourceSpan;
///
/// let span = SourceSpan::new(4, 9).expect("ordered offsets form a span");
/// assert_eq!(span.start(), 4, "the span starts at the supplied offset");
/// assert_eq!(span.end(), 9, "the span excludes its end offset");
/// assert_eq!(
///     span.len(),
///     5,
///     "the span length is the difference of its offsets"
/// );
/// assert!(!span.is_empty(), "a non-empty range has a positive length");
/// assert!(
///     SourceSpan::new(9, 4).is_none(),
///     "reversed offsets are rejected"
/// );
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SourceSpan {
    start: usize,
    end: usize,
}

impl SourceSpan {
    /// Creates a span when `start` does not follow `end`.
    #[must_use]
    pub const fn new(start: usize, end: usize) -> Option<Self> {
        if start <= end {
            Some(Self { start, end })
        } else {
            None
        }
    }

    /// Returns the inclusive start byte offset.
    #[must_use]
    pub const fn start(self) -> usize { self.start }

    /// Returns the exclusive end byte offset.
    #[must_use]
    pub const fn end(self) -> usize { self.end }

    /// Returns the span length in bytes.
    #[must_use]
    pub const fn len(self) -> usize { self.end - self.start }

    /// Returns whether the span contains no bytes.
    #[must_use]
    pub const fn is_empty(self) -> bool { self.start == self.end }
}

/// Describes where a directive occurrence originated.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceOrigin {
    /// A package or administrator supplied base unit.
    BaseUnit,
    /// A unit drop-in applied after a base unit.
    DropIn,
    /// Output produced by a unit generator.
    Generated,
    /// A synthetic source used by tests or tooling.
    Synthetic,
}

/// Raw and decoded forms of one directive value.
///
/// Debug output redacts both forms because unit values can contain credentials
/// or other sensitive material.
#[derive(Clone, Eq, PartialEq)]
pub struct DirectiveValue<'source> {
    raw: Cow<'source, str>,
    decoded: Cow<'source, str>,
}

impl fmt::Debug for DirectiveValue<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DirectiveValue")
            .field("raw", &"REDACTED")
            .field("decoded", &"REDACTED")
            .finish()
    }
}

impl<'source> DirectiveValue<'source> {
    /// Creates a directive value.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::DirectiveValue;
    ///
    /// let value = DirectiveValue::new("TOKEN=\"private value\"", "TOKEN=private value");
    /// assert_eq!(
    ///     value.raw(),
    ///     "TOKEN=\"private value\"",
    ///     "raw spelling is preserved"
    /// );
    /// assert_eq!(
    ///     value.decoded(),
    ///     "TOKEN=private value",
    ///     "decoded spelling is preserved"
    /// );
    /// assert!(
    ///     !format!("{value:?}").contains("private value"),
    ///     "debug output redacts values"
    /// );
    /// ```
    #[must_use]
    pub fn new(raw: impl Into<Cow<'source, str>>, decoded: impl Into<Cow<'source, str>>) -> Self {
        Self {
            raw: raw.into(),
            decoded: decoded.into(),
        }
    }

    /// Returns the value as written after the directive separator.
    #[must_use]
    pub fn raw(&self) -> &str { &self.raw }

    /// Returns the parser-decoded value.
    #[must_use]
    pub fn decoded(&self) -> &str { &self.decoded }
}

/// Source context attached to one directive occurrence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OccurrenceSource {
    span: Option<SourceSpan>,
    origin: SourceOrigin,
}

impl OccurrenceSource {
    /// Creates source context without a source span.
    #[must_use]
    pub const fn new(origin: SourceOrigin) -> Self { Self { span: None, origin } }

    /// Attaches a source span.
    #[must_use]
    pub const fn with_span(mut self, span: SourceSpan) -> Self {
        self.span = Some(span);
        self
    }

    /// Returns the source span when the adapter can provide one.
    #[must_use]
    pub const fn span(self) -> Option<SourceSpan> { self.span }

    /// Returns the source origin.
    #[must_use]
    pub const fn origin(self) -> SourceOrigin { self.origin }
}

/// One ordered occurrence of a directive in a unit view.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DirectiveOccurrence<'source> {
    section: Cow<'source, str>,
    directive: Cow<'source, str>,
    value: DirectiveValue<'source>,
    source: OccurrenceSource,
}

impl<'source> DirectiveOccurrence<'source> {
    /// Creates a directive occurrence.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::{
    ///     DirectiveOccurrence,
    ///     DirectiveValue,
    ///     OccurrenceSource,
    ///     SourceOrigin,
    /// };
    ///
    /// let occurrence = DirectiveOccurrence::new(
    ///     "Service",
    ///     "Environment",
    ///     DirectiveValue::new("TOKEN=\"private value\"", "TOKEN=private value"),
    ///     OccurrenceSource::new(SourceOrigin::BaseUnit),
    /// );
    /// assert_eq!(
    ///     occurrence.section(),
    ///     "Service",
    ///     "the source section is retained"
    /// );
    /// assert_eq!(
    ///     occurrence.raw_value(),
    ///     "TOKEN=\"private value\"",
    ///     "raw source is retained"
    /// );
    /// assert!(
    ///     !format!("{occurrence:?}").contains("private value"),
    ///     "debug redacts directive values"
    /// );
    /// ```
    #[must_use]
    pub fn new(
        section: impl Into<Cow<'source, str>>,
        directive: impl Into<Cow<'source, str>>,
        value: DirectiveValue<'source>,
        source: OccurrenceSource,
    ) -> Self {
        Self {
            section: section.into(),
            directive: directive.into(),
            value,
            source,
        }
    }

    /// Returns the section name without brackets.
    #[must_use]
    pub fn section(&self) -> &str { &self.section }

    /// Returns the directive name.
    #[must_use]
    pub fn directive(&self) -> &str { &self.directive }

    /// Returns the value as written after the directive separator.
    #[must_use]
    pub fn raw_value(&self) -> &str { self.value.raw() }

    /// Returns the parser-decoded value.
    #[must_use]
    pub fn decoded_value(&self) -> &str { self.value.decoded() }

    /// Returns the source span when the adapter can provide one.
    #[must_use]
    pub const fn span(&self) -> Option<SourceSpan> { self.source.span() }

    /// Returns the source origin.
    #[must_use]
    pub const fn origin(&self) -> SourceOrigin { self.source.origin() }
}

/// Presents ordered directive occurrences without exposing a parser type.
///
/// # Examples
///
/// ```
/// use repovec_unit_contract::{
///     DirectiveOccurrence,
///     DirectiveValue,
///     OccurrenceSource,
///     SourceOrigin,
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
/// let unit = EmptyUnit;
/// assert_eq!(
///     unit.occurrences("Service", "ExecStart").count(),
///     0,
///     "an empty unit has no matching directive occurrences",
/// );
/// ```
pub trait UnitView {
    /// Returns matching occurrences in effective source order.
    ///
    /// The iterator owns each occurrence while retaining source borrows for at
    /// most the lifetime of the view.
    fn occurrences<'view>(
        &'view self,
        section: &str,
        directive: &str,
    ) -> Box<dyn Iterator<Item = DirectiveOccurrence<'view>> + 'view>;
}
