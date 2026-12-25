//! Reads the list of a tab in Onshape's page, and works on its folders.

use std::time::Duration;

use serde_json::Value;
use tokio::time::{Instant, sleep};

use super::{Job, failed};
use crate::analysis::folders::{Step, Tree};
use crate::api::Ids;
use crate::error::Result;

/// Whether the tab shows its list, or something else that ends the wait.
pub const STATE: &str = "if (location.pathname === '/signin') return 'sign in';
  return document.querySelectorAll('.os-list-item').length > 2 ? 'list' : null";

const READ: &str = concat!(include_str!("find_list.js"), include_str!("read_list.js"));

const NEW_FOLDER: &str = "Add selection to folder…";
const LONG: Duration = Duration::from_secs(20);

impl Job<'_> {
  /// Read the tab's list once it has stopped changing.
  pub async fn read(&self) -> Result<Tree> {
    let started = Instant::now();
    let mut last = Value::Null;
    loop {
      let rows = self.run(READ, vec![]).await?;
      // Where a row is drawn can shift a little.
      let names = |rows: &Value| -> Vec<[Value; 3]> {
        let rows = rows.as_array().into_iter().flatten();
        rows
          .map(|row| ["id", "name", "broken"].map(|key| row[key].clone()))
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

  pub(crate) async fn read_element_tree(&self, ids: Ids<'_>, icon: &str) -> Result<Tree> {
    self.verify_element(ids, icon).await?;
    self.read().await
  }

  /// Whether the open tab is an assembly.
  pub async fn is_assembly(&self) -> Result<bool> {
    let script = "return !!document.querySelector('.os-list-item.is-instance')";
    Ok(self.run(script, vec![]).await? == true)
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
    self
      .settle(|tree| tree.matches(expected))
      .await?
      .map_err(|tree| {
        failed(format!(
          "the page doesn't show the expected folders, but {}",
          tree.summary()
        ))
      })
  }

  /// Read the list until it is as wanted, or return how it is after a while.
  pub(super) async fn settle(
    &self,
    wanted: impl Fn(&Tree) -> bool,
  ) -> Result<std::result::Result<Tree, Tree>> {
    let started = Instant::now();
    loop {
      let tree = self.read().await?;
      if wanted(&tree) {
        return Ok(Ok(tree));
      }
      if started.elapsed() > LONG {
        return Ok(Err(tree));
      }
    }
  }
}
