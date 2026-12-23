//! Errors whose text matches what the Python version reports.

use std::fmt;
use std::path::Path;

use crate::pyfmt;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
  /// Onshape answered with an error status.
  Http {
    status: u16,
    url: String,
    body: String,
    retry_after: Option<String>,
  },
  /// Something expected was missing, like Python's KeyError.
  Key(String),
  /// An input or response makes no sense, like Python's ValueError.
  Value(String),
  /// Anything else, with the name Python gives that kind of error.
  Other { kind: &'static str, text: String },
}

impl Error {
  pub fn value(text: impl Into<String>) -> Self {
    Self::Value(text.into())
  }

  pub fn key(name: impl Into<String>) -> Self {
    Self::Key(name.into())
  }

  pub fn other(kind: &'static str, text: impl Into<String>) -> Self {
    Self::Other {
      kind,
      text: text.into(),
    }
  }

  pub fn status(&self) -> Option<u16> {
    match self {
      Self::Http { status, .. } => Some(*status),
      _ => None,
    }
  }

  /// Whether Python would treat this as a ValueError.
  pub fn is_value(&self) -> bool {
    ["ValueError", "JSONDecodeError"].contains(&self.kind())
  }

  /// The error's text, or what kind it is if it has none.
  pub fn text_or_kind(&self) -> String {
    let text = self.to_string();
    if text.is_empty() {
      self.kind().into()
    } else {
      text
    }
  }

  pub fn kind(&self) -> &'static str {
    match self {
      Self::Http { .. } => "HTTPStatusError",
      Self::Key(_) => "KeyError",
      Self::Value(_) => "ValueError",
      Self::Other { kind, .. } => kind,
    }
  }
}

impl fmt::Display for Error {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self {
      Self::Http { status, url, .. } => {
        let kind = match status / 100 {
          1 => "Informational response",
          3 => "Redirect response",
          4 => "Client error",
          _ => "Server error",
        };
        let reason = reqwest::StatusCode::from_u16(*status)
          .ok()
          .and_then(|code| code.canonical_reason())
          .unwrap_or("");
        write!(
          f,
          "{kind} '{status} {reason}' for url '{url}'\nFor more information check: \
           https://developer.mozilla.org/en-US/docs/Web/HTTP/Status/{status}"
        )
      }
      Self::Key(name) => f.write_str(&crate::pyfmt::repr_str(name)),
      Self::Value(text) | Self::Other { text, .. } => f.write_str(text),
    }
  }
}

impl std::error::Error for Error {}

/// Describe a problem with a file, with its path as Python does.
pub fn file_error(error: std::io::Error, path: &Path) -> Error {
  let text = error.to_string();
  let text = match error.raw_os_error() {
    Some(number) => {
      let reason = text.split(" (os error").next().unwrap_or(&text);
      let path = pyfmt::repr_str(&path.display().to_string());
      format!("[Errno {number}] {reason}: {path}")
    }
    None => text,
  };
  Error::other("OSError", text)
}

impl From<std::io::Error> for Error {
  fn from(error: std::io::Error) -> Self {
    Self::other("OSError", error.to_string())
  }
}
