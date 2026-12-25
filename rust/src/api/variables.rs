//! Variable Studio requests.

use serde_json::{Value, json};

use super::Ids;
use super::client::OnshapeClient;
use crate::error::Result;
use crate::json::{Json, truthy};

/// Units, and the kind of variable they mean. The first that fits decides.
const TYPES: [(&str, &str); 7] = [
  ("in", "LENGTH"),
  ("mm", "LENGTH"),
  ("cm", "LENGTH"),
  ("m", "LENGTH"),
  ("ft", "LENGTH"),
  ("deg", "ANGLE"),
  ("rad", "ANGLE"),
];

pub fn infer_type(expression: &str) -> &'static str {
  let expression = expression.trim().to_lowercase();
  TYPES
    .iter()
    .find(|(unit, _)| expression.ends_with(unit))
    .map_or("ANY", |(_, kind)| kind)
}

pub struct VariableManager<'a>(pub &'a OnshapeClient);

impl VariableManager<'_> {
  pub async fn create_variable_studio(&self, did: &str, wid: &str, name: &str) -> Result<Value> {
    let path = format!("/api/variables/d/{did}/w/{wid}/variablestudio");
    self.0.post(&path, Some(&json!({"name": name})), &[]).await
  }

  /// List all variables, whichever studio they come from.
  pub async fn get_variables(&self, (did, wid, eid): Ids<'_>) -> Result<Vec<Value>> {
    let path = format!("/api/variables/d/{did}/w/{wid}/e/{eid}/variables");
    let response = self.0.get(&path, &[]).await?;
    let groups = response.as_array().into_iter().flatten();
    Ok(
      groups
        .flat_map(|group| group.list("variables"))
        .cloned()
        .collect(),
    )
  }

  /// Add or change a variable. Onshape replaces the whole list, so the others are sent too.
  pub async fn set_variable(
    &self,
    ids: Ids<'_>,
    name: &str,
    expression: &str,
    description: &str,
  ) -> Result<()> {
    let mut variables = Vec::new();
    for known in self.get_variables(ids).await? {
      let mut variable = json!({
        "name": known.need("name")?,
        "expression": known.need("expression")?,
        "type": known.get("type").unwrap_or(&json!("ANY")),
      });
      if truthy(known.at("description")) {
        variable["description"] = known["description"].clone();
      }
      variables.push(variable);
    }
    let mut new = json!({"name": name, "expression": expression, "type": infer_type(expression)});
    if !description.is_empty() {
      new["description"] = description.into();
    }
    match variables.iter_mut().find(|known| known["name"] == name) {
      Some(known) => *known = new,
      None => variables.push(new),
    }
    let (did, wid, eid) = ids;
    let path = format!("/api/variables/d/{did}/w/{wid}/e/{eid}/variables");
    let data = Value::Array(variables);
    self.0.post(&path, Some(&data), &[]).await.map(drop)
  }
}
