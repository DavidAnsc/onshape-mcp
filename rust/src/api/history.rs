//! Measure a Part Studio as it was at any point in its feature list.

use indexmap::IndexMap;
use serde_json::{Map, Value, json};

use super::Ids;
use super::client::OnshapeClient;
use super::partstudio::source_params;
use crate::analysis::assembly_parts::PartSource;
use crate::error::{Error, Result};
use crate::json::{Json, truthy};
use crate::pyfmt;

/// Turn Onshape's typed FeatureScript result into plain JSON.
fn decode_value(value: &Value) -> Value {
  if !value.is_object() {
    return value.clone();
  }
  let kind = value.text("btType");
  if kind.ends_with("BTFSValueMap") {
    let entries = value.list("value").iter();
    let entries = entries.map(|entry| {
      let key = pyfmt::str(&decode_value(entry.at("key")));
      (key, decode_value(entry.at("value")))
    });
    return Value::Object(entries.collect::<Map<String, Value>>());
  }
  if kind.ends_with("BTFSValueArray") {
    return value.list("value").iter().map(decode_value).collect();
  }
  value.at("value").clone()
}

fn read_result(response: &Value) -> Result<Value> {
  if !truthy(response.at("result")) {
    let notices = response.list("notices").iter();
    let messages: Vec<&str> = notices.map(|notice| notice.text("message")).collect();
    let messages: String = messages.join("; ").chars().take(300).collect();
    return Err(Error::other(
      "RuntimeError",
      format!("Onshape couldn't measure the model: {messages}"),
    ));
  }
  Ok(decode_value(response.at("result")))
}

pub struct HistoryManager<'a>(pub &'a OnshapeClient);

impl HistoryManager<'_> {
  /// Query the selected part's faces without modifying its feature list.
  pub async fn inspect_faces(&self, source: &PartSource, part_id: &str) -> Result<Value> {
    let part_id = pyfmt::dumps(&json!(part_id), None, true);
    let script = include_str!("scripts/inspect_faces.fs").trim_end();
    let data = json!({"script": script.replace("SELECTED_PART_ID", &part_id)});
    let mut params = vec![("rollbackBarIndex", "-1".to_string())];
    params.extend(source_params(source));
    let path = format!(
      "/api/v8/partstudios/d/{}/{}/e/{}/featurescript",
      source.document_id, source.state, source.element_id
    );
    read_result(&self.0.post(&path, Some(&data), &params).await?)
  }

  /// Measure every part, and the faces that some features made, with one request.
  ///
  /// `rollback_index` is how many features to apply, or -1 for all. The rollback bar the
  /// user sees doesn't move. Returns "bodies" (faces, volume and limits by part ID) and
  /// "created" (faces by feature ID), in meters.
  pub async fn measure(
    &self,
    (did, wid, eid): Ids<'_>,
    feature_ids: &[&str],
    rollback_index: i64,
  ) -> Result<Value> {
    let ids = pyfmt::dumps(&json!(feature_ids), None, true);
    let script = include_str!("scripts/measure.fs").trim_end();
    let data = json!({"script": script.replace("FEATURE_IDS", &ids)});
    let path = format!("/api/v8/partstudios/d/{did}/w/{wid}/e/{eid}/featurescript");
    let params = [("rollbackBarIndex", rollback_index.to_string())];
    read_result(&self.0.post(&path, Some(&data), &params).await?)
  }

  /// List the cylinder faces, such as holes and shafts, of every solid part by part ID.
  pub async fn get_cylinders(&self, source: &PartSource) -> Result<Value> {
    let mut params = vec![("rollbackBarIndex", "-1".to_string())];
    params.extend(source_params(source));
    let path = format!(
      "/api/v8/partstudios/d/{}/{}/e/{}/featurescript",
      source.document_id, source.state, source.element_id
    );
    let data = json!({"script": include_str!("scripts/cylinders.fs").trim_end()});
    read_result(&self.0.post(&path, Some(&data), &params).await?)
  }

  /// Get Onshape's error code for a feature, or nothing if it doesn't have one.
  pub async fn get_feature_error(
    &self,
    (did, wid, eid): Ids<'_>,
    feature_id: &str,
  ) -> Result<String> {
    let id = pyfmt::dumps(&json!(feature_id), None, true);
    let script = include_str!("scripts/feature_error.fs").trim_end();
    let data = json!({"script": script.replace("FEATURE_ID", &id)});
    let path = format!("/api/v8/partstudios/d/{did}/w/{wid}/e/{eid}/featurescript");
    let response = self.0.post(&path, Some(&data), &[]).await?;
    let error = decode_value(response.at("result"));
    Ok(if truthy(&error) {
      pyfmt::str(&error)
    } else {
      String::new()
    })
  }

  /// Get the name of every part in the finished model by part ID.
  pub async fn get_part_names(&self, (did, wid, eid): Ids<'_>) -> Result<IndexMap<String, String>> {
    let path = format!("/api/v9/parts/d/{did}/w/{wid}/e/{eid}");
    let response = self.0.get(&path, &[]).await?;
    let mut names = IndexMap::new();
    for part in response.as_array().into_iter().flatten() {
      let id = part.need_text("partId")?;
      let name = part.get("name").map_or(id.into(), pyfmt::str);
      names.insert(id.to_string(), name);
    }
    Ok(names)
  }
}
