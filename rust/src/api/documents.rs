//! Document management.

use serde_json::Value;

use super::client::OnshapeClient;
use crate::error::Result;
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
}
