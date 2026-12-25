//! The models that the browser exported, for tools that work on their shape.

use std::sync::Arc;

use serde_json::Value;

use super::Context;
use crate::analysis::exported::{Geometry, read};
use crate::analysis::folders::Tree;
use crate::api::Ids;
use crate::browser::{ExportedFile, Job};
use crate::error::{Error, Result};

/// How the IDs of these states start, which only this server knows.
const STATE: &str = "browser-";
/// How many states to remember, for comparing them. Only the last keeps its shape.
const MOST_STATES: usize = 10;

/// A tab as it was when the browser exported it.
#[derive(Clone)]
pub struct Model {
  pub state: String,
  element: [String; 3],
  /// Like the assembly definitions of Onshape's API, with what the export has of them.
  pub definition: Arc<Value>,
  /// The features or mates in the tab's list.
  pub features: Arc<Value>,
  geometry: Option<Arc<Geometry>>,
}

impl Model {
  pub fn geometry(&self) -> Result<&Arc<Geometry>> {
    self.geometry.as_ref().ok_or_else(|| forgotten(&self.state))
  }
}

fn forgotten(state: &str) -> Error {
  Error::value(format!(
    "the state {state} isn't kept any more, because only the last export is. Start again without a \
     state"
  ))
}

/// Export a tab now. `icon` is "partstudio" or "assembly".
pub async fn export(context: &Context, ids: Ids<'_>, icon: &str, hidden: bool) -> Result<Model> {
  let exported = context.browser.export_model(ids, icon, hidden).await?;
  remember(context, ids, exported).await
}

/// Export the tab that a job has open.
pub async fn export_open(
  context: &Context,
  job: &Job<'_>,
  ids: Ids<'_>,
  icon: &str,
) -> Result<Model> {
  let exported = job.export_model(ids, icon, true).await?;
  remember(context, ids, exported).await
}

async fn remember(
  context: &Context,
  ids: Ids<'_>,
  (tree, file): (Tree, ExportedFile),
) -> Result<Model> {
  let features = Arc::new(tree.feature_list());
  let name = file.path.file_stem().unwrap_or_default();
  let name = name.to_string_lossy().replace("onshape-mcp-", "");
  let model = context
    .heavy(move || read(&std::fs::read(&file.path)?, &tree))
    .await??;
  let model = Model {
    state: format!("{STATE}{name}"),
    element: [ids.0, ids.1, ids.2].map(String::from),
    definition: Arc::new(model.definition),
    features,
    geometry: Some(Arc::new(model.geometry)),
  };
  let mut models = context.models.lock().expect("never poisoned");
  for old in models.iter_mut() {
    old.geometry = None;
  }
  models.push_back(model.clone());
  if models.len() > MOST_STATES {
    models.pop_front();
  }
  Ok(model)
}

/// Find an earlier export of a tab.
pub fn find(context: &Context, ids: Ids<'_>, state: &str) -> Result<Model> {
  let models = context.models.lock().expect("never poisoned");
  let found = models
    .iter()
    .find(|model| model.state == state && model.element == [ids.0, ids.1, ids.2]);
  found.cloned().ok_or_else(|| {
    if state.starts_with(STATE) {
      forgotten(state)
    } else {
      Error::value(format!("reading the state {state} needs API access"))
    }
  })
}
