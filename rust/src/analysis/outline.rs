//! Summarize feature lists and assemblies as short text.

use std::collections::{HashMap, HashSet};

use indexmap::{IndexMap, IndexSet};
use serde_json::Value;

use super::attention::{assembly_attention, feature_attention};
use super::{Names, without_number};
use crate::api::organize::is_group;
use crate::json::{Json, truthy};
use crate::pyfmt;

/// Dimensions that only count while an option is on.
const OPTIONAL_DIMENSIONS: [(&str, &[&str]); 4] = [
  ("hasDraft", &["draftAngle"]),
  ("hasOffset", &["offsetDistance"]),
  ("startOffset", &["startOffsetDistance"]),
  (
    "hasSecondDirection",
    &[
      "secondDirectionDepth",
      "secondDirectionOffsetDistance",
      "secondDirectionDraftAngle",
    ],
  ),
];
/// Parts of the names of parameters that are never worth showing.
const NOISE: [&str; 4] = ["tolerance", "computed", "signature", "tapclearance"];

/// Visit every JSON object inside a value.
fn walk<'a>(value: &'a Value, visit: &mut impl FnMut(&'a Value)) {
  match value {
    Value::Object(map) => {
      visit(value);
      map.values().for_each(|child| walk(child, visit));
    }
    Value::Array(items) => items.iter().for_each(|child| walk(child, visit)),
    _ => (),
  }
}

/// The names of a feature list's features, by ID.
pub fn feature_names(feature_list: &Value) -> Names {
  let features = feature_list.list("features").iter();
  features
    .filter(|feature| truthy(feature.at("featureId")))
    .map(|feature| (feature.shown("featureId", ""), feature.shown("name", "")))
    .collect()
}

fn state(feature_list: &Value, feature: &Value) -> String {
  let states = feature_list.at("featureStates");
  let mut flags = vec![
    states
      .at(feature.text("featureId"))
      .shown("featureStatus", "OK"),
  ];
  flags.retain(|status| status != "OK");
  if truthy(feature.at("suppressed")) {
    flags.push("suppressed".into());
  }
  if flags.is_empty() {
    return String::new();
  }
  format!(" [{}]", flags.join(", "))
}

/// The names of the features that a feature's parameters refer to.
pub fn referenced_features(feature: &Value, names: &Names) -> Vec<String> {
  let own_id = feature.text("featureId");
  let mut found = IndexSet::new();
  walk(feature.at("parameters"), &mut |node| {
    let places = [node.text("featureId"), node.text("queryString")];
    for (id, name) in names {
      if id != own_id && places.iter().any(|text| text.contains(id.as_str())) {
        found.insert(name.clone());
      }
    }
  });
  found.into_iter().collect()
}

fn settings(feature: &Value) -> Vec<String> {
  let parameters: IndexMap<&str, &Value> = feature
    .list("parameters")
    .iter()
    .map(|parameter| (parameter.text("parameterId"), parameter))
    .collect();
  let value = |id: &str| parameters.get(id).map(|parameter| parameter.at("value"));
  let mut hidden: HashSet<String> = HashSet::new();
  for (option, dimensions) in OPTIONAL_DIMENSIONS {
    if value(option) == Some(&Value::Bool(false)) {
      hidden.extend(dimensions.iter().map(|name| name.to_string()));
    }
  }
  if value("bodyType").is_some_and(|kind| kind == "SOLID") {
    hidden.extend(["thickness", "thickness1", "thickness2"].map(String::from));
  }
  // Newer versions of a parameter replace the older ones, which keep their old values.
  for base in parameters.keys().filter_map(|id| id.strip_suffix("V3")) {
    hidden.extend([base.to_string(), format!("{base}V2")]);
  }
  let mut settings = Vec::new();
  for (&id, parameter) in &parameters {
    let lowered = id.to_lowercase();
    if hidden.contains(id) || NOISE.iter().any(|noise| lowered.contains(noise)) {
      continue;
    }
    if id == "operationType" {
      let operation = parameter.shown("value", "None");
      settings.push(format!("operationType={operation}"));
    } else if parameter
      .text("btType")
      .starts_with("BTMParameterQuantity-")
      && truthy(parameter.at("expression"))
    {
      settings.push(format!("{id}={}", pyfmt::str(parameter.at("expression"))));
    }
  }
  settings
}

/// Number, name, type, ID and state of a feature.
fn heading(index: usize, feature: &Value, kind: &str, feature_list: &Value) -> String {
  format!(
    "{}. {} ({kind}) ID: {}{}",
    index + 1,
    feature.shown("name", "None"),
    feature.shown("featureId", "None"),
    state(feature_list, feature)
  )
}

/// List a Part Studio's features. `made` says what each one made, by ID.
pub fn format_feature_outline(feature_list: &Value, made: &HashMap<String, String>) -> String {
  let features = feature_list.list("features");
  let names = feature_names(feature_list);
  let mut lines = vec![format!("Features ({}), in tree order:", features.len())];
  for (index, feature) in features.iter().enumerate() {
    let kind = feature.shown("featureType", "None");
    let mut line = heading(index, feature, &kind, feature_list);
    let settings = settings(feature);
    if !settings.is_empty() {
      line.push_str(&format!("\n   {}", settings.join(", ")));
    }
    let uses = referenced_features(feature, &names);
    if !uses.is_empty() {
      line.push_str(&format!("\n   uses: {}", uses.join(", ")));
    }
    let made = made.get(feature.text("featureId"));
    if let Some(made) = made.filter(|made| !made.is_empty()) {
      line.push_str(&format!("\n   made: {made}"));
    }
    lines.push(line);
  }
  lines.extend(feature_attention(feature_list));
  lines.join("\n")
}

/// List an assembly's instances, mates and groups.
pub fn format_assembly_outline(definition: &Value, feature_list: &Value) -> String {
  let root = definition.at("rootAssembly");
  let instances = root.list("instances");
  let names: HashMap<&str, String> = instances
    .iter()
    .map(|i| (i.text("id"), i.shown("name", i.text("id"))))
    .collect();
  let features = feature_list.list("features");
  let mated: HashMap<&str, Vec<&[Value]>> = root
    .list("features")
    .iter()
    .map(|feature| {
      let entities = feature.at("featureData").list("matedEntities").iter();
      let paths = entities.map(|entity| entity.list("matedOccurrence"));
      (feature.text("id"), paths.collect())
    })
    .collect();
  let instances_of = |feature: &Value| -> Vec<String> {
    let known = mated.get(feature.text("featureId"));
    let mut paths = known.cloned().unwrap_or_default();
    if paths.is_empty() {
      for key in ["parameters", "subFeatures"] {
        walk(feature.at(key), &mut |node| {
          paths.extend(node.at("path").as_array().map(Vec::as_slice));
        });
      }
    }
    let ids = paths.iter().filter_map(|path| path.first()?.as_str());
    let found: IndexSet<String> = ids
      .map(|id| names.get(id).cloned().unwrap_or(id.into()))
      .collect();
    found.into_iter().collect()
  };
  let touched: Vec<Vec<String>> = features.iter().map(instances_of).collect();
  let mut membership: HashMap<&str, Vec<String>> = HashMap::new();
  for (feature, members) in features.iter().zip(&touched) {
    if is_group(feature) {
      for member in members {
        let groups = membership.entry(member).or_default();
        groups.push(feature.shown("name", ""));
      }
    }
  }

  let mut sections: [(&str, IndexMap<&str, Vec<String>>); 2] = [
    ("Parts and subassemblies", IndexMap::new()),
    ("Hardware", IndexMap::new()),
  ];
  for instance in instances {
    let id = instance.text("id");
    let name = names[id].as_str();
    let mut entry = format!("   {name} ID: {id}");
    if truthy(instance.at("suppressed")) {
      entry.push_str(" [suppressed]");
    }
    if let Some(groups) = membership.get(name) {
      entry.push_str(&format!(" | group: {}", groups.join(", ")));
    }
    let section = usize::from(truthy(instance.at("isStandardContent")));
    let entries = sections[section].1.entry(without_number(name));
    entries.or_default().push(entry);
  }
  let mut lines = vec![format!("Instances ({}):", instances.len())];
  for (title, parts) in sections.iter().filter(|(_, parts)| !parts.is_empty()) {
    lines.push(format!("\n{title}:"));
    for (base, entries) in parts {
      lines.push(format!("- {base} x{}", entries.len()));
      lines.extend(entries.iter().cloned());
    }
  }
  lines.push(format!(
    "\nMates, connectors and groups ({}):",
    features.len()
  ));
  for (index, feature) in features.iter().enumerate() {
    let mut kind = feature.shown("featureType", "");
    for parameter in feature.list("parameters") {
      if parameter.text("parameterId") == "mateType" {
        kind = format!("{} mate", parameter.shown("value", "None"));
      }
    }
    let mut line = heading(index, feature, &kind, feature_list);
    if !touched[index].is_empty() {
      line.push_str(&format!("\n   between: {}", touched[index].join(", ")));
    }
    lines.push(line);
  }
  let grouped = membership.keys().copied().collect();
  lines.extend(assembly_attention(feature_list, instances, &grouped));
  lines.join("\n")
}
