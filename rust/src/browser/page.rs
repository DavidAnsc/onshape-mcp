//! Finds rows, menus and name boxes in Onshape's page, and clicks and types like a person would.

use std::time::Duration;

use serde_json::{Value, json};
use thirtyfour::{Key, TypingData, WebElement};
use tokio::time::sleep;

use super::{Job, failed, from_driver};
use crate::api::Ids;
use crate::error::Result;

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

const MENU_ITEM: &str = "return [...document.querySelectorAll('li.context-menu-item')]
  .find((item) => item.getClientRects().length && item.innerText.trim() === arguments[0]) || null";

const SELECTED: &str = "return [...document.querySelectorAll('.os-list-item.selected')]
  .map((row) => row.getAttribute('feature-id') || row.getAttribute('data-id'))";

const NAME_BOX: &str = "const box = [...document.querySelectorAll(
  '.name-dialog-wrapper input, #name-input, input.rename-tab-input')]
  .find((box) => box.getClientRects().length);
  if (box) { box.focus(); box.select(); }
  return box || null";

const NAME_BUTTON: &str = "return [...document.querySelectorAll('.name-dialog-wrapper .button-ok')]
  .find((button) => button.getClientRects().length) || null";

const UNDO: &str =
  "const button = document.querySelector('[command-id=UNDO_A_CHANGE]:not(.disabled)');
  if (!button) return false;
  for (const type of ['mousedown', 'mouseup', 'click']) {
    button.dispatchEvent(new MouseEvent(type, { bubbles: true, button: 0, view: window }));
  }
  return true";

const SHORT: Duration = Duration::from_secs(8);

impl Job<'_> {
  /// Make sure that the page shows this tab, and that it has the expected type.
  pub(super) async fn verify_element(&self, (did, wid, eid): Ids<'_>, icon: &str) -> Result<()> {
    let correct = self
      .run(
        r#"
      const [, route, did, kind, wid, element, eid] = location.pathname.split("/");
      const tab = document.querySelector(".os-tab-bar-tablist .os-tab-bar-tab.active");
      return route === "documents" && kind === "w" && element === "e"
        && did === arguments[0] && wid === arguments[1] && eid === arguments[2]
        && tab?.dataset.id === eid && tab.dataset.iconSrc === arguments[3];
    "#,
        vec![json!(did), json!(wid), json!(eid), json!(icon)],
      )
      .await?;
    if correct != true {
      return Err(failed("Onshape did not show the requested element tree"));
    }
    Ok(())
  }

  pub(super) async fn row(&self, id: &str) -> Result<WebElement> {
    let row = self.element(ROW, vec![json!(id)], SHORT).await?;
    row.ok_or_else(|| failed(format!("the page doesn't show {id} any more")))
  }

  pub(super) async fn press(&self, key: impl Into<TypingData>) -> Result<()> {
    let actions = self.driver()?.action_chain().send_keys(key);
    actions.perform().await.map_err(from_driver)
  }

  pub(super) async fn click(&self, element: &WebElement) -> Result<()> {
    let actions = self.driver()?.action_chain().click_element(element);
    actions.perform().await.map_err(from_driver)
  }

  /// Close what is open and select nothing.
  pub(super) async fn clear(&self) -> Result<()> {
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
  pub(super) async fn choose(
    &self,
    row: &WebElement,
    item: &str,
    selected: &[String],
  ) -> Result<()> {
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

  /// Press the undo button, and say if it was on.
  pub(super) async fn undo_once(&self) -> Result<bool> {
    Ok(self.run(UNDO, vec![]).await? == true)
  }

  /// Take back every change since the tab was loaded, which only covers those of this page.
  pub(super) async fn undo(&self) -> Result<()> {
    let mut still = 0;
    // Onshape turns the button off for a moment while it works.
    for _ in 0..400 {
      still = if self.undo_once().await? {
        0
      } else {
        still + 1
      };
      if still > 4 {
        return Ok(());
      }
      sleep(Duration::from_millis(700)).await;
    }
    Err(failed("Onshape's undo button didn't get to the start"))
  }

  /// Fill in the name that Onshape asks for.
  pub(super) async fn enter_name(&self, name: &str) -> Result<()> {
    let Some(input) = self.element(NAME_BOX, vec![], SHORT).await? else {
      return Err(failed("Onshape didn't ask for a name"));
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
}
