//! Exports a tab with Onshape's export dialog, into a private folder.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use tempfile::TempDir;
use thirtyfour::Key;
use thirtyfour::cdp::domains::browser::DownloadBehavior;
use tokio::time::{Instant, sleep};

use super::{Browser, Job, failed, from_driver};
use crate::analysis::folders::Tree;
use crate::api::Ids;
use crate::error::Result;

const SHORT: Duration = Duration::from_secs(10);
/// Onshape prepares the file on its servers, which takes longer for large models.
const LONG: Duration = Duration::from_secs(240);

pub(super) const TAB: &str =
  "const tab = document.querySelector('.os-tab-bar-tablist .os-tab-bar-tab.active');
  tab?.scrollIntoView({ block: 'nearest', inline: 'center' });
  return tab?.querySelector('.tab-content-wrapper') || null";

pub(super) const PART: &str = "const list = document.querySelector('#part-list');
  if (!list) return null;
  const row = [...list.querySelectorAll('.os-list-item[data-id]:not(.os-parts-heading-item)')]
    .find((row) => row.dataset.id === arguments[0]);
  if (row) {
    row.scrollIntoView({ block: 'nearest' });
    return row;
  }
  const end = list.scrollTop + list.clientHeight >= list.scrollHeight - 2;
  list.scrollTop = end ? 0 : list.scrollTop + list.clientHeight * 0.8;
  return null";

const FILL: &str = include_str!("fill_export.js");

const EXPORT: &str = "return document.querySelector(
  '.export-dialog button[type=submit]:not([disabled]):not(.ng-hide)')";

const PROBLEM: &str = "
  const message = [...document.querySelectorAll('.osx-message-bubble.alert-danger')]
    .find((message) => message.getClientRects().length);
  return message?.innerText.trim() || null";

/// What to export, and how.
pub struct Export<'a> {
  /// The icon of the tab: "partstudio" or "assembly".
  pub icon: &'a str,
  /// As Onshape's dialog calls it, such as "STL".
  pub format: &'a str,
  /// Only this part of a Part Studio, unless it is empty.
  pub part_id: &'a str,
  pub hidden: bool,
}

/// An exported file, which is deleted with this.
pub struct ExportedFile {
  pub path: PathBuf,
  _folder: TempDir,
}

impl Browser {
  /// Export the shape of a tab as glTF, and read the tab's list.
  pub async fn export_model(
    self: &Arc<Self>,
    ids: Ids<'_>,
    icon: &str,
    hidden: bool,
  ) -> Result<(Tree, ExportedFile)> {
    let job = self.open_tree(ids).await?;
    job.export_model(ids, icon, hidden).await
  }

  pub async fn export(
    self: &Arc<Self>,
    ids: Ids<'_>,
    options: &Export<'_>,
  ) -> Result<ExportedFile> {
    let job = self.open_tree(ids).await?;
    let result = job.export(ids, options).await;
    result.map_err(|error| job.explain(error))
  }
}

impl Job<'_> {
  /// Export the shape of the open tab, see `Browser::export_model`.
  pub async fn export_model(
    &self,
    ids: Ids<'_>,
    icon: &str,
    hidden: bool,
  ) -> Result<(Tree, ExportedFile)> {
    let options = Export {
      icon,
      format: "GLTF",
      part_id: "",
      hidden,
    };
    let result = async {
      let tree = self.read_element_tree(ids, icon).await?;
      Ok((tree, self.export(ids, &options).await?))
    };
    let result: Result<_> = result.await;
    result.map_err(|error| self.explain(error))
  }

  pub(super) async fn export(&self, ids: Ids<'_>, options: &Export<'_>) -> Result<ExportedFile> {
    self.verify_element(ids, options.icon).await?;
    let folder = tempfile::Builder::new().prefix("onshape-mcp-").tempdir()?;
    let path = folder.path().display().to_string();
    let tools = self.driver()?.cdp();
    let allowed = tools
      .browser()
      .set_download_behavior(DownloadBehavior::Allow, Some(path))
      .await;
    allowed.map_err(from_driver)?;

    // Tells this file from any other that the page may download.
    let name = folder.path().file_name().unwrap_or_default();
    let name = name.display().to_string();
    let started = self.start_export(&name, options).await;
    if started.is_err() {
      let _ = self.press(Key::Escape).await;
    }
    started?;
    let path = self.wait_for_file(folder.path(), &name).await?;
    Ok(ExportedFile {
      path,
      _folder: folder,
    })
  }

  async fn start_export(&self, name: &str, options: &Export<'_>) -> Result<()> {
    let item = if options.part_id.is_empty() {
      self.element(TAB, vec![], SHORT).await?
    } else {
      let id = json!(options.part_id);
      self.element(PART, vec![id], SHORT).await?
    };
    let item = item.ok_or_else(|| failed("the page doesn't show what to export"))?;
    // The page closes a menu that opens while it is still loading.
    if self.choose(&item, "Export…", &[]).await.is_err() {
      self.press(Key::Escape).await?;
      let chosen = self.choose(&item, "Export…", &[]).await;
      chosen.map_err(|_| {
        failed(
          "Onshape's menu has no 'Export…' here. Onshape hides it for a while after too many \
           exports, so wait before trying again. It also needs permission to export",
        )
      })?;
    }
    let values = vec![json!(name), json!(options.format), json!(options.hidden)];
    let filled = self.wait(FILL, values, SHORT).await?;
    let filled = filled.ok_or_else(|| failed("Onshape's export dialog didn't open"))?;
    if let Some(problem) = filled["problem"].as_str() {
      return Err(failed(problem));
    }
    let Some(button) = self.element(EXPORT, vec![], SHORT).await? else {
      return Err(failed("Onshape doesn't allow this export"));
    };
    self.click(&button).await
  }

  async fn wait_for_file(&self, folder: &Path, name: &str) -> Result<PathBuf> {
    let started = Instant::now();
    loop {
      for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        if file.starts_with(name) && !file.ends_with(".crdownload") {
          return Ok(path);
        }
      }
      if let Some(problem) = self.run(PROBLEM, vec![]).await?.as_str() {
        return Err(failed(format!("the export failed: {problem}")));
      }
      if started.elapsed() > LONG {
        return Err(failed("Onshape didn't finish the export in time"));
      }
      sleep(Duration::from_millis(300)).await;
    }
  }
}
