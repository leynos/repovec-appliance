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
    /// Header name/value pairs in the transport's iteration order.
    ///
    /// The HTTP header map groups duplicate names and does not promise wire
    /// order, so `headers` is neither sorted nor a record of transmission
    /// order. Every value is kept, including repeated names.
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

    /// Iterates over the headers in the transport's iteration order.
    ///
    /// Duplicate names are not collapsed. Their relative order follows the
    /// order the transport supplied, which is not a wire-order guarantee.
    pub fn headers(&self) -> impl Iterator<Item = (&str, &str)> {
        self.headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
    }
}

#[cfg(test)]
mod tests {
    //! Unit tests for the request-head semantics admission relies on.

    use pretty_assertions::assert_eq;

    use super::RequestHead;

    /// Duplicate header names are all retained, and lookup returns the first.
    #[test]
    fn duplicate_headers_are_retained_and_looked_up_in_order() {
        let head = RequestHead::new(
            "POST",
            "/mcp",
            vec![
                ("X-Test".to_owned(), "one".to_owned()),
                ("X-Test".to_owned(), "two".to_owned()),
            ],
        );

        let values: Vec<&str> = head
            .headers()
            .filter(|(name, _value)| name.eq_ignore_ascii_case("x-test"))
            .map(|(_name, value)| value)
            .collect();
        assert_eq!(values, ["one", "two"], "both header values are retained");
        assert_eq!(
            head.header("x-test"),
            Some("one"),
            "lookup returns the first value the transport supplied"
        );
    }
}
