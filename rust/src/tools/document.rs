//! Tools for documents and their tabs.

use serde_json::json;

use super::{Args, Context, text_or};
use crate::analysis::count;
use crate::api::documents::{DocumentInfo, DocumentManager, ElementInfo};
use crate::error::Result;
use crate::json::{Json, truthy};
use crate::pyfmt;

fn owner(document: &DocumentInfo) -> &str {
  let name = document.owner_name.as_deref();
  name
    .filter(|name| !name.is_empty())
    .unwrap_or(&document.owner_id)
}

fn description(document: &DocumentInfo, indent: &str) -> String {
  match document.description.as_deref() {
    None | Some("") => String::new(),
    Some(text) => format!("\n{indent}Description: {text}"),
  }
}

pub async fn list(context: &Context, args: &Args) -> Result<String> {
  let filter = match text_or(args, "filterType", "all") {
    "owned" => Some("1"),
    "created" => Some("4"),
    "shared" => Some("5"),
    _ => None,
  };
  let default_limit = json!(20);
  let documents = DocumentManager(&context.client)
    .list_documents(
      filter,
      text_or(args, "sortBy", "modifiedAt"),
      text_or(args, "sortOrder", "desc"),
      args.get("limit").unwrap_or(&default_limit),
    )
    .await?;
  if documents.is_empty() {
    return Ok("No documents found".into());
  }
  let list: Vec<String> = documents
    .iter()
    .map(|document| {
      format!(
        "**{}**\n  ID: {}\n  Modified: {}\n  Owner: {}{}",
        document.name,
        document.id,
        document.modified_at,
        owner(document),
        description(document, "  ")
      )
    })
    .collect();
  let list = list.join("\n\n");
  Ok(format!("Found {} document(s):\n\n{list}", documents.len()))
}

pub async fn search(context: &Context, args: &Args) -> Result<String> {
  let query = args.need_text("query")?;
  let default_limit = json!(20);
  let limit = args.get("limit").unwrap_or(&default_limit);
  let manager = DocumentManager(&context.client);
  let documents = manager.search_documents(query, limit).await?;
  if documents.is_empty() {
    return Ok(format!("No documents found matching '{query}'"));
  }
  let list: Vec<String> = documents
    .iter()
    .map(|d| {
      format!(
        "**{}**\n  ID: {}\n  Modified: {}",
        d.name, d.id, d.modified_at
      )
    })
    .collect();
  Ok(format!(
    "Found {} document(s) matching '{query}':\n\n{}",
    documents.len(),
    list.join("\n\n")
  ))
}

pub async fn get(context: &Context, args: &Args) -> Result<String> {
  let manager = DocumentManager(&context.client);
  let document = manager.get_document(args.need_text("documentId")?).await?;
  Ok(format!(
    "**{}**\nID: {}\nCreated: {}\nModified: {}\nOwner: {}\nPublic: {}{}",
    document.name,
    document.id,
    document.created_at,
    document.modified_at,
    owner(&document),
    pyfmt::repr(&document.public.into()),
    description(&document, "")
  ))
}

pub async fn summarize(context: &Context, args: &Args) -> Result<String> {
  let did = args.need_text("documentId")?;
  let manager = DocumentManager(&context.client);
  let document = manager.get_document(did).await?;
  let workspaces = manager.get_workspaces(did).await?;
  let mut lines = vec![
    format!("**{}**", document.name),
    format!("ID: {}", document.id),
    format!("Modified: {}", document.modified_at),
    String::new(),
    format!("Workspaces: {}", workspaces.len()),
  ];
  for workspace in &workspaces {
    let elements = manager.get_elements(did, &workspace.id, "").await?;
    lines.push(format!("\n**Workspace: {}**", workspace.name));
    lines.push(format!("  ID: {}", workspace.id));
    lines.push(format!("  Elements: {}", elements.len()));
    if !elements.is_empty() {
      lines.push("  Element types:".into());
    }
    for (kind, count) in count(elements.iter().map(|element| &element.element_type)) {
      lines.push(format!("    - {kind}: {count}"));
    }
  }
  Ok(lines.join("\n"))
}

pub async fn find_part_studios(context: &Context, args: &Args) -> Result<String> {
  let (did, wid) = (
    args.need_text("documentId")?,
    args.need_text("workspaceId")?,
  );
  let pattern = args.text("namePattern");
  let manager = DocumentManager(&context.client);
  let mut found = manager.get_elements(did, wid, "PARTSTUDIO").await?;
  found.retain(|tab| {
    let name = tab.name.to_lowercase();
    name.contains(&pattern.to_lowercase())
  });
  let matching = if pattern.is_empty() {
    String::new()
  } else {
    format!(" matching '{pattern}'")
  };
  if found.is_empty() {
    return Ok(format!("No Part Studios found{matching}"));
  }
  let list: Vec<String> = found
    .iter()
    .map(|tab| format!("- **{}** (ID: {})", tab.name, tab.id))
    .collect();
  Ok(format!(
    "Found {} Part Studio(s){matching}:\n\n{}",
    found.len(),
    list.join("\n")
  ))
}

pub async fn get_elements(context: &Context, args: &Args) -> Result<String> {
  let (did, wid) = (
    args.need_text("documentId")?,
    args.need_text("workspaceId")?,
  );
  let kind = args.text("elementType");
  let manager = DocumentManager(&context.client);
  let elements = manager.get_elements(did, wid, kind).await?;
  let of_type = if kind.is_empty() {
    String::new()
  } else {
    format!(" of type '{kind}'")
  };
  if elements.is_empty() {
    return Ok(format!("No elements found{of_type}"));
  }
  let describe = |element: &ElementInfo| {
    let mut text = format!(
      "**{}**\n  ID: {}\n  Type: {}",
      element.name, element.id, element.element_type
    );
    if !element.data_type.is_empty() {
      text.push_str(&format!("\n  Data Type: {}", element.data_type));
    }
    text
  };
  let list: Vec<String> = elements.iter().map(describe).collect();
  Ok(format!(
    "Found {} element(s){of_type}:\n\n{}",
    elements.len(),
    list.join("\n\n")
  ))
}

pub async fn create(context: &Context, args: &Args) -> Result<String> {
  let description = args.at("description").as_str();
  let is_public = args.get("isPublic").is_none_or(truthy);
  let document = DocumentManager(&context.client)
    .create_document(args.need_text("name")?, description, is_public)
    .await?;
  Ok(format!(
    "Created document '{}'\nDocument ID: {}\nUse this ID with other commands to work with this \
     document.",
    document.name, document.id
  ))
}
