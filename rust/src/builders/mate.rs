//! Mate connectors, mates and the transforms that move instances.

use serde_json::{Value, json};

use super::METERS_PER_INCH;
use crate::analysis::geometry::Mat4;
use crate::pyfmt;

/// Where a mate connector goes, and how it is turned and moved from there.
pub struct Connector<'a> {
  pub name: &'a str,
  pub face_id: &'a str,
  pub instance_id: &'a str,
  pub flip_primary: bool,
  pub secondary_axis: &'a str,  // PLUS_X unless changed
  pub offset: Option<[f64; 3]>, // in inches, along the connector's own axes
}

impl<'a> Connector<'a> {
  pub fn new(name: &'a str, instance_id: &'a str, face_id: &'a str) -> Self {
    Self {
      name,
      face_id,
      instance_id,
      flip_primary: false,
      secondary_axis: "PLUS_X",
      offset: None,
    }
  }

  pub fn build(&self) -> Value {
    let face_ids: Vec<&str> = Some(self.face_id)
      .filter(|id| !id.is_empty())
      .into_iter()
      .collect();
    let mut parameters = vec![
      json!({
        "btType": "BTMParameterEnum-145",
        "parameterId": "originType",
        "enumName": "Origin type",
        "value": "ON_ENTITY",
      }),
      json!({
        "btType": "BTMParameterQueryWithOccurrenceList-67",
        "parameterId": "originQuery",
        "queries": [{
          "btType": "BTMInferenceQueryWithOccurrence-1083",
          "inferenceType": "CENTROID",
          "path": [self.instance_id],
          "deterministicIds": face_ids,
        }],
      }),
    ];
    if self.flip_primary {
      parameters.push(on("flipPrimary"));
    }
    if self.secondary_axis != "PLUS_X" {
      parameters.push(json!({
        "btType": "BTMParameterEnum-145",
        "parameterId": "secondaryAxisType",
        "enumName": "Reorient secondary axis",
        "value": self.secondary_axis,
      }));
    }
    if let Some(offset) = self.offset {
      let quantity = |id: String, expression: String| {
        json!({
          "btType": "BTMParameterQuantity-147",
          "parameterId": id,
          "expression": expression,
          "isInteger": false,
        })
      };
      parameters.push(on("transform"));
      for (axis, inches) in ["X", "Y", "Z"].iter().zip(offset) {
        parameters.push(quantity(format!("translation{axis}"), in_meters(inches)));
      }
      parameters.push(json!({
        "btType": "BTMParameterEnum-145",
        "parameterId": "rotationType",
        "enumName": "Rotation axis",
        "value": "ABOUT_Z",
      }));
      parameters.push(quantity("rotation".into(), "0.0 rad".into()));
    }
    json!({
      "feature": {
        "btType": "BTMMateConnector-66",
        "featureType": "mateConnector",
        "name": self.name,
        "suppressed": false,
        "parameters": parameters,
      }
    })
  }
}

fn on(id: &str) -> Value {
  json!({"btType": "BTMParameterBoolean-144", "parameterId": id, "value": true})
}

fn in_meters(inches: f64) -> String {
  format!("{} m", pyfmt::float(inches * METERS_PER_INCH))
}

/// Mate two connectors. Limits are in inches, or degrees for a REVOLUTE mate.
pub fn mate(name: &str, kind: &str, connectors: [&str; 2], limits: Option<(f64, f64)>) -> Value {
  let queries = connectors.map(|id| {
    json!({
      "btType": "BTMFeatureQueryWithOccurrence-157",
      "featureId": id,
      "path": [],
      "queryData": "",
    })
  });
  let mut parameters = vec![
    json!({
      "btType": "BTMParameterEnum-145",
      "parameterId": "mateType",
      "enumName": "Mate type",
      "value": kind,
    }),
    json!({
      "btType": "BTMParameterQueryWithOccurrenceList-67",
      "parameterId": "mateConnectorsQuery",
      "queries": queries,
    }),
  ];
  if let Some((low, high)) = limits {
    parameters.push(on("limitsEnabled"));
    let (axis, unit): (&str, fn(f64) -> String) = if kind == "REVOLUTE" {
      ("limitAxialZ", |degrees| {
        format!("{} rad", pyfmt::float(degrees.to_radians()))
      })
    } else {
      ("limitZ", in_meters)
    };
    for (end, value) in [("Min", low), ("Max", high)] {
      parameters.push(json!({
        "btType": "BTMParameterNullableQuantity-807",
        "parameterId": format!("{axis}{end}"),
        "expression": unit(value),
        "isInteger": false,
        "isNull": false,
      }));
    }
  }
  json!({
    "feature": {
      "btType": "BTMMate-64",
      "featureType": "mate",
      "name": name,
      "suppressed": false,
      "parameters": parameters,
    }
  })
}

/// Move by inches after turning by degrees about the fixed X axis, then Y, then Z.
pub fn transform_matrix([x, y, z]: [f64; 3], turn: [f64; 3]) -> Mat4 {
  let [(sx, cx), (sy, cy), (sz, cz)] = turn.map(|angle| angle.to_radians().sin_cos());
  let [x, y, z] = [x, y, z].map(|inches| inches * METERS_PER_INCH);
  [
    cz * cy,
    cz * sy * sx - sz * cx,
    cz * sy * cx + sz * sx,
    x,
    sz * cy,
    sz * sy * sx + cz * cx,
    sz * sy * cx - cz * sx,
    y,
    -sy,
    cy * sx,
    cy * cx,
    z,
    0.0,
    0.0,
    0.0,
    1.0,
  ]
}
