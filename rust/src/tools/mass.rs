//! Tool that reads mass and center of gravity.

use indexmap::IndexMap;
use serde_json::Value;

use super::errors::describe_error;
use super::{Args, Context, ids, text_or};
use crate::analysis::assembly_parts::{PartSource, PlacedPart, placed_parts};
use crate::analysis::geometry::Vec3;
use crate::analysis::{METERS_TO_INCHES, count};
use crate::api::assemblies::AssemblyManager;
use crate::api::history::HistoryManager;
use crate::api::mass::MassManager;
use crate::api::partstudio::UNKNOWN_PART;
use crate::api::{Ids, by_source, gather};
use crate::error::Result;
use crate::json::{Json, truthy};
use crate::pyfmt;

pub async fn measure(context: &Context, args: &Args) -> Result<String> {
  if text_or(args, "elementType", "ASSEMBLY") == "ASSEMBLY" {
    measure_assembly(context, ids(args)?).await
  } else {
    measure_part_studio(context, ids(args)?).await
  }
}

fn has_mass(properties: &Value) -> bool {
  truthy(properties.at("hasMass")) && truthy(properties.at("mass"))
}

/// Onshape gives the mass, then the lowest and highest it could be.
fn grams(properties: &Value) -> f64 {
  let mass = properties.list("mass").first().and_then(Value::as_f64);
  mass.unwrap_or(0.0) * 1000.0
}

fn centroid(properties: &Value) -> Vec3 {
  let values = properties.list("centroid");
  std::array::from_fn(|i| values.get(i).and_then(Value::as_f64).unwrap_or(0.0))
}

fn format(grams: f64, centroid: Vec3, missing: &[String]) -> Vec<String> {
  let mut lines = Vec::new();
  if !missing.is_empty() {
    lines.push(format!(
      "INCOMPLETE: {} part(s) couldn't be counted, so the real mass is higher and the center of \
       gravity may be elsewhere. Set their materials in Onshape:",
      missing.len()
    ));
    lines.extend(missing.iter().map(|name| format!("- {name}")));
    lines.push(String::new());
  }
  let [x, y, z] = centroid.map(|meters| meters * METERS_TO_INCHES);
  let [mx, my, mz] = centroid.map(|meters| meters * 1000.0);
  lines.push(format!("Mass: {grams:.2} g"));
  lines.push(format!(
    "Center of gravity: X={x:.3}\", Y={y:.3}\", Z={z:.3}\" (X={mx:.2}, Y={my:.2}, Z={mz:.2} mm)"
  ));
  lines
}

async fn measure_part_studio(context: &Context, ids: Ids<'_>) -> Result<String> {
  let source = PartSource {
    document_id: ids.0.into(),
    state: format!("w/{}", ids.1),
    element_id: ids.2.into(),
    configuration: String::new(),
    link_document_id: String::new(),
  };
  let (masses, history) = (
    MassManager(&context.client),
    HistoryManager(&context.client),
  );
  let (parts, names) = tokio::join!(masses.get_parts(&source, &[]), history.get_part_names(ids));
  let (parts, names) = (parts?, names?);
  if names.is_empty() {
    return Ok("There are no parts in this Part Studio.".into());
  }
  let (mut known, mut missing) = (Vec::new(), Vec::new());
  for (id, name) in &names {
    let properties = parts.at(id);
    if has_mass(properties) {
      known.push((name, grams(properties), centroid(properties)));
    } else {
      missing.push(format!("{name} (no material)"));
    }
  }
  if known.is_empty() {
    return Ok(
      "No part has a material, so there is no mass to report. Set materials in Onshape.".into(),
    );
  }
  let total: f64 = known.iter().map(|(_, grams, _)| grams).sum();
  let centroid = [0, 1, 2].map(|axis| {
    let moments = known.iter().map(|(_, grams, center)| grams * center[axis]);
    moments.sum::<f64>() / total
  });
  let mut lines = format(total, centroid, &missing);
  lines.push("\nBy part:".into());
  let by_part = known.iter();
  lines.extend(by_part.map(|(name, grams, _)| format!("- {name}: {grams:.2} g")));
  Ok(lines.join("\n"))
}

async fn measure_assembly(context: &Context, ids: Ids<'_>) -> Result<String> {
  let (masses, assemblies) = (
    MassManager(&context.client),
    AssemblyManager(&context.client),
  );
  let (total, definition) = tokio::join!(
    masses.get_assembly(ids),
    assemblies.get_assembly_definition(ids, &[], None)
  );
  let (total, definition) = (total?, definition?);
  let mut missing = Vec::new();
  let unnamed = total.at("massMissingCount");
  if truthy(unnamed) || !has_mass(&total) {
    missing = without_mass(&masses, ids, &placed_parts(&definition, true)).await;
    if missing.is_empty() {
      let count = if truthy(unnamed) {
        pyfmt::str(unnamed)
      } else {
        "some".into()
      };
      missing.push(format!("{count} part(s) that Onshape doesn't name"));
    }
  }
  if !has_mass(&total) {
    let missing: Vec<String> = missing.iter().map(|name| format!("\n- {name}")).collect();
    return Ok(format!(
      "No part has a material, so there is no mass to report. Without mass:{}",
      missing.concat()
    ));
  }
  Ok(format(grams(&total), centroid(&total), &missing).join("\n"))
}

/// Name the parts whose mass isn't in an assembly's total, and why.
async fn without_mass(masses: &MassManager<'_>, ids: Ids<'_>, parts: &[PlacedPart]) -> Vec<String> {
  let (needed, unknown) = by_source(ids.0, ids.1, &parts.iter().collect::<Vec<_>>());
  let needed: Vec<(PartSource, IndexMap<&str, Vec<&str>>)> = needed
    .into_iter()
    .map(|(source, members)| {
      let mut names: IndexMap<&str, Vec<&str>> = IndexMap::new();
      for part in members {
        names.entry(part.part_id()).or_default().push(&part.name);
      }
      (source, names)
    })
    .collect();
  let requests = needed.iter().map(|(source, names)| async {
    let part_ids: Vec<&str> = names.keys().copied().collect();
    masses.get_parts(source, &part_ids).await
  });
  let mut missing = Vec::new();
  for ((_, parts), result) in needed.iter().zip(gather(requests.collect()).await) {
    for (id, names) in parts {
      let reason = match &result {
        Err(error) => format!("couldn't be checked: {}", describe_error(error)),
        Ok(found) if has_mass(found.at(id)) => continue,
        Ok(_) => "no material".into(),
      };
      missing.extend(names.iter().map(|name| format!("{name} ({reason})")));
    }
  }
  let mut missing: Vec<String> = count(missing).into_keys().collect();
  let unknown = unknown.iter();
  missing.extend(unknown.map(|part| format!("{} ({UNKNOWN_PART})", part.name)));
  missing
}
