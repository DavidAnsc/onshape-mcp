//! Tools that add a sketch with one shape.

use rmcp::model::ContentBlock;
use serde_json::{Value, json};

use super::{Args, Content, Context, ids, text_or};
use crate::api::Ids;
use crate::api::partstudio::{PartStudioManager, plane_id};
use crate::builders::sketch::{arc, axis_sketch, circle, line, rectangle, sketch};
use crate::error::{Error, Result};
use crate::json::Json;

pub async fn create(context: &Context, tool: &str, args: &Args) -> Content {
  let result = add(context, tool, args).await;
  let text = result.unwrap_or_else(|error| match shape_name(tool) {
    "rectangle" => format!(
      "Error creating sketch: {error}\n\nPlease check the document/workspace/element IDs and try \
       again."
    ),
    shape => format!("Error creating sketch {shape}: {error}"),
  });
  vec![ContentBlock::text(text)]
}

fn shape_name(tool: &str) -> &str {
  tool.trim_start_matches("create_sketch_")
}

async fn add(context: &Context, tool: &str, args: &Args) -> Result<String> {
  let plane = text_or(args, "plane", "Front");
  let number = |key: &str, default: i64| args.get(key).cloned().unwrap_or(json!(default));
  let center = [number("centerX", 0), number("centerY", 0)];
  let shape = match shape_name(tool) {
    "rectangle" => rectangle(
      args.need("corner1")?,
      args.need("corner2")?,
      args.text("variableWidth"),
      args.text("variableHeight"),
    ),
    "circle" => circle(&center[0], &center[1], args.need("radius")?),
    "line" => line(args.need("startPoint")?, args.need("endPoint")?, false)?,
    _ => arc(
      &center[0],
      &center[1],
      args.need("radius")?,
      &number("startAngle", 0),
      &number("endAngle", 180),
    ),
  };
  let name = text_or(args, "name", "Sketch");
  let feature = sketch(name, plane_id(plane), shape);
  let manager = PartStudioManager(&context.client);
  let result = manager.add_feature(ids(args)?, &feature).await?;
  let id = result.at("feature").shown("featureId", "unknown");
  Ok(match shape_name(tool) {
    "rectangle" => {
      format!("Created sketch '{name}' with rectangle on {plane} plane. Feature ID: {id}")
    }
    shape => format!("Created sketch with {shape} on {plane} plane. Feature ID: {id}"),
  })
}

/// Sketch a line along an axis and return the ID of its edge, for features that turn around it.
pub async fn create_axis_edge(context: &Context, ids: Ids<'_>, axis: &str) -> Result<Value> {
  let manager = PartStudioManager(&context.client);
  let result = manager.add_feature(ids, &axis_sketch(axis)?).await?;
  let sketch_id = crate::builders::feature::created_id(&result, "None");
  let script = format!(
    "function(context is Context, queries) {{ return \
     transientQueriesToStrings(evaluateQuery(context, qCreatedBy(makeId(\"{sketch_id}\"), \
     EntityType.EDGE))); }}"
  );
  let found = manager.evaluate(ids, &script).await?;
  let edge = found
    .at("result")
    .list("value")
    .first()
    .ok_or_else(|| Error::other("RuntimeError", "axis construction line produced no edge"))?;
  Ok(edge.need("value")?.clone())
}
