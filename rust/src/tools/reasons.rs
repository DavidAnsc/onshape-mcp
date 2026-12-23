//! Say why a feature may have a problem, since Onshape often doesn't.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use super::Context;
use super::errors::describe_error;
use crate::analysis::connections::{connected_instances, related_features};
use crate::analysis::outline::{feature_names, referenced_features};
use crate::api::Ids;
use crate::api::assemblies::AssemblyManager;
use crate::api::history::HistoryManager;
use crate::error::Result;
use crate::json::Json;

pub fn is_problem(status: &str) -> bool {
  !["OK", "INFO"].contains(&status)
}

/// What else holds the parts of some mates or groups, by feature ID.
///
/// Give `instance_ids` for features that are too new or broken to say what they hold.
pub async fn assembly_reasons(
  context: &Context,
  ids: Ids<'_>,
  feature_ids: &[&str],
  instance_ids: &[String],
) -> HashMap<String, String> {
  let result = find_reasons(context, ids, feature_ids, instance_ids).await;
  result.unwrap_or_else(|error| {
    let problem = format!("Couldn't look for a reason: {}", describe_error(&error));
    let ids = feature_ids.iter();
    ids.map(|id| (id.to_string(), problem.clone())).collect()
  })
}

async fn find_reasons(
  context: &Context,
  ids: Ids<'_>,
  feature_ids: &[&str],
  instance_ids: &[String],
) -> Result<HashMap<String, String>> {
  let params = [("includeMateFeatures", "true".to_string())];
  let definition = AssemblyManager(&context.client)
    .get_assembly_definition(ids, &params, None)
    .await?;
  let features = definition.need("rootAssembly")?.list("features");
  let mut reasons = HashMap::new();
  for &id in feature_ids {
    let mut held = instance_ids.to_vec();
    if held.is_empty() {
      let feature = features.iter().rfind(|feature| feature.text("id") == id);
      held = feature.map(connected_instances).unwrap_or_default();
    }
    let related = related_features(&definition, &held, &HashSet::from([id.to_string()]));
    let reason = if related.is_empty() {
      "Onshape gives no reason, and nothing else holds the same parts".into()
    } else {
      format!(
        "Onshape gives no reason. These also hold the same parts, so one may conflict: {}",
        related.join("; ")
      )
    };
    reasons.insert(id.to_string(), reason);
  }
  Ok(reasons)
}

/// Onshape's error for a Part Studio feature, or else what it depends on.
pub async fn part_studio_reason(
  context: &Context,
  ids: Ids<'_>,
  feature: &Value,
  feature_list: &Value,
) -> String {
  let manager = HistoryManager(&context.client);
  let id = feature.text("featureId");
  match manager.get_feature_error(ids, id).await {
    Err(error) => format!("Couldn't look for a reason: {}", describe_error(&error)),
    Ok(error) if !error.is_empty() => format!("Onshape's reason: {error}"),
    Ok(_) => {
      let uses = referenced_features(feature, &feature_names(feature_list));
      if uses.is_empty() {
        "Onshape gives no reason".into()
      } else {
        format!(
          "Onshape gives no reason. It depends on: {}",
          uses.join(", ")
        )
      }
    }
  }
}
