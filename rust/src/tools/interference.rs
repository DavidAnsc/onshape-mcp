//! Tool that finds overlapping parts, from their bounding boxes or their meshes.

use std::collections::HashMap;

use rmcp::model::ContentBlock;

use super::errors::describe_error;
use super::{Args, Content, Context, ids, model};
use crate::analysis::assembly_parts::{BoundingBox, PartPath, PlacedPart, placed_parts};
use crate::analysis::interference::{check_overlap, get_world_aabb, report};
use crate::analysis::mesh_overlap::{Problems, find_overlaps, format_overlaps};
use crate::analysis::section::Body;
use crate::api::assemblies::AssemblyManager;
use crate::api::partstudio::PartStudioManager;
use crate::api::section::SectionManager;
use crate::error::Result;
use crate::json::{Json, truthy};

pub async fn check(context: &Context, args: &Args) -> Content {
  if !truthy(args.at("exact")) {
    let result = check_boxes(context, args).await;
    return super::report(result, "checking interference", ".");
  }
  let result = check_meshes(context, args).await;
  let text = result.unwrap_or_else(|error| {
    let problem = describe_error(&error);
    format!("Error checking interference: {problem}")
  });
  vec![ContentBlock::text(text)]
}

async fn check_boxes(context: &Context, args: &Args) -> Result<String> {
  let ids = ids(args)?;
  if !context.client.api_enabled() {
    let model = model::export(context, ids, "assembly", true).await?;
    let parts = placed_parts(&model.definition, true);
    let boxes = model.geometry()?.boxes();
    return Ok(report(&parts, &boxes, &HashMap::new()));
  }
  let definition = AssemblyManager(&context.client)
    .get_assembly_definition(ids, &[], None)
    .await?;
  let parts = placed_parts(&definition, true);
  // One part can't overlap anything, so there is no need to measure it.
  let all: Vec<&PlacedPart> = parts.iter().filter(|_| parts.len() > 1).collect();
  let (boxes, problems) = PartStudioManager(&context.client)
    .measure_parts(ids.0, ids.1, &all)
    .await;
  Ok(report(&parts, &boxes, &problems))
}

/// The parts whose boxes overlap.
fn close_pairs(
  parts: &[PlacedPart],
  boxes: &HashMap<PartPath, BoundingBox>,
) -> Vec<(PlacedPart, PlacedPart)> {
  let placed: Vec<(&PlacedPart, BoundingBox)> = parts
    .iter()
    .filter_map(|part| {
      Some((
        part,
        get_world_aabb(boxes.get(&part.path)?, &part.transform),
      ))
    })
    .collect();
  let mut pairs = Vec::new();
  for (index, (first, first_box)) in placed.iter().enumerate() {
    for (second, second_box) in &placed[index + 1..] {
      if check_overlap(first_box, second_box).is_some() {
        pairs.push(((*first).clone(), (*second).clone()));
      }
    }
  }
  pairs
}

async fn check_meshes(context: &Context, args: &Args) -> Result<String> {
  let ids = ids(args)?;
  if !context.client.api_enabled() {
    let model = model::export(context, ids, "assembly", true).await?;
    let parts = placed_parts(&model.definition, true);
    let geometry = model.geometry()?;
    let pairs = close_pairs(&parts, &geometry.boxes());
    let bodies = pairs.iter().flat_map(|(a, b)| [&a.path, &b.path]);
    let bodies = bodies.map(|path| (path.clone(), geometry.bodies[path].clone()));
    let bodies: HashMap<PartPath, Body> = bodies.collect();
    let checked = pairs.len();
    let overlaps = context
      .heavy(move || find_overlaps(&pairs, &bodies))
      .await?;
    return Ok(format_overlaps(overlaps, checked));
  }
  let definition = AssemblyManager(&context.client)
    .get_assembly_definition(ids, &[], None)
    .await?;
  let parts = placed_parts(&definition, true);
  let (boxes, unmeasured) = PartStudioManager(&context.client)
    .measure_parts(ids.0, ids.1, &parts.iter().collect::<Vec<_>>())
    .await;
  let mut problems = Problems::new();
  for part in &parts {
    if let Some(problem) = unmeasured.get(&part.path) {
      problems.insert(part.name.clone(), problem.clone());
    }
  }

  // Only parts whose boxes overlap can overlap themselves, so only fetch those.
  let mut pairs = close_pairs(&parts, &boxes);
  let mut needed: Vec<PlacedPart> = Vec::new();
  for part in pairs.iter().flat_map(|(first, second)| [first, second]) {
    if !needed.iter().any(|known| known.path == part.path) {
      needed.push(part.clone());
    }
  }
  let read = SectionManager(&context.client)
    .get_placed_bodies(ids.0, &needed)
    .await;
  for part in &needed {
    if let Some(error) = read.problems.get(&part.path) {
      let problem = error
        .as_ref()
        .map_or("Onshape sent no geometry".into(), describe_error);
      problems.insert(part.name.clone(), problem);
    }
  }
  let bodies = read.bodies;
  pairs.retain(|(a, b)| bodies.contains_key(&a.path) && bodies.contains_key(&b.path));
  let checked = pairs.len();
  let mut overlaps = context
    .heavy(move || find_overlaps(&pairs, &bodies))
    .await?;
  problems.append(&mut overlaps.problems);
  overlaps.problems = problems;
  Ok(format_overlaps(overlaps, checked))
}
