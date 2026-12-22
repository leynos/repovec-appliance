//! Artefact identities, byte ranges and directive provenance.

/// Identifies one source or generated artefact under validation.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ArtefactId(String);

impl ArtefactId {
    /// Creates an artefact identifier.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// let id = ArtefactId::new("web.service");
    /// assert_eq!(id.as_str(), "web.service", "the service name is preserved");
    /// ```
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self { Self(value.into()) }

    /// Returns the identifier text.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// assert_eq!(
    ///     ArtefactId::new("demo.container").as_str(),
    ///     "demo.container",
    ///     "the container name is preserved"
    /// );
    /// ```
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
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// assert!(
    ///     SourceSpan::new(8, 3).is_none(),
    ///     "reversed offsets are rejected"
    /// );
    /// ```
    #[must_use]
    pub const fn new(start: usize, end: usize) -> Option<Self> {
        if start <= end {
            Some(Self { start, end })
        } else {
            None
        }
    }

    /// Returns the inclusive start byte offset.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// let span = SourceSpan::new(2, 5).expect("ordered offsets");
    /// assert_eq!(span.start(), 2, "the start offset is inclusive");
    /// ```
    #[must_use]
    pub const fn start(self) -> usize { self.start }

    /// Returns the exclusive end byte offset.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// let span = SourceSpan::new(2, 5).expect("ordered offsets");
    /// assert_eq!(span.end(), 5, "the end offset is exclusive");
    /// ```
    #[must_use]
    pub const fn end(self) -> usize { self.end }

    /// Returns the span length in bytes.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// let span = SourceSpan::new(2, 5).expect("ordered offsets");
    /// assert_eq!(span.len(), 3, "length counts covered bytes");
    /// ```
    #[must_use]
    pub const fn len(self) -> usize { self.end - self.start }

    /// Returns whether the span contains no bytes.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// assert!(
    ///     SourceSpan::new(2, 2).expect("empty range").is_empty(),
    ///     "equal offsets form an empty range"
    /// );
    /// ```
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

/// Source context attached to one directive occurrence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OccurrenceSource {
    span: Option<SourceSpan>,
    origin: SourceOrigin,
}

impl OccurrenceSource {
    /// Creates source context without a source span.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// let source = OccurrenceSource::new(SourceOrigin::DropIn);
    /// assert_eq!(
    ///     source.origin(),
    ///     SourceOrigin::DropIn,
    ///     "the source identifies a drop-in"
    /// );
    /// ```
    #[must_use]
    pub const fn new(origin: SourceOrigin) -> Self { Self { span: None, origin } }

    /// Attaches a source span.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// let source = OccurrenceSource::new(SourceOrigin::DropIn);
    /// let span = SourceSpan::new(1, 4).expect("ordered offsets");
    /// assert_eq!(
    ///     source.with_span(span).span(),
    ///     Some(span),
    ///     "the assigned span is preserved"
    /// );
    /// ```
    #[must_use]
    pub const fn with_span(mut self, span: SourceSpan) -> Self {
        self.span = Some(span);
        self
    }

    /// Returns the source span when the adapter can provide one.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// let source = OccurrenceSource::new(SourceOrigin::DropIn);
    /// assert_eq!(source.span(), None, "new sources have no range");
    /// ```
    #[must_use]
    pub const fn span(self) -> Option<SourceSpan> { self.span }

    /// Returns the source origin.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// let base = OccurrenceSource::new(SourceOrigin::BaseUnit);
    /// assert_eq!(
    ///     base.origin(),
    ///     SourceOrigin::BaseUnit,
    ///     "the base unit is distinguished from a drop-in"
    /// );
    /// ```
    #[must_use]
    pub const fn origin(self) -> SourceOrigin { self.origin }
}
