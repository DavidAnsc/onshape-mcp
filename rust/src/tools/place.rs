//! Adds, moves and mates instances through the browser.
//!
//! The page has no box for an instance's position. So a part is fastened to the assembly's origin
//! for a moment, with the offsets that put it where it should be, and stays there afterwards.

use std::collections::HashSet;

use serde_json::json;

use super::edit::Edit;
use super::errors::describe_error;
use super::model::Model;
use super::{Args, Context, ids};
use crate::analysis::assembly_parts::{matrix, placed_parts};
use crate::analysis::compare::movement;
use crate::analysis::exported::multiply;
use crate::analysis::geometry::Mat4;
use crate::analysis::interference::get_world_aabb;
use crate::analysis::positioning::{
  absolute_position, aligned_position, get_rotation_from_transform,
};
use crate::analysis::{METERS_TO_INCHES, bullets};
use crate::browser::Placement;
use crate::error::{Error, Result};
use crate::json::{Json, truthy};

/// Where an instance is, whether it is a part or a subassembly.
pub fn pose(model: &Model, id: &str) -> Result<Mat4> {
  let occurrences = model.definition.at("rootAssembly").list("occurrences");
  let mut occurrences = occurrences.iter();
  let found = occurrences.find(|item| matches!(item.list("path"), [only] if only == id));
  let found = found.and_then(|item| matrix(item.at("transform")));
  found.ok_or_else(|| {
    Error::value(format!(
      "no unsuppressed top-level instance with ID {id}, or Onshape's export doesn't have it"
    ))
  })
}

/// Move an instance of the open assembly from one place to another.
pub async fn place(edit: &Edit<'_>, id: &str, from: &Mat4, to: &Mat4) -> Result<()> {
  let inches = [3, 7, 11].map(|i| to[i] * METERS_TO_INCHES);
  let (old, new) = (
    get_rotation_from_transform(from),
    get_rotation_from_transform(to),
  );
  let origin = |axis, degrees| Placement {
    inches,
    axis,
    degrees,
  };
  let own = |degrees: f64| Placement {
    inches: [0.0; 3],
    axis: 'X',
    degrees: -degrees,
  };
  // A turn about X, then Y, then Z is one at the part, one between the connectors and one at the
  // origin. Onshape turns connectors by a quarter if that takes the part less far, so these start
  // like the part is now.
  let start = if old[1].abs() > 89.0 {
    origin('Y', old[1])
  } else {
    origin('Z', old[2])
  };
  let job = &edit.job;
  let at_origin = job.add_connector(None, start).await?;
  let at_part = job.add_connector(Some(id), own(old[0])).await?;
  let turned = json!([
    ["mateOffsetEnabled", true],
    ["rotationType", "Rotate about Y"],
    ["rotation", format!("{} deg", new[1])],
  ]);
  let connectors = [at_part.id.clone(), at_origin.id.clone()];
  let mate = job.add_mate(None, "Fastened", &connectors, 0, turned);
  let mate = mate.await?;
  let end = origin('Z', new[2]);
  if end != start {
    job.move_connector(&at_origin.id, end).await?;
  }
  if new[0] != old[0] {
    job.move_connector(&at_part.id, own(new[0])).await?;
  }
  let [part, origin] = connectors;
  job.delete(&[mate.id, part, origin]).await.map(drop)
}

pub fn is_at(now: &Mat4, wanted: &Mat4) -> bool {
  let (shift, angle) = movement(wanted, now);
  shift.iter().all(|inches| inches.abs() < 0.001) && angle < 0.01
}

/// Move one instance, and check where everything is. The text is what to say if it worked.
async fn move_and_check(edit: &mut Edit<'_>, id: &str, to: &Mat4, text: String) -> Result<String> {
  let from = pose(edit.model()?, id)?;
  let id = id.to_string();
  let result = async {
    place(edit, &id, &from, to).await?;
    let now = edit.export().await?;
    if !is_at(&pose(&now, &id)?, to) {
      return Err(Error::other(
        "StepFailed",
        "it didn't go there. It may be fixed, or held by mates",
      ));
    }
    let changes = edit.compare(&now, &HashSet::from([&id]), &HashSet::new())?;
    if !changes.broken.is_empty() {
      return Err(Error::other("StepFailed", changes.broken.join("; ")));
    }
    Ok(changes.moved)
  };
  let result: Result<Vec<String>> = result.await;
  match result {
    Ok(moved) => {
      let mut lines = vec![text];
      lines.extend(bullets("These moved with it", moved));
      Ok(lines.join("\n"))
    }
    Err(error) => {
      let problem = describe_error(&edit.job.explain(error));
      let undone = edit.undo().await.join("\n");
      Ok(format!("Instance {id} wasn't moved: {problem}\n{undone}"))
    }
  }
}

async fn open<'a>(context: &'a Context, args: &'a Args) -> Result<Edit<'a>> {
  let mut edit = Edit::open(context, ids(args)?, "assembly").await?;
  edit.record().await?;
  Ok(edit)
}

/// Move an instance to a place that is worked out from where it is, or to a fixed one.
pub async fn transform(
  context: &Context,
  args: &Args,
  by: &Mat4,
  relative: bool,
  text: String,
) -> Result<String> {
  let id = args.need_text("instanceId")?;
  let mut edit = open(context, args).await?;
  let to = if relative {
    multiply(by, &pose(edit.model()?, id)?)
  } else {
    *by
  };
  move_and_check(&mut edit, id, &to, text).await
}

pub async fn align(context: &Context, args: &Args, face: &str) -> Result<String> {
  let (source_id, target_id) = (
    args.need_text("sourceInstanceId")?,
    args.need_text("targetInstanceId")?,
  );
  let mut edit = open(context, args).await?;
  let model = edit.model()?;
  let parts = placed_parts(&model.definition, true);
  let boxes = model.geometry()?.boxes();
  let find = |id: &str, role: &str| {
    let part = parts.iter().find(|part| part.path == [id]);
    let part = part.and_then(|part| Some((part, boxes.get(&part.path)?)));
    part.ok_or_else(|| {
      Error::value(format!(
        "{role} instance '{id}' isn't a part in the assembly"
      ))
    })
  };
  let (source, source_box) = find(source_id, "Source")?;
  let (target, target_box) = find(target_id, "Target")?;
  let target_box = get_world_aabb(target_box, &target.transform);
  let position = aligned_position(source_box, &source.transform, &target_box, face)?;
  let [x, y, z] = position.map(|meters| meters * METERS_TO_INCHES);
  let text = format!(
    "Aligned '{}' to '{face}' face of '{}'.\nNew position: X={x:.3}\", Y={y:.3}\", Z={z:.3}\"",
    source.name, target.name
  );
  let to = absolute_position([x, y, z]);
  move_and_check(&mut edit, source_id, &to, text).await
}

pub async fn add_instance(context: &Context, args: &Args) -> Result<String> {
  let (did, wid, eid) = ids(args)?;
  let source = args.need_text("partStudioElementId")?;
  let part_id = args.text("partId");
  let is_assembly = truthy(args.at("isAssembly"));
  let part = if part_id.is_empty() || is_assembly {
    None
  } else {
    let names = context.browser.part_names((did, wid, source)).await?;
    let name = names
      .get(part_id)
      .ok_or_else(|| Error::value(format!("the Part Studio has no part with ID {part_id}")))?;
    Some(name.clone())
  };
  let job = context.browser.open_tree((did, wid, eid)).await?;
  job.read_element_tree((did, wid, eid), "assembly").await?;
  let added = job.insert(source, part.as_deref(), is_assembly).await;
  let added = added.map_err(|error| job.explain(error))?;
  let lines = added
    .iter()
    .map(|(name, id)| format!("Added instance '{name}' to assembly.\nInstance ID: {id}"));
  Ok(lines.collect::<Vec<_>>().join("\n"))
}
