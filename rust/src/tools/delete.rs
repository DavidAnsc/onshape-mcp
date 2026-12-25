//! Tool that deletes Part Studio features together, and undoes it if anything breaks.

use std::collections::HashSet;

use serde_json::Value;

use super::batch::{is_unanswered, others_edited};
use super::edit::Edit;
use super::errors::describe_error;
use super::rename::{broken_features, changed_parts, newly_broken};
use super::{Args, Context, ids, texts};
use crate::analysis::outline::{feature_names, referenced_features};
use crate::analysis::{Names, unique};
use crate::api::Ids;
use crate::api::documents::DocumentManager;
use crate::api::history::HistoryManager;
use crate::api::organize::{ElementType, OrganizeManager};
use crate::api::partstudio::PartStudioManager;
use crate::error::{Error, Result};
use crate::json::{Json, truthy};

const MAX_FEATURES: usize = 40;

/// List the features to delete, last first, refusing if another feature needs one.
fn plan<'a>(feature_list: &'a Value, wanted: &[String]) -> Result<Vec<&'a Value>> {
  let features = feature_list.list("features");
  let mut names = feature_names(feature_list);
  for (id, name) in &mut names {
    if name.is_empty() {
      *name = id.clone();
    }
  }
  let unknown = wanted.iter().filter(|id| !names.contains_key(*id));
  let mut wrong: Vec<String> = unknown
    .map(|id| format!("no feature with ID {id}"))
    .collect();
  if wanted.is_empty() {
    wrong.push("give featureIds".into());
  }
  if wanted.len() > MAX_FEATURES {
    wrong.push(format!(
      "{} features is more than the limit of {MAX_FEATURES}",
      wanted.len()
    ));
  }
  let targets: Names = wanted
    .iter()
    .filter_map(|id| Some((id.clone(), names.get(id)?.clone())))
    .collect();
  for feature in features {
    let id = feature.text("featureId");
    let uses = referenced_features(feature, &targets);
    if !targets.contains_key(id) && !uses.is_empty() {
      wrong.push(format!(
        "'{}' (ID: {id}) uses {}, so delete it too or leave those",
        names.get(id).map_or(id, String::as_str),
        uses.join(", ")
      ));
    }
  }
  if !wrong.is_empty() {
    return Err(Error::value(wrong.join("; ")));
  }
  let targets: HashSet<&String> = targets.keys().collect();
  let chosen = features.iter().rev();
  let chosen = chosen.filter(|feature| {
    let id = feature.text("featureId");
    targets.iter().any(|target| *target == id)
  });
  Ok(chosen.collect())
}

/// The state after each deletion, and whether there may be one more.
#[derive(Default)]
struct Progress {
  states: Vec<String>,
  unanswered: bool,
}

/// Lines with the names and types of features.
fn describe(features: &[&Value]) -> String {
  let lines = features.iter().map(|feature| {
    let kind = feature.shown("featureType", "None");
    format!("- {} ({kind})", feature.shown("name", "None"))
  });
  lines.collect::<Vec<_>>().join("\n")
}

async fn delete_in_browser(context: &Context, args: &Args) -> Result<String> {
  let mut edit = Edit::open(context, ids(args)?, "partstudio").await?;
  let feature_list = edit.tree.feature_list();
  let targets = plan(&feature_list, &unique(&texts(args, "featureIds")))?;
  let listed = describe(&targets);
  if truthy(args.at("checkOnly")) {
    return Ok(format!(
      "Would delete {}:\n{listed}\n\nThe page doesn't say reliably what uses them. If a \
       remaining feature breaks, deleting them is undone.",
      targets.len()
    ));
  }
  edit.record().await?;
  let rows: Vec<String> = targets
    .iter()
    .map(|feature| feature.text("featureId").to_string())
    .collect();
  let result = async {
    edit.job.delete(&rows).await?;
    edit.changes().await
  };
  let failure = match result.await {
    Err(error) => format!("Failed: {}", describe_error(&edit.job.explain(error))),
    Ok(changes) if !changes.broken.is_empty() => {
      format!("What went wrong: {}", changes.broken.join("; "))
    }
    Ok(changes) => {
      let affected = if changes.moved.is_empty() {
        "No part changed.".into()
      } else {
        format!("Parts affected:\n- {}", changes.moved.join("\n- "))
      };
      return Ok(format!(
        "Deleted {}. No remaining feature broke:\n{listed}\n\n{affected}",
        targets.len()
      ));
    }
  };
  Ok(format!("{}\n\n{failure}", edit.undo().await.join("\n")))
}

pub async fn delete(context: &Context, args: &Args) -> Result<String> {
  if !context.client.api_enabled() {
    return delete_in_browser(context, args).await;
  }
  let ids = ids(args)?;
  let documents = DocumentManager(&context.client);
  let history = HistoryManager(&context.client);
  let start = documents.get_current_microversion(ids.0, ids.1).await?;
  let feature_list = OrganizeManager(&context.client)
    .get_features(ids, ElementType::PartStudio)
    .await?;
  let targets = plan(&feature_list, &unique(&texts(args, "featureIds")))?;
  let listed = describe(&targets);
  if truthy(args.at("checkOnly")) {
    return Ok(format!(
      "Would delete {}. No other feature refers to them:\n{listed}",
      targets.len()
    ));
  }
  let (before, names) = tokio::join!(history.measure(ids, &[], -1), history.get_part_names(ids));
  let (before, names) = (before?, names?);

  let mut progress = Progress::default();
  let result = delete_and_check(context, ids, &targets, &feature_list, &mut progress).await;
  let after = match result {
    Ok(after) => after,
    Err(failure) => {
      let undone = undo(&documents, ids, &start, &progress).await;
      return Ok(format!("{undone}\n\n{failure}"));
    }
  };
  let changes = changed_parts(&before, &after, &names);
  let changes = if changes.is_empty() {
    "No part changed.".into()
  } else {
    format!("Parts affected:\n- {}", changes.join("\n- "))
  };
  Ok(format!(
    "Deleted {}. No remaining feature broke:\n{listed}\n\n{changes}\n\nState ID before the \
     changes: {start}",
    targets.len()
  ))
}

/// Delete features one by one, and measure the result. The error is ready to show.
async fn delete_and_check(
  context: &Context,
  ids: Ids<'_>,
  targets: &[&Value],
  feature_list: &Value,
  progress: &mut Progress,
) -> std::result::Result<Value, String> {
  for feature in targets {
    let result = delete_one(context, ids, feature, progress).await;
    result.map_err(|error| {
      let name = feature.shown("name", "None");
      format!("Failed at '{name}': {}", describe_error(&error))
    })?;
  }
  let organize = OrganizeManager(&context.client);
  let history = HistoryManager(&context.client);
  let (after_list, after) = tokio::join!(
    organize.get_features(ids, ElementType::PartStudio),
    history.measure(ids, &[], -1)
  );
  let unchecked = |error: Error| format!("Couldn't check the result: {}", describe_error(&error));
  let after_list = after_list.map_err(unchecked)?;
  let after = after.map_err(unchecked)?;
  let names = feature_names(&after_list);
  let problems = newly_broken(
    &broken_features(feature_list),
    &broken_features(&after_list),
    |id| names.get(id).cloned(),
  );
  if !problems.is_empty() {
    return Err(format!("What went wrong: {}", problems.join("; ")));
  }
  Ok(after)
}

async fn delete_one(
  context: &Context,
  ids: Ids<'_>,
  feature: &Value,
  progress: &mut Progress,
) -> Result<()> {
  let partstudios = PartStudioManager(&context.client);
  let id = feature.need_text("featureId")?;
  let response = partstudios.delete_feature(ids, id).await;
  let response = response.inspect_err(|error| progress.unanswered = is_unanswered(error))?;
  let mut state = response.text("sourceMicroversion").to_string();
  if state.is_empty() {
    progress.unanswered = true;
    let documents = DocumentManager(&context.client);
    state = documents.get_current_microversion(ids.0, ids.1).await?;
    progress.unanswered = false;
  }
  progress.states.push(state);
  Ok(())
}

async fn undo(
  documents: &DocumentManager<'_>,
  ids: Ids<'_>,
  start: &str,
  progress: &Progress,
) -> String {
  let Progress { states, unanswered } = progress;
  if states.is_empty() && !unanswered {
    return "Nothing was changed.".into();
  }
  let by_hand = format!(
    "THE PART STUDIO IS STILL CHANGED. To undo it, restore the entry from before these deletions \
     in Onshape's version history (state ID {start})."
  );
  let restore = async {
    let edited = others_edited(documents, ids, start, states, *unanswered).await?;
    if !edited {
      documents.restore_element(ids, start).await?;
    }
    Ok(edited)
  };
  let restored: Result<bool> = restore.await;
  match restored {
    Ok(false) => "UNDONE: the deleted features are back.".into(),
    Ok(true) => format!("NOT UNDONE: the document was also edited by someone else. {by_hand}"),
    Err(error) => {
      let problem = describe_error(&error);
      format!("UNDO FAILED OR UNCONFIRMED: {problem}. {by_hand}")
    }
  }
}
