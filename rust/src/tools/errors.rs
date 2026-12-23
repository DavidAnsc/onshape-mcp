//! Shared wording for errors from Onshape.

use crate::error::Error;
use crate::pyfmt;

/// Whether Onshape refused a request because too many were made.
pub fn is_rate_limited(error: &Error) -> bool {
  error.status() == Some(429)
}

/// Say what went wrong, including when requests are accepted again if that is known.
pub fn describe_error(error: &Error) -> String {
  let Error::Http {
    status,
    body,
    retry_after,
    ..
  } = error
  else {
    let text = error.to_string();
    return if text.is_empty() {
      error.kind().into()
    } else {
      text
    };
  };
  if is_rate_limited(error) {
    let wait = retry_after
      .as_deref()
      .filter(|w| w.bytes().all(|b| b.is_ascii_digit()));
    let when = wait
      .and_then(|wait| wait.parse::<f64>().ok())
      .map_or(String::new(), |seconds| {
        format!("; it resets in about {:.1} hours", seconds / 3600.0)
      });
    return format!("Onshape's request limit is used up{when}");
  }
  format!("API returned {status}: {}", shorten(body, 300))
}

/// The first characters of a text.
pub fn shorten(text: &str, length: usize) -> &str {
  text
    .char_indices()
    .nth(length)
    .map_or(text, |(end, _)| &text[..end])
}

/// Python's text for a value in an f-string, for a value that may be missing.
pub fn shown(value: Option<&serde_json::Value>, default: &str) -> String {
  value.map_or(default.into(), pyfmt::str)
}
