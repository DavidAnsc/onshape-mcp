//! Python-style text for numbers and JSON, so that results read the same as the Python version's.

use serde_json::Value;

/// Python's `repr` of a float: shortest digits, with an exponent outside 1e-4..1e16.
pub fn float(value: f64) -> String {
  if value.is_nan() {
    return "nan".into();
  }
  if value.is_infinite() {
    return if value > 0.0 { "inf" } else { "-inf" }.into();
  }
  if value == 0.0 {
    return if value.is_sign_negative() {
      "-0.0"
    } else {
      "0.0"
    }
    .into();
  }
  let (mantissa, exponent) = split_exponent(&format!("{value:e}"));
  if !(-4..16).contains(&exponent) {
    return with_exponent(&mantissa, exponent);
  }
  let text = format!("{value}");
  if text.contains('.') {
    text
  } else {
    text + ".0"
  }
}

/// Python's `format(value, ".{digits}g")`.
pub fn general(value: f64, digits: usize) -> String {
  if value == 0.0 || !value.is_finite() {
    return float(value).trim_end_matches(".0").into();
  }
  let digits = digits.max(1);
  let (mantissa, exponent) = split_exponent(&format!("{value:.*e}", digits - 1));
  if exponent < -4 || exponent >= digits as i32 {
    return with_exponent(trim_zeros(&mantissa), exponent);
  }
  let decimals = (digits as i32 - 1 - exponent) as usize;
  trim_zeros(&format!("{value:.decimals$}")).into()
}

/// Python's `round(value, digits)`.
pub fn round(value: f64, digits: usize) -> f64 {
  format!("{value:.digits$}").parse().unwrap_or(value)
}

fn split_exponent(text: &str) -> (String, i32) {
  let (mantissa, exponent) = text.split_once('e').unwrap_or((text, "0"));
  (mantissa.into(), exponent.parse().unwrap_or(0))
}

fn with_exponent(mantissa: &str, exponent: i32) -> String {
  let sign = if exponent < 0 { '-' } else { '+' };
  format!("{mantissa}e{sign}{:02}", exponent.abs())
}

fn trim_zeros(text: &str) -> &str {
  if text.contains('.') {
    text.trim_end_matches('0').trim_end_matches('.')
  } else {
    text
  }
}

/// Python's `repr` of a string.
pub fn repr_str(text: &str) -> String {
  let quote = if text.contains('\'') && !text.contains('"') {
    '"'
  } else {
    '\''
  };
  let mut out = String::from(quote);
  for c in text.chars() {
    match c {
      '\\' => out.push_str("\\\\"),
      '\n' => out.push_str("\\n"),
      '\r' => out.push_str("\\r"),
      '\t' => out.push_str("\\t"),
      c if c == quote => {
        out.push('\\');
        out.push(c);
      }
      c if (c as u32) < 0x20 || (0x7f..0xa1).contains(&(c as u32)) || c as u32 == 0xad => {
        out.push_str(&format!("\\x{:02x}", c as u32))
      }
      c => out.push(c),
    }
  }
  out.push(quote);
  out
}

/// Python's `repr` of a value parsed from JSON.
pub fn repr(value: &Value) -> String {
  match value {
    Value::Null => "None".into(),
    Value::Bool(true) => "True".into(),
    Value::Bool(false) => "False".into(),
    Value::Number(n) => match n.as_f64() {
      Some(f) if n.is_f64() => float(f),
      _ => n.to_string(),
    },
    Value::String(s) => repr_str(s),
    Value::Array(items) => format!(
      "[{}]",
      items.iter().map(repr).collect::<Vec<_>>().join(", ")
    ),
    Value::Object(map) => {
      let items: Vec<String> = map
        .iter()
        .map(|(k, v)| format!("{}: {}", repr_str(k), repr(v)))
        .collect();
      format!("{{{}}}", items.join(", "))
    }
  }
}

/// Python's `str` of a value parsed from JSON: like `repr`, except that strings have no quotes.
pub fn str(value: &Value) -> String {
  match value {
    Value::String(s) => s.clone(),
    other => repr(other),
  }
}

/// Python's `json.dumps(value, indent=indent, ensure_ascii=ascii)`. No indent means one line.
pub fn dumps(value: &Value, indent: Option<usize>, ascii: bool) -> String {
  let mut out = String::new();
  write_json(&mut out, value, indent, ascii, 0);
  out
}

fn write_json(out: &mut String, value: &Value, indent: Option<usize>, ascii: bool, depth: usize) {
  let new_line = |out: &mut String, depth: usize| {
    if let Some(width) = indent {
      out.push('\n');
      out.push_str(&" ".repeat(width * depth));
    }
  };
  let comma = if indent.is_some() { "," } else { ", " };
  match value {
    Value::Null => out.push_str("null"),
    Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
    Value::Number(_) => out.push_str(&repr(value)),
    Value::String(s) => write_string(out, s, ascii),
    Value::Array(items) if items.is_empty() => out.push_str("[]"),
    Value::Object(map) if map.is_empty() => out.push_str("{}"),
    Value::Array(items) => {
      out.push('[');
      for (i, item) in items.iter().enumerate() {
        if i > 0 {
          out.push_str(comma);
        }
        new_line(out, depth + 1);
        write_json(out, item, indent, ascii, depth + 1);
      }
      new_line(out, depth);
      out.push(']');
    }
    Value::Object(map) => {
      out.push('{');
      for (i, (key, item)) in map.iter().enumerate() {
        if i > 0 {
          out.push_str(comma);
        }
        new_line(out, depth + 1);
        write_string(out, key, ascii);
        out.push_str(": ");
        write_json(out, item, indent, ascii, depth + 1);
      }
      new_line(out, depth);
      out.push('}');
    }
  }
}

fn write_string(out: &mut String, text: &str, ascii: bool) {
  out.push('"');
  for c in text.chars() {
    match c {
      '"' => out.push_str("\\\""),
      '\\' => out.push_str("\\\\"),
      '\n' => out.push_str("\\n"),
      '\r' => out.push_str("\\r"),
      '\t' => out.push_str("\\t"),
      '\u{8}' => out.push_str("\\b"),
      '\u{c}' => out.push_str("\\f"),
      c if (c as u32) < 0x20 || (ascii && c as u32 > 0x7e) => {
        for unit in c.encode_utf16(&mut [0; 2]) {
          out.push_str(&format!("\\u{unit:04x}"));
        }
      }
      c => out.push(c),
    }
  }
  out.push('"');
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::json;

  #[test]
  fn floats_read_like_python() {
    for (value, text) in [
      (1.0, "1.0"),
      (0.1, "0.1"),
      (1e-7, "1e-07"),
      (0.0001, "0.0001"),
      (1e16, "1e+16"),
      (1.5e300, "1.5e+300"),
      (123456789012345.0, "123456789012345.0"),
      (-0.0, "-0.0"),
    ] {
      assert_eq!(float(value), text);
    }
    for (value, digits, text) in [
      (0.5, 6, "0.5"),
      (1234567.0, 6, "1.23457e+06"),
      (100.0, 4, "100"),
      (0.00001234, 3, "1.23e-05"),
    ] {
      assert_eq!(general(value, digits), text);
    }
    assert_eq!(round(2.675, 2), 2.67);
  }

  #[test]
  fn values_read_like_python() {
    let value = json!({"a": [1, 2.0, null, true], "b": "it's é"});
    assert_eq!(repr(&value), "{'a': [1, 2.0, None, True], 'b': \"it's é\"}");
    assert_eq!(
      dumps(&value, None, true),
      r#"{"a": [1, 2.0, null, true], "b": "it's \u00e9"}"#
    );
    assert_eq!(
      dumps(&json!({"a": [1], "b": {}}), Some(2), true),
      "{\n  \"a\": [\n    1\n  ],\n  \"b\": {}\n}"
    );
  }
}
