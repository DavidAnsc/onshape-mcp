use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use thirtyfour::Key;
use tokio::time::sleep;

use super::{Browser, Job, View, failed, from_driver};
use crate::api::Ids;
use crate::error::Result;

pub(super) const STATE: &str = "
  if (location.pathname === '/signin') return 'sign in';
  if (!document.querySelector('.os-tab-bar-tablist .os-tab-bar-tab.active')) return null;
  if (!document.querySelector('.os-tab-bar-tablist .os-tab-bar-tab.active[data-icon-src=variable-studio-element]')) {
    return 'the browser variable lookup needs a Variable Studio tab';
  }
  return document.querySelector('.variable-studio-container os-table') ? 'list' : null;
";

const READ: &str = include_str!("read_variables.js");
const WAIT: Duration = Duration::from_secs(8);

/// Selects what is in a cell of a variable's row, or in the box for a new name without a row.
const CELL: &str = "const [name, column] = arguments;
  const table = document.querySelector('.variable-studio-container os-table');
  const at = [...table.querySelectorAll('.os-th')].findIndex((cell) => cell.textContent.trim() === column);
  const row = [...table.querySelectorAll('.os-tr[data-id]')].find((row) => row.dataset.id === name);
  const cell = name ? row?.children[at] : table.querySelector('.temporary-next-cell');
  const box = cell?.querySelector('input.os-param-number, input.os-param-text, textarea');
  if (!box) return null;
  return (async () => {
    box.focus();
    // Onshape shows a value without the focus, and its expression with it.
    await new Promise((resolve) => setTimeout(resolve, 500));
    box.select();
    return box;
  })()";

/// Chooses the type of a variable, and returns true once it is chosen.
const TYPE: &str = "const [name, wanted] = arguments;
  const row = [...document.querySelectorAll('.variable-studio-container .os-tr[data-id]')]
    .find((row) => row.dataset.id === name);
  const list = row?.querySelector('[data-parameter-id=variableType] .osx-select-toggle');
  if (!list) return null;
  if (list.innerText.trim() === wanted) return true;
  const option = [...document.querySelectorAll('[id^=osx-select-choices-row]')]
    .find((option) => option.getClientRects().length && option.innerText.trim() === wanted);
  if (option) (option.querySelector('a, span') || option).click();
  else if (!document.querySelector('[id^=osx-select-choices-row]')) list.click();
  return null";

const WRONG: &str =
  "const row = [...document.querySelectorAll('.variable-studio-container .os-tr[data-id]')]
    .find((row) => row.dataset.id === arguments[0]);
  if (!row) return 'Onshape did not keep it';
  const wrong = row.querySelector('.os-invalid-textbox');
  if (!wrong) return null;
  return wrong.closest('.os-td')?.getAttribute('data-bs-original-title') || 'Onshape refused it'";

impl Browser {
  pub async fn variables(self: &Arc<Self>, ids: Ids<'_>) -> Result<Vec<Value>> {
    let (did, wid, eid) = ids;
    let job = self.open_document(did, wid, Some(eid), View::VariableStudio);
    let job = job.await?;
    job.read_variables(ids).await
  }

  /// Add or change a variable. `kind` is "Length", "Angle" or "Any".
  pub async fn set_variable(
    self: &Arc<Self>,
    ids: Ids<'_>,
    name: &str,
    kind: &str,
    expression: &str,
    description: &str,
  ) -> Result<()> {
    let (did, wid, eid) = ids;
    let job = self.open_document(did, wid, Some(eid), View::VariableStudio);
    let job = job.await?;
    let before = job.read_variables(ids).await?;
    let is_new = !before.iter().any(|variable| variable["name"] == name);
    let work = async {
      if is_new {
        job.type_cell("", "", name).await?;
      }
      let chosen = job.wait(TYPE, vec![json!(name), json!(kind)], WAIT).await?;
      chosen.ok_or_else(|| failed(format!("the variable's type couldn't be set to {kind}")))?;
      // Another type draws the row again.
      sleep(Duration::from_secs(1)).await;
      job.type_cell(name, "Value", expression).await?;
      if !description.is_empty() {
        job.type_cell(name, "Description", description).await?;
      }
      // An error can come a little later.
      sleep(Duration::from_millis(1500)).await;
      match job.run(WRONG, vec![json!(name)]).await?.as_str() {
        Some(problem) => Err(failed(problem)),
        None => Ok(()),
      }
    };
    let result: Result<()> = work.await;
    let Err(error) = result else {
      return Ok(());
    };
    let error = job.explain(error).to_string();
    let error = error.trim_end_matches('.');
    // Each cell is a change of its own.
    for _ in 0..5 {
      if matches!(job.read_variables(ids).await, Ok(now) if now == before) {
        return Err(failed(format!("{error}. The variables weren't changed")));
      }
      job.undo_once().await?;
      sleep(Duration::from_secs(1)).await;
    }
    Err(failed(format!(
      "{error}. It COULDN'T BE UNDONE, so check the Variable Studio"
    )))
  }
}

impl Job<'_> {
  async fn type_cell(&self, name: &str, column: &str, text: &str) -> Result<()> {
    let cell = self.element(CELL, vec![json!(name), json!(column)], WAIT);
    let cell = cell.await?;
    let cell = cell.ok_or_else(|| {
      failed(
        "the page doesn't let the variables be changed. This needs permission to edit the document",
      )
    })?;
    let typed = cell.send_keys(text.to_string() + Key::Tab).await;
    typed.map_err(from_driver)?;
    sleep(Duration::from_millis(500)).await;
    Ok(())
  }

  async fn read_variables(&self, (did, wid, eid): Ids<'_>) -> Result<Vec<Value>> {
    let arguments = vec![json!(did), json!(wid), json!(eid)];
    let result = self
      .wait(READ, arguments, WAIT)
      .await
      .map_err(|error| self.explain(error))?
      .ok_or_else(|| failed("Onshape did not show a complete Variable Studio table"))?;
    if let Some(reason) = result.as_str() {
      return Err(failed(reason));
    }
    serde_json::from_value(result).map_err(|_| failed("unexpected Variable Studio table"))
  }
}
