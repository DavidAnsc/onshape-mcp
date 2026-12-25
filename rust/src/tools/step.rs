//! Tools that add or edit Part Studio features through the browser.

use serde_json::{Value, json};

use self::Kind::*;
use super::{Args, Context, ids, text_or, texts};
use crate::api::Ids;
use crate::browser::{Added, Field};
use crate::error::{Error, Result};
use crate::json::Json;
use crate::pyfmt;

#[derive(Clone, Copy)]
enum Kind {
  Length,
  Angle,
  Count,
  Text,
  Flag,
  Point,
  /// Edges or parts.
  Entities,
}

/// The values of a request: name, kind and default. They are named like the tool's arguments.
type Shape = &'static [(&'static str, Kind, &'static str)];

const SKETCH: (&str, Kind, &str) = ("sketchFeatureId", Text, "");
const OPERATION: (&str, Kind, &str) = ("operationType", Text, "NEW");
const PLANE: (&str, Kind, &str) = ("plane", Text, "Front");
const OPPOSITE: (&str, Kind, &str) = ("oppositeDirection", Flag, "false");
const REAPPLY: (&str, Kind, &str) = ("reapplyFeatures", Flag, "false");
const CENTER_X: (&str, Kind, &str) = ("centerX", Length, "0");
const CENTER_Y: (&str, Kind, &str) = ("centerY", Length, "0");
const RADIUS: (&str, Kind, &str) = ("radius", Length, "");

/// The default name and the values of what a tool makes.
fn shape(kind: &str) -> (&'static str, Shape) {
  match kind {
    "sketch_rectangle" => (
      "Sketch",
      &[PLANE, ("corner1", Point, ""), ("corner2", Point, "")],
    ),
    "sketch_circle" => ("Sketch", &[PLANE, CENTER_X, CENTER_Y, RADIUS]),
    "sketch_line" => (
      "Sketch",
      &[PLANE, ("startPoint", Point, ""), ("endPoint", Point, "")],
    ),
    "sketch_arc" => (
      "Sketch",
      &[
        PLANE,
        CENTER_X,
        CENTER_Y,
        RADIUS,
        ("startAngle", Angle, "0"),
        ("endAngle", Angle, "180"),
      ],
    ),
    "extrude" => (
      "Extrude",
      &[SKETCH, ("depth", Length, ""), OPERATION, OPPOSITE],
    ),
    "thicken" => (
      "Thicken",
      &[
        SKETCH,
        ("thickness", Length, ""),
        OPERATION,
        ("midplane", Flag, "false"),
        OPPOSITE,
      ],
    ),
    "revolve" => (
      "Revolve",
      &[
        SKETCH,
        ("axis", Text, "Y"),
        ("angle", Angle, "360"),
        OPERATION,
      ],
    ),
    "fillet" => ("Fillet", &[("edgeIds", Entities, ""), RADIUS]),
    "chamfer" => (
      "Chamfer",
      &[("edgeIds", Entities, ""), ("distance", Length, "")],
    ),
    "mate_connector" => (
      "Mate connector",
      &[
        ("faceIds", Entities, ""),
        ("flipPrimary", Flag, "false"),
        ("secondaryAxisType", Text, "PLUS_X"),
        ("offsetX", Length, "0"),
        ("offsetY", Length, "0"),
        ("offsetZ", Length, "0"),
      ],
    ),
    "linear_pattern" => (
      "Linear pattern",
      &[
        ("distance", Length, ""),
        ("count", Count, "2"),
        ("direction", Text, "X"),
        REAPPLY,
      ],
    ),
    "circular_pattern" => (
      "Circular pattern",
      &[
        ("count", Count, ""),
        ("angle", Angle, "360"),
        ("axis", Text, "Z"),
        REAPPLY,
      ],
    ),
    _ => (
      "Boolean",
      &[
        ("booleanType", Text, ""),
        ("toolBodyIds", Entities, ""),
        ("targetBodyIds", Entities, ""),
      ],
    ),
  }
}

/// A number with its unit, or an expression as it is.
fn quantity(value: &Value, unit: &str) -> String {
  match value.as_str() {
    Some(text) => text.trim().into(),
    None => format!("{} {unit}", pyfmt::str(value)).trim().into(),
  }
}

fn point(value: &Value) -> String {
  format!(
    "[{}, {}]",
    quantity(&value[0], "in"),
    quantity(&value[1], "in")
  )
}

/// The expressions for the arguments of a tool that makes a feature.
fn request(kind: &str, args: &Args) -> Result<Vec<Field>> {
  let (name, shape) = shape(kind);
  let mut fields = vec![
    ("tool".to_string(), json!(kind).to_string()),
    (
      "name".into(),
      json!(text_or(args, "name", name)).to_string(),
    ),
  ];
  for &(key, kind, default) in shape {
    let given = args.get(key);
    // Such as variableDepth for depth
    let variable = format!("variable{}{}", key[..1].to_uppercase(), &key[1..]);
    let or_default = given.map_or(default.to_string(), pyfmt::str);
    let expression = match kind {
      Length if !args.text(&variable).is_empty() => format!("#{}", args.text(&variable)),
      Length => format!("{or_default} in"),
      Angle => format!("{or_default} deg"),
      Count => or_default,
      Text => json!(given.and_then(Value::as_str).unwrap_or(default)).to_string(),
      Flag => json!(given.is_some_and(|given| given == true)).to_string(),
      Point => point(args.need(key)?),
      Entities => json!(args.list(key)).to_string(),
    };
    fields.push((key.into(), expression));
  }
  for (variable, key) in [("variableWidth", "width"), ("variableHeight", "height")] {
    if !args.text(variable).is_empty() {
      fields.push((key.into(), format!("#{}", args.text(variable))));
    }
  }
  if kind == "boolean" {
    let targets = args.list("targetBodyIds");
    if args.text("booleanType") == "SUBTRACT" {
      if targets.is_empty() {
        return Err(Error::value(
          "SUBTRACT needs at least one tool body and one target body",
        ));
      }
    } else {
      // The others treat all bodies alike.
      let all = [args.list("toolBodyIds"), targets].concat();
      fields[3].1 = json!(all).to_string();
      fields[4].1 = "[]".into();
    }
  }
  Ok(fields)
}

fn with_note(text: String, note: &str) -> String {
  if note.is_empty() {
    return text;
  }
  format!("{text}\nOnshape's note: {note}")
}

/// Add a mate connector to a part in its Part Studio.
pub async fn add_connector(context: &Context, ids: Ids<'_>, args: &Args) -> Result<Added> {
  let fields = request("mate_connector", args)?;
  context.browser.add_step(ids, fields, &[]).await
}

/// Run a tool that makes a feature.
pub async fn create(context: &Context, tool: &str, args: &Args) -> Result<String> {
  let kind = tool.trim_start_matches("create_");
  let patterned = texts(args, "featureIds");
  if kind.ends_with("pattern") && patterned.is_empty() {
    return Err(Error::value("At least one feature must be added"));
  }
  let fields = request(kind, args)?;
  let added = context.browser.add_step(ids(args)?, fields, &patterned);
  let added = added.await?;
  let kind = kind.replace('_', " ");
  let name = text_or(args, "name", shape(tool.trim_start_matches("create_")).0);
  let text = format!("Created {kind} '{name}'. Feature ID: {}", added.id);
  Ok(with_note(text, &added.note))
}

/// The new expression for a value that was `old`.
fn replace(key: &str, old: &str, new: &Value) -> Result<String> {
  let wrong = |wanted: &str| Err(Error::value(format!("{key} needs {wanted}")));
  if matches!(
    key,
    "tool" | "edgeIds" | "faceIds" | "toolBodyIds" | "targetBodyIds"
  ) {
    return Err(Error::value(format!(
      "{key} can't be edited. Create a new feature for that"
    )));
  }
  if old.starts_with('"') {
    return match new {
      Value::String(_) => Ok(new.to_string()),
      _ => wrong("a text"),
    };
  }
  if ["true", "false"].contains(&old) {
    return match new {
      Value::Bool(_) => Ok(new.to_string()),
      _ => wrong("true or false"),
    };
  }
  if old.starts_with('[') {
    return match new.as_array() {
      Some(values) if values.len() == 2 => Ok(point(new)),
      _ => wrong("two coordinates"),
    };
  }
  if !(new.is_number() || new.as_str().is_some_and(|text| !text.trim().is_empty())) {
    return wrong("a number or an expression");
  }
  let unit = match key {
    "count" => "",
    key if key.to_lowercase().ends_with("angle") => "deg",
    _ => "in",
  };
  Ok(quantity(new, unit))
}

/// Replace values, and return a line for each.
fn apply(fields: &mut [Field], changes: &Args) -> Result<Vec<String>> {
  let mut lines = Vec::new();
  for (key, new) in changes {
    let names: Vec<String> = fields
      .iter()
      .map(|(key, value)| format!("{key} = {value}"))
      .collect();
    let field = fields.iter_mut().find(|(name, _)| name == key);
    let Some((_, value)) = field else {
      return Err(Error::value(format!(
        "there is no value '{key}'. This feature has: {}",
        names[1..].join("; ")
      )));
    };
    let new = replace(key, value, new)?;
    lines.push(format!("- {key}: {value} -> {new}"));
    *value = new;
  }
  Ok(lines)
}

/// Run edit_feature.
pub async fn edit(context: &Context, args: &Args) -> Result<String> {
  let id = args.need_text("featureId")?;
  let empty = Args::new();
  let changes = args.at("parameters").as_object().unwrap_or(&empty);
  let mut lines = Vec::new();
  let edited = context.browser.edit_step(ids(args)?, id, |fields| {
    lines = apply(fields, changes)?;
    Ok(())
  });
  let (added, broken) = edited.await?;
  lines.insert(0, format!("Edited feature {}:", added.id));
  if broken.is_empty() {
    lines.push("No other feature broke.".into());
  } else {
    lines.push("These have an error now. To undo this, set the old values again:".into());
    lines.extend(broken.iter().map(|name| format!("- {name}")));
  }
  Ok(with_note(lines.join("\n"), &added.note))
}

#[cfg(test)]
mod tests {
  use super::*;

  fn args(value: Value) -> Args {
    value.as_object().unwrap().clone()
  }

  fn text(kind: &str, value: Value) -> String {
    let fields = request(kind, &args(value)).unwrap();
    let fields: Vec<String> = fields
      .into_iter()
      .map(|(k, v)| format!("{k}={v}"))
      .collect();
    fields.join(" ")
  }

  #[test]
  fn turns_arguments_into_expressions() {
    assert_eq!(
      text(
        "extrude",
        json!({"sketchFeatureId": "F1", "depth": 2, "variableDepth": "h"})
      ),
      r#"tool="extrude" name="Extrude" sketchFeatureId="F1" depth=#h operationType="NEW" oppositeDirection=false"#
    );
    assert_eq!(
      text(
        "sketch_rectangle",
        json!({"corner1": [0, -0.5], "corner2": [4, 2], "variableWidth": "w"})
      ),
      r#"tool="sketch_rectangle" name="Sketch" plane="Front" corner1=[0 in, -0.5 in] corner2=[4 in, 2 in] width=#w"#
    );
    assert_eq!(
      text(
        "circular_pattern",
        json!({"featureIds": ["F1"], "count": 6, "name": "Lid \"a\""})
      ),
      r#"tool="circular_pattern" name="Lid \"a\"" count=6 angle=360 deg axis="Z" reapplyFeatures=false"#
    );
  }

  #[test]
  fn only_a_subtraction_tells_tools_and_targets_apart() {
    let bodies =
      |kind: &str| json!({"booleanType": kind, "toolBodyIds": ["A"], "targetBodyIds": ["B"]});
    assert!(
      text("boolean", bodies("UNION")).ends_with(r#"toolBodyIds=["A","B"] targetBodyIds=[]"#)
    );
    assert!(
      text("boolean", bodies("SUBTRACT")).ends_with(r#"toolBodyIds=["A"] targetBodyIds=["B"]"#)
    );
    let alone = args(json!({"booleanType": "SUBTRACT", "toolBodyIds": ["A"]}));
    assert!(request("boolean", &alone).is_err());
  }

  #[test]
  fn edits_keep_the_kind_of_a_value() {
    let given = json!({"sketchFeatureId": "F1", "angle": 90});
    let mut fields = request("revolve", &args(given)).unwrap();
    let lines = apply(&mut fields, &args(json!({"angle": 45, "axis": "X"}))).unwrap();
    assert_eq!(
      lines,
      ["- angle: 90 deg -> 45 deg", "- axis: \"Y\" -> \"X\""]
    );
    for wrong in [
      json!({"axis": 1}),
      json!({"angle": true}),
      json!({"tool": "fillet"}),
      json!({"depth": 1}),
    ] {
      assert!(apply(&mut fields, &args(wrong)).is_err());
    }
  }
}
