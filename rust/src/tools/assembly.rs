//! Tools for reading an assembly, and for adding and moving instances.

use std::sync::Arc;

use serde_json::Value;

use super::organize::browser_outline;
use super::reasons::{assembly_reasons, is_problem};
use super::{Args, Context, ids, model, place};
use crate::analysis::METERS_TO_INCHES;
use crate::analysis::assembly_parts::{PlacedPart, matrix, placed_parts};
use crate::analysis::face_cs::{FaceCoordinateSystem, extract_mc_coordinate_system};
use crate::analysis::geometry::{IDENTITY, Mat4};
use crate::analysis::interference::get_world_aabb;
use crate::analysis::positioning::{self, absolute_position, aligned_position};
use crate::api::assemblies::AssemblyManager;
use crate::api::partstudio::PartStudioManager;
use crate::builders::mate::{Connector, transform_matrix};
use crate::error::{Error, Result};
use crate::json::{Json, truthy};
use crate::pyfmt;

pub async fn create(context: &Context, args: &Args) -> Result<String> {
  let name = args.need_text("name")?;
  let (did, wid) = (
    args.need_text("documentId")?,
    args.need_text("workspaceId")?,
  );
  if !context.client.api_enabled() {
    let id = context
      .browser
      .create_tab(did, wid, "assembly", name)
      .await?;
    return Ok(format!("Created Assembly '{name}'\nElement ID: {id}"));
  }
  let manager = AssemblyManager(&context.client);
  let result = manager.create_assembly(did, wid, name).await?;
  Ok(format!(
    "Created Assembly '{name}'\nElement ID: {}",
    result.shown("id", "unknown")
  ))
}

pub async fn get(context: &Context, args: &Args) -> Result<String> {
  let ids = ids(args)?;
  let definition = if context.client.api_enabled() {
    let manager = AssemblyManager(&context.client);
    Arc::new(manager.get_assembly_definition(ids, &[], None).await?)
  } else {
    model::export(context, ids, "assembly", true)
      .await?
      .definition
  };
  let instances = definition.at("rootAssembly").list("instances");
  if instances.is_empty() {
    return Ok("No instances found in assembly".into());
  }
  let describe = |(index, instance): (usize, &Value)| {
    let mut text = format!(
      "**Instance {}: {}**\n  ID: {}\n  Type: {}",
      index + 1,
      instance.shown("name", "Unnamed"),
      instance.shown("id", "N/A"),
      instance.shown("type", "N/A")
    );
    for (key, label) in [
      ("partId", "Part ID"),
      ("elementId", "Element ID"),
      ("suppressed", "Suppressed"),
    ] {
      if let Some(value) = instance.get(key) {
        text.push_str(&format!("\n  {label}: {}", pyfmt::str(value)));
      }
    }
    text
  };
  let list: Vec<String> = instances.iter().enumerate().map(describe).collect();
  Ok(format!(
    "Assembly Structure:\n\nFound {} instance(s):\n\n{}",
    instances.len(),
    list.join("\n\n")
  ))
}

pub async fn add_instance(context: &Context, args: &Args) -> Result<String> {
  if !context.client.api_enabled() {
    return place::add_instance(context, args).await;
  }
  let result = AssemblyManager(&context.client)
    .add_instance(
      ids(args)?,
      args.need_text("partStudioElementId")?,
      args.at("partId").as_str().filter(|id| !id.is_empty()),
      truthy(args.at("isAssembly")),
    )
    .await?;
  Ok(format!(
    "Added instance '{}' to assembly.\nInstance ID: {}",
    result.shown("name", "unnamed"),
    result.shown("id", "unknown")
  ))
}

pub async fn transform(context: &Context, args: &Args) -> Result<String> {
  let id = args.need_text("instanceId")?;
  let numbers = |kind: &str| {
    ["X", "Y", "Z"].map(|axis| {
      let key = format!("{kind}{axis}");
      args.at(&key).as_f64().unwrap_or(0.0)
    })
  };
  let transform = transform_matrix(numbers("translate"), numbers("rotate"));
  let text = format!("Transformed instance {id}.");
  if !context.client.api_enabled() {
    return place::transform(context, args, &transform, true, text).await;
  }
  AssemblyManager(&context.client)
    .transform_occurrence(ids(args)?, id, &transform, true)
    .await?;
  Ok(text)
}

pub async fn get_positions(context: &Context, args: &Args) -> Result<String> {
  let ids = ids(args)?;
  if !context.client.api_enabled() {
    let model = model::export(context, ids, "assembly", true).await?;
    let parts = placed_parts(&model.definition, true);
    let boxes = model.geometry()?.boxes();
    let report = positioning::report(&parts, &boxes, &Default::default());
    return Ok(format!(
      "{report}\n\nMeasured on an exported mesh, so sizes of parts with other curves than \
       cylinders can be a few thousandths of an inch too small."
    ));
  }
  let params = [("includeNonSolids", "true".to_string())];
  let definition = AssemblyManager(&context.client)
    .get_assembly_definition(ids, &params, None)
    .await?;
  let parts = placed_parts(&definition, true);
  let all: Vec<&PlacedPart> = parts.iter().collect();
  let (boxes, problems) = PartStudioManager(&context.client)
    .measure_parts(ids.0, ids.1, &all)
    .await;
  Ok(positioning::report(&parts, &boxes, &problems))
}

pub async fn set_position(context: &Context, args: &Args) -> Result<String> {
  let id = args.need_text("instanceId")?;
  let mut position = [0.0; 3];
  for (value, key) in position.iter_mut().zip(["x", "y", "z"]) {
    *value = args.need(key)?.as_f64().unwrap_or(0.0);
  }
  let transform = absolute_position(position);
  let [x, y, z] = position;
  let text = format!("Set instance {id} to absolute position: X={x:.3}\", Y={y:.3}\", Z={z:.3}\"");
  if !context.client.api_enabled() {
    return place::transform(context, args, &transform, false, text).await;
  }
  AssemblyManager(&context.client)
    .transform_occurrence(ids(args)?, id, &transform, false)
    .await?;
  Ok(text)
}

pub async fn align(context: &Context, args: &Args) -> Result<String> {
  let ids = ids(args)?;
  let (source_id, target_id) = (
    args.need_text("sourceInstanceId")?,
    args.need_text("targetInstanceId")?,
  );
  let face = args.need_text("face")?.to_lowercase();
  let face = face.trim();
  if !context.client.api_enabled() {
    return place::align(context, args, face).await;
  }
  let assemblies = AssemblyManager(&context.client);
  let definition = assemblies.get_assembly_definition(ids, &[], None).await?;
  let root = definition.at("rootAssembly");
  let instances = root.list("instances");
  let find = |id: &str, role: &str| {
    let found = instances.iter().rfind(|instance| instance.text("id") == id);
    found.ok_or_else(|| Error::value(format!("{role} instance '{id}' not found in assembly")))
  };
  let source = find(source_id, "Source")?;
  let target = find(target_id, "Target")?;
  let transform_of = |id: &str| -> Mat4 {
    let mut occurrences = root.list("occurrences").iter();
    let found = occurrences.rfind(|item| matches!(item.list("path"), [only] if only == id));
    let found = found.and_then(|item| matrix(item.at("transform")));
    found.unwrap_or(IDENTITY)
  };
  let partstudios = PartStudioManager(&context.client);
  let measure = |instance: &Value| {
    let document = instance.shown("documentId", ids.0);
    let element = instance.shown("elementId", "None");
    let part = instance.shown("partId", "None");
    let partstudios = &partstudios;
    async move {
      let place = (document.as_str(), ids.1, element.as_str());
      partstudios.get_part_bounding_box(place, &part).await
    }
  };
  let source_box = measure(source).await?;
  let target_box = measure(target).await?;
  let target_box = get_world_aabb(&target_box, &transform_of(target_id));
  let position = aligned_position(&source_box, &transform_of(source_id), &target_box, face)?;
  let position = position.map(|meters| meters * METERS_TO_INCHES);
  assemblies
    .transform_occurrence(ids, source_id, &absolute_position(position), false)
    .await?;
  let [x, y, z] = position;
  Ok(format!(
    "Aligned '{}' to '{face}' face of '{}'.\nNew position: X={x:.3}\", Y={y:.3}\", Z={z:.3}\"",
    source.shown("name", source_id),
    target.shown("name", target_id)
  ))
}

pub async fn get_features(context: &Context, args: &Args) -> Result<String> {
  let ids = ids(args)?;
  if !context.client.api_enabled() {
    return browser_outline(context, ids, "assembly").await;
  }
  let result = AssemblyManager(&context.client)
    .get_features(ids, None)
    .await?;
  let features = result.list("features");
  let states = result.at("featureStates");
  if features.is_empty() {
    return Ok("No features found in assembly.".into());
  }
  let failing: Vec<&str> = features
    .iter()
    .filter(|feature| !truthy(feature.at("suppressed")))
    .map(|feature| feature.text("featureId"))
    .filter(|id| {
      let state = states.get(id);
      state.is_some_and(|state| is_problem(&state.shown("featureStatus", "OK")))
    })
    .collect();
  let reasons = if failing.is_empty() {
    Default::default()
  } else {
    assembly_reasons(context, ids, &failing, &[]).await
  };
  let describe = |(index, feature): (usize, &Value)| {
    let kind = feature.shown("typeName", &feature.shown("btType", "unknown"));
    let id = feature.shown("featureId", "N/A");
    let mut text = format!(
      "{}. **{}** ({kind})\n   ID: `{id}` | State: {}",
      index + 1,
      feature.shown("name", "Unnamed"),
      states.at(&id).shown("featureStatus", "UNKNOWN")
    );
    if kind == "mate" || feature.at("btType") == "BTMMate-64" {
      let mut parameters = feature.list("parameters").iter();
      if let Some(found) = parameters.find(|p| p.at("parameterId") == "mateType") {
        text.push_str(&format!(" | Type: {}", found.shown("value", "N/A")));
      }
    }
    if let Some(reason) = reasons.get(&id) {
      text.push_str(&format!("\n   {reason}"));
    }
    text
  };
  let list: Vec<String> = features.iter().enumerate().map(describe).collect();
  Ok(format!(
    "Assembly Features ({}):\n\n{}",
    features.len(),
    list.join("\n\n")
  ))
}

/// Ask Onshape by adding a mate connector to the face for a moment.
pub async fn get_face_coordinate_system(context: &Context, args: &Args) -> Result<String> {
  let ids = ids(args)?;
  let (instance_id, face_id) = (args.need_text("instanceId")?, args.need_text("faceId")?);
  let assemblies = AssemblyManager(&context.client);
  let connector = Connector::new("__temp_cs_query__", instance_id, face_id).build();
  let result = assemblies.add_feature(ids, &connector).await?;
  let feature_id = result.at("feature").text("featureId");
  if feature_id.is_empty() {
    let problem = "Failed to create temporary mate connector";
    return Err(Error::other("RuntimeError", problem));
  }
  let found = read_connector(&assemblies, ids, feature_id).await;
  if let Err(error) = assemblies.delete_feature(ids, feature_id).await {
    crate::log::error(&format!(
      "Failed to delete temporary MC {feature_id}: {}. You may need to manually delete \
       '__temp_cs_query__' from the assembly.",
      error.kind()
    ));
  }
  let FaceCoordinateSystem { origin, x, y, z } = found?;
  let axis = |[x, y, z]: [f64; 3]| format!("({x:.6}, {y:.6}, {z:.6})");
  Ok(format!(
    "Face `{face_id}` coordinate system on instance `{instance_id}`:\n\n  \
     Origin: ({:.4}, {:.4}, {:.4}) inches\n  Z-axis (outward normal): {}\n  X-axis: {}\n  \
     Y-axis: {}",
    origin[0],
    origin[1],
    origin[2],
    axis(z),
    axis(x),
    axis(y)
  ))
}

async fn read_connector(
  assemblies: &AssemblyManager<'_>,
  ids: crate::api::Ids<'_>,
  feature_id: &str,
) -> Result<FaceCoordinateSystem> {
  let params = [
    ("includeMateFeatures", "true".to_string()),
    ("includeMateConnectors", "true".into()),
  ];
  let definition = assemblies
    .get_assembly_definition(ids, &params, None)
    .await?;
  extract_mc_coordinate_system(&definition, feature_id).ok_or_else(|| {
    Error::other(
      "RuntimeError",
      format!(
        "Could not find resolved coordinate system for MC {feature_id}. The assembly definition \
         may not include mate feature data in the expected format."
      ),
    )
  })
}
