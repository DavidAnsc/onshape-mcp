//! Shared wording for errors from Onshape.

use crate::error::Error;

/// Whether Onshape refused a request because too many were made.
pub fn is_rate_limited(error: &Error) -> bool {
  error.status() == Some(429)
}

pub fn is_quota_exhausted(error: &Error) -> bool {
  error.status() == Some(402)
}

/// Say what went wrong, including when requests are accepted again if that is known.
pub fn describe_error(error: &Error) -> String {
  if is_quota_exhausted(error) {
    return "Onshape's annual API quota is exhausted (HTTP 402)".into();
  }
  let Error::Http {
    status,
    body,
    retry_after,
    ..
  } = error
  else {
    return error.text_or_kind();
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

/// Say what went wrong, without treating the request limit differently.
pub fn describe_plainly(error: &Error) -> String {
  match error {
    error if is_quota_exhausted(error) => describe_error(error),
    Error::Http { status, body, .. } => {
      format!("API returned {status}: {}", shorten(body, 300))
    }
    error => error.text_or_kind(),
  }
}

/// The first characters of a text.
pub fn shorten(text: &str, length: usize) -> &str {
  text
    .char_indices()
    .nth(length)
    .map_or(text, |(end, _)| &text[..end])
}
