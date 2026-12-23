//! Part Studio features other than sketches.

use serde_json::{Value, json};

use super::expression;
use crate::error::{Error, Result};
use crate::json::Json;
use crate::pyfmt;

fn feature(kind: &str, name: &str, parameters: Vec<Value>) -> Value {
  json!({
    "btType": "BTFeatureDefinitionCall-1406",
    "feature": {
      "btType": "BTMFeature-134",
      "featureType": kind,
      "name": name,
      "suppressed": false,
      "namespace": "",
      "parameters": parameters,
    },
  })
}

fn choice(id: &str, enum_name: &str, value: &str) -> Value {
  json!({
    "btType": "BTMParameterEnum-145",
    "namespace": "",
    "enumName": enum_name,
    "value": value,
    "parameterId": id,
    "parameterName": "",
  })
}

fn flag(id: &str, value: bool) -> Value {
  json!({
    "btType": "BTMParameterBoolean-144",
    "value": value,
    "parameterId": id,
    "parameterName": "",
  })
}

fn quantity(id: &str, value: &Value, expression: String) -> Value {
  json!({
    "btType": "BTMParameterQuantity-147",
    "isInteger": false,
    "value": value,
    "units": "",
    "expression": expression,
    "parameterId": id,
    "parameterName": "",
  })
}

fn count(value: &Value) -> Value {
  let mut parameter = quantity("instanceCount", value, pyfmt::str(value));
  parameter["isInteger"] = true.into();
  parameter
}

fn selection(id: &str, query: Value) -> Value {
  json!({
    "btType": "BTMParameterQueryList-148",
    "queries": [query],
    "parameterId": id,
    "parameterName": "",
  })
}

fn entities(ids: &[Value]) -> Value {
  json!({"btType": "BTMIndividualQuery-138", "deterministicIds": ids})
}

fn sketch_region(sketch_id: &str) -> Value {
  json!({
    "btType": "BTMIndividualSketchRegionQuery-140",
    "queryStatement": null,
    "filterInnerLoops": true,
    "queryString": format!("query = qSketchRegion(id + \"{sketch_id}\", true);"),
    "featureId": sketch_id,
    "deterministicIds": [],
  })
}

fn need_sketch(sketch_id: &str, kind: &str) -> Result<()> {
  if sketch_id.is_empty() {
    return Err(Error::value(format!(
      "Sketch feature ID must be set before building {kind}"
    )));
  }
  Ok(())
}

pub fn extrude(
  name: &str,
  sketch_id: &str,
  depth: &Value,
  variable: &str,
  operation: &str,
  opposite: bool,
) -> Result<Value> {
  need_sketch(sketch_id, "extrude")?;
  Ok(feature(
    "extrude",
    name,
    vec![
      selection("entities", sketch_region(sketch_id)),
      choice("operationType", "NewBodyOperationType", operation),
      quantity("depth", depth, expression(depth, "in", variable)),
      flag("oppositeDirection", opposite),
    ],
  ))
}

/// Thicken a sketch. Its parameters have fewer fields than those of other features.
pub fn thicken(
  name: &str,
  sketch_id: &str,
  thickness: &Value,
  variable: &str,
  operation: &str,
  midplane: bool,
  opposite: bool,
) -> Value {
  let flag = |id: &str, value: bool| {
    json!({
      "btType": "BTMParameterBoolean-144",
      "value": value,
      "parameterId": id,
    })
  };
  let quantity = |id: &str, expression: String| {
    json!({
      "btType": "BTMParameterQuantity-147",
      "expression": expression,
      "parameterId": id,
    })
  };
  feature(
    "thicken",
    name,
    vec![
      json!({
        "btType": "BTMParameterEnum-145",
        "enumName": "NewBodyOperationType",
        "value": operation,
        "parameterId": "operationType",
      }),
      json!({
        "btType": "BTMParameterQueryList-148",
        "queries": [sketch_region(sketch_id)],
        "parameterId": "entities",
      }),
      flag("midplane", midplane),
      quantity("thickness1", expression(thickness, "in", variable)),
      flag("oppositeDirection", opposite),
      quantity("thickness2", "0 in".into()),
    ],
  )
}

fn need_edges(edges: &[Value]) -> Result<()> {
  if edges.is_empty() {
    return Err(Error::value("At least one edge must be added"));
  }
  Ok(())
}

pub fn fillet(name: &str, edges: &[Value], radius: &Value, variable: &str) -> Result<Value> {
  need_edges(edges)?;
  Ok(feature(
    "fillet",
    name,
    vec![
      selection("entities", entities(edges)),
      quantity("radius", radius, expression(radius, "in", variable)),
    ],
  ))
}

pub fn chamfer(
  name: &str,
  edges: &[Value],
  distance: &Value,
  variable: &str,
  kind: &str,
) -> Result<Value> {
  need_edges(edges)?;
  Ok(feature(
    "chamfer",
    name,
    vec![
      selection("entities", entities(edges)),
      choice("chamferType", "ChamferType", kind),
      quantity("width", distance, expression(distance, "in", variable)),
    ],
  ))
}

/// Revolve a sketch around an edge.
pub fn revolve(
  name: &str,
  sketch_id: &str,
  axis_edge: &Value,
  angle: &Value,
  operation: &str,
) -> Result<Value> {
  need_sketch(sketch_id, "revolve")?;
  let full = angle.as_f64().is_some_and(|angle| angle >= 360.0);
  let region = json!({
    "btType": "BTMIndividualSketchRegionQuery-140",
    "featureId": sketch_id,
    "filterInnerLoops": true,
  });
  let mut parameters = vec![
    choice("bodyType", "ExtendedToolBodyType", "SOLID"),
    choice("operationType", "NewBodyOperationType", operation),
    selection("entities", region),
    selection("axis", entities(std::slice::from_ref(axis_edge))),
    flag("fullRevolve", full),
  ];
  if !full {
    parameters.push(flag("oppositeDirection", false));
    parameters.push(quantity("angle", angle, expression(angle, "deg", "")));
  }
  Ok(feature("revolve", name, parameters))
}

fn features(ids: &[Value]) -> Result<Value> {
  if ids.is_empty() {
    return Err(Error::value("At least one feature must be added"));
  }
  Ok(json!({
    "btType": "BTMParameterFeatureList-1749",
    "featureIds": ids,
    "parameterId": "instanceFunction",
    "parameterName": "",
  }))
}

pub fn linear_pattern(
  name: &str,
  feature_ids: &[Value],
  distance: &Value,
  copies: &Value,
  axis: &str,
  reapply: bool,
) -> Result<Value> {
  // The direction is the normal of the default plane that faces along the axis.
  let plane = match axis {
    "X" => "Right",
    "Y" => "Front",
    _ => "Top",
  };
  let direction = json!({
    "btType": "BTMIndividualQuery-138",
    "queryString": format!("query = qCreatedBy(makeId(\"{plane}\"), EntityType.FACE);"),
  });
  Ok(feature(
    "linearPattern",
    name,
    vec![
      choice("patternType", "PatternType", "FEATURE"),
      features(feature_ids)?,
      selection("directionOne", direction),
      quantity("distance", distance, expression(distance, "in", "")),
      count(copies),
      flag("fullFeaturePattern", reapply),
    ],
  ))
}

pub fn circular_pattern(
  name: &str,
  feature_ids: &[Value],
  axis_edge: &Value,
  angle: &Value,
  copies: &Value,
  reapply: bool,
) -> Result<Value> {
  Ok(feature(
    "circularPattern",
    name,
    vec![
      choice("patternType", "PatternType", "FEATURE"),
      features(feature_ids)?,
      selection("axis", entities(std::slice::from_ref(axis_edge))),
      quantity("angle", angle, expression(angle, "deg", "")),
      count(copies),
      flag("equalSpace", true),
      flag("fullFeaturePattern", reapply),
    ],
  ))
}

/// Combine bodies. `kind` is UNION, SUBTRACT or INTERSECT.
pub fn boolean(name: &str, kind: &str, tools: &[Value], targets: &[Value]) -> Result<Value> {
  let subtract = kind == "SUBTRACT";
  let operation = match kind {
    "SUBTRACT" => "SUBTRACTION",
    "INTERSECT" => "INTERSECTION",
    other => other,
  };
  let mut parameters = vec![choice("operationType", "BooleanOperationType", operation)];
  if subtract {
    if tools.is_empty() || targets.is_empty() {
      return Err(Error::value(
        "SUBTRACT needs at least one tool body and one target body",
      ));
    }
    parameters.push(selection("tools", entities(tools)));
    parameters.push(selection("targets", entities(targets)));
    parameters.push(flag("keepTools", false));
  } else {
    let all = [tools, targets].concat();
    if all.len() < 2 {
      return Err(Error::value(format!("{kind} needs at least two bodies")));
    }
    parameters.push(selection("tools", entities(&all)));
  }
  Ok(feature("booleanBodies", name, parameters))
}

/// The ID of a feature Onshape just made.
pub fn created_id(response: &Value, default: &str) -> String {
  let id = response
    .at("feature")
    .get("featureId")
    .or_else(|| response.get("featureId"));
  id.map_or(default.into(), pyfmt::str)
}
