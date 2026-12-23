//! Onshape's own shaded screenshots.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::Value;

use super::Ids;
use super::client::{OnshapeClient, Params};
use crate::error::{Error, Result};
use crate::json::Json;

const NAMED_VIEWS: [&str; 6] = ["top", "bottom", "front", "back", "left", "right"];
/// Onshape only has names for the six straight views. This is its documentation's example.
const ISOMETRIC: &str = "0.612,0.612,0,0,-0.354,0.354,0.707,0,0.707,-0.707,0.707,0";

fn view_matrix(view: &str) -> String {
  let lowered = view.to_lowercase();
  if NAMED_VIEWS.contains(&lowered.as_str()) {
    return lowered;
  }
  if ["iso", "isometric"].contains(&lowered.as_str()) {
    return ISOMETRIC.into();
  }
  view.into()
}

pub struct VisualsManager<'a>(pub &'a OnshapeClient);

impl VisualsManager<'_> {
  /// Capture a PNG of "partstudios" or "assemblies".
  pub async fn capture(
    &self,
    kind: &str,
    (did, wid, eid): Ids<'_>,
    view: &str,
    options: Params<'_>,
  ) -> Result<Vec<u8>> {
    let mut params = vec![("viewMatrix", view_matrix(view))];
    params.extend(options.iter().cloned());
    params.push(("useAntiAliasing", "true".into()));
    // 0 fits the model to the image. Onshape's default crops large models.
    params.push(("pixelSize", "0".into()));
    let path = format!("/api/v10/{kind}/d/{did}/w/{wid}/e/{eid}/shadedviews");
    let response = self.0.get(&path, &params).await?;
    // Documented as a list of lists, but in practice a flat list.
    let encoded = response
      .list("images")
      .iter()
      .flat_map(|entry| match entry {
        Value::Array(row) => row.iter().collect(),
        other => vec![other],
      })
      .filter_map(Value::as_str)
      .find(|text| !text.is_empty())
      .ok_or_else(|| Error::value("Onshape shaded-view response contained no image data"))?;
    STANDARD
      .decode(encoded)
      .map_err(|error| Error::value(error.to_string()))
  }
}
