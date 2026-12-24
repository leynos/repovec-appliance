//! Source identities and ordered unit directive views.

use std::{borrow::Cow, fmt};

use crate::{OccurrenceSource, SourceOrigin, SourceSpan};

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
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// let value = DirectiveValue::new(r#""two words""#, "two words");
    /// assert_eq!(value.raw(), r#""two words""#, "raw text includes quotes");
    /// ```
    #[must_use]
    pub fn raw(&self) -> &str { &self.raw }

    /// Returns the parser-decoded value.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// let value = DirectiveValue::new(r#""two words""#, "two words");
    /// assert_eq!(value.decoded(), "two words", "decoding removes quotes");
    /// ```
    #[must_use]
    pub fn decoded(&self) -> &str { &self.decoded }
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
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// let item = DirectiveOccurrence::new(
    ///     "Unit",
    ///     "Description",
    ///     DirectiveValue::new(r#""two words""#, "two words"),
    ///     OccurrenceSource::new(SourceOrigin::BaseUnit),
    /// );
    /// assert_eq!(item.section(), "Unit", "the section is preserved");
    /// ```
    #[must_use]
    pub fn section(&self) -> &str { &self.section }

    /// Returns the directive name.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// let item = DirectiveOccurrence::new(
    ///     "Unit",
    ///     "Description",
    ///     DirectiveValue::new(r#""two words""#, "two words"),
    ///     OccurrenceSource::new(SourceOrigin::BaseUnit),
    /// );
    /// assert_eq!(
    ///     item.directive(),
    ///     "Description",
    ///     "the directive name is preserved"
    /// );
    /// ```
    #[must_use]
    pub fn directive(&self) -> &str { &self.directive }

    /// Returns the value as written after the directive separator.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// let item = DirectiveOccurrence::new(
    ///     "Unit",
    ///     "Description",
    ///     DirectiveValue::new(r#""two words""#, "two words"),
    ///     OccurrenceSource::new(SourceOrigin::BaseUnit),
    /// );
    /// assert_eq!(
    ///     item.raw_value(),
    ///     r#""two words""#,
    ///     "raw text retains its quoting"
    /// );
    /// ```
    #[must_use]
    pub fn raw_value(&self) -> &str { self.value.raw() }

    /// Returns the parser-decoded value.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// let item = DirectiveOccurrence::new(
    ///     "Unit",
    ///     "Description",
    ///     DirectiveValue::new(r#""two words""#, "two words"),
    ///     OccurrenceSource::new(SourceOrigin::BaseUnit),
    /// );
    /// assert_eq!(
    ///     item.decoded_value(),
    ///     "two words",
    ///     "decoded text excludes quotes"
    /// );
    /// ```
    #[must_use]
    pub fn decoded_value(&self) -> &str { self.value.decoded() }

    /// Returns the source span when the adapter can provide one.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// let item = DirectiveOccurrence::new(
    ///     "Unit",
    ///     "Description",
    ///     DirectiveValue::new(r#""two words""#, "two words"),
    ///     OccurrenceSource::new(SourceOrigin::BaseUnit),
    /// );
    /// assert_eq!(item.span(), None, "the item has no range by default");
    /// ```
    #[must_use]
    pub const fn span(&self) -> Option<SourceSpan> { self.source.span() }

    /// Returns the source origin.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_unit_contract::*;
    ///
    /// let item = DirectiveOccurrence::new(
    ///     "Unit",
    ///     "Description",
    ///     DirectiveValue::new(r#""two words""#, "two words"),
    ///     OccurrenceSource::new(SourceOrigin::BaseUnit),
    /// );
    /// assert_eq!(
    ///     item.origin(),
    ///     SourceOrigin::BaseUnit,
    ///     "the item comes from the base unit"
    /// );
    /// ```
    #[must_use]
    pub const fn origin(&self) -> SourceOrigin { self.source.origin() }
}

/// Presents ordered directive occurrences without exposing a parser type.
pub trait UnitView {
    /// Returns matching occurrences in effective source order.
    ///
    /// The iterator owns each occurrence while retaining source borrows for at
    /// most the lifetime of the view.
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
    fn occurrences<'view>(
        &'view self,
        section: &str,
        directive: &str,
    ) -> Box<dyn Iterator<Item = DirectiveOccurrence<'view>> + 'view>;
}
