use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use super::{Browser, failed};
use crate::analysis::Names;
use crate::api::Ids;
use crate::error::Result;
use crate::json::Json;

const READ: &str = include_str!("read_parts.js");

impl Browser {
  pub async fn parts(self: &Arc<Self>, ids: Ids<'_>) -> Result<Value> {
    let job = self.open_tree(ids).await?;
    job.verify_element(ids, "partstudio").await?;
    let result = job
      .wait(READ, vec![], Duration::from_secs(8))
      .await
      .map_err(|error| job.explain(error))?
      .ok_or_else(|| failed("Onshape did not show a readable Parts list"))?;
    if let Some(reason) = result.as_str() {
      return Err(failed(reason));
    }
    if !result.is_array() {
      return Err(failed("unexpected Parts list"));
    }
    Ok(result)
  }

  /// The names of the parts by ID.
  pub async fn part_names(self: &Arc<Self>, ids: Ids<'_>) -> Result<Names> {
    let parts = self.parts(ids).await?;
    let parts = parts.as_array().into_iter().flatten();
    Ok(
      parts
        .map(|part| (part.text("partId").into(), part.text("name").into()))
        .collect(),
    )
  }
}
