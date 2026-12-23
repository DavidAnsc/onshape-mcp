//! Compare two states of an assembly.

use std::collections::HashSet;

use indexmap::IndexMap;
use serde_json::Value;

use super::METERS_TO_INCHES;
use super::assembly_parts::{PartPath, PlacedPart, placed_parts};
use super::geometry::{Mat4, Vec3, norm};
use crate::json::{Json, truthy};

const DISTANCE_TOLERANCE_INCHES: f64 = 0.0001;
const ANGLE_TOLERANCE_DEGREES: f64 = 0.001;
const SOURCE_KEYS: [&str; 5] = [
  "documentId",
  "documentVersion",
  "elementId",
  "partId",
  "fullConfiguration",
];

#[derive(Default)]
pub struct AssemblyDifference {
  parts_before: usize,
  parts_after: usize,
  parts_in_both: usize,
  pub moved: Vec<String>,
  pub removed: Vec<String>,
  pub added: Vec<String>,
  replaced: Vec<String>,
  pub new_problems: Vec<String>,
  features_removed: Vec<String>,
  features_added: Vec<String>,
}

/// How far a part moved, in inches along each axis, and by how many degrees it turned.
pub fn movement(before: &Mat4, after: &Mat4) -> (Vec3, f64) {
  let shift = [3, 7, 11].map(|i| (after[i] - before[i]) * METERS_TO_INCHES);
  let difference: f64 = [0, 1, 2, 4, 5, 6, 8, 9, 10]
    .iter()
    .map(|&i| (after[i] - before[i]).powi(2))
    .sum::<f64>()
    .sqrt();
  let angle = 2.0 * (difference / (2.0 * 2f64.sqrt())).min(1.0).asin();
  (shift, angle.to_degrees())
}

/// Name and status of every feature, by ID.
fn feature_states(
  feature_list: &Value,
  ignored: &HashSet<String>,
) -> IndexMap<String, (String, String)> {
  let states = feature_list.at("featureStates");
  let features = feature_list.list("features").iter();
  features
    .map(|feature| {
      let id = feature.text("featureId").to_string();
      let state = if truthy(feature.at("suppressed")) {
        "suppressed".into()
      } else if ignored.contains(&id) {
        "OK".into()
      } else {
        states.at(&id).shown("featureStatus", "OK")
      };
      let name = if truthy(feature.at("name")) {
        feature.shown("name", "")
      } else {
        id.clone()
      };
      (id, (name, state))
    })
    .collect()
}

pub fn find_differences(
  before: &Value,
  after: &Value,
  before_features: &Value,
  after_features: &Value,
  ignored_features: &HashSet<String>, // whose new states don't matter
) -> AssemblyDifference {
  let by_path = |definition: &Value| -> IndexMap<PartPath, PlacedPart> {
    let parts = placed_parts(definition, true).into_iter();
    parts.map(|part| (part.path.clone(), part)).collect()
  };
  let (old, new) = (by_path(before), by_path(after));
  let mut result = AssemblyDifference {
    parts_before: old.len(),
    parts_after: new.len(),
    ..Default::default()
  };
  for (path, part) in &new {
    let Some(was) = old.get(path) else {
      result.added.push(part.name.clone());
      continue;
    };
    result.parts_in_both += 1;
    let (shift, angle) = movement(&was.transform, &part.transform);
    let distance = norm(shift);
    let mut changes = Vec::new();
    if distance > DISTANCE_TOLERANCE_INCHES {
      let [x, y, z] = shift;
      changes.push(format!(
        "moved {distance:.4}\" (X {x:+.4}, Y {y:+.4}, Z {z:+.4})"
      ));
    }
    if angle > ANGLE_TOLERANCE_DEGREES {
      changes.push(format!("rotated {angle:.3} degrees"));
    }
    if !changes.is_empty() {
      let changes = changes.join(", ");
      result.moved.push(format!("{}: {changes}", part.name));
    }
    if SOURCE_KEYS
      .iter()
      .any(|key| was.instance.at(key) != part.instance.at(key))
    {
      result.replaced.push(part.name.clone());
    }
  }
  let gone = old.iter().filter(|(path, _)| !new.contains_key(*path));
  result.removed = gone.map(|(_, part)| part.name.clone()).collect();

  let (old, new) = (
    feature_states(before_features, &HashSet::new()),
    feature_states(after_features, ignored_features),
  );
  for (id, (name, state)) in &new {
    let was = old.get(id).map_or("new", |(_, state)| state);
    let fine = state == "OK" || state == "INFO";
    if !fine && state != was {
      result
        .new_problems
        .push(format!("{name}: {was} -> {state}"));
    }
  }
  let missing = |from: &IndexMap<String, (String, String)>, other: &IndexMap<_, _>| {
    let missing = from.iter().filter(|(id, _)| !other.contains_key(*id));
    missing.map(|(_, (name, _))| name.clone()).collect()
  };
  result.features_removed = missing(&old, &new);
  result.features_added = missing(&new, &old);
  result
}

pub fn compare_assemblies(
  before: &Value,
  after: &Value,
  before_features: &Value,
  after_features: &Value,
) -> String {
  let found = find_differences(
    before,
    after,
    before_features,
    after_features,
    &HashSet::new(),
  );
  let shared = found.parts_in_both;
  let verdict = if found.parts_before == 0 && found.parts_after == 0 {
    "There are no parts to compare in either state.".into()
  } else if !found.moved.is_empty() {
    format!(
      "{} of the {shared} parts in both states MOVED.",
      found.moved.len()
    )
  } else if !found.removed.is_empty() || !found.added.is_empty() {
    format!("None of the {shared} parts in both states moved, but the parts differ.")
  } else {
    format!("NOTHING MOVED: all {shared} parts have the same position and rotation.")
  };
  let mut lines = vec![
    verdict,
    format!(
      "Parts before: {}, after: {}, including those in subassemblies.",
      found.parts_before, found.parts_after
    ),
  ];
  for (title, items) in [
    ("Moved", &found.moved),
    ("Parts removed", &found.removed),
    ("Parts added", &found.added),
    (
      "Now a different part, version or configuration",
      &found.replaced,
    ),
    ("Mates and groups with a new problem", &found.new_problems),
    ("Mates and groups removed", &found.features_removed),
    ("Mates and groups added", &found.features_added),
  ] {
    lines.extend(super::bullets(&format!("{title} ({})", items.len()), items));
  }
  lines.push(String::new());
  lines.push(format!(
    "Ignores movement up to {DISTANCE_TOLERANCE_INCHES}\" and {ANGLE_TOLERANCE_DEGREES} degrees. \
     Doesn't check whether a part's own shape was edited, or mates inside subassemblies."
  ));
  lines.join("\n")
}
