//! Tool that says what one feature does.

use std::collections::HashMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rmcp::model::ContentBlock;

use super::errors::{describe_error, describe_plainly};
use super::reasons::is_problem;
use super::{Args, Content, Context, ids};
use crate::analysis::explain::{best_section, describe_change};
use crate::analysis::outline::{feature_names, referenced_features};
use crate::analysis::section::{HIGHLIGHT_COLOR, Plane, render_section, view_rotation};
use crate::analysis::{METERS_TO_INCHES, Names, unique};
use crate::api::Ids;
use crate::api::history::HistoryManager;
use crate::api::organize::{ElementType, OrganizeManager};
use crate::api::section::SectionManager;
use crate::error::{Error, Result};
use crate::json::{Json, truthy};

/// Only mentions the request limit if Onshape said when it resets.
fn describe(error: &Error) -> String {
  match error {
    Error::Http {
      status: 429,
      retry_after: Some(wait),
      ..
    } if !wait.is_empty() && wait.bytes().all(|b| b.is_ascii_digit()) => describe_error(error),
    error => describe_plainly(error),
  }
}

pub async fn explain(context: &Context, name: &str, args: &Args) -> Content {
  let result = explain_or_fail(context, args).await;
  result.unwrap_or_else(|error| {
    let problem = describe(&error);
    vec![ContentBlock::text(format!("Error in {name}: {problem}"))]
  })
}

async fn explain_or_fail(context: &Context, args: &Args) -> Result<Content> {
  let ids = ids(args)?;
  let id = args.need_text("featureId")?;
  let history = HistoryManager(&context.client);
  let feature_list = OrganizeManager(&context.client)
    .get_features(ids, ElementType::PartStudio)
    .await?;
  let features = feature_list.list("features");
  let index = features.iter().position(|f| f.at("featureId") == id);
  let index = index.ok_or_else(|| Error::value(format!("no feature with ID {id}")))?;
  let feature = &features[index];
  let changed = [id];
  let (before, after, names) = tokio::join!(
    history.measure(ids, &[], index as i64),
    history.measure(ids, &changed, index as i64 + 1),
    history.get_part_names(ids),
  );
  let (before, after, names) = (before?, after?, names?);

  let mut lines = vec![format!(
    "{} ({}), feature {}",
    feature.shown("name", "None"),
    feature.shown("featureType", "None"),
    index + 1
  )];
  let state = feature_list.at("featureStates").at(id);
  let state = state.shown("featureStatus", "OK");
  if truthy(feature.at("suppressed")) {
    lines.push("It is suppressed, so it does nothing.".into());
  } else if is_problem(&state) {
    lines.push(format!(
      "It has the state {state}, so it may not do what it was meant to."
    ));
  }
  lines.push(String::new());
  let changes = describe_change(&before, &after, id, &names);
  if changes.is_empty() {
    lines.push("It doesn't change any part directly.".into());
  }
  lines.extend(changes);
  let uses = referenced_features(feature, &feature_names(&feature_list));
  if !uses.is_empty() {
    lines.push(format!("Uses: {}", uses.join(", ")));
  }
  let own = Names::from([(id.to_string(), feature.shown("name", ""))]);
  let used_by: Vec<String> = features[index + 1..]
    .iter()
    .filter(|later| !referenced_features(later, &own).is_empty())
    .map(|later| later.shown("name", ""))
    .collect();
  if !used_by.is_empty() {
    lines.push(format!("Referenced by: {}", used_by.join(", ")));
  }

  let mut image = None;
  if truthy(args.at("sectionView")) {
    lines.push(String::new());
    lines.push(match draw(context, ids, id).await {
      Ok((block, note)) => {
        image = Some(block);
        note
      }
      Err(error) => format!("No picture: {}", describe(&error)),
    });
  }
  let mut content = vec![ContentBlock::text(lines.join("\n"))];
  content.extend(image);
  Ok(content)
}

/// Draw the finished parts that a feature made faces on, cut through those faces.
async fn draw(context: &Context, ids: Ids<'_>, id: &str) -> Result<(ContentBlock, String)> {
  let history = HistoryManager(&context.client);
  let measured = history.measure(ids, &[id], -1).await?;
  let faces = measured.at("created").list(id);
  if faces.is_empty() {
    return Err(Error::value(
      "none of this feature's faces are in the finished model",
    ));
  }
  let parts: Vec<String> = faces.iter().map(|face| face.text("body").into()).collect();
  let mut bodies = SectionManager(&context.client)
    .get_part_studio_bodies(ids.0, ids.1, ids.2, &unique(&parts))
    .await?;
  if bodies.is_empty() {
    return Err(Error::value("there is no geometry to show"));
  }
  let colors: HashMap<&str, _> = faces
    .iter()
    .map(|face| (face.text("id"), HIGHLIGHT_COLOR))
    .collect();
  bodies.iter_mut().for_each(|body| body.color_faces(&colors));
  let (axis, position) = best_section(faces);
  let mut normal = [0.0; 3];
  normal[axis] = 1.0;
  let plane = Plane {
    point: normal.map(|value| value * position),
    normal,
  };
  let rotation = view_rotation("iso")?;
  let image = context
    .heavy(move || render_section(&bodies, &[plane], &rotation, 800, 600))
    .await??;
  Ok((
    ContentBlock::image(STANDARD.encode(image), "image/png"),
    format!(
      "Picture: the finished parts, cut at {} = {:.3} in. Faces this feature made are orange.",
      ["X", "Y", "Z"][axis],
      position * METERS_TO_INCHES
    ),
  ))
}
