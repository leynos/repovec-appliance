//! Typed caller-supplied source forms for the external consumer ports.

use std::fmt;

use repovec_unit_contract::ArtefactId;

/// A Quadlet document supplied to a Podman generator.
///
/// ```
/// use repovec_systemd_probe::QuadletSource;
/// use repovec_unit_contract::ArtefactId;
///
/// let id = ArtefactId::new("demo.container");
/// let source = QuadletSource::new(&id, "[Container]\nImage=example/demo");
/// assert_eq!(
///     source.expose_contents(),
///     "[Container]\nImage=example/demo",
///     "the supplied Quadlet document remains explicitly accessible"
/// );
/// ```
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct QuadletSource<'source> {
    id: &'source ArtefactId,
    contents: &'source str,
}

impl<'source> QuadletSource<'source> {
    /// Creates a typed Quadlet source for the generator port.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_systemd_probe::QuadletSource;
    /// use repovec_unit_contract::ArtefactId;
    ///
    /// let id = ArtefactId::new("demo.container");
    /// let source = QuadletSource::new(&id, "[Container]");
    /// assert_eq!(
    ///     source.id().as_str(),
    ///     "demo.container",
    ///     "the source identity is available"
    /// );
    /// ```
    #[must_use]
    pub const fn new(id: &'source ArtefactId, contents: &'source str) -> Self {
        Self { id, contents }
    }

    /// Returns the artefact identity.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_systemd_probe::QuadletSource;
    /// use repovec_unit_contract::ArtefactId;
    ///
    /// let id = ArtefactId::new("demo.container");
    /// let source = QuadletSource::new(&id, "[Container]");
    /// assert_eq!(
    ///     source.id(),
    ///     &id,
    ///     "the original artefact identity is returned"
    /// );
    /// ```
    #[must_use]
    pub const fn id(&self) -> &ArtefactId { self.id }

    /// Explicitly exposes the source contents to a probe adapter.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_systemd_probe::QuadletSource;
    /// use repovec_unit_contract::ArtefactId;
    ///
    /// let id = ArtefactId::new("demo.container");
    /// let source = QuadletSource::new(&id, "[Container]");
    /// assert_eq!(
    ///     source.expose_contents(),
    ///     "[Container]",
    ///     "the source text is exposed"
    /// );
    /// ```
    #[must_use]
    pub const fn expose_contents(&self) -> &str { self.contents }
}

impl fmt::Debug for QuadletSource<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("QuadletSource")
            .field("id", &self.id)
            .field("contents_len", &self.contents.len())
            .finish()
    }
}

/// A native systemd unit supplied to the verifier port.
///
/// ```
/// use repovec_systemd_probe::NativeUnitSource;
/// use repovec_unit_contract::ArtefactId;
///
/// let id = ArtefactId::new("demo.service");
/// let source = NativeUnitSource::new(&id, "[Service]\nExecStart=/usr/bin/demo");
/// assert_eq!(
///     source.id().as_str(),
///     "demo.service",
///     "the supplied unit identity is retained"
/// );
/// ```
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct NativeUnitSource<'source> {
    id: &'source ArtefactId,
    contents: &'source str,
}

impl<'source> NativeUnitSource<'source> {
    /// Creates a typed native unit source for the verifier port.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_systemd_probe::NativeUnitSource;
    /// use repovec_unit_contract::ArtefactId;
    ///
    /// let id = ArtefactId::new("demo.service");
    /// let source = NativeUnitSource::new(&id, "[Service]");
    /// assert_eq!(
    ///     source.id().as_str(),
    ///     "demo.service",
    ///     "the source identity is available"
    /// );
    /// ```
    #[must_use]
    pub const fn new(id: &'source ArtefactId, contents: &'source str) -> Self {
        Self { id, contents }
    }

    /// Returns the artefact identity.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_systemd_probe::NativeUnitSource;
    /// use repovec_unit_contract::ArtefactId;
    ///
    /// let id = ArtefactId::new("demo.service");
    /// let source = NativeUnitSource::new(&id, "[Service]");
    /// assert_eq!(
    ///     source.id(),
    ///     &id,
    ///     "the original artefact identity is returned"
    /// );
    /// ```
    #[must_use]
    pub const fn id(&self) -> &ArtefactId { self.id }

    /// Explicitly exposes the source contents to a probe adapter.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_systemd_probe::NativeUnitSource;
    /// use repovec_unit_contract::ArtefactId;
    ///
    /// let id = ArtefactId::new("demo.service");
    /// let source = NativeUnitSource::new(&id, "[Service]");
    /// assert_eq!(
    ///     source.expose_contents(),
    ///     "[Service]",
    ///     "the source text is exposed"
    /// );
    /// ```
    #[must_use]
    pub const fn expose_contents(&self) -> &str { self.contents }
}

impl fmt::Debug for NativeUnitSource<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NativeUnitSource")
            .field("id", &self.id)
            .field("contents_len", &self.contents.len())
            .finish()
    }
}
