//! Checks tool arguments against their schema, with the wording of Python's `jsonschema`.
//!
//! Only covers the keywords that `tools.json` uses, which a test makes sure of.

use std::cmp::Ordering;

use serde_json::{Map, Value};

use crate::pyfmt;

#[derive(Clone, Debug, PartialEq)]
enum Step {
  Key(String),
  Index(usize),
}

struct Problem {
  path: Vec<Step>,
  right_type: bool,
  message: String,
}

/// The most relevant problem, chosen the way `jsonschema.validate` does.
pub fn check(arguments: &Map<String, Value>, schema: &Map<String, Value>) -> Result<(), String> {
  let mut problems = Vec::new();
  visit(
    &Value::Object(arguments.clone()),
    schema,
    &mut Vec::new(),
    &mut problems,
  );
  let mut best: Option<Problem> = None;
  for problem in problems {
    if best
      .as_ref()
      .is_none_or(|b| compare(&problem, b) == Ordering::Greater)
    {
      best = Some(problem);
    }
  }
  best.map_or(Ok(()), |problem| Err(problem.message))
}

fn compare(a: &Problem, b: &Problem) -> Ordering {
  let steps = a.path.iter().zip(&b.path).map(|(a, b)| match (a, b) {
    (Step::Key(a), Step::Key(b)) => a.cmp(b),
    (Step::Index(a), Step::Index(b)) => a.cmp(b),
    _ => Ordering::Equal,
  });
  let by_path = steps
    .into_iter()
    .find(|order| order.is_ne())
    .unwrap_or(Ordering::Equal);
  b.path
    .len()
    .cmp(&a.path.len())
    .then(by_path)
    .then(b.right_type.cmp(&a.right_type))
}

fn is_type(value: &Value, name: &str) -> bool {
  match name {
    "string" => value.is_string(),
    "object" => value.is_object(),
    "array" => value.is_array(),
    "boolean" => value.is_boolean(),
    "number" => value.is_number(),
    "integer" => value.as_f64().is_some_and(|n| n.fract() == 0.0),
    _ => value.is_null(),
  }
}

fn visit(
  value: &Value,
  schema: &Map<String, Value>,
  path: &mut Vec<Step>,
  problems: &mut Vec<Problem>,
) {
  let right_type = schema
    .get("type")
    .and_then(Value::as_str)
    .is_some_and(|t| is_type(value, t));
  let length = match value {
    Value::String(s) => s.chars().count(),
    Value::Array(items) => items.len(),
    Value::Object(map) => map.len(),
    _ => 0,
  } as u64;
  let shown = || pyfmt::repr(value);
  for (keyword, rule) in schema {
    let limit = rule.as_u64().unwrap_or(0);
    let mut messages = Vec::new();
    match (keyword.as_str(), value) {
      ("type", _) if !right_type => {
        messages.push(format!("{} is not of type {}", shown(), pyfmt::repr(rule)))
      }
      ("enum", _)
        if !rule
          .as_array()
          .is_some_and(|options| options.contains(value)) =>
      {
        messages.push(format!("{} is not one of {}", shown(), pyfmt::repr(rule)))
      }
      ("minimum", Value::Number(n)) if n.as_f64() < rule.as_f64() => messages.push(format!(
        "{} is less than the minimum of {}",
        shown(),
        pyfmt::repr(rule)
      )),
      ("maximum", Value::Number(n)) if n.as_f64() > rule.as_f64() => messages.push(format!(
        "{} is greater than the maximum of {}",
        shown(),
        pyfmt::repr(rule)
      )),
      ("minItems", Value::Array(_)) | ("minLength", Value::String(_)) if length < limit => {
        let problem = if limit == 1 {
          "should be non-empty"
        } else {
          "is too short"
        };
        messages.push(format!("{} {problem}", shown()))
      }
      ("maxItems", Value::Array(_)) if length > limit => {
        let problem = if limit == 0 {
          "is expected to be empty"
        } else {
          "is too long"
        };
        messages.push(format!("{} {problem}", shown()))
      }
      ("minProperties", Value::Object(_)) if length < limit => {
        let problem = if limit == 1 {
          "should be non-empty"
        } else {
          "does not have enough properties"
        };
        messages.push(format!("{} {problem}", shown()))
      }
      ("required", Value::Object(map)) => {
        for name in rule
          .as_array()
          .into_iter()
          .flatten()
          .filter_map(Value::as_str)
        {
          if !map.contains_key(name) {
            messages.push(format!("{} is a required property", pyfmt::repr_str(name)));
          }
        }
      }
      ("properties", Value::Object(map)) => {
        for (name, rules) in rule.as_object().into_iter().flatten() {
          if let (Some(item), Some(rules)) = (map.get(name), rules.as_object()) {
            path.push(Step::Key(name.clone()));
            visit(item, rules, path, problems);
            path.pop();
          }
        }
      }
      ("items", Value::Array(items)) => {
        for (index, item) in items.iter().enumerate() {
          if let Some(rules) = rule.as_object() {
            path.push(Step::Index(index));
            visit(item, rules, path, problems);
            path.pop();
          }
        }
      }
      _ => {}
    }
    problems.extend(messages.into_iter().map(|message| Problem {
      path: path.clone(),
      right_type,
      message,
    }));
  }
}

#[cfg(test)]
mod tests {
  use serde_json::json;

  use super::*;

  fn keywords(schema: &Map<String, Value>, found: &mut Vec<String>) {
    for (keyword, rule) in schema {
      found.push(keyword.clone());
      match keyword.as_str() {
        "properties" => rule
          .as_object()
          .unwrap()
          .values()
          .for_each(|s| keywords(s.as_object().unwrap(), found)),
        "items" => keywords(rule.as_object().unwrap(), found),
        "type" => assert!(rule.is_string()),
        _ => {}
      }
    }
  }

  #[test]
  fn covers_every_keyword_in_use() {
    let mut found = Vec::new();
    for tool in crate::server::load_tools() {
      keywords(&tool.input_schema, &mut found);
    }
    let known = [
      "type",
      "enum",
      "minimum",
      "maximum",
      "minItems",
      "maxItems",
      "minLength",
      "minProperties",
      "required",
      "properties",
      "items",
      "description",
      "default",
    ];
    found.retain(|keyword| !known.contains(&keyword.as_str()));
    assert!(found.is_empty(), "{found:?}");
  }

  #[test]
  fn reports_the_shallowest_problem() {
    let schema = json!({
      "type": "object",
      "properties": {"n": {"type": "integer", "minimum": 1}, "s": {"type": "string"}},
      "required": ["s"],
    });
    let check = |arguments: Value| {
      check(arguments.as_object().unwrap(), schema.as_object().unwrap()).unwrap_err()
    };
    assert_eq!(check(json!({"n": 0})), "'s' is a required property");
    assert_eq!(
      check(json!({"n": 0, "s": ""})),
      "0 is less than the minimum of 1"
    );
    assert_eq!(
      check(json!({"n": 0, "s": true})),
      "True is not of type 'string'"
    );
  }
}
