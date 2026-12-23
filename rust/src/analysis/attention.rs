//! Point out names and states in an outline that usually need fixing.

use std::collections::HashSet;

use serde_json::Value;

use super::{bullets, count, without_number};
use crate::json::{Json, truthy};

/// Default names that aren't the feature's type with a number.
const DEFAULT_NAMES: [(&str, &str); 7] = [
  ("newSketch", "sketch"),
  ("cPlane", "plane"),
  ("booleanBodies", "boolean"),
  ("deleteBodies", "deletepart"),
  ("splitPart", "split"),
  ("importDerived", "derived"),
  ("mateGroup", "group"),
];

type Findings = Vec<(&'static str, Vec<String>)>;

/// Whether a name is one that Onshape gave, such as "Extrude 3".
fn is_default(name: &str, kind: &str) -> bool {
  let Some((words, number)) = name.rsplit_once(' ') else {
    return false;
  };
  if words.is_empty() || number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
    return false;
  }
  let default = DEFAULT_NAMES.iter().find(|(key, _)| *key == kind);
  let default = default.map_or(kind, |(_, name)| name);
  words.replace(' ', "").to_lowercase() == default.to_lowercase()
}

fn section(findings: Findings) -> Vec<String> {
  let findings = findings.into_iter().filter(|(_, names)| !names.is_empty());
  bullets(
    "Needs attention",
    findings.map(|(title, names)| format!("{title}: {}", names.join(", "))),
  )
}

fn duplicates<'a>(names: impl IntoIterator<Item = &'a String>) -> Vec<String> {
  let repeated = count(names).into_iter().filter(|(_, count)| *count > 1);
  repeated
    .map(|(name, count)| format!("{name} (x{count})"))
    .collect()
}

fn feature_findings(feature_list: &Value) -> Findings {
  let features = feature_list.list("features");
  let states = feature_list.at("featureStates");
  // Onshape makes the names of variables, and of features whose name uses one.
  let renamable: Vec<(String, &str)> = features
    .iter()
    .map(|f| (f.shown("name", ""), f.text("featureType")))
    .filter(|(name, kind)| !name.contains('#') && !["assignVariable", "mate"].contains(kind))
    .collect();
  let failed = features.iter().filter_map(|feature| {
    let state = states.at(feature.text("featureId"));
    let status = state.shown("featureStatus", "OK");
    let fine = status == "OK" || status == "INFO" || truthy(feature.at("suppressed"));
    (!fine).then(|| format!("{} ({status})", feature.shown("name", "None")))
  });
  vec![
    (
      "Default names",
      renamable
        .iter()
        .filter(|(name, kind)| is_default(name, kind))
        .map(|(name, _)| name.clone())
        .collect(),
    ),
    (
      "Same name more than once",
      duplicates(renamable.iter().map(|(name, _)| name)),
    ),
    ("Not working", failed.collect()),
    (
      "Suppressed",
      features
        .iter()
        .filter(|f| truthy(f.at("suppressed")))
        .map(|f| f.shown("name", ""))
        .collect(),
    ),
  ]
}

pub fn feature_attention(feature_list: &Value) -> Vec<String> {
  section(feature_findings(feature_list))
}

pub fn part_attention<'a>(names: impl Iterator<Item = &'a String> + Clone) -> Vec<String> {
  let default = names.clone().filter(|name| is_default(name, "part"));
  section(vec![
    ("Default names", default.cloned().collect()),
    ("Same name more than once", duplicates(names)),
  ])
}

/// `grouped` has the names of the instances that are in a group.
pub fn assembly_attention(
  feature_list: &Value,
  instances: &[Value],
  grouped: &HashSet<&str>,
) -> Vec<String> {
  let loose = instances.iter().filter_map(|instance| {
    let name = instance.shown("name", instance.text("id"));
    let is_loose = truthy(instance.at("isStandardContent"))
      && !truthy(instance.at("suppressed"))
      && !grouped.contains(name.as_str());
    is_loose.then(|| without_number(&name).to_string())
  });
  let loose = count(loose).into_iter();
  let mut findings = feature_findings(feature_list);
  findings.push((
    "Hardware not in a group",
    loose
      .map(|(name, count)| format!("{name} x{count}"))
      .collect(),
  ));
  section(findings)
}
