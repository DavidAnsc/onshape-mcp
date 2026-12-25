//! Renames, deletes and suppresses what is in a document, and adds tabs, versions and documents.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use thirtyfour::Key;

use super::export::{PART, TAB};
use super::{Browser, Job, SITE, View, failed, from_driver};
use crate::analysis::folders::Tree;
use crate::api::Ids;
use crate::error::{Error, Result};

const SHORT: Duration = Duration::from_secs(10);
const LONG: Duration = Duration::from_secs(60);

const TAB_NAME: &str = "return document.querySelector(
  '.os-tab-bar-tablist .os-tab-bar-tab.active [data-automation=tab-name]')?.textContent.trim()";

const PART_NAME: &str = "return [...document.querySelectorAll('#part-list .os-list-item[data-id]')]
  .find((row) => row.dataset.id === arguments[0])?.innerText.trim()";

const ROW_NAME: &str = "return [...document.querySelectorAll('.os-list-item')]
  .find((row) => [row.getAttribute('feature-id'), row.getAttribute('data-id')].includes(arguments[0]))
  ?.querySelector('.os-list-item-name')?.innerText.trim()";

/// A narrow window covers most of the title, so this doesn't use the mouse.
const DOCUMENT: &str = "const title = document.querySelector('.navbar-document-name');
  title?.click();
  return !!title";
const DOCUMENT_NAME: &str =
  "return document.querySelector('.navbar-document-name')?.innerText.trim()";

const ADD_TAB: &str = "const button = document.querySelector(arguments[0]);
  if (button?.getClientRects().length) return button;
  document.querySelector('#add-element-button')?.click();
  return null";

/// The active tab's ID and icon, once it is another one.
const NEW_TAB: &str =
  "const tab = document.querySelector('.os-tab-bar-tablist .os-tab-bar-tab.active');
  const id = location.pathname.split('/')[6];
  return tab && id !== arguments[0] && tab.dataset.id === id && tab.dataset.iconSrc === arguments[1]
    ? id : null";

const VERSION: &str =
  "return document.querySelector('[data-automation=panel-selector-create-version-button]')";
/// Fills in the dialog, and presses its button once it has been open for a moment.
const VERSION_DIALOG: &str = "
  const dialog = [...document.querySelectorAll('.modal-content')]
    .find((dialog) => dialog.getClientRects().length && dialog.querySelector('textarea[placeholder=Description]'));
  if (!dialog) return null;
  if (self.versionDialog !== dialog) {
    self.versionDialog = dialog;
    self.versionSince = Date.now();
  }
  if (Date.now() - self.versionSince < 1000) return null;
  const enter = (box, text) => {
    box.value = text;
    box.dispatchEvent(new Event('input', { bubbles: true }));
    box.dispatchEvent(new Event('change', { bubbles: true }));
  };
  enter(dialog.querySelector('input[placeholder=Name]'), arguments[0]);
  enter(dialog.querySelector('textarea'), arguments[1]);
  const button = dialog.querySelector('button[type=submit]');
  if (button.disabled) return null;
  button.click();
  return true";
const DIALOG_CLOSED: &str = "return ![...document.querySelectorAll('.modal-content')]
  .some((dialog) => dialog.getClientRects().length)";

/// Clicking the button again would close its menu.
const CREATE: &str = "
  const item = [...document.querySelectorAll('.dropdown-item, [role=menuitem], .dropdown-menu li')]
    .find((item) => item.getClientRects().length && item.innerText.trim() === 'Document…');
  if (!item) document.querySelector('#create-new-type')?.click();
  return item || null";
const DOCUMENT_BOX: &str = "const box = document.querySelector('#document-name-input');
  if (box?.getClientRects().length) { box.focus(); box.select(); return box; }
  return null";
const DOCUMENT_OPEN: &str =
  "const [, route, did, kind, wid, element] = location.pathname.split('/');
  return route === 'documents' && kind === 'w' && element === 'e' ? [did, wid] : null";

/// What to give another name.
#[derive(Clone, Copy)]
pub enum Named<'a> {
  Row(&'a str),
  Part(&'a str),
  Tab,
}

impl Browser {
  /// Give a feature, mate, instance, part or the tab itself another name.
  pub async fn rename(
    self: &Arc<Self>,
    ids: Ids<'_>,
    icon: &str,
    item: Named<'_>,
    name: &str,
  ) -> Result<()> {
    let mut job = self.open_tree(ids).await?;
    job.verify_element(ids, icon).await?;
    let result = job.rename(item, name).await;
    result.map_err(|error| job.explain(error))
  }

  /// Rename a tab of any type.
  pub async fn rename_tab(self: &Arc<Self>, (did, wid, eid): Ids<'_>, name: &str) -> Result<()> {
    let job = self.open_document(did, wid, Some(eid), View::TabStrip);
    let job = job.await?;
    let result = job.rename_tab(name).await;
    result.map_err(|error| job.explain(error))
  }

  pub async fn rename_document(self: &Arc<Self>, did: &str, name: &str) -> Result<()> {
    let job = self.open_first_tab(did).await?;
    let try_once = async || -> Result<()> {
      let title = job.wait(DOCUMENT, vec![], SHORT).await?;
      title.ok_or_else(|| failed("the page doesn't show the document's name"))?;
      job.enter_name(name).await?;
      job.wait_for_name(DOCUMENT_NAME, "", name).await
    };
    let mut result = try_once().await;
    if result.is_err() {
      // The page resets the box while it is still loading.
      job.press(Key::Escape).await?;
      tokio::time::sleep(Duration::from_secs(2)).await;
      result = try_once().await;
    }
    result.map_err(|error| job.explain(error))
  }

  /// Open the document itself, and let Onshape choose the workspace and tab.
  async fn open_first_tab(self: &Arc<Self>, did: &str) -> Result<Job<'_>> {
    if did.is_empty() || !did.bytes().all(|b| b.is_ascii_alphanumeric()) {
      return Err(Error::value("the document ID is wrong"));
    }
    self
      .open_page(format!("{SITE}/documents/{did}"), View::TabStrip)
      .await
  }

  /// Delete some rows of a tab, and wait until they are gone.
  pub async fn delete(self: &Arc<Self>, ids: Ids<'_>, icon: &str, rows: &[String]) -> Result<Tree> {
    let job = self.open_tree(ids).await?;
    job.read_element_tree(ids, icon).await?;
    let result = job.delete(rows).await;
    result.map_err(|error| job.explain(error))
  }

  /// Add a tab, whose `icon` is as in `tab_icon`, and return its ID.
  pub async fn create_tab(
    self: &Arc<Self>,
    did: &str,
    wid: &str,
    icon: &str,
    name: &str,
  ) -> Result<String> {
    let job = self.open_document(did, wid, None, View::TabStrip).await?;
    let result = job.create_tab(icon, name).await;
    result.map_err(|error| job.explain(error))
  }

  pub async fn create_version(
    self: &Arc<Self>,
    did: &str,
    wid: &str,
    name: &str,
    description: &str,
  ) -> Result<()> {
    let job = self.open_document(did, wid, None, View::TabStrip).await?;
    let result = async {
      let Some(button) = job.element(VERSION, vec![], SHORT).await? else {
        return Err(failed(
          "the page can't create versions here. This needs permission to edit the document",
        ));
      };
      job.click(&button).await?;
      let values = vec![json!(name), json!(description)];
      if job.wait(VERSION_DIALOG, values, SHORT).await?.is_none() {
        return Err(failed(
          "Onshape's dialog for versions couldn't be filled in",
        ));
      }
      let closed = job.wait(DIALOG_CLOSED, vec![], LONG).await?;
      closed.map(drop).ok_or_else(|| {
        failed(
          "Onshape didn't confirm the version. Check the version history before trying again, \
           because versions can't be deleted",
        )
      })
    };
    let result: Result<()> = result.await;
    result.map_err(|error| job.explain(error))
  }

  /// Create a document, and return its ID and that of its workspace.
  pub async fn create_document(self: &Arc<Self>, name: &str) -> Result<(String, String)> {
    let address = format!("{SITE}/documents");
    let mut job = self.open_page(address, View::Documents).await?;
    let result = async {
      let Some(item) = job.element(CREATE, vec![], SHORT).await? else {
        return Err(failed("the page doesn't offer to create a document"));
      };
      job.click(&item).await?;
      let Some(input) = job.element(DOCUMENT_BOX, vec![], SHORT).await? else {
        return Err(failed("Onshape didn't open its dialog for new documents"));
      };
      input.send_keys(name).await.map_err(from_driver)?;
      let typed = "return document.querySelector('#document-name-input').value === arguments[0]";
      if job.run(typed, vec![json!(name)]).await? != true {
        return Err(failed(format!("the name '{name}' couldn't be typed")));
      }
      input.send_keys(Key::Enter).await.map_err(from_driver)?;
      let created = job.wait(DOCUMENT_OPEN, vec![], LONG).await?;
      created.ok_or_else(|| {
        failed("Onshape didn't open the new document. Check the document list before trying again")
      })
    };
    let result: Result<Value> = result.await;
    let created = result.map_err(|error| job.explain(error));
    // It isn't the list of documents any more.
    job.close().await;
    let created = created?;
    let id = |index: usize| created[index].as_str().unwrap_or("").to_string();
    Ok((id(0), id(1)))
  }
}

impl Job<'_> {
  pub async fn tab_name(&self) -> Result<String> {
    let name = self.run(TAB_NAME, vec![]).await?;
    Ok(name.as_str().unwrap_or("").into())
  }

  /// Give something in the open tab another name.
  pub async fn rename(&mut self, item: Named<'_>, name: &str) -> Result<()> {
    let id = match item {
      Named::Tab => return self.rename_tab(name).await,
      Named::Part(id) => {
        self.clear().await?;
        let Some(row) = self.element(PART, vec![json!(id)], SHORT).await? else {
          return Err(failed(format!("the page doesn't show part {id}")));
        };
        self.choose(&row, "Rename", &[]).await?;
        self.enter_name(name).await?;
        return self.wait_for_name(PART_NAME, id, name).await;
      }
      Named::Row(id) => id,
    };
    self.clear().await?;
    let tree = self.read().await?;
    let all = tree.all();
    let node = all.iter().find(|(node, _)| node.id == id);
    let (node, _) = node.ok_or_else(|| Error::value(format!("nothing here has the ID {id}")))?;
    if node.detail == "mcpStep" {
      let edited = self.edit_step(id, |fields| {
        let field = fields.iter_mut().find(|(key, _)| key == "name");
        let field = field.ok_or_else(|| failed("the feature has no name to change"))?;
        field.1 = json!(name).to_string();
        Ok(())
      });
      edited.await?;
    } else {
      let row = self.row(id).await?;
      self.choose(&row, "Rename", &[]).await?;
      self.enter_name(name).await?;
    }
    self.wait_for_name(ROW_NAME, id, name).await
  }

  async fn rename_tab(&self, name: &str) -> Result<()> {
    let Some(tab) = self.element(TAB, vec![], SHORT).await? else {
      return Err(failed("the page doesn't show the tab"));
    };
    // The page closes a menu that opens while it is still loading.
    if self.choose(&tab, "Rename", &[]).await.is_err() {
      self.press(Key::Escape).await?;
      self.choose(&tab, "Rename", &[]).await?;
    }
    self.enter_name(name).await?;
    self.wait_for_name(TAB_NAME, "", name).await
  }

  async fn wait_for_name(&self, script: &str, id: &str, name: &str) -> Result<()> {
    // Onshape shows several spaces as one.
    let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut shown = String::new();
    for _ in 0..40 {
      let found = self.run(script, vec![json!(id)]).await?;
      shown = found.as_str().unwrap_or("").into();
      if words(&shown) == words(name) {
        return Ok(());
      }
      tokio::time::sleep(Duration::from_millis(250)).await;
    }
    Err(failed(format!(
      "the page still shows the name '{shown}' instead of '{name}'"
    )))
  }

  /// Select some rows, and choose something from their menu.
  pub async fn choose_for(&self, rows: &[String], item: &str) -> Result<()> {
    self.clear().await?;
    // Clicking a row adds it to the selection.
    for id in rows {
      let row = self.row(id).await?;
      self.click(&row).await?;
    }
    let row = self.row(rows.last().map_or("", String::as_str)).await?;
    self.choose(&row, item, rows).await
  }

  /// Delete rows of the open tab, and wait until they are gone.
  pub async fn delete(&self, rows: &[String]) -> Result<Tree> {
    self.choose_for(rows, "Delete").await?;
    let gone = |tree: &Tree| !tree.all().iter().any(|(node, _)| rows.contains(&node.id));
    let tree = self.settle(gone).await?;
    tree.map_err(|_| failed("the page still shows what should be deleted"))
  }

  /// Suppress instances of the open assembly, or bring them back.
  pub async fn suppress(&self, rows: &[String], suppressed: bool) -> Result<Tree> {
    let item = if suppressed { "Suppress" } else { "Unsuppress" };
    self.choose_for(rows, item).await?;
    let done = |tree: &Tree| {
      let all = tree.all();
      let mut chosen = all.iter().filter(|(node, _)| rows.contains(&node.id));
      chosen.all(|(node, _)| node.suppressed == suppressed)
    };
    let tree = self.settle(done).await?;
    tree.map_err(|_| failed(format!("the page didn't {} them all", item.to_lowercase())))
  }

  /// Undo everything that this job did since it opened the tab, and make sure that it worked.
  pub async fn undo_all(&self, before: &Tree) -> Result<()> {
    self.clear().await?;
    self.undo().await?;
    let tree = self.settle(|tree| tree.same(before)).await?;
    tree
      .map(drop)
      .map_err(|_| failed("the list isn't as it was before"))
  }

  async fn create_tab(&self, icon: &str, name: &str) -> Result<String> {
    let button = match icon {
      "partstudio" => "#create-part-studio-button",
      "assembly" => "#create-assembly-button",
      _ => "#create-variable-studio-button",
    };
    let path = "return location.pathname.split('/')[6] || ''";
    let old = self.run(path, vec![]).await?;
    let Some(button) = self.element(ADD_TAB, vec![json!(button)], SHORT).await? else {
      return Err(failed(
        "the page can't add tabs here. This needs permission to edit the document",
      ));
    };
    self.click(&button).await?;
    let id = self.wait(NEW_TAB, vec![old, json!(icon)], LONG).await?;
    let id = id.as_ref().and_then(Value::as_str);
    let id = id.ok_or_else(|| {
      failed("the page didn't open the new tab. Check the tabs before trying again")
    })?;
    self.rename_tab(name).await.map_err(|error| {
      failed(format!(
        "the new tab was created with the element ID {id}, but not named: {error}"
      ))
    })?;
    Ok(id.into())
  }
}
