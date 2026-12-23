//! Exports to other file formats.

use std::path::Path;

use serde_json::{Value, json};

use super::Ids;
use super::client::OnshapeClient;
use crate::error::Result;

pub struct ExportManager<'a>(pub &'a OnshapeClient);

impl ExportManager<'_> {
  /// Start an export of "partstudios" or "assemblies".
  pub async fn export(
    &self,
    kind: &str,
    (did, wid, eid): Ids<'_>,
    format: &str,
    part_id: &str,
  ) -> Result<Value> {
    let format = format.to_uppercase();
    let mut data = json!({"formatName": format, "storeInDocument": false});
    // An STL file doesn't say what its units are, and 3D printing software assumes millimeters.
    if format == "STL" {
      data["specifyUnits"] = true.into();
      data["unit"] = "millimeter".into();
    }
    if !part_id.is_empty() {
      data["partIds"] = part_id.into();
    }
    let path = format!("/api/v11/{kind}/d/{did}/w/{wid}/e/{eid}/translations");
    self.0.post(&path, Some(&data), &[]).await
  }

  pub async fn get_translation_status(&self, translation_id: &str) -> Result<Value> {
    let path = format!("/api/v6/translations/{translation_id}");
    self.0.get(&path, &[]).await
  }

  /// Save a finished export, returning its size in bytes.
  pub async fn download(&self, did: &str, file_id: &str, output: &Path) -> Result<u64> {
    let path = format!("/api/v6/documents/d/{did}/externaldata/{file_id}");
    self.0.download(&path, output).await
  }
}
