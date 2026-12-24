//! Tool that takes a screenshot with some parts and features in color.

use std::collections::HashMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rmcp::model::ContentBlock;

use super::section::default_plane;
use super::{Args, Content, Context, ids, texts};
use crate::analysis::geometry::Vec3;
use crate::analysis::outline::feature_names;
use crate::analysis::section::{render_section, view_rotation};
use crate::analysis::unique;
use crate::api::history::HistoryManager;
use crate::api::organize::{ElementType, OrganizeManager};
use crate::api::section::SectionManager;
use crate::error::{Error, Result};
use crate::json::Json;

/// Colors that are easy to tell apart, in the order they are given out.
const PALETTE: [(&str, Vec3); 8] = [
  ("red", [0.90, 0.15, 0.15]),
  ("blue", [0.15, 0.35, 0.95]),
  ("green", [0.10, 0.70, 0.20]),
  ("yellow", [1.00, 0.85, 0.10]),
  ("purple", [0.55, 0.20, 0.80]),
  ("orange", [1.00, 0.50, 0.00]),
  ("cyan", [0.10, 0.80, 0.90]),
  ("pink", [1.00, 0.50, 0.75]),
];
pub(super) const OTHERS: Vec3 = [0.85, 0.85, 0.85];

pub async fn capture(context: &Context, name: &str, args: &Args) -> Content {
  let result = capture_or_fail(context, args).await;
  result.unwrap_or_else(|error| super::report_named(name, Err(error)))
}

async fn capture_or_fail(context: &Context, args: &Args) -> Result<Content> {
  let ids = ids(args)?;
  let items = unique(&texts(args, "itemIds"));
  if items.is_empty() || items.len() > PALETTE.len() {
    let most = PALETTE.len();
    return Err(Error::value(format!("give 1 to {most} itemIds")));
  }
  let plane = args.text("plane");
  if !args.at("position").is_null() && plane.is_empty() {
    return Err(Error::value("'position' needs 'plane' as well"));
  }
  let view = args.text("view");
  let rotation = view_rotation(if view.is_empty() { "iso" } else { view })?;
  let (organize, history) = (
    OrganizeManager(&context.client),
    HistoryManager(&context.client),
  );
  let (feature_list, parts) = tokio::join!(
    organize.get_features(ids, ElementType::PartStudio),
    history.get_part_names(ids)
  );
  let (features, parts) = (feature_names(&feature_list?), parts?);
  let chosen: Vec<&str> = items
    .iter()
    .map(String::as_str)
    .filter(|item| !parts.contains_key(*item))
    .collect();
  let unknown = chosen.iter().filter(|item| !features.contains_key(**item));
  let unknown: Vec<&str> = unknown.copied().collect();
  if !unknown.is_empty() {
    let unknown = unknown.join(", ");
    return Err(Error::value(format!(
      "no part or feature with ID {unknown}"
    )));
  }

  let colors: HashMap<&str, (&str, Vec3)> = items.iter().map(String::as_str).zip(PALETTE).collect();
  let made = if chosen.is_empty() {
    Default::default()
  } else {
    history.measure(ids, &chosen, -1).await?
  };
  let made = made.at("created");
  let mut face_colors: HashMap<&str, Vec3> = HashMap::new();
  for item in &chosen {
    let faces = made.list(item).iter();
    face_colors.extend(faces.map(|face| (face.text("id"), colors[item].1)));
  }
  let mut bodies = SectionManager(&context.client)
    .get_part_studio_bodies(ids.0, ids.1, ids.2, &[])
    .await?;
  if bodies.is_empty() {
    return Err(Error::value("there is no geometry to show"));
  }
  for body in &mut bodies {
    body.color_faces(&face_colors);
    let own = colors.get(body.mesh.part_id.as_str());
    body.color = Some(own.map_or(OTHERS, |(_, color)| *color));
  }

  let (mut legend, mut absent) = (Vec::new(), Vec::new());
  for item in &items {
    let label = match parts.get(item) {
      Some(name) => format!("part '{name}' ID: {item}"),
      None => format!("feature '{}' ID: {item}", features[item]),
    };
    let drawn = bodies.iter().any(|body| body.mesh.part_id == *item);
    if drawn || !made.list(item).is_empty() {
      legend.push(format!("- {}: {label}", colors[item.as_str()].0));
    } else {
      absent.push(format!("- {label}"));
    }
  }
  let mut lines = Vec::new();
  if !legend.is_empty() {
    lines.push("Colors, with everything else light gray:".into());
    lines.extend(legend.iter().cloned());
  }
  if !absent.is_empty() {
    lines.push("Not shown, because the finished model has no faces of theirs:".into());
    lines.extend(absent);
  }
  let mut planes = Vec::new();
  if !plane.is_empty() {
    let position = args.at("position").as_f64();
    let (plane, note) = default_plane(plane, position, &bodies)?;
    planes.push(plane);
    lines.push(note);
  }
  if !legend.is_empty() {
    let hint = "If a color is missing, it is hidden: try another view, or cut with 'plane'.";
    lines.push(hint.into());
  }
  let image = context
    .heavy(move || render_section(&bodies, &planes, &rotation, 800, 600))
    .await??;
  Ok(vec![
    ContentBlock::image(STANDARD.encode(image), "image/png"),
    ContentBlock::text(lines.join("\n")),
  ])
}
