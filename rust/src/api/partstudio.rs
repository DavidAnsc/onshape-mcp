//! Part Studio requests, including FeatureScript evaluation.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::client::OnshapeClient;
use super::{Ids, by_source, gather};
use crate::analysis::assembly_parts::{BoundingBox, PartPath, PartSource, PlacedPart};
use crate::error::{Error, Result};
use crate::json::{Json, truthy};

pub struct PartStudioManager<'a>(pub &'a OnshapeClient);

fn studio_path((did, wid, eid): Ids<'_>) -> String {
  format!("/api/v9/partstudios/d/{did}/w/{wid}/e/{eid}")
}

pub const UNKNOWN_PART: &str = "Onshape didn't say which part this is";

fn describe(error: &Error) -> String {
  let Error::Http {
    status,
    retry_after,
    ..
  } = error
  else {
    return error.text_or_kind();
  };
  match retry_after {
    Some(wait) => format!("API returned {status}, retry after {wait} seconds"),
    None => format!("API returned {status}"),
  }
}

/// The ID of a default plane, which is the same in every Part Studio.
pub fn plane_id(name: &str) -> &'static str {
  match name {
    "Top" => "JDC",
    "Right" => "JEC",
    _ => "JCC",
  }
}

/// Request parameters for reading the finished model of a part's source.
pub fn source_params(source: &PartSource) -> Vec<(&'static str, String)> {
  let mut params = Vec::new();
  if !source.configuration.is_empty() {
    params.push(("configuration", source.configuration.clone()));
  }
  if !source.link_document_id.is_empty() {
    params.push(("linkDocumentId", source.link_document_id.clone()));
  }
  params
}

impl PartStudioManager<'_> {
  pub async fn get_features(&self, ids: Ids<'_>) -> Result<Value> {
    let path = format!("{}/features", studio_path(ids));
    self.0.get(&path, &[]).await
  }

  pub async fn add_feature(&self, ids: Ids<'_>, feature: &Value) -> Result<Value> {
    let path = format!("{}/features", studio_path(ids));
    self.0.post(&path, Some(feature), &[]).await
  }

  pub async fn delete_feature(&self, ids: Ids<'_>, feature_id: &str) -> Result<Value> {
    let path = format!("{}/features/featureid/{feature_id}", studio_path(ids));
    self.0.delete(&path).await
  }

  pub async fn get_parts(&self, (did, wid, eid): Ids<'_>) -> Result<Value> {
    let path = format!("/api/v9/parts/d/{did}/w/{wid}/e/{eid}");
    self.0.get(&path, &[]).await
  }

  pub async fn get_part_bounding_box(
    &self,
    (did, wid, eid): Ids<'_>,
    part_id: &str,
  ) -> Result<BoundingBox> {
    let path = format!("/api/v6/parts/d/{did}/w/{wid}/e/{eid}/partid/{part_id}/boundingboxes");
    let response = self.0.get(&path, &[]).await?;
    let corner = |side: &str| -> Result<[f64; 3]> {
      let mut corner = [0.0; 3];
      for (value, axis) in corner.iter_mut().zip(["X", "Y", "Z"]) {
        let key = format!("{side}{axis}");
        *value = response.at(&key).as_f64().ok_or_else(|| Error::key(&key))?;
      }
      Ok(corner)
    };
    Ok(BoundingBox {
      low: corner("low")?,
      high: corner("high")?,
    })
  }

  /// Get the bounding box of every part in a Part Studio with a single request.
  ///
  /// Onshape limits requests per window and per year, so prefer this for several parts.
  pub async fn get_part_bounding_boxes(
    &self,
    source: &PartSource,
  ) -> Result<HashMap<String, BoundingBox>> {
    let mut params = vec![("rollbackBarIndex", "-1".to_string())];
    params.extend(source_params(source));
    let path = format!(
      "/api/v8/partstudios/d/{}/{}/e/{}/featurescript",
      source.document_id, source.state, source.element_id
    );
    let data = json!({"script": include_str!("scripts/bounding_boxes.fs").trim_end()});
    let response = self.0.post(&path, Some(&data), &params).await?;
    if !truthy(response.at("result")) {
      return Err(Error::other(
        "RuntimeError",
        "Onshape couldn't measure this Part Studio",
      ));
    }
    let mut boxes = HashMap::new();
    for entry in response.at("result").list("value") {
      let sizes = entry.at("value").list("value").iter();
      let sizes: Vec<f64> = sizes.filter_map(|n| n.at("value").as_f64()).collect();
      let &[a, b, c, d, e, f] = &sizes[..] else {
        return Err(Error::key("highZ"));
      };
      let part = entry.at("key").text("value").to_string();
      boxes.insert(
        part,
        BoundingBox {
          low: [a, b, c],
          high: [d, e, f],
        },
      );
    }
    Ok(boxes)
  }

  /// Get the bounding boxes of an assembly's parts, in each part's own coordinates.
  ///
  /// Returns them by path, and why the others couldn't be measured.
  pub async fn measure_parts(
    &self,
    did: &str,
    wid: &str,
    parts: &[&PlacedPart],
  ) -> (HashMap<PartPath, BoundingBox>, HashMap<PartPath, String>) {
    let (needed, unknown) = by_source(did, wid, parts);
    let mut boxes = HashMap::new();
    let mut problems: HashMap<PartPath, String> = unknown
      .iter()
      .map(|part| (part.path.clone(), UNKNOWN_PART.into()))
      .collect();
    let requests = needed
      .keys()
      .map(|source| self.get_part_bounding_boxes(source));
    for (members, result) in needed.values().zip(gather(requests.collect()).await) {
      for part in members {
        let path = part.path.clone();
        match &result {
          Err(error) => drop(problems.insert(path, describe(error))),
          Ok(found) => match found.get(part.part_id()) {
            Some(found) => drop(boxes.insert(path, *found)),
            None => drop(problems.insert(path, "not found in its Part Studio".into())),
          },
        }
      }
    }
    (boxes, problems)
  }

  pub async fn create_part_studio(&self, did: &str, wid: &str, name: &str) -> Result<Value> {
    let path = format!("/api/v9/partstudios/d/{did}/w/{wid}");
    self.0.post(&path, Some(&json!({"name": name})), &[]).await
  }

  /// Get face IDs, surface types, normals and origins of every body.
  pub async fn get_body_details(&self, ids: Ids<'_>) -> Result<Value> {
    let path = format!("{}/bodydetails", studio_path(ids));
    self.0.get(&path, &[]).await
  }

  /// Evaluate a FeatureScript lambda, which can't change the model.
  pub async fn evaluate(&self, (did, wid, eid): Ids<'_>, script: &str) -> Result<Value> {
    let path = format!("/api/v8/partstudios/d/{did}/w/{wid}/e/{eid}/featurescript");
    let params = [("rollbackBarIndex", "-1".to_string())];
    self
      .0
      .post(&path, Some(&json!({"script": script})), &params)
      .await
  }
}
