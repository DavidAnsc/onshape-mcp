//! Work out what holds the instances of an assembly together.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use super::assembly_parts::definition_key;
use super::unique;
use crate::json::{Json, truthy};

/// Stands for everything that can't move: fixed parts and the origin.
const GROUND: &str = "";

pub fn feature_name(feature: &Value) -> String {
  let name = feature.at("featureData").at("name");
  if truthy(name) {
    crate::pyfmt::str(name)
  } else {
    feature.shown("id", "")
  }
}

/// The top-level instances that a mate or group touches.
pub fn connected_instances(feature: &Value) -> Vec<String> {
  let data = feature.at("featureData");
  let mated = data.list("matedEntities").iter();
  let grouped = data.list("occurrences").iter();
  let paths = mated
    .map(|entity| entity.list("matedOccurrence"))
    .chain(grouped.map(|entity| entity.list("occurrence")));
  let ids = paths.filter_map(|path| path.first()?.as_str().map(String::from));
  unique(&ids.collect::<Vec<_>>())
}

pub fn instances_by_id(definition: &Value) -> HashMap<&str, &Value> {
  let instances = definition.at("rootAssembly").list("instances").iter();
  instances.map(|i| (i.text("id"), i)).collect()
}

/// Whether two lists of instances have any in common.
pub fn overlaps(first: &[String], second: &[String]) -> bool {
  first.iter().any(|id| second.contains(id))
}

fn active(definition: &Value) -> impl Iterator<Item = &Value> {
  let features = definition.at("rootAssembly").list("features").iter();
  features.filter(|feature| !truthy(feature.at("suppressed")))
}

/// List the mates inside a subassembly as (where it is, mate name).
fn mates_inside(definition: &Value, instance: &Value, name: &str) -> Vec<(String, String)> {
  let mut found = Vec::new();
  if instance.text("type") != "Assembly" {
    return found;
  }
  let key = definition_key(instance);
  let subassemblies = definition.list("subAssemblies").iter();
  let Some(assembly) = subassemblies.into_iter().find(|a| definition_key(a) == key) else {
    return found;
  };
  for feature in assembly.list("features") {
    if feature.text("featureType") == "mate" && !truthy(feature.at("suppressed")) {
      found.push((name.to_string(), feature_name(feature)));
    }
  }
  for child in assembly.list("instances") {
    let name = format!("{name} / {}", child.shown("name", "None"));
    found.extend(mates_inside(definition, child, &name));
  }
  found
}

fn kind(feature: &Value) -> String {
  let mate_type = feature.at("featureData").at("mateType");
  if truthy(mate_type) {
    format!("{} mate", crate::pyfmt::str(mate_type))
  } else {
    feature.shown("featureType", "")
  }
}

/// Describe the mates and groups that touch some instances, and the mates inside those.
pub fn related_features(
  definition: &Value,
  instance_ids: &[String],
  ignore: &HashSet<String>,
) -> Vec<String> {
  let instances = instances_by_id(definition);
  let mut lines = Vec::new();
  for feature in active(definition) {
    let connected = connected_instances(feature);
    if ignore.contains(feature.text("id")) || !overlaps(&connected, instance_ids) {
      continue;
    }
    let names: Vec<String> = connected
      .iter()
      .map(|id| {
        instances
          .get(id.as_str())
          .map_or(id.clone(), |i| i.shown("name", id))
      })
      .collect();
    let kind = if feature.text("featureType") == "mateGroup" {
      "group".into()
    } else {
      kind(feature)
    };
    lines.push(format!(
      "{} ({kind}): {}",
      feature_name(feature),
      names.join(", ")
    ));
  }
  for id in instance_ids {
    let Some(instance) = instances.get(id.as_str()) else {
      continue;
    };
    for (place, mate) in mates_inside(definition, instance, &instance.shown("name", "")) {
      lines.push(format!("{mate} (mate inside {place})"));
    }
  }
  lines
}

/// Say why Onshape may refuse a new group, given the mates and groups that are there.
pub fn group_warnings(
  definition: &Value,
  name: &str,
  instance_ids: &[String],
  deleted: &HashSet<String>,
) -> Vec<String> {
  let instances = instances_by_id(definition);
  let name_of = |id: &str, default: &str| instances[id].shown("name", default);
  let mut warnings = Vec::new();
  for feature in active(definition) {
    let connected = connected_instances(feature);
    let shared: Vec<&String> = instance_ids
      .iter()
      .filter(|id| connected.contains(id))
      .collect();
    if deleted.contains(feature.text("id")) || shared.is_empty() {
      continue;
    }
    let kind_of_feature = feature.text("featureType");
    if kind_of_feature == "mateGroup" {
      let names: Vec<String> = shared.iter().map(|id| name_of(id, id)).collect();
      warnings.push(format!(
        "{name}: {} already in group '{}'",
        names.join(", "),
        feature_name(feature)
      ));
    } else if kind_of_feature == "mate" && shared.len() > 1 {
      warnings.push(format!(
        "{name}: contains both ends of the {} '{}'. Onshape usually gives the group an error \
         unless that mate is deleted too",
        kind(feature),
        feature_name(feature)
      ));
    }
  }
  for id in instance_ids {
    let instance = instances[id.as_str()];
    let inside = mates_inside(definition, instance, &instance.shown("name", ""));
    if inside.is_empty() {
      continue;
    }
    let mates: Vec<&str> = inside.iter().take(5).map(|(_, mate)| &mate[..]).collect();
    let more = if inside.len() > 5 { ", ..." } else { "" };
    warnings.push(format!(
      "{name}: {} has {} mate(s) inside it ({}{more}), which a group can clash with",
      name_of(id, "None"),
      inside.len(),
      mates.join(", ")
    ));
  }
  warnings
}

/// Which instances belong together, as chains of parents.
#[derive(Default)]
struct Links(HashMap<String, String>);

impl Links {
  fn find(&self, item: &str) -> String {
    let mut item = item;
    while let Some(parent) = self.0.get(item).filter(|parent| *parent != item) {
      item = parent;
    }
    item.into()
  }

  fn join(&mut self, items: &[String]) {
    for item in items.iter().skip(1) {
      let (from, to) = (self.find(item), self.find(&items[0]));
      self.0.insert(from, to);
    }
  }
}

/// List what nothing holds together any more once some features are deleted.
pub fn lost_connections(
  definition: &Value,
  deleted: &HashSet<String>,
  new_groups: &[&[String]],
) -> Vec<String> {
  let instances = instances_by_id(definition);
  let name_of = |id: &String| match instances.get(id.as_str()) {
    _ if id == GROUND => "the fixed parts or origin".to_string(),
    Some(instance) => instance.shown("name", id),
    None => id.clone(),
  };
  // A mate with a single instance holds it to the origin.
  let members = |feature: &Value| {
    let mut connected = connected_instances(feature);
    if feature.text("featureType") == "mate" && connected.len() == 1 {
      connected.push(GROUND.into());
    }
    connected
  };
  let mut fixed = vec![GROUND.to_string()];
  for occurrence in definition.at("rootAssembly").list("occurrences") {
    if let ([id], true) = (occurrence.list("path"), truthy(occurrence.at("fixed"))) {
      fixed.extend(id.as_str().map(String::from));
    }
  }
  let mut links = Links::default();
  links.join(&fixed);
  for feature in active(definition).filter(|f| !deleted.contains(f.text("id"))) {
    links.join(&members(feature));
  }
  new_groups.iter().for_each(|group| links.join(group));

  let mut lines = Vec::new();
  for feature in active(definition).filter(|f| deleted.contains(f.text("id"))) {
    let linked = members(feature);
    let roots: HashSet<String> = linked.iter().map(|item| links.find(item)).collect();
    if roots.len() > 1 {
      let names: Vec<String> = linked.iter().map(name_of).collect();
      lines.push(format!(
        "{} (was {})",
        names.join(" and "),
        feature_name(feature)
      ));
    }
  }
  lines
}
