//! Tool that copies a fastener into the empty holes like the one it is in.

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;
use serde_json::Value;

use super::batch::{Batch, Step, is_unanswered, step_failed};
use super::edit::Edit;
use super::errors::describe_error;
use super::hole_fit::{exported_cylinders, read_cylinders};
use super::place::{is_at, place, pose};
use super::reasons::is_problem;
use super::{Args, Context, ids};
use crate::analysis::assembly_parts::{PartPath, PlacedPart, placed_parts};
use crate::analysis::explain::middle;
use crate::analysis::folders::{Kind, Node};
use crate::analysis::geometry::{Mat4, Vec3, transform};
use crate::analysis::hardware::{
  Cylinders, Hole, SAME, Spot, find_spots, holes_around, host_name, instance_name,
};
use crate::analysis::hole_fit::{Size, is_fastener, judge, radius_key, thread_size};
use crate::analysis::{METERS_TO_INCHES, unique};
use crate::api::assemblies::AssemblyManager;
use crate::api::organize::{
  ElementType, OrganizeManager, change_group_members, feature_status, find_feature, group_members,
  is_group,
};
use crate::api::partstudio::PartStudioManager;
use crate::error::{Error, Result};
use crate::json::{Json, truthy};

const MAX_HOLES: usize = 100;
const INSERT: &str = "insert";
const LOOK: &str = "Check on a screenshot that they face the right way. If not, take them out of the \
  group with update_group, delete them with apply_assembly_changes, and use flip.";

fn describe_hole((part, hole): Hole<'_>) -> String {
  let [x, y, z] = hole.center.map(|meters| meters * METERS_TO_INCHES);
  format!(
    "- {} at X={x:.3}\", Y={y:.3}\", Z={z:.3}\" (partPath: {}, faceId: {})",
    part.name,
    part.path_text(),
    hole.face_id
  )
}

/// Say how the fastener fits the holes that it is in.
fn describe_fit(references: &[Hole<'_>], size: &Size) -> Vec<String> {
  let fits: IndexMap<u64, f64> = references
    .iter()
    .map(|(_, hole)| (radius_key(hole), hole.radius * 2000.0))
    .collect();
  fits
    .values()
    .map(|&hole| {
      let (_, reason) = judge(size, hole);
      format!("{} in a {hole:.2} mm hole: {reason}", size.name)
    })
    .collect()
}

async fn insert_in_browser(context: &Context, args: &Args) -> Result<String> {
  let mut edit = Edit::open(context, ids(args)?, "assembly").await?;
  edit.record().await?;
  let model = edit.model()?.clone();
  let parts = placed_parts(&model.definition, true);
  let (original, size) = find_original(&parts, args.need_text("copyInstanceId")?)?;
  let name = &original.name;
  let geometry = model.geometry()?;
  let cylinders = exported_cylinders(geometry);
  let references = holes_around(original, &size, &parts, &cylinders);
  if references.is_empty() {
    return Err(Error::value(format!(
      "{name} isn't in a hole, so there is no position to copy"
    )));
  }
  let boxes = geometry.boxes();
  let center = |part: &PlacedPart| {
    let found = boxes.get(&part.path)?;
    let middle = middle(found.low, found.high);
    Some((part.path.clone(), transform(&part.transform, middle)))
  };
  let centers = parts.iter().filter_map(center).collect();
  let flip = truthy(args.at("flip"));
  let (spots, unclear) = find_spots(original, &size, &parts, &cylinders, &centers, flip);
  let notes = describe_fit(&references, &size);
  let wanted = args.list("holes");
  if wanted.is_empty() {
    return Ok(list(original, &spots, &unclear, &notes));
  }
  let spots = choose(&spots, wanted)?;
  match copy_to(&edit, original, &spots).await {
    Ok(copies) => {
      let mut lines = vec![format!(
        "Inserted {} of {name}. No other part moved and nothing broke.",
        spots.len()
      )];
      for (spot, id) in spots.iter().zip(copies) {
        let hole = describe_hole((spot.part, spot.hole));
        lines.push(format!("{hole}: instance {id}"));
      }
      lines.push("Each is locked to its part with a group.\n".into());
      lines.extend(notes);
      lines.push(LOOK.into());
      lines.push(format!(
        "\nState ID before the changes, for compare_assembly: {}",
        model.state
      ));
      Ok(lines.join("\n"))
    }
    Err(error) => {
      let problem = describe_error(&edit.job.explain(error));
      let undone = edit.undo().await.join("\n");
      Ok(format!("{undone}\n\nWhat went wrong: {problem}"))
    }
  }
}

/// Put copies into holes and lock them there. Returns their instance IDs.
async fn copy_to(
  edit: &Edit<'_>,
  original: &PlacedPart,
  spots: &[Spot<'_>],
) -> Result<Vec<String>> {
  let copies = edit.job.copy(&original.path[0], spots.len()).await?;
  let pasted = edit.export().await?;
  for (spot, id) in spots.iter().zip(&copies) {
    let from = pose(&pasted, id)?;
    place(edit, id, &from, &spot.transform).await?;
  }
  let mut hosts: IndexMap<&String, Vec<String>> = IndexMap::new();
  for (spot, id) in spots.iter().zip(&copies) {
    hosts
      .entry(&spot.part.path[0])
      .or_default()
      .push(id.clone());
  }
  for (host, copies) in hosts {
    lock(edit, host, copies).await?;
  }
  let now = edit.export().await?;
  for (spot, id) in spots.iter().zip(&copies) {
    if !is_at(&pose(&now, id)?, &spot.transform) {
      return Err(step_failed(format!(
        "a copy for {} isn't in its hole",
        spot.part.name
      )));
    }
  }
  let changes = edit.compare(&now, &copies.iter().collect(), &HashSet::new())?;
  match changes.all() {
    problems if problems.is_empty() => Ok(copies),
    problems => Err(step_failed(problems.join("; "))),
  }
}

/// Group copies with the instance that they are in, using a group it is in already if any.
async fn lock(edit: &Edit<'_>, host: &str, mut copies: Vec<String>) -> Result<()> {
  let all: Vec<&Node> = edit.tree.all().into_iter().map(|(node, _)| node).collect();
  let name = all.iter().find(|node| node.id == host);
  let name = name.map_or(host, |node| node.name.as_str());
  let groups = all
    .iter()
    .filter(|node| node.kind == Kind::Mate && node.detail == "mateGroup" && !node.suppressed);
  for group in groups {
    let members = edit.job.group_members(&group.id).await?;
    if members.iter().any(|member| member == name) {
      let count = members.len() + copies.len();
      let group = edit.job.update_group(&group.id, &copies, count).await?;
      return check_group(group.broken);
    }
  }
  copies.insert(0, host.into());
  let title = format!("{name} – hardware");
  let group = edit.job.create_group(&title, &copies).await?;
  check_group(group.broken)
}

fn check_group(broken: bool) -> Result<()> {
  if broken {
    return Err(step_failed("Onshape gives the group an error"));
  }
  Ok(())
}

pub async fn insert(context: &Context, args: &Args) -> Result<String> {
  if !context.client.api_enabled() {
    return insert_in_browser(context, args).await;
  }
  let ids = ids(args)?;
  let batch = Batch::start(context, ids).await?;
  let parts = placed_parts(&batch.before.0, true);
  let (original, size) = find_original(&parts, args.need_text("copyInstanceId")?)?;
  let name = &original.name;
  let (cylinders, unread) = read_cylinders(context, ids, &parts).await;
  if cylinders.get(&original.path).is_none_or(Vec::is_empty) {
    let reason = unread.get(&original.path);
    let reason = reason.map_or("it has no round faces", String::as_str);
    return Err(Error::value(format!("{name} can't be measured: {reason}")));
  }
  let references = holes_around(original, &size, &parts, &cylinders);
  if references.is_empty() {
    return Err(Error::value(format!(
      "{name} isn't in a hole, so there is no position to copy"
    )));
  }
  let centers = read_centers(context, &batch, &parts, &cylinders, &references).await;
  let flip = truthy(args.at("flip"));
  let (spots, unclear) = find_spots(original, &size, &parts, &cylinders, &centers, flip);

  let mut notes = describe_fit(&references, &size);
  let skipped: Vec<String> = parts
    .iter()
    .filter_map(|part| Some(format!("- {}: {}", part.name, unread.get(&part.path)?)))
    .collect();
  if !skipped.is_empty() {
    notes.push("Parts that couldn't be read:".into());
    notes.extend(skipped);
  }
  let wanted = args.list("holes");
  if wanted.is_empty() {
    return Ok(list(original, &spots, &unclear, &notes));
  }
  let spots = choose(&spots, wanted)?;
  let mut insertion = Insertion {
    batch,
    original,
    spots,
  };
  Ok(insertion.fill(&notes).await)
}

fn find_original<'a>(parts: &'a [PlacedPart], id: &str) -> Result<(&'a PlacedPart, Size)> {
  let original = parts.iter().find(|part| part.path == [id]);
  let original = original.ok_or_else(|| {
    Error::value(format!(
      "no unsuppressed top-level part with instance ID {id}"
    ))
  })?;
  let name = &original.name;
  if !is_fastener(&original.instance) {
    return Err(Error::value(format!(
      "{name} isn't called a screw, bolt or nut"
    )));
  }
  let size = thread_size(&original.instance)
    .ok_or_else(|| Error::value(format!("the size of {name} isn't in its name or settings")))?;
  Ok((original, size))
}

/// Find the middle of the parts that have holes of the right size.
async fn read_centers(
  context: &Context,
  batch: &Batch<'_>,
  parts: &[PlacedPart],
  cylinders: &Cylinders,
  references: &[Hole<'_>],
) -> HashMap<PartPath, Vec3> {
  let relevant: Vec<&PlacedPart> = parts
    .iter()
    .filter(|part| {
      let holes = cylinders.get(&part.path).into_iter().flatten();
      holes.into_iter().any(|own| {
        let mut radii = references.iter().map(|(_, hole)| hole.radius);
        own.concave && radii.any(|radius| (own.radius - radius).abs() < SAME)
      })
    })
    .collect();
  let (boxes, _) = PartStudioManager(&context.client)
    .measure_parts(batch.ids.0, batch.ids.1, &relevant)
    .await;
  let center = |part: &&PlacedPart| {
    let found = boxes.get(&part.path)?;
    let middle = middle(found.low, found.high);
    Some((part.path.clone(), transform(&part.transform, middle)))
  };
  relevant.iter().filter_map(center).collect()
}

fn list(
  original: &PlacedPart,
  spots: &[Spot<'_>],
  unclear: &[Hole<'_>],
  notes: &[String],
) -> String {
  let mut lines = vec![format!(
    "{} empty hole(s) like the one {} is in:",
    spots.len(),
    original.name
  )];
  lines.extend(
    spots
      .iter()
      .map(|spot| describe_hole((spot.part, spot.hole))),
  );
  if !unclear.is_empty() {
    lines.push("\nCan't tell which way round it goes in these, so fill them by hand:".into());
    lines.extend(unclear.iter().map(|hole| describe_hole(*hole)));
  }
  lines.push(String::new());
  lines.extend(notes.iter().cloned());
  lines.push("\nNothing was changed.".into());
  lines.join("\n")
}

fn choose<'a>(spots: &[Spot<'a>], wanted: &[Value]) -> Result<Vec<Spot<'a>>> {
  let mut keys = Vec::new();
  for hole in wanted {
    keys.push((hole.need_text("partPath")?, hole.need_text("faceId")?));
  }
  let keys = unique(&keys);
  let find = |(path, face): (&str, &str)| {
    let mut spots = spots.iter();
    spots.rfind(|spot| spot.part.path_text() == path && spot.hole.face_id == face)
  };
  let wrong = keys.iter().filter(|key| find(**key).is_none());
  let wrong: Vec<String> = wrong
    .map(|(path, face)| format!("{face} in {path}"))
    .collect();
  if !wrong.is_empty() {
    return Err(Error::value(format!(
      "not an empty hole like the original's: {}. Leave out holes to list the ones that are",
      wrong.join(", ")
    )));
  }
  if keys.len() > MAX_HOLES {
    return Err(Error::value(format!(
      "{} holes is more than the limit of {MAX_HOLES}",
      keys.len()
    )));
  }
  Ok(keys.into_iter().filter_map(find).cloned().collect())
}

struct Insertion<'a> {
  batch: Batch<'a>,
  original: &'a PlacedPart,
  spots: Vec<Spot<'a>>,
}

impl Insertion<'_> {
  async fn fill(&mut self, notes: &[String]) -> String {
    let inserted = format!("{} of {}", self.spots.len(), self.original.name);
    let mut steps = vec![Step {
      description: format!("insert {inserted}"),
      target: INSERT.into(),
      ..Default::default()
    }];
    let mut hosts: IndexMap<&str, &PlacedPart> = IndexMap::new();
    for spot in &self.spots {
      hosts.entry(&spot.part.path[0]).or_insert(spot.part);
    }
    steps.extend(hosts.into_iter().map(|(host, part)| Step {
      description: format!("lock them to {}", host_name(part)),
      instance_ids: vec![host.into()],
      target: host.into(),
      ..Default::default()
    }));
    let mut current = &steps[0];
    let result = async {
      for step in &steps {
        current = step;
        self.apply(step).await?;
      }
      let mut problems = self.misplaced().await?;
      problems.extend(self.batch.problems().await?);
      Ok(problems)
    };
    let result: Result<Vec<String>> = result.await;
    match result {
      Err(error) => {
        let mut lines = self.batch.undo().await;
        let problem = describe_error(&error);
        lines.push(format!("\nFailed at: {}: {problem}", current.description));
        lines.extend(self.batch.why(current));
        lines.join("\n")
      }
      Ok(problems) if !problems.is_empty() => {
        let mut lines = self.batch.undo().await;
        lines.extend(self.batch.explain(&steps, problems).await);
        lines.join("\n")
      }
      Ok(_) => {
        let mut lines = vec![format!(
          "Inserted {inserted}. No other part moved and nothing broke."
        )];
        for (spot, id) in self.spots.iter().zip(self.copies()) {
          let hole = describe_hole((spot.part, spot.hole));
          lines.push(format!("{hole}: instance {id}"));
        }
        lines.push("Each is locked to its part with a group.\n".into());
        lines.extend(notes.iter().cloned());
        lines.push(LOOK.into());
        lines.push(format!(
          "\nState ID before the changes, for compare_assembly: {}",
          self.batch.start
        ));
        lines.join("\n")
      }
    }
  }

  /// The instance IDs of the copies, in the order of the spots.
  fn copies(&self) -> &[String] {
    let copies = self.batch.changes.get(INSERT);
    copies.map_or(&[], Vec::as_slice)
  }

  async fn apply(&mut self, step: &Step) -> Result<()> {
    let status = self.send(step).await;
    if let Err(error) = &status {
      self.batch.unanswered |= is_unanswered(error) && error.kind() != "StepFailed";
    }
    let status = status?;
    if is_problem(&status) {
      return Err(step_failed(format!("Onshape reports {status}")));
    }
    Ok(())
  }

  async fn send(&mut self, step: &Step) -> Result<String> {
    if step.target != INSERT {
      let status = self.lock(&step.target).await?;
      let state = self.batch.state_now().await?;
      self.batch.states.push(state);
      return Ok(status);
    }
    let transforms: Vec<Mat4> = self.spots.iter().map(|spot| spot.transform).collect();
    AssemblyManager(&self.batch.context.client)
      .insert_copies(self.batch.ids, &self.original.instance, &transforms)
      .await?;
    let state = self.batch.state_now().await?;
    self.batch.states.push(state);
    let copies = self.match_new().await?;
    self.batch.changes.insert(INSERT, copies);
    Ok("OK".into())
  }

  /// Where the instances are that weren't there before, by ID.
  async fn positions(&self) -> Result<IndexMap<String, Mat4>> {
    let state = self.batch.states.last().map_or("", String::as_str);
    let (definition, _) = self.batch.read(state).await?;
    let old = self.batch.before.0.at("rootAssembly").list("instances");
    let parts = placed_parts(&definition, true).into_iter();
    Ok(
      parts
        .filter(|part| {
          !old
            .iter()
            .any(|instance| instance.text("id") == part.path[0])
        })
        .map(|part| (part.path[0].clone(), part.transform))
        .collect(),
    )
  }

  /// Find which new instance is in which hole.
  async fn match_new(&self) -> Result<Vec<String>> {
    let mut new = self.positions().await?;
    let mut matched = Vec::new();
    for spot in &self.spots {
      let near = new
        .iter()
        .position(|(_, matrix)| is_at(matrix, &spot.transform));
      let near = near.and_then(|index| new.shift_remove_index(index));
      let (id, _) =
        near.ok_or_else(|| step_failed("Onshape didn't put every copy where it was asked to"))?;
      matched.push(id);
    }
    if !new.is_empty() {
      return Err(step_failed("more parts appeared than were asked for"));
    }
    Ok(matched)
  }

  /// The copies that moved when they were locked.
  async fn misplaced(&self) -> Result<Vec<String>> {
    let now = self.positions().await?;
    let copies = self.spots.iter().zip(self.copies());
    let moved = copies.filter(|(spot, id)| {
      let matrix = now.get(*id);
      !matrix.is_some_and(|matrix| is_at(matrix, &spot.transform))
    });
    let describe = |(spot, _): (&Spot<'_>, &String)| {
      format!(
        "{} copy for {}: moved out of its hole",
        self.original.name, spot.part.name
      )
    };
    Ok(moved.map(describe).collect())
  }

  /// Group the copies with the part they are in, using a group it is in already if any.
  async fn lock(&self, host: &str) -> Result<String> {
    let copies = self.spots.iter().zip(self.copies());
    let mut copies: Vec<String> = copies
      .filter(|(spot, _)| spot.part.path[0] == host)
      .map(|(_, id)| id.clone())
      .collect();
    let ids = self.batch.ids;
    let organize = OrganizeManager(&self.batch.context.client);
    let mut features = organize.get_features(ids, ElementType::Assembly).await?;
    let group = features.list("features").iter().find(|feature| {
      is_group(feature)
        && !truthy(feature.at("suppressed"))
        && group_members(feature).iter().any(|path| *path == [host])
    });
    if let Some(id) = group.map(|group| group.text("featureId").to_string()) {
      let group = find_feature(&mut features, &id)?;
      change_group_members(group, &copies, &[])?;
      let group = group.clone();
      return organize
        .update_feature(ids, ElementType::Assembly, &group, &features)
        .await;
    }
    let instances = self.batch.before.0.at("rootAssembly").list("instances");
    let name = format!("{} – hardware", instance_name(instances, host));
    copies.insert(0, host.into());
    let response = organize.create_group(ids, &name, &copies).await?;
    Ok(feature_status(&response, "OK"))
  }
}
