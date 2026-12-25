//! Tools that add or delete a Part Studio feature.

use serde_json::{Value, json};

use super::sketch::create_axis_edge;
use super::{Args, Content, Context, ids, text_or};
use crate::api::assemblies::AssemblyManager;
use crate::api::partstudio::PartStudioManager;
use crate::builders::feature::{self, created_id};
use crate::error::{Error, Result};
use crate::json::{Json, truthy};

async fn add(context: &Context, args: &Args, feature: Value) -> Result<String> {
  let manager = PartStudioManager(&context.client);
  let result = manager.add_feature(ids(args)?, &feature).await?;
  Ok(created_id(&result, "unknown"))
}

/// Extrudes and thickens say more about errors than other features.
fn report_operation(result: Result<String>, kind: &str) -> Content {
  let doing = format!("creating {kind}");
  let result = result.or_else(|error| match error {
    Error::Http { .. } => Err(error),
    Error::Key(_) => Ok(format!(
      "Error {doing}: Invalid operation type. Must be one of: NEW, ADD, REMOVE, INTERSECT."
    )),
    error if error.is_value() => Err(error),
    error => Ok(format!(
      "Error {doing}: {error}\n\nPlease check the parameters and try again."
    )),
  });
  super::report(
    result,
    &doing,
    ". Check that the sketch feature ID is valid and parameters are correct.",
  )
}

pub async fn extrude(context: &Context, args: &Args) -> Content {
  let result = async {
    let name = text_or(args, "name", "Extrude");
    let feature = feature::extrude(
      name,
      args.need_text("sketchFeatureId")?,
      args.need("depth")?,
      args.text("variableDepth"),
      text_or(args, "operationType", "NEW"),
      truthy(args.at("oppositeDirection")),
    )?;
    let id = add(context, args, feature).await?;
    Ok(format!("Created extrude '{name}'. Feature ID: {id}"))
  };
  report_operation(result.await, "extrude")
}

pub async fn thicken(context: &Context, args: &Args) -> Content {
  let result = async {
    let name = text_or(args, "name", "Thicken");
    let feature = feature::thicken(
      name,
      args.need_text("sketchFeatureId")?,
      args.need("thickness")?,
      args.text("variableThickness"),
      text_or(args, "operationType", "NEW"),
      truthy(args.at("midplane")),
      truthy(args.at("oppositeDirection")),
    );
    let id = add(context, args, feature).await?;
    Ok(format!("Created thicken '{name}'. Feature ID: {id}"))
  };
  report_operation(result.await, "thicken")
}

pub async fn fillet(context: &Context, args: &Args) -> Result<String> {
  let feature = feature::fillet(
    text_or(args, "name", "Fillet"),
    args.list("edgeIds"),
    args.need("radius")?,
    args.text("variableRadius"),
  )?;
  let id = add(context, args, feature).await?;
  Ok(format!("Created fillet. Feature ID: {id}"))
}

pub async fn chamfer(context: &Context, args: &Args) -> Result<String> {
  let feature = feature::chamfer(
    text_or(args, "name", "Chamfer"),
    args.list("edgeIds"),
    args.need("distance")?,
    args.text("variableDistance"),
    text_or(args, "chamferType", "EQUAL_OFFSETS"),
  )?;
  let id = add(context, args, feature).await?;
  Ok(format!("Created chamfer. Feature ID: {id}"))
}

pub async fn revolve(context: &Context, args: &Args) -> Result<String> {
  let edge = create_axis_edge(context, ids(args)?, text_or(args, "axis", "Y")).await?;
  let full = json!(360.0);
  let feature = feature::revolve(
    text_or(args, "name", "Revolve"),
    args.need_text("sketchFeatureId")?,
    &edge,
    args.get("angle").unwrap_or(&full),
    text_or(args, "operationType", "NEW"),
  )?;
  let id = add(context, args, feature).await?;
  Ok(format!("Created revolve. Feature ID: {id}"))
}

pub async fn linear_pattern(context: &Context, args: &Args) -> Result<String> {
  let two = json!(2);
  let feature = feature::linear_pattern(
    text_or(args, "name", "Linear pattern"),
    args.list("featureIds"),
    args.need("distance")?,
    args.get("count").unwrap_or(&two),
    text_or(args, "direction", "X"),
    truthy(args.at("reapplyFeatures")),
  )?;
  let id = add(context, args, feature).await?;
  Ok(format!("Created linear pattern. Feature ID: {id}"))
}

pub async fn circular_pattern(context: &Context, args: &Args) -> Result<String> {
  let edge = create_axis_edge(context, ids(args)?, text_or(args, "axis", "Z")).await?;
  let full = json!(360.0);
  let feature = feature::circular_pattern(
    text_or(args, "name", "Circular pattern"),
    args.list("featureIds"),
    &edge,
    args.get("angle").unwrap_or(&full),
    args.need("count")?,
    truthy(args.at("reapplyFeatures")),
  )?;
  let id = add(context, args, feature).await?;
  Ok(format!("Created circular pattern. Feature ID: {id}"))
}

pub async fn boolean(context: &Context, args: &Args) -> Result<String> {
  let kind = args.need_text("booleanType")?;
  let feature = feature::boolean(
    text_or(args, "name", "Boolean"),
    kind,
    args.list("toolBodyIds"),
    args.list("targetBodyIds"),
  )?;
  let id = add(context, args, feature).await?;
  let kind = kind.to_lowercase();
  Ok(format!("Created boolean {kind}. Feature ID: {id}"))
}

pub async fn delete(context: &Context, args: &Args) -> Result<String> {
  let id = args.need_text("featureId")?;
  let assembly = text_or(args, "elementType", "PARTSTUDIO") == "ASSEMBLY";
  if !context.client.api_enabled() {
    let icon = if assembly { "assembly" } else { "partstudio" };
    let rows = [id.to_string()];
    context.browser.delete(ids(args)?, icon, &rows).await?;
  } else if assembly {
    let manager = AssemblyManager(&context.client);
    manager.delete_feature(ids(args)?, id).await?;
  } else {
    let manager = PartStudioManager(&context.client);
    manager.delete_feature(ids(args)?, id).await?;
  }
  Ok(format!("Deleted feature {id}"))
}
