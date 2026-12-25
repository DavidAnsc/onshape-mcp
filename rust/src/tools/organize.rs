//! Tools that outline, rename, edit and group what is already in Onshape.

use std::collections::HashMap;

use serde_json::Value;

use super::errors::{describe_error, describe_plainly, is_rate_limited};
use super::reasons::{assembly_reasons, is_problem, part_studio_reason};
use super::{Args, Context, ids, text_or, texts};
use crate::analysis::explain::summarize_created;
use crate::analysis::folders::{Kind, Node};
use crate::analysis::outline::{format_assembly_outline, format_feature_outline};
use crate::analysis::unique;
use crate::api::Ids;
use crate::api::assemblies::AssemblyManager;
use crate::api::history::HistoryManager;
use crate::api::organize::{
  ElementType, OrganizeManager, change_group_members, feature_status, find_feature, group_members,
  set_parameters,
};
use crate::browser::Named;
use crate::error::{Error, Result};
use crate::json::Json;

pub async fn run(context: &Context, name: &str, args: &Args) -> Result<String> {
  match name {
    "rename_item" => rename_item(context, args).await,
    "get_feature_outline" => outline_features(context, args).await,
    "get_assembly_outline" => outline_assembly(context, args).await,
    "rename_features" => rename_features(context, args).await,
    "edit_feature" => edit_feature(context, args).await,
    "create_group" => create_group(context, args).await,
    _ => update_group(context, args).await,
  }
}

async fn outline_features(context: &Context, args: &Args) -> Result<String> {
  let ids = ids(args)?;
  if !context.client.api_enabled() {
    return browser_outline(context, ids, "partstudio").await;
  }
  let organize = OrganizeManager(&context.client);
  let feature_list = organize.get_features(ids, ElementType::PartStudio).await?;
  match what_features_made(context, ids, &feature_list).await {
    Ok(made) => Ok(format_feature_outline(&feature_list, &made)),
    Err(error) => Ok(format!(
      "{}\n\nCouldn't read what each feature made: {}",
      format_feature_outline(&feature_list, &HashMap::new()),
      describe_plainly(&error)
    )),
  }
}

pub async fn browser_outline(context: &Context, ids: Ids<'_>, icon: &str) -> Result<String> {
  let job = context.browser.open_tree(ids).await?;
  let tree = job
    .read_element_tree(ids, icon)
    .await
    .map_err(|error| job.explain(error))?;
  let (title, coverage) = if icon == "partstudio" {
    (
      "Part Studio feature tree (browser)",
      "API access is needed for feature parameters, references, and created geometry.",
    )
  } else {
    (
      "Assembly tree (browser)",
      "This view lists the visible instance and mate tree. API access adds mate endpoints, hardware details, and group membership.",
    )
  };
  let mut lines = vec![title.into(), coverage.into()];
  if tree.0.is_empty() {
    lines.push("No tree entries found.".into());
  }
  for node in &tree.0 {
    outline_node(node, 0, &mut lines);
  }
  Ok(lines.join("\n"))
}

fn outline_node(node: &Node, depth: usize, lines: &mut Vec<String>) {
  let indent = "  ".repeat(depth);
  let states: Vec<_> = [(node.suppressed, "suppressed"), (node.broken, "error")]
    .into_iter()
    .filter_map(|(shown, label)| shown.then_some(label))
    .collect();
  let status = if states.is_empty() {
    String::new()
  } else {
    format!(" [{}]", states.join(", "))
  };
  if let Some(members) = &node.members {
    lines.push(format!(
      "{indent}- Folder {} ID: {}{status}",
      node.name, node.id
    ));
    for member in members {
      outline_node(member, depth + 1, lines);
    }
  } else {
    let kind = match node.kind {
      Kind::Feature => "",
      Kind::Instance => "Instance ",
      Kind::Mate => "Mate ",
    };
    let detail = if node.detail.is_empty() {
      String::new()
    } else {
      format!(" ({})", node.detail)
    };
    lines.push(format!(
      "{indent}- {kind}{}{detail} ID: {}{status}",
      node.name, node.id
    ));
  }
}

/// The IDs of all features in a list.
pub fn feature_ids(feature_list: &Value) -> Result<Vec<&str>> {
  let features = feature_list.list("features").iter();
  features
    .map(|feature| feature.need_text("featureId"))
    .collect()
}

async fn what_features_made(
  context: &Context,
  ids: Ids<'_>,
  feature_list: &Value,
) -> Result<HashMap<String, String>> {
  let history = HistoryManager(&context.client);
  let feature_ids = feature_ids(feature_list)?;
  let (measured, names) = tokio::join!(
    history.measure(ids, &feature_ids, -1),
    history.get_part_names(ids)
  );
  let (measured, names) = (measured?, names?);
  let created = measured.at("created").as_object().into_iter().flatten();
  Ok(
    created
      .map(|(id, faces)| {
        let faces = faces.as_array().map_or(&[][..], Vec::as_slice);
        (id.clone(), summarize_created(faces, &names))
      })
      .collect(),
  )
}

async fn outline_assembly(context: &Context, args: &Args) -> Result<String> {
  let ids = ids(args)?;
  if !context.client.api_enabled() {
    return browser_outline(context, ids, "assembly").await;
  }
  let params = [("includeMateFeatures", "true".to_string())];
  let definition = AssemblyManager(&context.client)
    .get_assembly_definition(ids, &params, None)
    .await?;
  let organize = OrganizeManager(&context.client);
  let feature_list = organize.get_features(ids, ElementType::Assembly).await?;
  Ok(format_assembly_outline(&definition, &feature_list))
}

fn element_type(args: &Args) -> ElementType {
  ElementType::parse(text_or(args, "elementType", "PARTSTUDIO"))
}

async fn rename_features(context: &Context, args: &Args) -> Result<String> {
  let ids = ids(args)?;
  let element_type = element_type(args);
  let organize = OrganizeManager(&context.client);
  let in_browser = !context.client.api_enabled();
  let icon = match element_type {
    ElementType::Assembly => "assembly",
    ElementType::PartStudio => "partstudio",
  };
  let mut feature_list = if in_browser {
    let job = context.browser.open_tree(ids).await?;
    let tree = job.read_element_tree(ids, icon).await;
    tree.map_err(|error| job.explain(error))?.feature_list()
  } else {
    organize.get_features(ids, element_type).await?
  };
  let renames = args.list("renames");
  let mut lines = Vec::new();
  let mut renamed = 0;
  for (index, item) in renames.iter().enumerate() {
    let (id, new_name) = (item.need_text("featureId")?, item.need_text("name")?);
    let mut old_name = id.to_string();
    let result = async {
      let feature = find_feature(&mut feature_list, id)?;
      old_name = feature.shown("name", "None");
      if feature.at("featureType") == "assignVariable" {
        return Err(Error::value(
          "left alone, because Onshape generates a variable's name",
        ));
      }
      if in_browser {
        let row = Named::Row(id);
        context.browser.rename(ids, icon, row, new_name).await?;
        return Ok("OK".into());
      }
      feature["name"] = new_name.into();
      let feature = feature.clone();
      organize
        .update_feature(ids, element_type, &feature, &feature_list)
        .await
    };
    match result.await {
      Ok(status) => {
        renamed += 1;
        lines.push(format!("- {old_name} -> {new_name} ({status})"));
      }
      Err(error) if is_rate_limited(&error) => {
        let left = renames.len() - index;
        let problem = describe_error(&error);
        lines.push(format!("- STOPPED at {old_name}, {left} left: {problem}"));
        break;
      }
      Err(error) => {
        let problem = describe_plainly(&error);
        lines.push(format!("- FAILED {old_name}: {problem}"));
      }
    }
  }
  let summary = format!("Renamed {renamed} of {} features:", renames.len());
  lines.insert(0, summary);
  Ok(lines.join("\n"))
}

async fn edit_feature(context: &Context, args: &Args) -> Result<String> {
  let ids = ids(args)?;
  let element_type = element_type(args);
  let organize = OrganizeManager(&context.client);
  let mut feature_list = organize.get_features(ids, element_type).await?;
  let id = args.need_text("featureId")?;
  let feature = find_feature(&mut feature_list, id)?;
  let empty = Args::new();
  let changes = args.at("parameters").as_object().unwrap_or(&empty);
  let changes = set_parameters(feature, changes)?;
  let feature = feature.clone();
  let status = organize
    .update_feature(ids, element_type, &feature, &feature_list)
    .await?;
  let name = feature.shown("name", "None");
  let mut lines = vec![format!("Edited '{name}' (state: {status}):")];
  lines.extend(changes);
  if is_problem(&status) {
    lines.push(match element_type {
      ElementType::Assembly => assembly_reasons(context, ids, &[id], &[])
        .await
        .remove(id)
        .unwrap_or_default(),
      ElementType::PartStudio => part_studio_reason(context, ids, &feature, &feature_list).await,
    });
  }
  Ok(lines.join("\n"))
}

/// Why a group has a problem, on a line of its own, or nothing if it doesn't have one.
async fn group_reason(
  context: &Context,
  ids: Ids<'_>,
  status: &str,
  group_id: &str,
  instance_ids: &[String],
) -> String {
  if !is_problem(status) {
    return String::new();
  }
  let reasons = assembly_reasons(context, ids, &[group_id], instance_ids).await;
  format!("\n{}", reasons[group_id])
}

async fn create_group(context: &Context, args: &Args) -> Result<String> {
  let ids = ids(args)?;
  let name = args.need_text("name")?;
  let instance_ids = unique(&texts(args, "instanceIds"));
  if !context.client.api_enabled() {
    let job = context.browser.open_tree(ids).await?;
    job.read_element_tree(ids, "assembly").await?;
    let group = job.create_group(name, &instance_ids).await;
    let group = group.map_err(|error| job.explain(error))?;
    let state = browser_state(group.broken);
    return Ok(format!(
      "Created group '{name}' with {} instances (state: {state}). Group ID: {}",
      instance_ids.len(),
      group.id
    ));
  }
  let organize = OrganizeManager(&context.client);
  let result = organize.create_group(ids, name, &instance_ids).await?;
  let id = result.at("feature").shown("featureId", "unknown");
  let status = feature_status(&result, "UNKNOWN");
  let reason = group_reason(context, ids, &status, &id, &instance_ids).await;
  Ok(format!(
    "Created group '{name}' with {} instances (state: {status}). Group ID: {id}{reason}",
    instance_ids.len()
  ))
}

fn browser_state(broken: bool) -> &'static str {
  if broken { "ERROR" } else { "OK" }
}

async fn update_group_in_browser(context: &Context, args: &Args) -> Result<String> {
  let ids = ids(args)?;
  let id = args.need_text("groupId")?;
  let job = context.browser.open_tree(ids).await?;
  let tree = job.read_element_tree(ids, "assembly").await?;
  let name_of = |id: &str| {
    let all = tree.all().into_iter();
    let mut found = all.filter(|(node, _)| node.id == id);
    let found = found.next().map(|(node, _)| node.name.clone());
    found.ok_or_else(|| Error::value(format!("nothing in this assembly has the ID {id}")))
  };
  let group = name_of(id)?;
  let members = job.group_members(id).await;
  let members = members.map_err(|error| job.explain(error))?;
  let (add, remove) = (unique(&texts(args, "add")), unique(&texts(args, "remove")));
  let mut wrong = Vec::new();
  for (ids, wanted, problem) in [
    (&add, false, "is already in the group"),
    (&remove, true, "isn't in the group"),
  ] {
    for id in ids {
      let name = name_of(id)?;
      if members.contains(&name) != wanted {
        wrong.push(format!("{name} {problem}"));
      }
    }
  }
  if add.is_empty() && remove.is_empty() {
    wrong.push("give add or remove".into());
  }
  if !wrong.is_empty() {
    return Err(Error::value(wrong.join("; ")));
  }
  let count = members.len() + add.len() - remove.len();
  let updated = job.update_group(id, &[add, remove].concat(), count).await;
  let updated = updated.map_err(|error| job.explain(error))?;
  Ok(format!(
    "Group '{group}' now has {count} instances (state: {})",
    browser_state(updated.broken)
  ))
}

async fn update_group(context: &Context, args: &Args) -> Result<String> {
  if !context.client.api_enabled() {
    return update_group_in_browser(context, args).await;
  }
  let ids = ids(args)?;
  let organize = OrganizeManager(&context.client);
  let mut feature_list = organize.get_features(ids, ElementType::Assembly).await?;
  let id = args.need_text("groupId")?;
  let group = find_feature(&mut feature_list, id)?;
  change_group_members(group, &texts(args, "add"), &texts(args, "remove"))?;
  let group = group.clone();
  let status = organize
    .update_feature(ids, ElementType::Assembly, &group, &feature_list)
    .await?;
  let members: Vec<String> = group_members(&group)
    .into_iter()
    .filter_map(|path| path.into_iter().next())
    .collect();
  let reason = group_reason(context, ids, &status, id, &members).await;
  Ok(format!(
    "Group '{}' now has {} instances (state: {status}){reason}",
    group.shown("name", "None"),
    members.len()
  ))
}

async fn rename_item(context: &Context, args: &Args) -> Result<String> {
  let (did, name) = (args.need_text("documentId")?, args.need_text("name")?);
  let kind = args.need_text("itemType")?;
  let needed: &[&str] = match kind {
    "DOCUMENT" => &[],
    "TAB" => &["workspaceId", "elementId"],
    _ => &["workspaceId", "elementId", "partId"],
  };
  let missing = needed.iter().filter(|key| args.text(key).is_empty());
  let missing: Vec<&str> = missing.copied().collect();
  if !missing.is_empty() {
    let missing = missing.join(", ");
    return Err(Error::value(format!("{kind} also needs {missing}")));
  }
  let organize = OrganizeManager(&context.client);
  if !context.client.api_enabled() {
    let browser = &context.browser;
    match kind {
      "DOCUMENT" => browser.rename_document(did, name).await?,
      "TAB" => browser.rename_tab(ids(args)?, name).await?,
      _ => {
        let part = Named::Part(args.text("partId"));
        browser.rename(ids(args)?, "partstudio", part, name).await?;
      }
    }
  } else if kind == "DOCUMENT" {
    organize.rename_document(did, name).await?;
  } else {
    let part_id = (kind == "PART").then(|| args.text("partId"));
    organize.rename_element(ids(args)?, name, part_id).await?;
  }
  let kind = kind.to_lowercase();
  Ok(format!("Renamed {kind} to '{name}'"))
}
