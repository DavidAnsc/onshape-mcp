//! Document management.

use serde_json::{Value, json};

use super::Ids;
use super::client::OnshapeClient;
use crate::error::{Error, Result};
use crate::json::{Json, truthy};
use crate::pyfmt;

pub struct DocumentInfo {
  pub id: String,
  pub name: String,
  pub created_at: String,
  pub modified_at: String,
  pub owner_id: String,
  pub owner_name: Option<String>,
  pub public: bool,
  pub description: Option<String>,
}

impl DocumentInfo {
  /// None if anything a document must have is missing.
  fn parse(data: &Value) -> Option<Self> {
    let text = |key: &str| data.at(key).as_str().map(String::from);
    let owner = data.at("owner");
    Some(Self {
      id: text("id")?,
      name: text("name")?,
      created_at: timestamp(data.text("createdAt"))?,
      modified_at: timestamp(data.text("modifiedAt"))?,
      owner_id: owner.text("id").into(),
      owner_name: owner.at("name").as_str().map(String::from),
      public: truthy(data.at("public")),
      description: text("description"),
    })
  }
}

pub struct WorkspaceInfo {
  pub id: String,
  pub name: String,
}

/// A tab, such as a Part Studio or an assembly.
pub struct ElementInfo {
  pub id: String,
  pub name: String,
  pub element_type: String,
  pub data_type: String, // empty if there is none
}

/// Rewrite an ISO timestamp the way Python prints a `datetime`.
pub fn timestamp(text: &str) -> Option<String> {
  let (date, rest) = text.split_once(['T', ' '])?;
  let zone_at = rest.find(['Z', '+', '-']).unwrap_or(rest.len());
  let (time, zone) = rest.split_at(zone_at);
  let (clock, fraction) = time.split_once('.').unwrap_or((time, ""));
  let digits = |text: &str, lengths: &[usize]| {
    let parts: Vec<&str> = text.split(['-', ':']).collect();
    parts.len() == lengths.len()
      && parts
        .iter()
        .zip(lengths)
        .all(|(p, &n)| p.len() == n && p.bytes().all(|b| b.is_ascii_digit()))
  };
  if !digits(date, &[4, 2, 2]) || !digits(clock, &[2, 2, 2]) {
    return None;
  }
  let mut out = format!("{date} {clock}");
  if fraction.bytes().any(|b| b != b'0') {
    out.push_str(&format!(".{:0<6.6}", fraction));
  }
  match zone {
    "" => {}
    "Z" => out.push_str("+00:00"),
    zone if zone.len() == 5 => out.push_str(&format!("{}:{}", &zone[..3], &zone[3..])),
    zone => out.push_str(zone),
  }
  Some(out)
}

pub struct DocumentManager<'a>(pub &'a OnshapeClient);

impl DocumentManager<'_> {
  pub async fn list_documents(
    &self,
    filter: Option<&str>,
    sort_by: &str,
    sort_order: &str,
    limit: &Value,
  ) -> Result<Vec<DocumentInfo>> {
    let mut params = vec![
      ("sortColumn", sort_by.to_string()),
      ("sortOrder", sort_order.to_string()),
      ("limit", pyfmt::str(limit)),
      ("offset", "0".into()),
    ];
    if let Some(filter) = filter {
      params.push(("filter", filter.into()));
    }
    let response = self.0.get("/api/v6/documents", &params).await?;
    Ok(
      response
        .list("items")
        .iter()
        .filter_map(DocumentInfo::parse)
        .collect(),
    )
  }

  pub async fn search_documents(&self, query: &str, limit: &Value) -> Result<Vec<DocumentInfo>> {
    let params = [("q", query.to_string()), ("limit", pyfmt::str(limit))];
    let response = self.0.get("/api/v6/documents", &params).await?;
    let items = response.list("items").iter();
    Ok(items.filter_map(DocumentInfo::parse).collect())
  }

  pub async fn get_document(&self, did: &str) -> Result<DocumentInfo> {
    let response = self.0.get(&format!("/api/v6/documents/{did}"), &[]).await?;
    read_document(&response)
  }

  pub async fn get_workspaces(&self, did: &str) -> Result<Vec<WorkspaceInfo>> {
    let path = format!("/api/v6/documents/d/{did}/workspaces");
    let response = self.0.get(&path, &[]).await?;
    let mut workspaces = Vec::new();
    for item in response.as_array().into_iter().flatten() {
      workspaces.push(WorkspaceInfo {
        id: item.need_text("id")?.into(),
        name: item.need_text("name")?.into(),
      });
    }
    Ok(workspaces)
  }

  /// List the tabs in a workspace, or just those of one type ("PARTSTUDIO" or "Part Studio").
  pub async fn get_elements(
    &self,
    did: &str,
    wid: &str,
    element_type: &str,
  ) -> Result<Vec<ElementInfo>> {
    let path = format!("/api/v6/documents/d/{did}/w/{wid}/elements");
    let response = self.0.get(&path, &[]).await?;
    let normalized = |text: &str| text.replace(' ', "").to_uppercase();
    let mut elements = Vec::new();
    for item in response.as_array().into_iter().flatten() {
      let found = item.text("type");
      if !element_type.is_empty() && normalized(found) != normalized(element_type) {
        continue;
      }
      elements.push(ElementInfo {
        id: item.need_text("id")?.into(),
        name: item.need_text("name")?.into(),
        element_type: item.get("type").map_or("UNKNOWN", |_| found).into(),
        data_type: item.text("dataType").into(),
      });
    }
    Ok(elements)
  }

  pub async fn create_document(
    &self,
    name: &str,
    description: Option<&str>,
    is_public: bool,
  ) -> Result<DocumentInfo> {
    let mut data = json!({"name": name});
    if let Some(description) = description {
      data["description"] = description.into();
    }
    data["isPublic"] = is_public.into();
    let response = self.0.post("/api/v10/documents", Some(&data), &[]).await?;
    read_document(&response)
  }

  /// Get the ID of a workspace's current state.
  pub async fn get_current_microversion(&self, did: &str, wid: &str) -> Result<String> {
    let path = format!("/api/v6/documents/d/{did}/w/{wid}/currentmicroversion");
    let response = self.0.get(&path, &[]).await?;
    Ok(response.need_text("microversion")?.into())
  }

  /// Save the workspace's current state as a named version, which can't be edited.
  pub async fn create_version(
    &self,
    did: &str,
    wid: &str,
    name: &str,
    description: &str,
  ) -> Result<Value> {
    let data = json!({
      "documentId": did,
      "workspaceId": wid,
      "name": name,
      "description": description,
    });
    let path = format!("/api/v6/documents/d/{did}/versions");
    self.0.post(&path, Some(&data), &[]).await
  }

  /// Get a workspace's edit history, with the state ID after each edit, newest first.
  pub async fn get_history(&self, did: &str, wid: &str) -> Result<Vec<Value>> {
    let path = format!("/api/v6/documents/d/{did}/w/{wid}/documenthistory");
    match self.0.get(&path, &[]).await? {
      Value::Array(entries) => Ok(entries),
      _ => Ok(Vec::new()),
    }
  }

  /// Put one tab back to an earlier state, leaving the document's other tabs alone.
  pub async fn restore_element(&self, (did, wid, eid): Ids<'_>, microversion: &str) -> Result<()> {
    let data = json!({
      "defaultRestoreStrategy": "KEEP",
      "elementIdToStrategyOverride": {eid: "REPLACE"},
    });
    let path = format!("/api/v6/documents/{did}/w/{wid}/restore/m/{microversion}");
    self.0.post(&path, Some(&data), &[]).await.map(drop)
  }
}

fn read_document(response: &Value) -> Result<DocumentInfo> {
  DocumentInfo::parse(response)
    .ok_or_else(|| Error::value("Onshape's answer doesn't describe a document"))
}
