//! Works on folders in Onshape's page. Everything that depends on how the page is built is here,
//! in the scripts next to it and in `sign_in.rs`.

use std::time::Duration;

use serde_json::{Value, json};
use thirtyfour::{Key, TypingData, WebElement};
use tokio::time::{Instant, sleep};

use super::{Job, failed, from_driver};
use crate::analysis::folders::{Step, Tree};
use crate::error::Result;

/// Whether the tab shows its list, or something else that ends the wait.
pub const STATE: &str = "if (location.pathname === '/signin') return 'sign in';
  return document.querySelectorAll('.os-list-item').length > 2 ? 'list' : null";

/// Scrolls to a row and returns it.
const ROW: &str = concat!(
  include_str!("find_list.js"),
  "return (async () => {
  const pause = (time) => new Promise((resolve) => setTimeout(resolve, time));
  const find = () => [...box.querySelectorAll('.os-list-item')].find((row) =>
    [row.getAttribute('feature-id'), row.getAttribute('data-id')].includes(arguments[0]));
  let row = find();
  for (box.scrollTop = row ? box.scrollTop : 0; !row; box.scrollTop += box.clientHeight * 0.8) {
    await pause(120);
    row = find();
    if (!row && box.scrollTop + box.clientHeight >= box.scrollHeight - 2) return null;
  }
  row.scrollIntoView({block: 'center'});
  await pause(120);
  return find();
})()"
);
const READ: &str = concat!(include_str!("find_list.js"), include_str!("read_list.js"));

const MENU_ITEM: &str = "return [...document.querySelectorAll('li.context-menu-item')]
  .find((item) => item.getClientRects().length && item.innerText.trim() === arguments[0]) || null";

const SELECTED: &str = "return [...document.querySelectorAll('.os-list-item.selected')]
  .map((row) => row.getAttribute('feature-id') || row.getAttribute('data-id'))";

const NAME_BOX: &str = "const box = [...document.querySelectorAll('.name-dialog-wrapper input')]
  .find((box) => box.getClientRects().length);
  if (box) { box.focus(); box.select(); }
  return box || null";

const NAME_BUTTON: &str = "return [...document.querySelectorAll('.name-dialog-wrapper .button-ok')]
  .find((button) => button.getClientRects().length) || null";

const NEW_FOLDER: &str = "Add selection to folder…";
const SHORT: Duration = Duration::from_secs(8);
const LONG: Duration = Duration::from_secs(20);

impl Job<'_> {
  /// Read the tab's list once it has stopped changing.
  pub async fn read(&self) -> Result<Tree> {
    let started = Instant::now();
    let mut last = Value::Null;
    loop {
      let rows = self.run(READ, vec![]).await?;
      // Where a row is drawn can shift a little.
      let names = |rows: &Value| -> Vec<(Value, Value)> {
        let rows = rows.as_array().into_iter().flatten();
        rows
          .map(|row| (row["id"].clone(), row["name"].clone()))
          .collect()
      };
      if !last.is_null() && names(&rows) == names(&last) {
        return Ok(Tree::parse(&rows));
      }
      if started.elapsed() > Duration::from_secs(60) {
        return Err(failed("the tab's list keeps changing"));
      }
      last = rows;
      sleep(Duration::from_millis(700)).await;
    }
  }

  /// Whether the open tab is an assembly.
  pub async fn is_assembly(&self) -> Result<bool> {
    let script = "return !!document.querySelector('.os-list-item.is-instance')";
    Ok(self.run(script, vec![]).await? == true)
  }

  async fn row(&self, id: &str) -> Result<WebElement> {
    let row = self.element(ROW, vec![json!(id)], SHORT).await?;
    row.ok_or_else(|| failed(format!("the page doesn't show {id} any more")))
  }

  async fn press(&self, key: impl Into<TypingData>) -> Result<()> {
    let actions = self.driver()?.action_chain().send_keys(key);
    actions.perform().await.map_err(from_driver)
  }

  async fn click(&self, element: &WebElement) -> Result<()> {
    let actions = self.driver()?.action_chain().click_element(element);
    actions.perform().await.map_err(from_driver)
  }

  /// Close what is open and select nothing.
  async fn clear(&self) -> Result<()> {
    self.press(Key::Escape).await?;
    // The space bar would press a button that has the focus.
    self.run("document.activeElement?.blur()", vec![]).await?;
    self.press(" ").await?;
    let nothing = "return !document.querySelector('.os-list-item.selected')";
    let cleared = self.wait(nothing, vec![], SHORT).await?;
    cleared
      .map(drop)
      .ok_or_else(|| failed("the page didn't clear its selection"))
  }

  /// Choose something from the menu of a row.
  async fn choose(&self, row: &WebElement, item: &str, selected: &[String]) -> Result<()> {
    let actions = self.driver()?.action_chain().context_click_element(row);
    actions.perform().await.map_err(from_driver)?;
    let Some(item_element) = self.element(MENU_ITEM, vec![json!(item)], SHORT).await? else {
      return Err(failed(format!(
        "Onshape's menu has no '{item}' here. This needs permission to edit the document"
      )));
    };
    if !selected.is_empty() {
      let found = self.run(SELECTED, vec![]).await?;
      let found: Vec<&str> = found
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
      if found.is_empty() || !found.iter().all(|id| selected.iter().any(|s| s == id)) {
        return Err(failed("the page selected something else"));
      }
    }
    self.click(&item_element).await
  }

  /// Fill in the name that Onshape asks for.
  async fn enter_name(&self, name: &str) -> Result<()> {
    let Some(input) = self.element(NAME_BOX, vec![], SHORT).await? else {
      return Err(failed("Onshape didn't ask for the folder's name"));
    };
    input.send_keys(name).await.map_err(from_driver)?;
    let typed = self.run(
      "return document.activeElement.value === arguments[0]",
      vec![json!(name)],
    );
    if typed.await? != true {
      return Err(failed(format!("the name '{name}' couldn't be typed")));
    }
    // A new folder has a button for it, and renaming only takes Enter.
    let button = self.element(NAME_BUTTON, vec![], Duration::ZERO).await?;
    match button {
      Some(button) => self.click(&button).await,
      None => input.send_keys(Key::Enter).await.map_err(from_driver),
    }
  }

  /// Do one step, and wait until the page shows what it should lead to.
  pub async fn change(&self, step: &Step, expected: &Tree) -> Result<Tree> {
    self.clear().await?;
    match step {
      Step::Unpack { id, .. } => {
        let row = self.row(id).await?;
        self.choose(&row, "Unpack folder", &[]).await?;
      }
      Step::Rename { id, name, .. } => {
        let row = self.row(id).await?;
        self.choose(&row, "Rename", &[]).await?;
        self.enter_name(name).await?;
      }
      Step::Create { name, ids } => {
        // Clicking a row adds it to the selection.
        for id in ids {
          let row = self.row(id).await?;
          self.click(&row).await?;
        }
        let last = ids.last().map_or("", String::as_str);
        let row = self.row(last).await?;
        self.choose(&row, NEW_FOLDER, ids).await?;
        self.enter_name(name).await?;
      }
    }
    let started = Instant::now();
    loop {
      let tree = self.read().await?;
      if tree.matches(expected) {
        return Ok(tree);
      }
      if started.elapsed() > LONG {
        return Err(failed(format!(
          "the page doesn't show the expected folders, but {}",
          tree.summary()
        )));
      }
    }
  }
}
