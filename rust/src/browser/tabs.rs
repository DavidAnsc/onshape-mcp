use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use super::{Browser, Job, View, failed, from_driver};
use crate::api::documents::ElementInfo;
use crate::error::Result;

pub(super) const STATE: &str = "
  if (location.pathname === '/signin') return 'sign in';
  return document.querySelector('.os-tab-bar-tablist .os-tab-bar-tab.active') ? 'list' : null;
";

const READ: &str = include_str!("read_tabs.js");
const WAIT: Duration = Duration::from_secs(8);
const HOME: &str = r#"
  return document.querySelector('.os-tab-bar-breadcrumb[data-bs-original-title="All tabs"]');
"#;
const FOLDER: &str = "
  const item = [...document.querySelectorAll('tab-list-item.os-tab-bar-tab-group:not(.hidden)')]
    .find(tab => tab.dataset.id === arguments[0]);
  const target = item?.querySelector('.tab-content-wrapper');
  if (!target) return null;
  const strip = item.closest('tab-list');
  const bounds = strip.getBoundingClientRect();
  const point = target.getBoundingClientRect();
  const x = (point.left + point.right) / 2;
  const y = (point.top + point.bottom) / 2;
  if (x <= bounds.left + 5 || x >= bounds.right - 5 || !target.contains(document.elementFromPoint(x, y))) {
    strip.scrollLeft += x - (bounds.left + bounds.right) / 2;
    return null;
  }
  return target;
";

#[derive(Clone, Deserialize)]
struct Tab {
  id: String,
  name: String,
  icon: String,
}

#[derive(Deserialize)]
struct TabList {
  root: bool,
  elements: Vec<Tab>,
  folders: Vec<Tab>,
}

/// The types of tabs that the page's icons tell apart for sure.
const TYPES: [(&str, &str); 4] = [
  ("PARTSTUDIO", "partstudio"),
  ("ASSEMBLY", "assembly"),
  ("VARIABLESTUDIO", "variable-studio-element"),
  ("FEATURESTUDIO", "feature-studio-element"),
];

pub fn tab_icon(element_type: &str) -> Option<&'static str> {
  let known = TYPES.iter().find(|(kind, _)| *kind == element_type);
  known.map(|(_, icon)| *icon)
}

fn tab_type(icon: &str) -> &str {
  let known = TYPES.iter().find(|(_, known)| *known == icon);
  known.map_or(icon, |(kind, _)| kind)
}

impl Browser {
  /// List the tabs of one type, or all if it is empty.
  pub async fn elements(
    self: &Arc<Self>,
    did: &str,
    wid: &str,
    element_type: &str,
  ) -> Result<Vec<ElementInfo>> {
    let icon = match element_type {
      "" => "",
      kind => tab_icon(kind).ok_or_else(|| failed("The browser does not verify this tab type"))?,
    };
    let job = self.open_document(did, wid, None, View::TabStrip).await?;
    let tabs = job
      .tabs(did, wid, icon)
      .await
      .map_err(|error| job.explain(error))?;
    Ok(
      tabs
        .into_iter()
        .map(|tab| ElementInfo {
          id: tab.id,
          name: tab.name,
          element_type: tab_type(&tab.icon).into(),
          data_type: String::new(),
        })
        .collect(),
    )
  }
}

impl Job<'_> {
  async fn tabs(&self, did: &str, wid: &str, icon: &str) -> Result<Vec<Tab>> {
    let initial = self.read_tabs(did, wid, icon, Value::Null).await?;
    let original_tab = if initial.root && initial.folders.is_empty() {
      None
    } else {
      Some(self.driver()?.current_url().await.map_err(from_driver)?)
    };
    let root = if initial.root {
      initial
    } else {
      self.open_root_tabs().await?;
      self.read_tabs(did, wid, icon, json!("")).await?
    };
    let mut tabs = root.elements;
    let mut pending: Vec<_> = root
      .folders
      .into_iter()
      .rev()
      .map(|folder| vec![folder])
      .collect();
    let mut visited = HashSet::new();
    while let Some(path) = pending.pop() {
      let id = &path.last().expect("folder path").id;
      if !visited.insert(id.clone()) {
        return Err(failed("the same tab folder appeared more than once"));
      }
      let mut contents = None;
      for folder in &path {
        let target = self
          .element(FOLDER, vec![json!(folder.id)], WAIT)
          .await?
          .ok_or_else(|| failed("a tab folder did not become visible"))?;
        self
          .driver()?
          .action_chain()
          .double_click_element(&target)
          .perform()
          .await
          .map_err(from_driver)?;
        contents = Some(
          self
            .read_tabs(
              did,
              wid,
              icon,
              json!({"id": folder.id, "name": folder.name}),
            )
            .await?,
        );
      }
      let contents = contents.expect("opened a folder");
      tabs.extend(contents.elements);
      for folder in contents.folders.into_iter().rev() {
        let mut next = path.clone();
        next.push(folder);
        pending.push(next);
      }
      self.open_root_tabs().await?;
      self.read_tabs(did, wid, icon, json!("")).await?;
    }
    if let Some(original_tab) = original_tab
      && self.driver()?.current_url().await.map_err(from_driver)? != original_tab
    {
      self
        .driver()?
        .goto(original_tab.as_str())
        .await
        .map_err(from_driver)?;
    }
    Ok(tabs)
  }

  async fn open_root_tabs(&self) -> Result<()> {
    let home = self
      .element(HOME, vec![], WAIT)
      .await?
      .ok_or_else(|| failed("Onshape did not show the All tabs control"))?;
    home.click().await.map_err(from_driver)
  }

  async fn read_tabs(&self, did: &str, wid: &str, icon: &str, folder: Value) -> Result<TabList> {
    let label = folder
      .get("name")
      .and_then(Value::as_str)
      .unwrap_or("the workspace");
    let rows = self
      .wait(
        READ,
        vec![json!(did), json!(wid), folder.clone(), json!(icon)],
        WAIT,
      )
      .await?
      .ok_or_else(|| failed(format!("Onshape did not show the tab list for {label}")))?;
    if let Some(reason) = rows.as_str() {
      return Err(failed(reason));
    }
    serde_json::from_value(rows).map_err(|_| failed("unexpected workspace tab list"))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn names_tab_types_like_the_api() {
    assert_eq!(tab_icon("ASSEMBLY"), Some("assembly"));
    assert_eq!(tab_icon("DRAWING"), None);
    assert_eq!(tab_type("feature-studio-element"), "FEATURESTUDIO");
    assert_eq!(tab_type("something-new"), "something-new");
  }
}
