//! The tools themselves. Each function takes the arguments of one tool, already checked
//! against its schema, and reports failures as text like the Python version does.

pub mod document;
pub mod errors;
pub mod section;

use rmcp::model::ContentBlock;
use serde_json::{Map, Value};
use tokio::sync::Semaphore;

use crate::api::client::OnshapeClient;
use crate::error::{Error, Result};
use crate::json::Json;

pub type Args = Map<String, Value>;
pub type Content = Vec<ContentBlock>;

pub struct Context {
  pub client: OnshapeClient,
  /// Lets one job at a time draw or intersect geometry, which needs a lot of memory.
  pub heavy: Semaphore,
}

impl Context {
  /// Run something slow off the event loop.
  pub async fn heavy<T: Send + 'static>(
    &self,
    job: impl FnOnce() -> T + Send + 'static,
  ) -> Result<T> {
    let _permit = self.heavy.acquire().await.expect("never closed");
    let result = tokio::task::spawn_blocking(job).await;
    result.map_err(|error| Error::other("RuntimeError", error.to_string()))
  }
}

/// The document, workspace and element that most tools work on.
pub fn ids(args: &Args) -> Result<(&str, &str, &str)> {
  Ok((
    args.need_text("documentId")?,
    args.need_text("workspaceId")?,
    args.need_text("elementId")?,
  ))
}

/// Text that may be left out.
pub fn text_or<'a>(args: &'a Args, key: &str, default: &'a str) -> &'a str {
  args.at(key).as_str().unwrap_or(default)
}

/// An error is for what the Python version doesn't catch itself.
pub async fn call(context: &Context, name: &str, args: &Args) -> Result<Content> {
  match name {
    "list_documents" => Ok(vec![ContentBlock::text(
      document::list_documents(context, args).await,
    )]),
    "capture_section_screenshot" => Ok(section::capture(context, args).await),
    _ => Err(Error::value(format!("Unknown tool: {name}"))),
  }
}
