//! Renaming, editing and grouping of things that already exist in Onshape.

use std::collections::HashSet;

use serde_json::{Map, Value, json};

use super::client::OnshapeClient;
use super::{Ids, quote};
use crate::error::{Error, Result};
use crate::json::{Json, truthy};
use crate::pyfmt;

/// Onshape's built-in "Name" metadata property. The ID is the same in every document.
const NAME_PROPERTY_ID: &str = "57f3fb8efa3416c06701d60d";
const GROUP: &str = "BTMMateGroup-65";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ElementType {
  PartStudio,
  Assembly,
}

impl ElementType {
  pub fn parse(name: &str) -> Self {
    if name == "ASSEMBLY" {
      Self::Assembly
    } else {
      Self::PartStudio
    }
  }
}

pub struct OrganizeManager<'a>(pub &'a OnshapeClient);

fn features_path((did, wid, eid): Ids<'_>, element_type: ElementType) -> String {
  let kind = match element_type {
    ElementType::PartStudio => "partstudios",
    ElementType::Assembly => "assemblies",
  };
  format!("/api/v9/{kind}/d/{did}/w/{wid}/e/{eid}/features")
}

impl OrganizeManager<'_> {
  /// Get the raw feature list of a Part Studio or assembly.
  pub async fn get_features(&self, ids: Ids<'_>, element_type: ElementType) -> Result<Value> {
    self.0.get(&features_path(ids, element_type), &[]).await
  }

  /// Replace one feature with an edited copy of itself, returning its status afterwards.
  ///
  /// `feature_list` is the response the feature was read from: its microversion tells
  /// Onshape how to interpret geometry IDs.
  pub async fn update_feature(
    &self,
    ids: Ids<'_>,
    element_type: ElementType,
    feature: &Value,
    feature_list: &Value,
  ) -> Result<String> {
    // Onshape gives a mate's built-in connectors new IDs on every write, but leaves the
    // mate pointing at the old ones, so even an unchanged mate comes back broken.
    if truthy(feature.at("mateConnectors")) {
      return Err(Error::value(
        "left alone, because Onshape's API breaks this kind of mate when it is changed; \
         change it in Onshape itself",
      ));
    }
    let mut call = json!({"btType": "BTFeatureDefinitionCall-1406", "feature": feature});
    for key in [
      "serializationVersion",
      "sourceMicroversion",
      "libraryVersion",
    ] {
      if let Some(value) = feature_list.get(key) {
        call[key] = value.clone();
      }
    }
    let id = quote(feature.need_text("featureId")?);
    let path = format!("{}/featureid/{id}", features_path(ids, element_type));
    let response = self.0.post(&path, Some(&call), &[]).await?;
    Ok(feature_status(&response, "UNKNOWN"))
  }

  /// Create a named group of top-level assembly instances.
  pub async fn create_group(
    &self,
    ids: Ids<'_>,
    name: &str,
    instance_ids: &[String],
  ) -> Result<Value> {
    let queries: Vec<Value> = instance_ids.iter().map(|id| occurrence_query(id)).collect();
    let call = json!({
      "btType": "BTFeatureDefinitionCall-1406",
      "feature": {
        "btType": GROUP,
        "featureType": "mateGroup",
        "name": name,
        "suppressed": false,
        "parameters": [{
          "btType": "BTMParameterQueryWithOccurrenceList-67",
          "parameterId": "occurrencesQuery",
          "queries": queries,
        }],
      },
    });
    let path = features_path(ids, ElementType::Assembly);
    self.0.post(&path, Some(&call), &[]).await
  }

  pub async fn rename_document(&self, did: &str, name: &str) -> Result<()> {
    let path = format!("/api/v10/documents/{did}");
    let data = json!({"name": name});
    self.0.post(&path, Some(&data), &[]).await.map(drop)
  }

  /// Rename a tab, or a part inside a Part Studio.
  pub async fn rename_element(
    &self,
    (did, wid, eid): Ids<'_>,
    name: &str,
    part_id: Option<&str>,
  ) -> Result<()> {
    let mut path = format!("/api/v9/metadata/d/{did}/w/{wid}/e/{eid}");
    if let Some(part_id) = part_id {
      path.push_str(&format!("/p/{}", quote(part_id)));
    }
    let data = json!({"properties": [{"propertyId": NAME_PROPERTY_ID, "value": name}]});
    let response = self.0.post(&path, Some(&data), &[]).await?;
    for property in response.list("properties") {
      if property
        .get("status")
        .is_some_and(|status| status != "SUCCEEDED")
      {
        let reason = match property.text("errorMessage") {
          "" => "Onshape rejected the new name",
          reason => reason,
        };
        return Err(Error::other("RuntimeError", reason));
      }
    }
    Ok(())
  }
}

/// The status of a feature Onshape just saved, such as "OK" or "ERROR".
pub fn feature_status(response: &Value, default: &str) -> String {
  let status = response.at("featureState").get("featureStatus");
  status.map_or(default.into(), pyfmt::str)
}

fn occurrence_query(instance_id: &str) -> Value {
  json!({"btType": "BTMIndividualOccurrenceQuery-626", "path": [instance_id]})
}

/// Find a feature in a feature list, to edit.
pub fn find_feature<'a>(feature_list: &'a mut Value, feature_id: &str) -> Result<&'a mut Value> {
  let features = feature_list
    .get_mut("features")
    .and_then(Value::as_array_mut);
  features
    .into_iter()
    .flatten()
    .find(|feature| feature.at("featureId") == feature_id)
    .ok_or_else(|| Error::value(format!("no feature with ID {feature_id}")))
}

pub fn is_group(feature: &Value) -> bool {
  feature.at("btType") == GROUP
}

fn queries(group: &Value) -> &[Value] {
  group
    .list("parameters")
    .iter()
    .find(|parameter| parameter.at("parameterId") == "occurrencesQuery")
    .map_or(&[], |parameter| parameter.list("queries"))
}

/// The occurrence paths in a group.
pub fn group_members(group: &Value) -> Vec<Vec<String>> {
  queries(group)
    .iter()
    .map(crate::analysis::assembly_parts::path_of)
    .filter(|path| !path.is_empty())
    .collect()
}

/// Add and remove top-level instances in a group.
pub fn change_group_members(group: &mut Value, add: &[String], remove: &[String]) -> Result<()> {
  if !is_group(group) {
    let name = pyfmt::str(group.at("name"));
    return Err(Error::value(format!("'{name}' is not a group")));
  }
  let own_id = |query: &Value| match query.list("path") {
    [id] => id.as_str().map(String::from),
    _ => None,
  };
  let present: HashSet<String> = queries(group).iter().filter_map(own_id).collect();
  let missing: Vec<&str> = remove
    .iter()
    .filter(|id| !present.contains(*id))
    .map(String::as_str)
    .collect();
  if !missing.is_empty() {
    return Err(Error::value(format!(
      "not in the group: {}",
      missing.join(", ")
    )));
  }
  let mut kept: Vec<Value> = queries(group)
    .iter()
    .filter(|query| own_id(query).is_none_or(|id| !remove.contains(&id)))
    .cloned()
    .collect();
  let mut seen = present;
  for id in add {
    if seen.insert(id.clone()) {
      kept.push(occurrence_query(id));
    }
  }
  if kept.is_empty() {
    return Err(Error::value(
      "a group cannot be empty; use delete_feature to remove it",
    ));
  }
  let parameters = group.get_mut("parameters").and_then(Value::as_array_mut);
  for parameter in parameters.into_iter().flatten() {
    if parameter["parameterId"] == "occurrencesQuery" {
      parameter["queries"] = Value::Array(kept);
      break;
    }
  }
  Ok(())
}

/// Change quantity, enum, boolean and text parameters of a feature.
///
/// Returns one "parameterId: old -> new" line per change.
pub fn set_parameters(feature: &mut Value, changes: &Map<String, Value>) -> Result<Vec<String>> {
  let name = pyfmt::str(feature.at("name"));
  let mut nothing = Vec::new();
  let parameters = feature
    .get_mut("parameters")
    .and_then(Value::as_array_mut)
    .unwrap_or(&mut nothing);
  let mut lines = Vec::new();
  for (id, value) in changes {
    let parameter = parameters
      .iter_mut()
      .rfind(|parameter| parameter.at("parameterId") == id.as_str())
      .ok_or_else(|| Error::value(format!("'{name}' has no parameter '{id}'")))?;
    let kind = parameter.text("btType");
    let (key, value) = if kind.starts_with("BTMParameterQuantity-") {
      ("expression", pyfmt::str(value).into())
    } else if kind.starts_with("BTMParameterBoolean-") {
      if !value.is_boolean() {
        return Err(Error::value(format!("'{id}' needs true or false")));
      }
      ("value", value.clone())
    } else if kind.starts_with("BTMParameterEnum-") || kind.starts_with("BTMParameterString-") {
      ("value", pyfmt::str(value).into())
    } else {
      return Err(Error::value(format!(
        "'{id}' selects geometry and can't be set this way"
      )));
    };
    let old = pyfmt::str(parameter.at(key));
    lines.push(format!("{id}: {old} -> {}", pyfmt::str(&value)));
    parameter[key] = value;
  }
  Ok(lines)
}
