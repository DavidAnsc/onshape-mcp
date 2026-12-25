//! Tools for documents and their tabs.

use serde_json::json;

use super::{Args, Context, text_or};
use crate::analysis::count;
use crate::api::documents::{DocumentInfo, DocumentManager, ElementInfo};
use crate::browser::ListedDocument;
use crate::error::{Error, Result};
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

const OWNED: &str = "Owned by me";
const SHARED: &str = "Shared with me";
const EVERY: usize = u32::MAX as usize;
const LISTED: &str = "Browser document list, from what you own and what is shared with you. \
  Documents inside folders may be missing.";

fn limit(args: &Args) -> usize {
  let limit = args.at("limit").as_u64().unwrap_or(20);
  usize::try_from(limit).unwrap_or(EVERY).min(EVERY)
}

fn describe_listed(document: &ListedDocument) -> String {
  let mut text = format!("**{}**\n  ID: {}", document.name, document.id);
  if !document.workspace.is_empty() {
    text.push_str(&format!("\n  Workspace ID: {}", document.workspace));
  }
  text.push_str(&format!("\n  Modified: {}", document.modified_at));
  if !document.modified_by.is_empty() {
    text.push_str(&format!(" by {}", document.modified_by));
  }
  text
}

async fn list_in_browser(context: &Context, args: &Args) -> Result<String> {
  let views: &[&str] = match text_or(args, "filterType", "all") {
    "owned" => &[OWNED],
    "created" => &["Created by me"],
    "shared" => &[SHARED],
    _ => &[OWNED, SHARED],
  };
  let by_name = text_or(args, "sortBy", "modifiedAt") == "name";
  let ascending = text_or(args, "sortOrder", "desc") == "asc";
  let limit = limit(args);
  let most = if by_name || ascending { EVERY } else { limit };
  let mut documents = context.browser.documents(views, most).await?;
  if by_name {
    documents.sort_by_key(|document| std::cmp::Reverse(document.name.to_lowercase()));
  }
  if ascending {
    documents.reverse();
  }
  documents.truncate(limit);
  if documents.is_empty() {
    return Ok(format!("No documents found\n\n{LISTED}"));
  }
  let list: Vec<String> = documents.iter().map(describe_listed).collect();
  Ok(format!(
    "Found {} document(s):\n\n{}\n\n{LISTED}",
    documents.len(),
    list.join("\n\n")
  ))
}

async fn find_in_browser(context: &Context, did: &str) -> Result<ListedDocument> {
  let documents = context.browser.documents(&[OWNED, SHARED], EVERY).await?;
  let found = documents.into_iter().find(|document| document.id == did);
  found.ok_or_else(|| {
    Error::value(
      "the document isn't in the browser's lists of what you own or what is shared with you",
    )
  })
}

pub async fn list(context: &Context, args: &Args) -> Result<String> {
  if !context.client.api_enabled() {
    return list_in_browser(context, args).await;
  }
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
  if !context.client.api_enabled() {
    let mut found = context.browser.documents(&[OWNED, SHARED], EVERY).await?;
    found.retain(|d| d.name.to_lowercase().contains(&query.to_lowercase()));
    found.truncate(limit(args));
    let note = format!("{LISTED} Only names were searched, not descriptions.");
    if found.is_empty() {
      return Ok(format!("No documents found matching '{query}'\n\n{note}"));
    }
    let list: Vec<String> = found.iter().map(describe_listed).collect();
    return Ok(format!(
      "Found {} document(s) matching '{query}':\n\n{}\n\n{note}",
      found.len(),
      list.join("\n\n")
    ));
  }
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
  if !context.client.api_enabled() {
    let document = find_in_browser(context, args.need_text("documentId")?).await?;
    return Ok(format!(
      "{}\n\nAPI access adds the owner, creation date, description and visibility.",
      describe_listed(&document)
    ));
  }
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
  if !context.client.api_enabled() {
    return summarize_in_browser(context, did).await;
  }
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

async fn summarize_in_browser(context: &Context, did: &str) -> Result<String> {
  let document = find_in_browser(context, did).await?;
  if document.workspace.is_empty() {
    return Err(Error::value(
      "the document opens a version, so its workspace isn't known",
    ));
  }
  let elements = context
    .browser
    .elements(did, &document.workspace, "")
    .await?;
  let mut lines = vec![
    describe_listed(&document),
    format!("  Elements: {}", elements.len()),
  ];
  for (kind, count) in count(elements.iter().map(|element| &element.element_type)) {
    lines.push(format!("    - {kind}: {count}"));
  }
  lines.push(
    "\nThis is the workspace that the document opens with. API access lists the others.".into(),
  );
  Ok(lines.join("\n"))
}

pub async fn find_part_studios(context: &Context, args: &Args) -> Result<String> {
  let (did, wid) = (
    args.need_text("documentId")?,
    args.need_text("workspaceId")?,
  );
  let pattern = args.text("namePattern");
  let mut found = if !context.browser.is_configured() && context.client.api_enabled() {
    DocumentManager(&context.client)
      .get_elements(did, wid, "PARTSTUDIO")
      .await?
  } else {
    context.browser.elements(did, wid, "PARTSTUDIO").await?
  };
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
  let normalized = kind.replace(' ', "").to_uppercase();
  let known = normalized.is_empty() || crate::browser::tab_icon(&normalized).is_some();
  let browser = !context.client.api_enabled() && known;
  let elements = if browser {
    context.browser.elements(did, wid, &normalized).await?
  } else {
    DocumentManager(&context.client)
      .get_elements(did, wid, kind)
      .await?
  };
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
  let note = if browser {
    "\n\nBrowser tab listing. API access adds data-type metadata."
  } else {
    ""
  };
  Ok(format!(
    "Found {} element(s){of_type}:\n\n{}{note}",
    elements.len(),
    list.join("\n\n")
  ))
}

pub async fn create(context: &Context, args: &Args) -> Result<String> {
  let description = args.at("description").as_str();
  let is_public = args.get("isPublic").is_none_or(truthy);
  if !context.client.api_enabled() {
    let name = args.need_text("name")?;
    let (document, workspace) = context.browser.create_document(name).await?;
    let mut text = format!(
      "Created document '{name}'\nDocument ID: {document}\nWorkspace ID: {workspace}\nIt has a \
       first Part Studio and assembly, and the visibility that your Onshape plan gives new \
       documents."
    );
    if description.is_some_and(|text| !text.is_empty()) || args.contains_key("isPublic") {
      text.push_str(" Setting the description or visibility needs API access.");
    }
    return Ok(text);
  }
  let document = DocumentManager(&context.client)
    .create_document(args.need_text("name")?, description, is_public)
    .await?;
  Ok(format!(
    "Created document '{}'\nDocument ID: {}\nUse this ID with other commands to work with this \
     document.",
    document.name, document.id
  ))
}
