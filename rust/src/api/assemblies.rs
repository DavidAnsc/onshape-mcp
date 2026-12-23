//! Assembly requests.

use serde_json::Value;

use super::client::{OnshapeClient, Params};
use crate::error::Result;

pub struct AssemblyManager<'a>(pub &'a OnshapeClient);

impl AssemblyManager<'_> {
  /// Get the definition of an assembly, as it is now or at a past state.
  pub async fn get_assembly_definition(
    &self,
    did: &str,
    wid: &str,
    eid: &str,
    params: Params<'_>,
    microversion: Option<&str>,
  ) -> Result<Value> {
    let state = microversion.map_or(format!("w/{wid}"), |id| format!("m/{id}"));
    self
      .0
      .get(
        &format!("/api/v9/assemblies/d/{did}/{state}/e/{eid}"),
        params,
      )
      .await
  }
}
