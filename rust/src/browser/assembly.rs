//! Works on an assembly with its list and dialogs: instances, groups, mate connectors and mates.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use thirtyfour::Key;
use tokio::time::sleep;

use super::step::{ACCEPT, CLOSED, EDITED, STATE};
use super::{Browser, Job, SITE, failed, from_driver};
use crate::analysis::folders::{Kind, Tree};
use crate::api::Ids;
use crate::error::Result;

const SHORT: Duration = Duration::from_secs(10);
const LONG: Duration = Duration::from_secs(60);

const TOOL: &str = "return document.querySelector(`[command-id=${arguments[0]}]:not(.disabled)`)";

const FILL: &str = include_str!("fill_dialog.js");

/// Names the feature of the open dialog, and returns the name that it has then.
const NAME: &str = "return (async () => {
  const pause = (time) => new Promise((resolve) => setTimeout(resolve, time));
  const dialog = document.querySelector('#feature-dialog');
  dialog.querySelector('.os-dialog-button-edit-name').click();
  await pause(300);
  const box = dialog.querySelector('input.os-dialog-header-rename-textbox');
  if (!box) return null;
  box.focus();
  box.select();
  document.execCommand('insertText', false, arguments[0]);
  box.blur();
  await pause(300);
  return dialog.querySelector('.ns-dialog-title')?.innerText.trim() || null;
}).apply(null, arguments)";

const OPEN: &str = "return !!document.querySelector('#feature-dialog .os-parameter-list-item')";

/// The names of what a list in the open dialog has.
const PICKED: &str = "return [...document.querySelectorAll(
  `#feature-dialog [data-parameter-id=${arguments[0]}] .os-param-query-list-entry-text`)]
  .map((entry) => entry.innerText.trim())";

/// Makes the z axes of the two connectors point the same way, and returns true once they do.
const ALIGN: &str = "const button = document.querySelector(
    '#feature-dialog [data-parameter-id=primaryAxisAlignment] .os-param-icon-button');
  const icon = button?.getAttribute('icon');
  if (icon === 'flip-direction-opposite') return true;
  if (icon && !(Date.now() - self.alignedAt < 1500)) {
    self.alignedAt = Date.now();
    button.click();
  }
  return null";

const TURN: &str = "document.querySelector(
  '#feature-dialog [data-parameter-id=secondaryAxisAlignment] .os-param-icon-button').click()";

/// Unfolds an instance, and returns true once it is.
const UNFOLD: &str = "const expander = arguments[0].querySelector('.node-expander');
  if (expander.classList.contains('is-leaf')) return null;
  if (expander.querySelector('.expanded')) return true;
  expander.dispatchEvent(new MouseEvent('mousedown', { bubbles: true, button: 0 }));
  return null";

/// Finds the item that opens the tab of an instance.
const SOURCE: &str = "return [...document.querySelectorAll('li.context-menu-item')]
  .filter((item) => item.getClientRects().length)
  .map((item) => item.innerText.trim()).find((text) => text.startsWith('Switch to ')) || null";

const OTHER_TAB: &str = "const id = location.pathname.split('/')[6];
  return id && id !== arguments[0] && document.querySelector('.os-tab-bar-tab.active')?.dataset.id === id
    ? location.pathname : null";

const INSERT: &str = include_str!("insert_instance.js");
/// The button that keeps what was inserted. It turns on once Onshape has the new instance.
const INSERT_DONE: &str = "return document.querySelector(
  '.assembly-insert-dialog-wrapper .ns-dialog-button-ok:not(.disabled)')";
const INSERT_CANCEL: &str = "return document.querySelector(
  '.assembly-insert-dialog-wrapper .ns-dialog-button-cancel')";
const INSERT_CLOSED: &str = "return !document.querySelector('.assembly-insert-dialog-wrapper')";

/// A row that a dialog made or changed.
pub struct Row {
  pub id: String,
  pub broken: bool,
}

/// Where a mate connector goes from an origin: moved by inches, and turned about one axis.
#[derive(Clone, Copy, PartialEq)]
pub struct Placement {
  pub inches: [f64; 3],
  pub axis: char,
  pub degrees: f64,
}

impl Placement {
  fn values(&self) -> Value {
    let [x, y, z] = self.inches.map(|value| format!("{value} in"));
    json!([
      ["transform", true],
      ["translationX", x],
      ["translationY", y],
      ["translationZ", z],
      ["rotationType", format!("Rotate about {}", self.axis)],
      ["rotation", format!("{} deg", self.degrees)],
    ])
  }
}

/// The IDs of the instances or of the mates in a list.
fn rows_of(tree: &Tree, kind: Kind) -> Vec<String> {
  let all = tree.all().into_iter().map(|(node, _)| node);
  let all = all.filter(|node| node.kind == kind && node.members.is_none());
  all.map(|node| node.id.clone()).collect()
}

impl Browser {
  /// The Part Studio that an instance is from, which has to be in the same workspace.
  pub async fn source(self: &Arc<Self>, ids: Ids<'_>, instance_id: &str) -> Result<String> {
    let mut job = self.open_tree(ids).await?;
    job.verify_element(ids, "assembly").await?;
    let result = job.open_source(ids, instance_id).await;
    result.map_err(|error| job.explain(error))
  }
}

impl Job<'_> {
  async fn open_source(&mut self, (did, wid, eid): Ids<'_>, instance_id: &str) -> Result<String> {
    self.clear().await?;
    let row = self.row(instance_id).await?;
    let actions = self.driver()?.action_chain().context_click_element(&row);
    actions.perform().await.map_err(from_driver)?;
    let item = self.wait(SOURCE, vec![], SHORT).await?;
    let item = item.as_ref().and_then(Value::as_str);
    let item =
      item.ok_or_else(|| failed("the page doesn't say which tab this instance is from"))?;
    self.press(Key::Escape).await?;
    self.choose(&row, item, &[]).await?;
    let path = self.wait(OTHER_TAB, vec![json!(eid)], LONG).await?;
    let source = path.as_ref().and_then(Value::as_str);
    let source = source.and_then(|path| path.strip_prefix(&format!("/documents/{did}/w/{wid}/e/")));
    let Some(source) = source.map(String::from) else {
      self.close().await;
      return Err(failed(
        "this instance is from another document or a version, so mate connectors can't be added \
         to it",
      ));
    };
    if let Some(page) = &mut *self.page {
      page.tab = format!("{SITE}/documents/{did}/w/{wid}/e/{source}");
    }
    Ok(source)
  }

  /// Insert a whole tab or one of its parts, and return the new instances' names and IDs.
  pub async fn insert(
    &self,
    element_id: &str,
    part: Option<&str>,
    is_assembly: bool,
  ) -> Result<Vec<(String, String)>> {
    let before = self.read().await?;
    self.clear().await?;
    self.open_tool("insertPartOrAssembly").await?;
    let arguments = vec![json!(element_id), json!(part), json!(is_assembly)];
    let chosen = self.wait(INSERT, arguments, LONG).await;
    let inserted = matches!(&chosen, Ok(Some(answer)) if *answer == true);
    let button = if inserted {
      self.element(INSERT_DONE, vec![], LONG).await
    } else {
      self.element(INSERT_CANCEL, vec![], Duration::ZERO).await
    };
    let closed = async {
      match button? {
        Some(button) => self.click(&button).await?,
        None => return Ok(None),
      }
      self.wait(INSERT_CLOSED, vec![], SHORT).await
    };
    let closed: Result<Option<Value>> = closed.await;
    match chosen? {
      None => {
        return Err(failed(
          "Onshape's insert dialog doesn't show what to insert",
        ));
      }
      Some(problem) if problem != true => {
        return Err(failed(problem.as_str().unwrap_or("nothing was inserted")));
      }
      Some(_) => {}
    }
    if closed?.is_none() {
      return Err(failed(
        "Onshape's insert dialog didn't close, so the instance may not be saved",
      ));
    }
    let new = |tree: &Tree| -> Vec<(String, String)> {
      let all = tree.all().into_iter().map(|(node, _)| node);
      let all = all.filter(|node| node.kind == Kind::Instance);
      let old = before.all();
      let new = all.filter(|node| !old.iter().any(|(known, _)| known.id == node.id));
      new
        .map(|node| (node.name.clone(), node.id.clone()))
        .collect()
    };
    let tree = self.settle(|tree| !new(tree).is_empty()).await?;
    let tree = tree.map_err(|_| failed("the page doesn't show a new instance"))?;
    Ok(new(&tree))
  }

  /// Paste copies of an instance, and return their IDs. They are where Onshape puts them, and
  /// without the mate connectors that it copies too.
  pub async fn copy(&self, instance_id: &str, count: usize) -> Result<Vec<String>> {
    self.clear().await?;
    let row = self.row(instance_id).await?;
    self.click(&row).await?;
    self.shortcut("c").await?;
    let mut tree = self.read().await?;
    let mut copies = Vec::new();
    for _ in 0..count {
      // The page may still be busy with the last one.
      sleep(Duration::from_secs(1)).await;
      self.shortcut("v").await?;
      let (old, before) = (rows_of(&tree, Kind::Instance), rows_of(&tree, Kind::Mate));
      let pasted = self
        .settle(|tree| rows_of(tree, Kind::Instance).len() == old.len() + 1)
        .await?;
      tree = pasted.map_err(|_| failed("the page didn't paste a copy"))?;
      let new = |now: Vec<String>, old: &[String]| -> Vec<String> {
        now.into_iter().filter(|id| !old.contains(id)).collect()
      };
      copies.extend(new(rows_of(&tree, Kind::Instance), &old));
      let extra = new(rows_of(&tree, Kind::Mate), &before);
      if !extra.is_empty() {
        tree = self.delete(&extra).await?;
      }
    }
    Ok(copies)
  }

  async fn shortcut(&self, key: &str) -> Result<()> {
    let actions = self.driver()?.action_chain().key_down(Key::Control);
    let actions = actions.send_keys(key).key_up(Key::Control);
    actions.perform().await.map_err(from_driver)
  }

  async fn open_tool(&self, command: &str) -> Result<()> {
    let tool = self.element(TOOL, vec![json!(command)], SHORT).await?;
    let tool = tool.ok_or_else(|| {
      failed("this assembly has no tools to change it. This needs permission to edit the document")
    })?;
    self.click(&tool).await
  }

  async fn wait_for_dialog(&self) -> Result<()> {
    let opened = self.wait(OPEN, vec![], SHORT).await?;
    opened
      .map(drop)
      .ok_or_else(|| failed("Onshape's dialog didn't open"))
  }

  async fn fill_dialog(&self, values: Value) -> Result<()> {
    match self.run(FILL, vec![values]).await?.as_str() {
      Some(problem) => Err(failed(problem)),
      None => Ok(()),
    }
  }

  /// Click rows for a list of the open dialog, which must have `expected` entries then.
  async fn pick(&self, rows: &[String], list: &str, expected: usize) -> Result<()> {
    for id in rows {
      let row = self.row(id).await?;
      self.click(&row).await?;
      sleep(Duration::from_millis(400)).await;
    }
    let started = std::time::Instant::now();
    loop {
      let count = self.picked(list).await?.len();
      if count == expected {
        return Ok(());
      }
      if started.elapsed() > SHORT {
        return Err(failed(format!(
          "Onshape's dialog took {count} item(s) instead of {expected}"
        )));
      }
      sleep(Duration::from_millis(300)).await;
    }
  }

  async fn picked(&self, list: &str) -> Result<Vec<String>> {
    let found = self.run(PICKED, vec![json!(list)]).await?;
    let found = found.as_array().into_iter().flatten();
    Ok(found.filter_map(Value::as_str).map(String::from).collect())
  }

  /// Fill in a dialog with `work` and accept it, or cancel it if that fails.
  async fn dialog(
    &self,
    name: Option<&str>,
    work: impl Future<Output = Result<()>>,
  ) -> Result<Row> {
    let fill = async {
      work.await?;
      if let Some(name) = name {
        let named = self.run(NAME, vec![json!(name)]).await?;
        if named != name.trim() {
          return Err(failed(format!("the name '{name}' couldn't be typed")));
        }
      }
      let id = self.wait(EDITED, vec![], SHORT).await?.unwrap_or_default();
      let id = id.as_str().map(String::from);
      let id = id.ok_or_else(|| failed("the page doesn't show what the dialog is for"))?;
      let button = self.element(ACCEPT, vec![], Duration::ZERO).await?;
      let button = button.ok_or_else(|| failed("the dialog closed by itself"))?;
      Ok((id, button))
    };
    let filled: Result<_> = fill.await;
    let (id, button) = match filled {
      Ok(filled) => filled,
      Err(error) => {
        self.cancel_custom("assembly").await?;
        return Err(error);
      }
    };
    self.click(&button).await?;
    if self.wait(CLOSED, vec![], LONG).await?.is_none() {
      self.cancel_custom("assembly").await?;
      return Err(failed("Onshape didn't accept the dialog"));
    }
    let row = self.row(&id).await?.to_json().map_err(from_driver)?;
    let state = self.wait(STATE, vec![row], SHORT).await?;
    let state = state.ok_or_else(|| failed("the page didn't confirm the change"))?;
    Ok(Row {
      id,
      broken: state != "ok",
    })
  }

  pub async fn create_group(&self, name: &str, instance_ids: &[String]) -> Result<Row> {
    self.clear().await?;
    self.open_tool("mateGroup").await?;
    let work = async {
      self.wait_for_dialog().await?;
      let count = instance_ids.len();
      self.pick(instance_ids, "occurrencesQuery", count).await
    };
    self.dialog(Some(name), work).await
  }

  /// The names of a group's instances.
  pub async fn group_members(&self, group_id: &str) -> Result<Vec<String>> {
    self.edit_row(group_id).await?;
    let members = async {
      self.wait_for_dialog().await?;
      sleep(Duration::from_millis(500)).await;
      self.picked("occurrencesQuery").await
    };
    let members = members.await;
    self.cancel_custom("assembly").await?;
    members
  }

  /// Add or remove instances, given how many the group has then.
  pub async fn update_group(&self, group_id: &str, change: &[String], count: usize) -> Result<Row> {
    self.edit_row(group_id).await?;
    let work = async {
      self.wait_for_dialog().await?;
      sleep(Duration::from_millis(500)).await;
      // Clicking an instance adds it, or removes it if it is in the list.
      self.pick(change, "occurrencesQuery", count).await
    };
    self.dialog(None, work).await
  }

  async fn edit_row(&self, id: &str) -> Result<()> {
    self.clear().await?;
    let row = self.row(id).await?;
    self.choose(&row, "Edit…", &[]).await
  }

  /// Add a mate connector at the origin of an instance, or of the assembly.
  pub async fn add_connector(&self, instance_id: Option<&str>, place: Placement) -> Result<Row> {
    self.clear().await?;
    if let Some(id) = instance_id {
      let row = self.row(id).await?;
      let item = "Add mate connector to instance origin…";
      self.choose(&row, item, &[]).await?;
    } else {
      self.open_tool("mateConnector").await?;
    }
    let work = async {
      self.wait_for_dialog().await?;
      if instance_id.is_none() {
        self.pick(&["Origin".into()], "originQuery", 1).await?;
      }
      self.fill_dialog(place.values()).await
    };
    self.dialog(None, work).await
  }

  pub async fn move_connector(&self, id: &str, place: Placement) -> Result<Row> {
    self.edit_row(id).await?;
    let work = async {
      self.wait_for_dialog().await?;
      self.fill_dialog(place.values()).await
    };
    self.dialog(None, work).await
  }

  /// Find the row of a mate connector that a step in the Part Studio added to an instance's part.
  pub async fn part_connector(&self, instance_id: &str, step_id: &str) -> Result<String> {
    let row = self.row(instance_id).await?.to_json();
    let row = row.map_err(from_driver)?;
    let unfolded = self.wait(UNFOLD, vec![row], LONG).await?;
    let id = format!("{instance_id}.{step_id}.step");
    let found = match unfolded {
      Some(_) => {
        sleep(Duration::from_millis(500)).await;
        self.row(&id).await.is_ok()
      }
      None => false,
    };
    if !found {
      return Err(failed(
        "the page doesn't show the new mate connector on this instance. The face may be on another \
         part than the instance's",
      ));
    }
    Ok(id)
  }

  /// Turn a mate by some more quarter turns.
  pub async fn turn_mate(&self, id: &str, turns: usize) -> Result<Row> {
    self.edit_row(id).await?;
    let work = async {
      self.wait_for_dialog().await?;
      sleep(Duration::from_secs(1)).await;
      self.turn(turns).await
    };
    self.dialog(None, work).await
  }

  async fn turn(&self, turns: usize) -> Result<()> {
    for _ in 0..turns {
      self.run(TURN, vec![]).await?;
      sleep(Duration::from_millis(800)).await;
    }
    Ok(())
  }

  /// Mate two connectors with their z axes the same way.
  ///
  /// `turns` are quarter turns to add to the way round that Onshape chooses. `kind` is as the
  /// dialog calls it, and `values` are more of its parameters.
  pub async fn add_mate(
    &self,
    name: Option<&str>,
    kind: &str,
    connectors: &[String; 2],
    turns: usize,
    values: Value,
  ) -> Result<Row> {
    self.clear().await?;
    self.open_tool("mate").await?;
    let work = async {
      self.wait_for_dialog().await?;
      self.fill_dialog(json!([["mateType", kind]])).await?;
      self.pick(connectors, "mateConnectorsQuery", 2).await?;
      sleep(Duration::from_secs(1)).await;
      let aligned = self.wait(ALIGN, vec![], SHORT).await?;
      aligned.ok_or_else(|| failed("the mate connectors couldn't be aligned"))?;
      self.turn(turns).await?;
      self.fill_dialog(values).await
    };
    self.dialog(name, work).await
  }
}
