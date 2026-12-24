//! Assembly requests.

use serde_json::{Value, json};

use super::client::{OnshapeClient, Params};
use super::{Ids, quote};
use crate::analysis::geometry::Mat4;
use crate::analysis::hole_fit::encoded_configuration;
use crate::error::{Error, Result};
use crate::json::Json;

pub struct AssemblyManager<'a>(pub &'a OnshapeClient);

/// The workspace as it is now, or a past state.
fn state_path((did, wid, eid): Ids<'_>, microversion: Option<&str>) -> String {
  let state = microversion.map_or(format!("w/{wid}"), |id| format!("m/{id}"));
  format!("/api/v9/assemblies/d/{did}/{state}/e/{eid}")
}

impl AssemblyManager<'_> {
  pub async fn inspect_definition(
    &self,
    did: &str,
    state: &str,
    eid: &str,
    configuration: &str,
  ) -> Result<Value> {
    let path = format!("/api/v9/assemblies/d/{did}/{state}/e/{eid}");
    let mut params = vec![("includeMateFeatures", "true".into())];
    if !configuration.is_empty() {
      params.push(("configuration", configuration.into()));
    }
    self.0.get(&path, &params).await
  }

  /// Get the definition of an assembly, as it is now or at a past state.
  pub async fn get_assembly_definition(
    &self,
    ids: Ids<'_>,
    params: Params<'_>,
    microversion: Option<&str>,
  ) -> Result<Value> {
    self.0.get(&state_path(ids, microversion), params).await
  }

  /// Get the mates, mate connectors and groups, as they are now or at a past state.
  pub async fn get_features(&self, ids: Ids<'_>, microversion: Option<&str>) -> Result<Value> {
    let path = format!("{}/features", state_path(ids, microversion));
    self.0.get(&path, &[]).await
  }

  pub async fn create_assembly(&self, did: &str, wid: &str, name: &str) -> Result<Value> {
    let path = format!("/api/v9/assemblies/d/{did}/w/{wid}");
    self.0.post(&path, Some(&json!({"name": name})), &[]).await
  }

  /// Insert a part, a whole Part Studio (without a part ID) or another assembly.
  pub async fn add_instance(
    &self,
    ids: Ids<'_>,
    source: &str,
    part_id: Option<&str>,
    is_assembly: bool,
  ) -> Result<Value> {
    let data = if is_assembly {
      json!({"documentId": ids.0, "elementId": source, "isAssembly": true})
    } else {
      json!({
        "documentId": ids.0,
        "elementId": source,
        "partId": part_id,
        "isAssembly": false,
        "isWholePartStudio": part_id.is_none(),
      })
    };
    let path = format!("{}/instances", state_path(ids, None));
    self.0.post(&path, Some(&data), &[]).await
  }

  /// Insert more instances of the part that an instance shows, as one history entry.
  ///
  /// Its part may come from another document, such as Onshape's standard hardware.
  pub async fn insert_copies(
    &self,
    ids: Ids<'_>,
    instance: &Value,
    transforms: &[Mat4],
  ) -> Result<Value> {
    let source = match instance.text("documentId") {
      "" => ids.0,
      other => other,
    };
    let mut part = json!({
      "documentId": source,
      "elementId": instance.need("elementId")?,
      "partId": instance.need("partId")?,
      "isAssembly": false,
      "isWholePartStudio": false,
    });
    let version = instance.text("documentVersion");
    if !version.is_empty() {
      part["versionId"] = version.into();
    } else if source != ids.0 {
      return Err(Error::value(
        "the part is in another document, and Onshape gave no version of it",
      ));
    }
    let configuration = encoded_configuration(instance);
    if !configuration.is_empty() {
      part["configuration"] = configuration.into();
    }
    let groups: Vec<Value> = transforms
      .iter()
      .map(|transform| json!({"instances": [part], "transform": transform.to_vec()}))
      .collect();
    let path = format!("{}/transformedinstances", state_path(ids, None));
    let data = json!({"transformGroups": groups});
    self.0.post(&path, Some(&data), &[]).await
  }

  /// Delete, suppress and unsuppress top-level instances as one history entry.
  pub async fn modify_instances(
    &self,
    ids: Ids<'_>,
    delete: &[String],
    suppress: &[String],
    unsuppress: &[String],
  ) -> Result<Value> {
    let data = json!({
      "deleteInstances": delete,
      "suppressInstances": suppress,
      "unsuppressInstances": unsuppress,
      "editDescription": "Delete or suppress parts",
    });
    let path = format!("{}/modify", state_path(ids, None));
    self.0.post(&path, Some(&data), &[]).await
  }

  /// Move an instance, relative to where it is or to an absolute position.
  pub async fn transform_occurrence(
    &self,
    ids: Ids<'_>,
    instance_id: &str,
    transform: &Mat4,
    is_relative: bool,
  ) -> Result<Value> {
    let data = json!({
      "isRelative": is_relative,
      "occurrences": [{"path": [instance_id]}],
      "transform": transform.to_vec(),
    });
    let path = format!("{}/occurrencetransforms", state_path(ids, None));
    self.0.post(&path, Some(&data), &[]).await
  }

  pub async fn add_feature(&self, ids: Ids<'_>, feature: &Value) -> Result<Value> {
    let path = format!("{}/features", state_path(ids, None));
    self.0.post(&path, Some(feature), &[]).await
  }

  pub async fn delete_feature(&self, ids: Ids<'_>, feature_id: &str) -> Result<Value> {
    let (path, id) = (state_path(ids, None), quote(feature_id));
    self
      .0
      .delete(&format!("{path}/features/featureid/{id}"))
      .await
  }
}
