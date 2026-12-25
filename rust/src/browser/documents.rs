use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::json;

use super::{Browser, SITE, View, failed};
use crate::error::Result;

pub(super) const STATE: &str = "
  if (location.pathname === '/signin') return 'sign in';
  return document.querySelector('.document-filter-item.selected') ? 'list' : null;
";

const READ: &str = include_str!("read_documents.js");
const WAIT: Duration = Duration::from_secs(20);

/// A document as the page lists it.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListedDocument {
  pub id: String,
  pub name: String,
  /// The workspace that the document opens with, or empty if it opens a version.
  pub workspace: String,
  /// As the page words it, such as "9:43 PM Yesterday".
  pub modified_at: String,
  #[serde(default)]
  pub modified_by: String,
}

impl Browser {
  /// List the documents of some of the page's views, last modified first, with at most `most` each.
  pub async fn documents(
    self: &Arc<Self>,
    views: &[&str],
    most: usize,
  ) -> Result<Vec<ListedDocument>> {
    let address = format!("{SITE}/documents");
    let job = self.open_page(address, View::Documents).await?;
    let mut documents: Vec<ListedDocument> = Vec::new();
    for view in views {
      let rows = job
        .wait(READ, vec![json!(view), json!(most)], WAIT)
        .await
        .map_err(|error| job.explain(error))?
        .ok_or_else(|| failed(format!("Onshape did not show a complete \"{view}\" list")))?;
      if let Some(reason) = rows.as_str() {
        return Err(failed(reason));
      }
      let rows: Vec<ListedDocument> =
        serde_json::from_value(rows).map_err(|_| failed("unexpected document list"))?;
      for row in rows {
        if !documents.iter().any(|known| known.id == row.id) {
          documents.push(row);
        }
      }
    }
    Ok(documents)
  }
}
