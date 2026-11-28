//! Application-owned view of an inbound request's head.

/// The method, path, and headers of an inbound request.
///
/// Admission reads this before any request body is read. Header lookup is
/// ASCII-case-insensitive, as HTTP requires.
///
/// The transport adapter omits header values that are not valid UTF-8, so an
/// absent value and a non-UTF-8 value are indistinguishable here. No 4.1.1
/// admission policy needs to tell them apart; a later policy that does must
/// extend this type rather than read HTTP types directly.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RequestHead {
    /// Upper-case method token, such as `POST`.
    method: String,
    /// Request path, without a query string.
    path: String,
    /// Header name/value pairs in wire order.
    headers: Vec<(String, String)>,
}

impl RequestHead {
    /// Builds a request head from its parts.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_mcpd::application::RequestHead;
    ///
    /// let head = RequestHead::new(
    ///     "POST",
    ///     "/mcp",
    ///     vec![("Origin".to_owned(), "https://example.test".to_owned())],
    /// );
    /// assert_eq!(head.method(), "POST");
    /// assert_eq!(head.header("origin"), Some("https://example.test"));
    /// ```
    #[must_use]
    pub fn new(
        method: impl Into<String>,
        path: impl Into<String>,
        headers: Vec<(String, String)>,
    ) -> Self {
        Self {
            method: method.into(),
            path: path.into(),
            headers,
        }
    }

    /// Returns the request method.
    #[must_use]
    pub fn method(&self) -> &str { &self.method }

    /// Returns the request path.
    #[must_use]
    pub fn path(&self) -> &str { &self.path }

    /// Returns the first header whose name matches, ignoring ASCII case.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_mcpd::application::RequestHead;
    ///
    /// let head = RequestHead::new(
    ///     "POST",
    ///     "/mcp",
    ///     vec![("Authorization".to_owned(), "Bearer token".to_owned())],
    /// );
    /// assert_eq!(head.header("authorization"), Some("Bearer token"));
    /// assert_eq!(head.header("origin"), None);
    /// ```
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find_map(|(candidate, value)| {
            candidate
                .eq_ignore_ascii_case(name)
                .then_some(value.as_str())
        })
    }

    /// Iterates over the headers in wire order.
    pub fn headers(&self) -> impl Iterator<Item = (&str, &str)> {
        self.headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
    }
}
