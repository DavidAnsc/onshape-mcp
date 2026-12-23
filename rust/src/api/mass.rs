//! Read the mass and center of gravity Onshape calculates. Kilograms and meters.

use serde_json::Value;

use super::Ids;
use super::client::OnshapeClient;
use super::partstudio::source_params;
use crate::analysis::assembly_parts::PartSource;
use crate::error::Result;
use crate::json::Json;

pub struct MassManager<'a>(pub &'a OnshapeClient);

impl MassManager<'_> {
  /// Get the mass properties of a whole assembly.
  pub async fn get_assembly(&self, (did, wid, eid): Ids<'_>) -> Result<Value> {
    let path = format!("/api/v10/assemblies/d/{did}/w/{wid}/e/{eid}/massproperties");
    let response = self.0.get(&path, &[]).await?;
    Ok(
      response
        .at("bodies")
        .get("-all-")
        .cloned()
        .unwrap_or(response),
    )
  }

  /// Get the mass properties of parts in a Part Studio by part ID: all, or just some.
  pub async fn get_parts(&self, source: &PartSource, part_ids: &[&str]) -> Result<Value> {
    let mut params = vec![("massAsGroup", "false".to_string())];
    params.extend(part_ids.iter().map(|id| ("partId", id.to_string())));
    params.extend(source_params(source));
    let path = format!(
      "/api/v10/partstudios/d/{}/{}/e/{}/massproperties",
      source.document_id, source.state, source.element_id
    );
    let response = self.0.get(&path, &params).await?;
    Ok(response.at("bodies").clone())
  }
}
