//! Summarize a Part Studio's parts: size, shape, and where they are used.

use std::collections::HashMap;

use indexmap::IndexMap;
use serde_json::Value;

use super::attention::part_attention;
use super::connections::{connected_instances, feature_name, instances_by_id, overlaps};
use super::explain::{cubic_inches, describe_faces, limits, size, size_text};
use super::{Names, count};
use crate::json::{Json, truthy};

/// What an assembly does with each part, by part ID.
pub type Uses = HashMap<String, Vec<String>>;

/// Find how many copies of a Part Studio's parts an assembly has, and what holds them.
pub fn find_uses(definition: &Value, document_id: &str, element_id: &str) -> Uses {
  let root = definition.at("rootAssembly");
  let mut instances = instances_by_id(definition);
  instances.retain(|_, instance| !truthy(instance.at("suppressed")));
  let mut copies: HashMap<String, Vec<String>> = HashMap::new();
  for instance in root.list("instances") {
    let same_document = instance.shown("documentId", document_id) == document_id;
    let part_id = instance.text("partId");
    if same_document
      && !truthy(instance.at("suppressed"))
      && instance.text("elementId") == element_id
      && !part_id.is_empty()
    {
      let own = copies.entry(part_id.into()).or_default();
      own.push(instance.text("id").into());
    }
  }
  let mut uses = Uses::new();
  for (part_id, own) in copies {
    let mut links = Vec::new();
    for feature in root.list("features") {
      let connected = connected_instances(feature);
      if truthy(feature.at("suppressed")) || !overlaps(&connected, &own) {
        continue;
      }
      if feature.text("featureType") == "mateGroup" {
        links.push(format!("in group '{}'", feature_name(feature)));
        continue;
      }
      let mate_type = feature.at("featureData").text("mateType");
      if mate_type.is_empty() {
        continue;
      }
      let others: Vec<String> = connected
        .iter()
        .filter(|id| !own.contains(id))
        .map(|id| {
          let name = instances
            .get(id.as_str())
            .map_or(id.clone(), |i| i.shown("name", id));
          name
            .rsplit_once(" <")
            .map_or(name.clone(), |(base, _)| base.into())
        })
        .collect();
      let target = if !others.is_empty() {
        others.join(" and ")
      } else if connected.len() > 1 {
        "another copy".into()
      } else {
        "the origin".into()
      };
      links.push(format!("{} mate to {target}", mate_type.to_lowercase()));
    }
    let mut lines = vec![format!("x{}", own.len())];
    lines.extend(count(links).into_iter().map(|(text, count)| {
      if count > 1 {
        format!("{text} x{count}")
      } else {
        text
      }
    }));
    uses.insert(part_id, lines);
  }
  uses
}

/// `uses` is by assembly name, or None if the assemblies weren't read.
pub fn format_part_outline(
  measured: &Value,
  names: &Names,
  feature_list: &Value,
  uses: Option<&IndexMap<String, Uses>>,
) -> String {
  let mut lines = vec![format!("Parts ({}):", names.len())];
  for (number, (part_id, name)) in names.iter().enumerate() {
    lines.push(format!("{}. {name} ID: {part_id}", number + 1));
    let body = measured.at("bodies").at(part_id);
    if let Some(limits) = limits(body) {
      let volume = cubic_inches(body.at("volume").as_f64().unwrap_or(0.0));
      lines.push(format!(
        "   size: {} (X x Y x Z), {volume:.4} cubic inches",
        size_text(size(&limits))
      ));
    }
    let mut faces: Vec<&Value> = Vec::new();
    let mut shaped_by = Vec::new();
    for feature in feature_list.list("features") {
      let made = measured.at("created").list(feature.text("featureId"));
      let before = faces.len();
      faces.extend(made.iter().filter(|face| face.text("body") == part_id));
      if faces.len() > before {
        shaped_by.push(feature.shown("name", ""));
      }
    }
    if !faces.is_empty() {
      lines.push(format!("   has: {}", describe_faces(&faces)));
      lines.push(format!("   shaped by: {}", shaped_by.join(", ")));
    }
    let Some(uses) = uses else {
      continue;
    };
    let mut used = false;
    for (tab, found) in uses {
      if let Some(found) = found.get(part_id) {
        used = true;
        lines.push(format!("   used in {tab}: {}", found.join(", ")));
      }
    }
    if !used {
      lines.push("   not used directly in any assembly that was read".into());
    }
  }
  lines.extend(part_attention(names.values()));
  lines.join("\n")
}
