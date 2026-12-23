//! Tool that checks whether fasteners fit their holes.

use std::collections::HashMap;

use super::errors::describe_error;
use super::{Args, Context, ids};
use crate::analysis::assembly_parts::{PartPath, PlacedPart, placed_parts};
use crate::analysis::hardware::Cylinders;
use crate::analysis::hole_fit::{
  Fit, format_hole_fit, is_fastener, is_washer, main_cylinder, matching_holes, offset,
  place_cylinders, thread_size,
};
use crate::api::assemblies::AssemblyManager;
use crate::api::history::HistoryManager;
use crate::api::partstudio::UNKNOWN_PART;
use crate::api::{Ids, by_source, gather};
use crate::error::Result;
use crate::json::Json;

/// Read the holes and shafts of parts, and why the other parts couldn't be read.
pub async fn read_cylinders(
  context: &Context,
  ids: Ids<'_>,
  parts: &[PlacedPart],
) -> (Cylinders, HashMap<PartPath, String>) {
  let (needed, unknown) = by_source(ids.0, ids.1, &parts.iter().collect::<Vec<_>>());
  let mut cylinders = Cylinders::new();
  let mut problems: HashMap<PartPath, String> = unknown
    .iter()
    .map(|part| (part.path.clone(), UNKNOWN_PART.into()))
    .collect();
  let history = HistoryManager(&context.client);
  let requests = needed.keys().map(|source| history.get_cylinders(source));
  for (members, result) in needed.values().zip(gather(requests.collect()).await) {
    for part in members {
      let path = part.path.clone();
      match &result {
        Err(error) => drop(problems.insert(path, describe_error(error))),
        Ok(found) if found.get(part.part_id()).is_none() => {
          problems.insert(path, "not a solid part in its Part Studio".into());
        }
        Ok(found) => {
          let faces = found.list(part.part_id());
          cylinders.insert(path, place_cylinders(faces, &part.transform));
        }
      }
    }
  }
  (cylinders, problems)
}

pub async fn check(context: &Context, args: &Args) -> Result<String> {
  let ids = ids(args)?;
  let definition = AssemblyManager(&context.client)
    .get_assembly_definition(ids, &[], None)
    .await?;
  let parts = placed_parts(&definition, true);
  let fasteners = parts.iter().filter(|part| is_fastener(&part.instance));
  let fasteners: Vec<&PlacedPart> = fasteners.collect();
  if fasteners.is_empty() {
    return Ok("There are no screws, bolts or nuts in this assembly.".into());
  }
  let (cylinders, problems) = read_cylinders(context, ids, &parts).await;
  let mut unchecked: Vec<String> = parts
    .iter()
    .filter_map(|part| Some(format!("{}: {}", part.name, problems.get(&part.path)?)))
    .collect();
  let mut results = Vec::new();
  for fastener in fasteners {
    let Some(own) = cylinders.get(&fastener.path) else {
      continue;
    };
    let size = thread_size(&fastener.instance).filter(|_| !own.is_empty());
    let Some(size) = size else {
      let reason = if own.is_empty() {
        "it has no round faces"
      } else {
        "its size isn't in its name or settings"
      };
      unchecked.push(format!("{}: {reason}", fastener.name));
      continue;
    };
    let mut holes = Vec::new();
    for part in &parts {
      if is_fastener(&part.instance) || is_washer(&part.instance) {
        continue;
      }
      let found = cylinders.get(&part.path);
      let found = found.map(|found| matching_holes(own, found, &size));
      if let Some(&hole) = found.iter().flatten().next() {
        holes.push((part, hole, offset(hole, main_cylinder(own))));
      }
    }
    results.push(Fit {
      fastener,
      size,
      holes,
    });
  }
  Ok(format_hole_fit(&results, &unchecked))
}
