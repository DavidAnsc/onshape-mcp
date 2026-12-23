//! Read the coordinate system that Onshape gave a mate connector.

use serde_json::Value;

use super::METERS_TO_INCHES;
use super::geometry::Vec3;
use crate::json::{Json, truthy};

/// The axes a mate connector on a face gets. `z` points out of the face.
pub struct FaceCoordinateSystem {
  pub origin: Vec3, // inches
  pub x: Vec3,
  pub y: Vec3,
  pub z: Vec3,
}

pub fn extract_mc_coordinate_system(
  definition: &Value,
  feature_id: &str,
) -> Option<FaceCoordinateSystem> {
  let root = definition.at("rootAssembly");
  let is_wanted = |item: &&Value| {
    let id = item.at("featureId");
    (if truthy(id) { id } else { item.at("id") }) == feature_id
  };
  let features = root.list("features").iter().filter(is_wanted);
  let features = features.map(|feature| {
    let data = feature.at("featureData");
    let found = [
      feature.at("matedCS"),
      data.at("matedCS"),
      data.at("mateConnectorCS"),
    ];
    found.into_iter().find(|value| truthy(value))
  });
  let connectors = root.list("mateConnectors").iter().filter(is_wanted);
  let connectors = connectors.map(|item| Some(item.at("matedCS")).filter(|value| truthy(value)));
  features.chain(connectors).flatten().next().map(read)
}

fn read(value: &Value) -> FaceCoordinateSystem {
  let vector = |key: &str, default: Vec3| {
    let mut vector = default;
    for (number, found) in vector.iter_mut().zip(value.list(key)) {
      *number = found.as_f64().unwrap_or(*number);
    }
    vector
  };
  FaceCoordinateSystem {
    origin: vector("origin", [0.0; 3]).map(|meters| meters * METERS_TO_INCHES),
    x: vector("xAxis", [1.0, 0.0, 0.0]),
    y: vector("yAxis", [0.0, 1.0, 0.0]),
    z: vector("zAxis", [0.0, 0.0, 1.0]),
  }
}
