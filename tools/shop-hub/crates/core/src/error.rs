//! The one error type `shop_core` returns. Small on purpose: callers mostly show the message.

use std::fmt;

/// What went wrong, in three kinds a window or command can act on differently.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The input breaks a rule (a bad date, a non-https URL, a negative price, ...).
    /// The message names the field and the rule, in plain English.
    Invalid(String),
    /// The thing asked for does not exist (no watch item with that id, ...).
    NotFound(String),
    /// Storage failed: SQLite, the file system, or a database from a newer shop-hub.
    Storage(String),
}

/// `Result` with [`Error`].
pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// The message without the kind.
    pub fn message(&self) -> &str {
        match self {
            Error::Invalid(m) | Error::NotFound(m) | Error::Storage(m) => m,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Invalid(m) => write!(f, "invalid: {m}"),
            Error::NotFound(m) => write!(f, "not found: {m}"),
            Error::Storage(m) => write!(f, "storage: {m}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Storage(e.to_string())
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Storage(e.to_string())
    }
}

/// Shorthand for `Err(Error::Invalid(..))`.
pub(crate) fn invalid<T>(msg: impl Into<String>) -> Result<T> {
    Err(Error::Invalid(msg.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_and_message() {
        let e = Error::Invalid("ordered_on: not a date".into());
        assert_eq!(e.message(), "ordered_on: not a date");
        assert_eq!(e.to_string(), "invalid: ordered_on: not a date");
        assert_eq!(Error::NotFound("x".into()).to_string(), "not found: x");
        assert_eq!(Error::Storage("x".into()).to_string(), "storage: x");
        let r: Result<()> = invalid("bad");
        assert_eq!(r, Err(Error::Invalid("bad".into())));
    }
}
