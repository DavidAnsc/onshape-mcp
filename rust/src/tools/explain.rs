//! Tool that says what one feature does.

use std::collections::HashMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rmcp::model::ContentBlock;
use serde_json::Value;

use super::errors::{describe_error, describe_plainly};
use super::parts::read_features;
use super::reasons::is_problem;
use super::{Args, Content, Context, ids, model};
use crate::analysis::explain::{best_section, describe_change};
use crate::analysis::exported::describe_unmatched;
use crate::analysis::outline::{feature_names, referenced_features};
use crate::analysis::section::{Body, HIGHLIGHT_COLOR, Plane, render_section, view_rotation};
use crate::analysis::{METERS_TO_INCHES, Names, unique};
use crate::api::Ids;
use crate::api::history::HistoryManager;
use crate::api::organize::{ElementType, OrganizeManager};
use crate::api::section::SectionManager;
use crate::error::{Error, Result};
use crate::json::{Json, truthy};

const NO_FACES: &str = "none of this feature's faces are in the finished model";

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

/// Describe a feature by its faces in the finished model, which is all that the page can measure.
async fn explain_in_browser(context: &Context, args: &Args) -> Result<Content> {
  let ids = ids(args)?;
  let id = args.need_text("featureId")?;
  let feature_list = read_features(context, ids).await?;
  let features = feature_list.list("features");
  let index = features.iter().position(|f| f.at("featureId") == id);
  let index = index.ok_or_else(|| Error::value(format!("no feature with ID {id}")))?;
  let names = context.browser.part_names(ids).await?;
  let measured = context.browser.measure(ids, &[id], false, false).await?;
  let mut lines = describe_feature(&feature_list, index);
  let faces = describe_change(&measured, &measured, id, &names);
  if faces.is_empty() {
    lines.push("None of its faces are in the finished model.".into());
  }
  lines.extend(faces);
  lines.push(String::new());
  lines.push(
    "This only shows the faces it made that are still in the finished model. API access adds what \
     it changed, cut, moved or removed, and which features it uses."
      .into(),
  );
  let mut content = Vec::new();
  if truthy(args.at("sectionView")) {
    let faces = measured.at("created").list(id);
    let picture = async {
      let model = model::export(context, ids, "partstudio", true).await?;
      let mut bodies = model.geometry()?.with_face_ids(faces);
      let parts: Vec<&str> = faces.iter().map(|face| face.text("body")).collect();
      bodies.retain(|body| parts.contains(&body.mesh.part_id.as_str()));
      let unmatched = describe_unmatched(faces, &bodies);
      let (block, note) = draw(context, faces, bodies).await?;
      let notes: Vec<String> = [note].into_iter().chain(unmatched).collect();
      Ok((block, notes.join(" ")))
    };
    let picture: Result<_> = if faces.is_empty() {
      Err(Error::value(NO_FACES))
    } else {
      picture.await
    };
    lines.push(match picture {
      Ok((block, note)) => {
        content.push(block);
        note
      }
      Err(error) => format!("No picture: {}", describe(&error)),
    });
  }
  content.insert(0, ContentBlock::text(lines.join("\n")));
  Ok(content)
}

/// Name, type, place and problems of a feature.
fn describe_feature(feature_list: &Value, index: usize) -> Vec<String> {
  let feature = &feature_list.list("features")[index];
  let mut lines = vec![format!(
    "{} ({}), feature {}",
    feature.shown("name", "None"),
    feature.shown("featureType", "None"),
    index + 1
  )];
  let state = feature_list
    .at("featureStates")
    .at(feature.text("featureId"));
  let state = state.shown("featureStatus", "OK");
  if truthy(feature.at("suppressed")) {
    lines.push("It is suppressed, so it does nothing.".into());
  } else if is_problem(&state) {
    lines.push(format!(
      "It has the state {state}, so it may not do what it was meant to."
    ));
  }
  lines.push(String::new());
  lines
}

async fn explain_or_fail(context: &Context, args: &Args) -> Result<Content> {
  if !context.client.api_enabled() {
    return explain_in_browser(context, args).await;
  }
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

  let mut lines = describe_feature(&feature_list, index);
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
    lines.push(match draw_feature(context, ids, id).await {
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
async fn draw_feature(context: &Context, ids: Ids<'_>, id: &str) -> Result<(ContentBlock, String)> {
  let history = HistoryManager(&context.client);
  let measured = history.measure(ids, &[id], -1).await?;
  let faces = measured.at("created").list(id);
  if faces.is_empty() {
    return Err(Error::value(NO_FACES));
  }
  let parts: Vec<String> = faces.iter().map(|face| face.text("body").into()).collect();
  let bodies = SectionManager(&context.client)
    .get_part_studio_bodies(ids.0, ids.1, ids.2, &unique(&parts))
    .await?;
  draw(context, faces, bodies).await
}

/// Draw parts cut through some of their faces, which are orange.
async fn draw(
  context: &Context,
  faces: &[Value],
  mut bodies: Vec<Body>,
) -> Result<(ContentBlock, String)> {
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
