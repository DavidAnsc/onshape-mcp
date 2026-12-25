use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use super::{Browser, View, failed};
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

impl Browser {
  pub async fn variables(self: &Arc<Self>, (did, wid, eid): Ids<'_>) -> Result<Vec<Value>> {
    let job = self
      .open_document(did, wid, Some(eid), View::VariableStudio)
      .await?;
    let result = job
      .wait(
        READ,
        vec![json!(did), json!(wid), json!(eid)],
        Duration::from_secs(8),
      )
      .await
      .map_err(|error| job.explain(error))?
      .ok_or_else(|| failed("Onshape did not show a complete Variable Studio table"))?;
    if let Some(reason) = result.as_str() {
      return Err(failed(reason));
    }
    serde_json::from_value(result).map_err(|_| failed("unexpected Variable Studio table"))
  }
}
