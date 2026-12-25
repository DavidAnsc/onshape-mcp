//! Tool for taking a screenshot with a section applied.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rmcp::model::ContentBlock;
use serde_json::Value;

use super::{Args, Content, Context, ids, model, text_or};
use crate::analysis::assembly_parts::{PartPath, placed_parts};
use crate::analysis::section::{Body, Plane, render_section, view_rotation};
use crate::api::assemblies::AssemblyManager;
use crate::api::section::SectionManager;
use crate::api::visuals::VisualsManager;
use crate::error::{Error, Result, file_error};
use crate::json::{Json, truthy};

pub const METERS_PER_INCH: f64 = 0.0254;
const MOST_PIXELS: u64 = 2000;

/// Draw what the browser exported, because the page's own picture isn't drawn there.
async fn capture_exported(context: &Context, args: &Args, kind: &str) -> Result<Content> {
  let rotation = view_rotation(text_or(args, "view", "iso"))?;
  let icon = if kind == "assemblies" {
    "assembly"
  } else {
    "partstudio"
  };
  let hidden = args.at("showAllParts").as_bool().unwrap_or(true);
  let model = model::export(context, ids(args)?, icon, hidden).await?;
  let bodies: Vec<Body> = model.geometry()?.bodies.values().cloned().collect();
  if bodies.is_empty() {
    return Err(Error::value("There is no geometry to show"));
  }
  let size = |key: &str, default: u64| {
    let size = args.at(key).as_u64().unwrap_or(default);
    size.clamp(1, MOST_PIXELS) as usize
  };
  let (width, height) = (size("outputWidth", 800), size("outputHeight", 600));
  let image = context
    .heavy(move || render_section(&bodies, &[], &rotation, width, height))
    .await??;
  let mut content = vec![ContentBlock::image(STANDARD.encode(&image), "image/png")];
  let output = args.text("outputPath");
  if !output.is_empty() {
    save(Path::new(output), &image)?;
    content.push(ContentBlock::text(format!("Saved to {output}")));
  }
  Ok(content)
}

/// Get Onshape's own screenshot of "partstudios" or "assemblies".
pub async fn capture_plain(context: &Context, args: &Args, kind: &str) -> Content {
  if !context.client.api_enabled() {
    let result = capture_exported(context, args, kind).await;
    return result.unwrap_or_else(|error| super::report(Err(error), "capturing screenshot", "."));
  }
  let size = |key: &str, default: &str| args.shown(key, default);
  let options = [
    ("outputWidth", size("outputWidth", "800")),
    ("outputHeight", size("outputHeight", "600")),
    (
      "showAllParts",
      args
        .at("showAllParts")
        .as_bool()
        .unwrap_or(true)
        .to_string(),
    ),
  ];
  let result = async {
    let view = text_or(args, "view", "iso");
    let manager = VisualsManager(&context.client);
    let image = manager.capture(kind, ids(args)?, view, &options).await?;
    let mut content = vec![ContentBlock::image(STANDARD.encode(&image), "image/png")];
    let output = args.text("outputPath");
    if !output.is_empty() {
      save(Path::new(output), &image)?;
      content.push(ContentBlock::text(format!("Saved to {output}")));
    }
    Ok(content)
  };
  let result: Result<Content> = result.await;
  result.unwrap_or_else(|error| super::report(Err(error), "capturing screenshot", "."))
}

pub async fn capture(context: &Context, args: &Args) -> Content {
  let result = capture_or_fail(context, args).await;
  result.unwrap_or_else(|error| super::report_named("capture_section_screenshot", Err(error)))
}

async fn capture_or_fail(context: &Context, args: &Args) -> Result<Content> {
  let (did, wid, eid) = ids(args)?;
  let sections = SectionManager(&context.client);
  let element_type = text_or(args, "elementType", "PARTSTUDIO");
  let named_view = args.text("namedView");
  let plane_name = args.text("plane");
  let mut seen = HashSet::new();
  let hide: Vec<&str> = args
    .list("hide")
    .iter()
    .filter_map(Value::as_str)
    .filter(|id| seen.insert(*id))
    .collect();
  let sectioned = !named_view.is_empty() || !plane_name.is_empty();
  if (!named_view.is_empty() && !plane_name.is_empty()) || !(sectioned || !hide.is_empty()) {
    return Err(Error::value(
      "Give either plane or namedView, or hide to only leave parts out",
    ));
  }
  if !args.at("position").is_null() && !sectioned {
    return Err(Error::value("'position' needs 'plane' as well"));
  }

  // Checked before fetching geometry, which can be slow.
  let view = args.text("view");
  let mut rotation = view_rotation(if view.is_empty() { "iso" } else { view })?;
  let mut planes: Vec<Plane> = Vec::new();
  if !named_view.is_empty() {
    let saved = sections
      .get_named_view(did, eid, element_type, named_view)
      .await?;
    planes = saved.0;
    if view.is_empty() {
      rotation = saved.1;
    }
  }

  let mut missing = 0;
  let mut bodies;
  if element_type == "ASSEMBLY" {
    let show_all = args.get("showAllParts").is_none_or(truthy);
    let model = if context.client.api_enabled() {
      None
    } else {
      Some(model::export(context, (did, wid, eid), "assembly", show_all).await?)
    };
    let definition = match &model {
      Some(model) => model.definition.clone(),
      None => {
        let assemblies = AssemblyManager(&context.client);
        let ids = (did, wid, eid);
        Arc::new(assemblies.get_assembly_definition(ids, &[], None).await?)
      }
    };
    let paths: Vec<PartPath> = hide
      .iter()
      .map(|item| {
        item
          .split('>')
          .map(|part| part.trim().to_string())
          .collect()
      })
      .collect();
    let parts = placed_parts(&definition, true);
    let unknown = hide.iter().zip(&paths);
    let unknown = unknown.filter(|(_, path)| !parts.iter().any(|part| part.path.starts_with(path)));
    refuse_unknown(unknown.map(|(item, _)| *item).collect())?;
    if let Some(model) = &model {
      let shown = model.geometry()?.bodies.iter();
      let shown = shown.filter(|(own, _)| !paths.iter().any(|path| own.starts_with(path)));
      bodies = shown.map(|(_, body)| body.clone()).collect();
    } else {
      (bodies, missing) = sections
        .get_assembly_bodies(did, &definition, show_all, &paths)
        .await?;
    }
  } else {
    bodies = if context.client.api_enabled() {
      sections.get_part_studio_bodies(did, wid, eid, &[]).await?
    } else {
      let model = model::export(context, (did, wid, eid), "partstudio", true).await?;
      model.geometry()?.bodies.values().cloned().collect()
    };
    let known: HashSet<&str> = bodies
      .iter()
      .map(|body| body.mesh.part_id.as_str())
      .collect();
    refuse_unknown(
      hide
        .iter()
        .filter(|id| !known.contains(*id))
        .copied()
        .collect(),
    )?;
    bodies.retain(|body| !hide.contains(&body.mesh.part_id.as_str()));
  }
  if bodies.is_empty() {
    return Err(Error::value("There is no geometry to show"));
  }

  let mut notes = Vec::new();
  if !hide.is_empty() {
    notes.push(format!("Hidden: {}", hide.join(", ")));
  }
  if !plane_name.is_empty() {
    let (plane, note) = default_plane(plane_name, args.at("position").as_f64(), &bodies)?;
    planes = vec![plane];
    notes.push(note);
  }
  if missing > 0 {
    notes.push(format!(
      "Left out {missing} part(s) whose geometry couldn't be read."
    ));
  }

  let size = |key: &str, default: f64| args.at(key).as_f64().unwrap_or(default) as usize;
  let (width, height) = (size("outputWidth", 800.0), size("outputHeight", 600.0));
  let image = context
    .heavy(move || render_section(&bodies, &planes, &rotation, width, height))
    .await??;
  let output = args.text("outputPath");
  if !output.is_empty() {
    save(Path::new(output), &image)?;
    notes.push(format!("Saved to {output}"));
  }
  let mut content = vec![ContentBlock::image(STANDARD.encode(&image), "image/png")];
  if !notes.is_empty() {
    content.push(ContentBlock::text(notes.join("\n")));
  }
  Ok(content)
}

pub fn save(path: &Path, data: &[u8]) -> Result<()> {
  if let Some(folder) = path
    .parent()
    .filter(|folder| !folder.as_os_str().is_empty())
  {
    std::fs::create_dir_all(folder).map_err(|error| file_error(error, folder))?;
  }
  std::fs::write(path, data).map_err(|error| file_error(error, path))
}

fn refuse_unknown(mut ids: Vec<&str>) -> Result<()> {
  if ids.is_empty() {
    return Ok(());
  }
  ids.sort_unstable();
  Err(Error::value(format!(
    "Can't hide {}: no such part or instance ID",
    ids.join(", ")
  )))
}

/// A plane parallel to one of Onshape's default planes, through the middle unless told where.
pub fn default_plane(
  name: &str,
  position: Option<f64>,
  bodies: &[Body],
) -> Result<(Plane, String)> {
  let axis = match name {
    "Right" => 0,
    "Front" => 1,
    _ => 2,
  };
  let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
  for (_, triangle) in bodies.iter().flat_map(Body::triangles) {
    for corner in triangle {
      low = low.min(corner[axis]);
      high = high.max(corner[axis]);
    }
  }
  let (low, high) = (low / METERS_PER_INCH, high / METERS_PER_INCH);
  let position = position.unwrap_or((low + high) / 2.0);
  let letter = ["X", "Y", "Z"][axis];
  let span = format!("the model spans {letter} = {low:.3} to {high:.3} in");
  if !(low < position && position < high) {
    return Err(Error::value(format!(
      "{letter} = {position:.3} in doesn't cut the model: {span}"
    )));
  }
  let mut normal = [0.0; 3];
  normal[axis] = 1.0;
  let point = normal.map(|value| value * position * METERS_PER_INCH);
  Ok((
    Plane { point, normal },
    format!("Cut at {letter} = {position:.3} in; {span}."),
  ))
}
