//! Builds the JSON Onshape expects for new features. No API calls.
//!
//! Sizes are kept as the JSON numbers they were given as, so that `2` stays "2 in".

pub mod feature;
pub mod mate;
pub mod sketch;

use serde_json::Value;

use crate::pyfmt;

pub const METERS_PER_INCH: f64 = 0.0254;

/// A number of inches, as meters.
fn meters(inches: &Value) -> f64 {
  inches.as_f64().unwrap_or(0.0) * METERS_PER_INCH
}

/// A reference to a variable if there is one, or else a number with its unit.
fn expression(value: &Value, unit: &str, variable: &str) -> String {
  if variable.is_empty() {
    format!("{} {unit}", pyfmt::str(value))
  } else {
    format!("#{variable}")
  }
}
