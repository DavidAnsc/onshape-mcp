//! Shorthand for reading JSON the way Python's `dict.get` does, without stopping at gaps.

use serde_json::{Map, Value};

use crate::error::{Error, Result};

static NULL: Value = Value::Null;

pub trait Json {
  /// A field, or null if it is missing.
  fn at(&self, key: &str) -> &Value;

  /// A field's text, or "" if it isn't text.
  fn text(&self, key: &str) -> &str {
    self.at(key).as_str().unwrap_or("")
  }

  /// A field's items, or none if it isn't a list.
  fn list(&self, key: &str) -> &[Value] {
    self.at(key).as_array().map_or(&[], Vec::as_slice)
  }

  /// A field as Python would print it, or a default if it is missing.
  fn shown(&self, key: &str, default: &str) -> String;

  /// A field that must be there.
  fn need(&self, key: &str) -> Result<&Value>;

  /// Text that must be there.
  fn need_text(&self, key: &str) -> Result<&str> {
    let value = self.need(key)?;
    value
      .as_str()
      .ok_or_else(|| Error::other("TypeError", format!("'{key}' isn't text")))
  }
}

impl Json for Map<String, Value> {
  fn shown(&self, key: &str, default: &str) -> String {
    self.get(key).map_or(default.into(), crate::pyfmt::str)
  }

  fn at(&self, key: &str) -> &Value {
    self.get(key).unwrap_or(&NULL)
  }

  fn need(&self, key: &str) -> Result<&Value> {
    self.get(key).ok_or_else(|| Error::key(key))
  }
}

impl Json for Value {
  fn shown(&self, key: &str, default: &str) -> String {
    self.get(key).map_or(default.into(), crate::pyfmt::str)
  }

  fn at(&self, key: &str) -> &Value {
    self.get(key).unwrap_or(&NULL)
  }

  fn need(&self, key: &str) -> Result<&Value> {
    self.get(key).ok_or_else(|| Error::key(key))
  }
}

/// Whether Python would treat a value as true.
pub fn truthy(value: &Value) -> bool {
  match value {
    Value::Null => false,
    Value::Bool(b) => *b,
    Value::Number(n) => n.as_f64() != Some(0.0),
    Value::String(s) => !s.is_empty(),
    Value::Array(items) => !items.is_empty(),
    Value::Object(map) => !map.is_empty(),
  }
}
