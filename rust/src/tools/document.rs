//! Tools for documents and their tabs.

use serde_json::json;

use super::{Args, Context, text_or};
use crate::api::documents::{DocumentInfo, DocumentManager};
use crate::error::Error;

fn describe(document: &DocumentInfo) -> String {
  let owner = document
    .owner_name
    .as_deref()
    .filter(|name| !name.is_empty());
  let mut text = format!(
    "**{}**\n  ID: {}\n  Modified: {}\n  Owner: {}",
    document.name,
    document.id,
    document.modified_at,
    owner.unwrap_or(&document.owner_id)
  );
  if let Some(description) = document
    .description
    .as_deref()
    .filter(|text| !text.is_empty())
  {
    text.push_str(&format!("\n  Description: {description}"));
  }
  text
}

pub async fn list_documents(context: &Context, args: &Args) -> String {
  let filter = match text_or(args, "filterType", "all") {
    "owned" => Some("1"),
    "created" => Some("4"),
    "shared" => Some("5"),
    _ => None,
  };
  let sort_by = text_or(args, "sortBy", "modifiedAt");
  let sort_order = text_or(args, "sortOrder", "desc");
  let default_limit = json!(20);
  let limit = args.get("limit").unwrap_or(&default_limit);
  let manager = DocumentManager(&context.client);
  match manager
    .list_documents(filter, sort_by, sort_order, limit)
    .await
  {
    Ok(documents) if documents.is_empty() => "No documents found".into(),
    Ok(documents) => {
      let list: Vec<String> = documents.iter().map(describe).collect();
      format!(
        "Found {} document(s):\n\n{}",
        documents.len(),
        list.join("\n\n")
      )
    }
    Err(Error::Http { status, .. }) => {
      format!("Error listing documents: API returned {status}. Please check your API credentials.")
    }
    Err(error) => format!("Error listing documents: {error}"),
  }
}
