//! Tools that save versions, list past states and compare two of them.

use super::{Args, Context, ids, model};
use crate::analysis::compare::compare_assemblies;
use crate::api::assemblies::AssemblyManager;
use crate::api::documents::DocumentManager;
use crate::error::{Error, Result};
use crate::json::{Json, truthy};
use crate::pyfmt;

const HISTORY_LENGTH: usize = 15;

pub async fn create_version(context: &Context, args: &Args) -> Result<String> {
  if !context.client.api_enabled() {
    let (did, wid) = (
      args.need_text("documentId")?,
      args.need_text("workspaceId")?,
    );
    let name = args.need_text("name")?;
    let browser = &context.browser;
    browser
      .create_version(did, wid, name, args.text("description"))
      .await?;
    return Ok(format!(
      "Created version '{name}'. The page doesn't show its ID. For compare_assembly, call it \
       without 'before' to get a state ID."
    ));
  }
  let version = DocumentManager(&context.client)
    .create_version(
      args.need_text("documentId")?,
      args.need_text("workspaceId")?,
      args.need_text("name")?,
      args.text("description"),
    )
    .await?;
  let mut text = format!(
    "Created version '{}'. Version ID: {}",
    version.shown("name", "None"),
    version.shown("id", "None")
  );
  if truthy(version.at("microversion")) {
    let state = pyfmt::str(version.at("microversion"));
    text.push_str(&format!("\nState ID, for compare_assembly: {state}"));
  }
  Ok(text)
}

pub async fn compare(context: &Context, args: &Args) -> Result<String> {
  let before = args.text("before");
  let after = Some(args.text("after")).filter(|id| !id.is_empty());
  if before.is_empty() {
    if after.is_some() {
      return Err(Error::value("'after' needs 'before' as well"));
    }
    if !context.client.api_enabled() {
      let model = model::export(context, ids(args)?, "assembly", true).await?;
      return Ok(format!(
        "Current state ID: {}\nPass it as 'before' after your edits to see what moved. This server \
         only remembers the last few states, until it restarts. API access adds past edits.",
        model.state
      ));
    }
    return list_states(context, args).await;
  }
  let ids = ids(args)?;
  if !context.client.api_enabled() {
    let old = model::find(context, ids, before)?;
    let new = match after {
      Some(after) => model::find(context, ids, after)?,
      None => model::export(context, ids, "assembly", true).await?,
    };
    return Ok(compare_assemblies(
      &old.definition,
      &new.definition,
      &old.features,
      &new.features,
    ));
  }
  let assemblies = AssemblyManager(&context.client);
  let params = [("includeNonSolids", "true".to_string())];
  if after == Some(before) {
    let (definition, features) = tokio::join!(
      assemblies.get_assembly_definition(ids, &params, Some(before)),
      assemblies.get_features(ids, Some(before)),
    );
    let (definition, features) = (definition?, features?);
    return Ok(compare_assemblies(
      &definition,
      &definition,
      &features,
      &features,
    ));
  }
  let (old, new, old_features, new_features) = tokio::join!(
    assemblies.get_assembly_definition(ids, &params, Some(before)),
    assemblies.get_assembly_definition(ids, &params, after),
    assemblies.get_features(ids, Some(before)),
    assemblies.get_features(ids, after),
  );
  Ok(compare_assemblies(
    &old?,
    &new?,
    &old_features?,
    &new_features?,
  ))
}

async fn list_states(context: &Context, args: &Args) -> Result<String> {
  let (did, wid) = (
    args.need_text("documentId")?,
    args.need_text("workspaceId")?,
  );
  let documents = DocumentManager(&context.client);
  let (current, history) = tokio::join!(
    documents.get_current_microversion(did, wid),
    documents.get_history(did, wid)
  );
  let (current, mut history) = (current?, history?);
  history.sort_by(|a, b| b.text("date").cmp(a.text("date")));
  let mut lines = vec![
    format!("Current state ID: {current}"),
    "Pass it as 'before' after your edits to see what moved.".into(),
    String::new(),
    format!(
      "Latest {} of {} edits to this document, newest first. Each ID is the state just after that \
       edit:",
      history.len().min(HISTORY_LENGTH),
      history.len()
    ),
  ];
  for entry in history.iter().take(HISTORY_LENGTH) {
    let description = match entry.text("description") {
      "" => "(no description)",
      text => text,
    };
    lines.push(format!(
      "- {} {description} ID: {}",
      entry.shown("date", "None"),
      entry.shown("microversionId", "None")
    ));
  }
  Ok(lines.join("\n"))
}
