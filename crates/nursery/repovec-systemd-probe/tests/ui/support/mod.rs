//! Keep diagnostic source excerpts independent of the installed rust-src component.

use std::{error::Error, fmt, rc::Rc};

#[derive(Debug)]
pub struct LocalError(Rc<str>);

impl fmt::Display for LocalError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl Error for LocalError {}
