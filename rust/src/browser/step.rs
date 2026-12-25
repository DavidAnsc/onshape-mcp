//! Adds and edits modeling steps with the custom feature "MCP step" in `scripts/mcp_tools.fs`.
//!
//! Its dialog takes a map with FeatureScript expressions. The step is only accepted after its
//! preview worked, so a step that fails leaves the document as it was.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use thirtyfour::Key;

use super::probe::new_id;
use super::{Browser, Job, failed, from_driver};
use crate::api::Ids;
use crate::error::Result;
use crate::json::Json;

const FEATURE: &str = "MCP step";
const SHORT: Duration = Duration::from_secs(10);
const LONG: Duration = Duration::from_secs(60);

/// The name of a value in a request, and its expression.
pub type Field = (String, String);

const REQUEST: &str = "return document.querySelector(
  '#feature-dialog [data-parameter-id=request] input.os-param-number')";

/// Selects the request, and returns its expression. Onshape shows its value without the focus.
const SELECT_REQUEST: &str = "return (async () => {
  const [box] = arguments;
  box.focus();
  await new Promise((resolve) => setTimeout(resolve, 600));
  box.select();
  return box.value;
})()";

const FEATURE_LIST: &str = "return document.querySelector(
  '#feature-dialog [data-parameter-id=features] .os-param-query-list')";

/// The ID of the feature in the open dialog, which is the last one if it is new.
pub(super) const EDITED: &str = concat!(
  include_str!("find_list.js"),
  "return (async () => {
  box.scrollTop = box.scrollHeight;
  await new Promise((resolve) => setTimeout(resolve, 200));
  return document.querySelector('.os-list-item.edited')?.getAttribute('feature-id') || null;
})()"
);

pub(super) const ACCEPT: &str =
  "return document.querySelector('#feature-dialog .ns-dialog-button-ok')";

pub(super) const CLOSED: &str = "return !document.querySelector('#feature-dialog')";

pub(super) const STATE: &str = "const classes = arguments[0].classList;
  if (classes.contains('edited')) return null;
  return classes.contains('ns-list-item-error') ? 'error' : 'ok'";

fn write_request(id: &str, fields: &[Field]) -> String {
  let fields = fields
    .iter()
    .map(|(key, value)| format!("\"{key}\": {value}"));
  let all: Vec<String> = std::iter::once(format!("\"id\": \"{id}\""))
    .chain(fields)
    .collect();
  format!("{{{}}}", all.join(", "))
}

/// Split a request into its values, without its ID. None if it isn't one map.
fn read_request(text: &str) -> Option<Vec<Field>> {
  let inside = text.trim().strip_prefix('{')?.strip_suffix('}')?;
  let (mut depth, mut quoted, mut escaped, mut start) = (0, false, false, 0);
  let mut parts = Vec::new();
  for (at, char) in inside.char_indices() {
    match char {
      _ if escaped => escaped = false,
      '\\' if quoted => escaped = true,
      '"' => quoted = !quoted,
      _ if quoted => {}
      '{' | '[' | '(' => depth += 1,
      '}' | ']' | ')' => depth -= 1,
      ',' if depth == 0 => {
        parts.push(&inside[start..at]);
        start = at + 1;
      }
      _ => {}
    }
    if depth < 0 {
      return None;
    }
  }
  if depth != 0 || quoted {
    return None;
  }
  parts.push(&inside[start..]);
  let fields = parts.into_iter().map(|part| {
    let (key, value) = part.trim().strip_prefix('"')?.split_once("\":")?;
    Some((key.to_string(), value.trim().to_string()))
  });
  let mut fields: Vec<Field> = fields.collect::<Option<_>>()?;
  fields.retain(|(key, _)| key != "id");
  Some(fields)
}

/// What an accepted step says besides its ID.
pub struct Added {
  pub id: String,
  pub note: String,
  /// Where a mate connector is on its part: "origin" in meters, and the axes "x" and "z".
  pub frame: Value,
}

impl Browser {
  /// Add a step at the end of a Part Studio. `patterned` are the features that it repeats.
  pub async fn add_step(
    self: &Arc<Self>,
    ids: Ids<'_>,
    fields: Vec<Field>,
    patterned: &[String],
  ) -> Result<Added> {
    let mut job = self.open_tree(ids).await?;
    job.verify_element(ids, "partstudio").await?;
    let work = async {
      if !patterned.is_empty() {
        job.read().await?; // unfolds the folders
      }
      job.insert_custom(FEATURE).await?;
      job.fill(fields, patterned, None).await
    };
    let result = work.await;
    job.finish(result).await
  }

  /// Change values of a step. `change` gets the old ones.
  ///
  /// Returns what it did, and the names of other features that broke.
  pub async fn edit_step(
    self: &Arc<Self>,
    ids: Ids<'_>,
    feature_id: &str,
    change: impl FnOnce(&mut Vec<Field>) -> Result<()>,
  ) -> Result<(Added, Vec<String>)> {
    let mut job = self.open_tree(ids).await?;
    let before = job.read_element_tree(ids, "partstudio").await?;
    let all = before.all();
    let node = all.iter().find(|(node, _)| node.id == feature_id);
    let Some((node, _)) = node else {
      return Err(failed(format!("there is no feature {feature_id}")));
    };
    if node.detail != "mcpStep" {
      return Err(failed(format!(
        "'{}' isn't a feature that this server added in browser mode, so editing it needs the API",
        node.name
      )));
    }
    let added = job.edit_step(feature_id, change).await?;
    let after = job.read().await?;
    Ok((added, after.newly_broken(&before)))
  }
}

impl Job<'_> {
  /// Change values of a step in the open tab, see `Browser::edit_step`.
  pub(super) async fn edit_step(
    &mut self,
    feature_id: &str,
    change: impl FnOnce(&mut Vec<Field>) -> Result<()>,
  ) -> Result<Added> {
    let work = async {
      let row = self.row(feature_id).await?;
      self.choose(&row, "Edit…", &[]).await?;
      let mut fields = read_request(&self.select_request().await?)
        .ok_or_else(|| failed("the feature's request can't be read"))?;
      change(&mut fields)?;
      let same = read_request(&write_request("", &fields)).is_some_and(|read| read == fields);
      if !same {
        return Err(failed("one of the new values isn't a complete expression"));
      }
      self.fill(fields, &[], Some(feature_id)).await
    };
    let result = work.await;
    self.finish(result).await
  }

  /// Focus and select the request of the open dialog.
  async fn select_request(&self) -> Result<String> {
    let Some(input) = self.element(REQUEST, vec![], SHORT).await? else {
      return Err(failed(format!("Onshape didn't open '{FEATURE}'")));
    };
    let element = input.to_json().map_err(from_driver)?;
    let text = self.run(SELECT_REQUEST, vec![element]).await?;
    Ok(text.as_str().unwrap_or("").into())
  }

  /// Type a request, and return what its preview says.
  async fn preview(&self, fields: &[Field]) -> Result<Value> {
    self.select_request().await?;
    let id = new_id();
    let Some(input) = self.element(REQUEST, vec![], Duration::ZERO).await? else {
      return Err(failed("the dialog closed by itself"));
    };
    // Enter would accept the dialog, and Tab only leaves the box.
    let typed = input.send_keys(write_request(&id, fields) + Key::Tab).await;
    typed.map_err(from_driver)?;
    let answer = self.answer(&id, true).await?;
    match answer.text("problem") {
      "" => Ok(answer),
      problem => Err(failed(problem)),
    }
  }

  /// Fill in the open dialog until its preview works, and return the feature's ID and a note.
  ///
  /// `existing` is the feature if it isn't a new one.
  async fn fill(
    &self,
    mut fields: Vec<Field>,
    patterned: &[String],
    existing: Option<&str>,
  ) -> Result<Added> {
    if !patterned.is_empty() {
      let Some(list) = self.element(FEATURE_LIST, vec![], SHORT).await? else {
        return Err(failed(format!("Onshape didn't open '{FEATURE}'")));
      };
      self.click(&list).await?;
      for id in patterned {
        let row = self.row(id).await?;
        self.click(&row).await?;
      }
    }
    let mut answer = self.preview(&fields).await?;
    let picked = answer.list("features");
    if !patterned.is_empty()
      && (picked.len() != patterned.len()
        || !patterned.iter().all(|id| picked.contains(&json!(id))))
    {
      return Err(failed("the page selected other features to pattern"));
    }
    // The IDs of edges and parts only hold until the model changes.
    let references = answer.at("references").as_object().cloned();
    let references = references.filter(|references| !references.is_empty());
    if let Some(references) = references {
      for (key, value) in &mut fields {
        if let Some(reference) = references.get(key) {
          *value = reference.to_string();
        }
      }
      answer = self.preview(&fields).await?;
    }
    let id = match existing {
      Some(id) => json!(id),
      None => self.wait(EDITED, vec![], SHORT).await?.unwrap_or_default(),
    };
    let id = id
      .as_str()
      .ok_or_else(|| failed("the page doesn't show the new feature"))?;
    Ok(Added {
      id: id.into(),
      note: answer.text("note").into(),
      frame: answer.at("frame").clone(),
    })
  }

  /// Accept the dialog if everything worked, or else cancel it.
  async fn finish(&mut self, result: Result<Added>) -> Result<Added> {
    let added = match result {
      Ok(added) => added,
      Err(error) => {
        let cancelled = self.cancel_custom(FEATURE).await;
        if cancelled.is_err() {
          // Without the page, the unfinished feature can't be added.
          self.close().await;
        }
        let error = self.explain(error);
        cancelled.map_err(|error| self.explain(error))?;
        let problem = error.to_string();
        let problem = problem.trim_end_matches('.');
        return Err(failed(format!("{problem}. The model wasn't changed")));
      }
    };
    let accept = async {
      let button = self.element(ACCEPT, vec![], Duration::ZERO).await?;
      let button = button.ok_or_else(|| failed("the dialog closed by itself"))?;
      self.click(&button).await?;
      if self.wait(CLOSED, vec![], LONG).await?.is_none() {
        return Ok(None);
      }
      let row = self.row(&added.id).await?;
      let row = row.to_json().map_err(from_driver)?;
      self.wait(STATE, vec![row], SHORT).await
    };
    let problem = match accept.await {
      Ok(Some(state)) if state == "ok" => return Ok(added),
      Ok(Some(_)) => "it has an error now".into(),
      Ok(None) => "the page didn't confirm it".into(),
      Err(error) => self.explain(error).to_string(),
    };
    self.close().await;
    Err(failed(format!(
      "the step was accepted, but {problem}. Check feature {} in the feature list before trying \
       again",
      added.id
    )))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn reads_the_requests_that_it_writes() {
    let fields: Vec<Field> = [
      ("tool", "\"extrude\""),
      ("name", r#""Lid – \"top\", {a: b"#),
      ("depth", "#height / 2 + max([1 in, 2 mm])"),
      (
        "edgeIds",
        r#"[{"kind": "LINE", "at": [0, 0.5, 1]}, {"of": 4}]"#,
      ),
    ]
    .map(|(key, value)| (key.into(), value.into()))
    .to_vec();
    let mut fields = fields;
    fields[1].1.push('"');
    let text = write_request("a1", &fields);
    assert!(text.starts_with(r#"{"id": "a1", "tool": "extrude", "#));
    assert_eq!(read_request(&text), Some(fields));
  }

  #[test]
  fn refuses_incomplete_requests() {
    assert_eq!(read_request("0"), None);
    assert_eq!(read_request(r#"{"depth": (1 in}"#), None);
    assert_eq!(read_request(r#"{"depth": 1 in}, "x": {2}"#), None);
    assert_eq!(read_request(r#"{"name": "open}"#), None);
  }
}
