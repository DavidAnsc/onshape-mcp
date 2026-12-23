//! Sketches with one shape. Coordinates come in inches.

use std::f64::consts::PI;

use serde_json::{Value, json};

use super::meters;
use crate::error::{Error, Result};

/// The entities and constraints of a sketch.
pub type Shape = (Vec<Value>, Vec<Value>);

pub fn sketch(name: &str, plane_id: &str, (entities, constraints): Shape) -> Value {
  json!({
    "feature": {
      "btType": "BTMSketch-151",
      "featureType": "newSketch",
      "name": name,
      "suppressed": false,
      "parameters": [{
        "btType": "BTMParameterQueryList-148",
        "queries": [{"btType": "BTMIndividualQuery-138", "deterministicIds": [plane_id]}],
        "parameterId": "sketchPlane",
      }],
      "entities": entities,
      "constraints": constraints,
    }
  })
}

/// Add a construction line through the origin along a global axis.
///
/// Onshape has no origin axis to select, so revolves and circular patterns use this line.
/// In the planes' own coordinates, Top has x = X and y = Y, and Right has x = Y and y = Z.
pub fn axis_sketch(axis: &str) -> Result<Value> {
  let (plane, x, y) = match axis {
    "X" => ("JDC", 1.0, 0.0),
    "Y" => ("JDC", 0.0, 1.0),
    _ => ("JEC", 0.0, 1.0),
  };
  let shape = line(&json!([-x, -y]), &json!([x, y]), true)?;
  Ok(sketch(&format!("_Axis {axis}"), plane, shape))
}

fn segment(id: &str, start: [f64; 2], direction: [f64; 2], length: f64, helper: bool) -> Value {
  json!({
    "btType": "BTMSketchCurveSegment-155",
    "entityId": id,
    "startPointId": format!("{id}.start"),
    "endPointId": format!("{id}.end"),
    "startParam": 0.0,
    "endParam": length,
    "geometry": {
      "btType": "BTCurveGeometryLine-117",
      "pntX": start[0],
      "pntY": start[1],
      "dirX": direction[0],
      "dirY": direction[1],
    },
    "isConstruction": helper,
  })
}

fn constraint(kind: &str, id: String, first: &str, second: Option<&str>) -> Value {
  let mut parameters = vec![json!({
    "btType": "BTMParameterString-149",
    "value": first,
    "parameterId": "localFirst",
  })];
  parameters.extend(second.map(|second| {
    json!({"btType": "BTMParameterString-149", "value": second, "parameterId": "localSecond"})
  }));
  json!({
    "btType": "BTMSketchConstraint-2",
    "constraintType": kind,
    "entityId": id,
    "parameters": parameters,
  })
}

fn dimension(id: String, side: &str, variable: &str) -> Value {
  json!({
    "btType": "BTMSketchConstraint-2",
    "constraintType": "LENGTH",
    "entityId": id,
    "parameters": [
      {"btType": "BTMParameterString-149", "value": side, "parameterId": "localFirst"},
      {
        "btType": "BTMParameterEnum-145",
        "value": "MINIMUM",
        "enumName": "DimensionDirection",
        "parameterId": "direction",
      },
      {
        "btType": "BTMParameterQuantity-147",
        "expression": format!("#{variable}"),
        "parameterId": "length",
        "isInteger": false,
      },
      {
        "btType": "BTMParameterEnum-145",
        "value": "ALIGNED",
        "enumName": "DimensionAlignment",
        "parameterId": "alignment",
      },
    ],
  })
}

/// A rectangle between two corners. Its sides can follow variables.
pub fn rectangle(corner1: &Value, corner2: &Value, width: &str, height: &str) -> Shape {
  let [x1, y1] = [meters(&corner1[0]), meters(&corner1[1])];
  let [x2, y2] = [meters(&corner2[0]), meters(&corner2[1])];
  let right = if x2 > x1 { 1.0 } else { -1.0 };
  let up = if y2 > y1 { 1.0 } else { -1.0 };
  let id = "rect.1";
  let [bottom, right_side, top, left] =
    ["bottom", "right", "top", "left"].map(|side| format!("{id}.{side}"));
  let (wide, high) = ((x2 - x1).abs(), (y2 - y1).abs());
  let entities = vec![
    segment(&bottom, [x1, y1], [right, 0.0], wide, false),
    segment(&right_side, [x2, y1], [0.0, up], high, false),
    segment(&top, [x2, y2], [-right, 0.0], wide, false),
    segment(&left, [x1, y2], [0.0, -up], high, false),
  ];
  let named = |name: &str| format!("{id}.{name}");
  let mut constraints = vec![
    constraint(
      "PERPENDICULAR",
      named("perpendicular"),
      &bottom,
      Some(&left),
    ),
    constraint("PARALLEL", named("parallel.1"), &bottom, Some(&top)),
    constraint("PARALLEL", named("parallel.2"), &left, Some(&right_side)),
    constraint("HORIZONTAL", named("horizontal"), &bottom, None),
  ];
  let corners = [
    (format!("{bottom}.start"), format!("{left}.end")),
    (format!("{bottom}.end"), format!("{right_side}.start")),
    (format!("{top}.start"), format!("{right_side}.end")),
    (format!("{top}.end"), format!("{left}.start")),
  ];
  for (number, (first, second)) in corners.iter().enumerate() {
    let name = named(&format!("corner{number}"));
    constraints.push(constraint("COINCIDENT", name, first, Some(second)));
  }
  if !width.is_empty() {
    constraints.push(dimension(named("width"), &bottom, width));
  }
  if !height.is_empty() {
    constraints.push(dimension(named("height"), &right_side, height));
  }
  (entities, constraints)
}

fn curve(
  id: &str,
  points: [&str; 3],
  angles: [f64; 2],
  center: [&Value; 2],
  radius: &Value,
) -> Value {
  json!({
    "btType": "BTMSketchCurveSegment-155",
    "entityId": id,
    "startPointId": points[0],
    "endPointId": points[1],
    "startParam": angles[0],
    "endParam": angles[1],
    "geometry": {
      "btType": "BTCurveGeometryCircle-115",
      "radius": meters(radius),
      "xCenter": meters(center[0]),
      "yCenter": meters(center[1]),
      "xDir": 1.0,
      "yDir": 0.0,
      "clockwise": false,
    },
    "centerId": points[2],
    "isConstruction": false,
  })
}

/// A circle, made of two half circles.
pub fn circle(x: &Value, y: &Value, radius: &Value) -> Shape {
  let (start, mid, center) = ("circle.1.start", "circle.1.mid", "circle.1.center");
  let (first, second) = ("circle.1.arc1", "circle.1.arc2");
  let half = |id, points, angles| curve(id, points, angles, [x, y], radius);
  let join = |number: usize, from: &str, to: &str| {
    constraint(
      "COINCIDENT",
      format!("circle.1.close{number}"),
      &format!("{from}.end"),
      Some(&format!("{to}.start")),
    )
  };
  (
    vec![
      half(first, [start, mid, center], [0.0, PI]),
      half(second, [mid, start, center], [PI, 2.0 * PI]),
    ],
    vec![join(1, first, second), join(2, second, first)],
  )
}

/// An arc, with angles in degrees.
pub fn arc(x: &Value, y: &Value, radius: &Value, start: &Value, end: &Value) -> Shape {
  let points = ["arc.1.start", "arc.1.end", "arc.1.center"];
  let angles = [start, end].map(|angle| angle.as_f64().unwrap_or(0.0).to_radians());
  (
    vec![curve("arc.1", points, angles, [x, y], radius)],
    Vec::new(),
  )
}

pub fn line(start: &Value, end: &Value, helper: bool) -> Result<Shape> {
  let [sx, sy] = [meters(&start[0]), meters(&start[1])];
  let [ex, ey] = [meters(&end[0]), meters(&end[1])];
  let length = ((ex - sx) * (ex - sx) + (ey - sy) * (ey - sy)).sqrt();
  if length == 0.0 {
    return Err(Error::value("Line start and end points must be different"));
  }
  let direction = [(ex - sx) / length, (ey - sy) / length];
  Ok((
    vec![segment("line.1", [sx, sy], direction, length, helper)],
    Vec::new(),
  ))
}
