//! Measures a Part Studio with the custom feature in `scripts/mcp_tools.fs`.
//!
//! While its dialog is open, the feature prints what it measured to Onshape's FeatureScript
//! notices. The dialog is always cancelled, so the document doesn't change.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use thirtyfour::Key;

use super::{Browser, Job, failed, from_driver};
use crate::api::Ids;
use crate::error::Result;

const FEATURE: &str = "MCP probe";
const SHORT: Duration = Duration::from_secs(10);
/// Long enough to measure every face of a large model.
const LONG: Duration = Duration::from_secs(120);

/// The probe goes to the rollback bar, so it would miss what is below.
const ROLLED_BACK: &str = concat!(
  include_str!("find_list.js"),
  "return (async () => {
  box.scrollTop = box.scrollHeight;
  await new Promise((resolve) => setTimeout(resolve, 200));
  const last = [...box.querySelectorAll('.os-list-item')].at(-1);
  return !last?.classList.contains('ns-rollbackbar-holder');
})()"
);

const SEARCH: &str = "document.querySelector('.command-search-trigger')?.click();
  return document.querySelector('.command-search-trigger') !== null";

const SEARCH_BOX: &str = "const box = document.querySelector('input.os-search-box-input');
  box?.focus();
  return box";

const FOUND: &str = "return [...document.querySelectorAll('.command-search-list .tool-label')]
  .find((label) => label.textContent.trim() === arguments[0])?.closest('.tool') || null";

const REQUEST: &str = "return document.querySelector(
  '#feature-dialog [data-parameter-id=request] input.os-param-text')";

const CANCEL: &str = "return document.querySelector('#feature-dialog .ns-dialog-button-cancel')";

/// Opens the notices, and returns what a request printed or why it failed.
const OUTPUT: &str = "const [id, always] = arguments;
  const open = [...document.querySelectorAll('input[placeholder=\"Filter notices\"]')]
    .some((filter) => filter.getClientRects().length);
  if (!open) {
    // Another click before it has opened would close it again.
    if (!(Date.now() - self.noticesOpened < 3000)) {
      self.noticesOpened = Date.now();
      document.querySelector('.notice-pane-toggle-button')?.click();
    }
    return null;
  }
  const text = [...document.querySelectorAll('.part-studio-console-output')]
    .map((output) => output.textContent).find((text) => text.includes(`|${id}>MCP`));
  if (text) return { text };
  const wrong = document.querySelector('#feature-dialog [data-parameter-id=request] .os-invalid-textbox');
  self.requestWrong = wrong ? self.requestWrong || Date.now() : 0;
  if (wrong && Date.now() - self.requestWrong > 2000) {
    return { problem: wrong.dataset.automationTooltipText || 'Onshape refused the request' };
  }
  // A step always prints its error, which can arrive a little later.
  const failed = document.querySelector('.os-list-item.edited.ns-list-item-error');
  return failed && !always ? { problem: 'the probe failed in this model' } : null";

/// A text that no other request has.
pub(super) fn new_id() -> String {
  let now = SystemTime::now().duration_since(UNIX_EPOCH);
  format!("{:x}", now.unwrap_or_default().as_nanos())
}

/// The JSON between the marks of a request. None if it is cut off or from another request.
fn read_output(text: &str, id: &str) -> Option<Value> {
  let (_, rest) = text.split_once(&format!("MCP<{id}|"))?;
  let (json, _) = rest.split_once(&format!("|{id}>MCP"))?;
  serde_json::from_str(json).ok()
}

impl Browser {
  /// Measure every part, and the faces that some features made. Lengths are in meters.
  ///
  /// The result is like that of `HistoryManager::measure`. `surfaces` adds each body's faces, and
  /// `edges` its edges.
  pub async fn measure(
    self: &Arc<Self>,
    ids: Ids<'_>,
    feature_ids: &[&str],
    surfaces: bool,
    edges: bool,
  ) -> Result<Value> {
    let mut job = self.open_tree(ids).await?;
    job.verify_element(ids, "partstudio").await?;
    job.measure(feature_ids, surfaces, edges).await
  }
}

impl Job<'_> {
  /// Measure the open Part Studio, see `Browser::measure`.
  pub async fn measure(
    &mut self,
    feature_ids: &[&str],
    surfaces: bool,
    edges: bool,
  ) -> Result<Value> {
    let measured = self.probe(feature_ids, surfaces, edges).await;
    let cancelled = self.cancel_custom(FEATURE).await;
    if cancelled.is_err() {
      // Without the page, the unfinished feature can't be added.
      self.close().await;
    }
    let measured = measured.map_err(|error| self.explain(error))?;
    cancelled.map_err(|error| self.explain(error))?;
    Ok(measured)
  }

  async fn probe(&self, feature_ids: &[&str], surfaces: bool, edges: bool) -> Result<Value> {
    self.insert_custom(FEATURE).await?;
    let Some(input) = self.element(REQUEST, vec![], SHORT).await? else {
      return Err(failed(format!("Onshape didn't open '{FEATURE}'")));
    };
    let id = new_id();
    let request = json!({"id": id, "features": feature_ids, "surfaces": surfaces, "edges": edges});
    // Enter would accept the dialog, and Tab only leaves the box.
    let typed = input.send_keys(request.to_string() + Key::Tab).await;
    typed.map_err(from_driver)?;
    self.answer(&id, false).await
  }

  /// Wait for what a custom feature prints for a request.
  ///
  /// `always` says that it prints something even if it fails.
  pub(super) async fn answer(&self, id: &str, always: bool) -> Result<Value> {
    let arguments = vec![json!(id), json!(always)];
    let Some(output) = self.wait(OUTPUT, arguments, LONG).await? else {
      return Err(failed("the custom feature didn't answer in time"));
    };
    if let Some(problem) = output["problem"].as_str() {
      return Err(failed(problem));
    }
    let text = output["text"].as_str().unwrap_or("");
    read_output(text, id).ok_or_else(|| failed("the custom feature's answer is incomplete"))
  }

  /// Open the dialog of a custom feature, at the end of the feature list.
  pub(super) async fn insert_custom(&self, feature: &str) -> Result<()> {
    if self.run(ROLLED_BACK, vec![]).await? == true {
      return Err(failed(
        "the rollback bar isn't at the end of the feature list, so this can't use the \
         finished model. Move it to the end first",
      ));
    }
    if self.run(SEARCH, vec![]).await? != true {
      return Err(failed(
        "this tab has no tools to insert features. This needs permission to edit the document",
      ));
    }
    let Some(search) = self.element(SEARCH_BOX, vec![], SHORT).await? else {
      return Err(failed("Onshape didn't open its tool search"));
    };
    search.send_keys(feature).await.map_err(from_driver)?;
    let Some(tool) = self.element(FOUND, vec![json!(feature)], SHORT).await? else {
      return Err(failed(format!(
        "the custom feature '{feature}' isn't in your Onshape toolbar, or its version there is too old. The server's README says \
         how to add or update it"
      )));
    };
    self.click(&tool).await
  }

  /// Close the dialog without adding the feature.
  pub(super) async fn cancel_custom(&self, feature: &str) -> Result<()> {
    if let Some(button) = self.element(CANCEL, vec![], Duration::ZERO).await? {
      self.click(&button).await?;
    } else {
      self.press(Key::Escape).await?;
    }
    let closed = "return !document.querySelector('#feature-dialog')";
    let closed = self.wait(closed, vec![], SHORT).await?;
    closed.map(drop).ok_or_else(|| {
      failed(format!(
        "the '{feature}' dialog didn't close, so the browser was stopped. Check the end of the \
         feature list for an unwanted '{feature}'"
      ))
    })
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn only_takes_a_whole_answer_to_the_same_request() {
    let answer = r#"MCP<b2|{"bodies":{"JHD":{"volume":6.38e-5}}}|b2>MCP"#;
    let text = format!(r#"MCP<a1|{{"bodies":{{}}}}|a1>MCP{answer}  Result: Regeneration complete"#);
    let read = read_output(&text, "b2").unwrap();
    assert_eq!(read["bodies"]["JHD"]["volume"], 6.38e-5);
    assert_eq!(read_output(&text, "c3"), None);
    assert_eq!(read_output(&answer[..30], "b2"), None);
    assert_eq!(read_output("MCP<b2|{\"bodies\":|b2>MCP", "b2"), None);
  }
}
