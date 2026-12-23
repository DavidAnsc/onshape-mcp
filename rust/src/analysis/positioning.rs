//! Report where parts are, and work out where to move them.

use std::collections::HashMap;

use super::METERS_TO_INCHES;
use super::assembly_parts::{BoundingBox, PartPath, PlacedPart};
use super::geometry::{IDENTITY, Mat4, Vec3, sub};
use super::interference::get_world_aabb;
use crate::error::{Error, Result};
use crate::pyfmt;

const METERS_PER_INCH: f64 = 0.0254;

fn position(matrix: &Mat4) -> Vec3 {
  [matrix[3], matrix[7], matrix[11]]
}

/// Degrees to turn about the assembly's fixed X axis, then Y, then Z.
pub fn get_rotation_from_transform(r: &Mat4) -> Vec3 {
  let level = r[0].hypot(r[4]);
  let y = (-r[8]).atan2(level);
  let (x, z) = if level > 1e-6 {
    (r[9].atan2(r[10]), r[4].atan2(r[0]))
  } else {
    // Pointing straight up or down, X and Z turn the same way, so all of it is given as X.
    ((-r[6]).atan2(r[5]), 0.0)
  };
  // Adding 0 turns -0 into 0.
  [x, y, z].map(|angle| pyfmt::round(angle.to_degrees(), 4) + 0.0)
}

pub fn absolute_position(inches: Vec3) -> Mat4 {
  let mut matrix = IDENTITY;
  for (axis, value) in inches.into_iter().enumerate() {
    matrix[axis * 4 + 3] = value * METERS_PER_INCH;
  }
  matrix
}

/// Where to move a part so that it touches one side of another part's box, from outside.
///
/// Only one coordinate changes. Like the rest of the calculation, it ignores that the part
/// loses its rotation when it is moved to an absolute position. In meters.
pub fn aligned_position(
  source: &BoundingBox,
  source_transform: &Mat4,
  target: &BoundingBox,
  face: &str,
) -> Result<Vec3> {
  let (axis, high) = match face {
    "left" => (0, false),
    "right" => (0, true),
    "front" => (1, false),
    "back" => (1, true),
    "bottom" => (2, false),
    "top" => (2, true),
    _ => {
      return Err(Error::value(format!(
        "Invalid face '{face}'. Must be one of: ['back', 'bottom', 'front', 'left', 'right', 'top']"
      )));
    }
  };
  let mut position = position(source_transform);
  position[axis] = if high {
    target.high[axis] - source.low[axis]
  } else {
    target.low[axis] - source.high[axis]
  };
  Ok(position)
}

/// Describe the position, rotation and size of every part.
pub fn report(
  parts: &[PlacedPart],
  boxes: &HashMap<PartPath, BoundingBox>,
  problems: &HashMap<PartPath, String>,
) -> String {
  let mut lines = vec![
    "Assembly Instance Positions".to_string(),
    "=".repeat(40),
    String::new(),
  ];
  if parts.is_empty() {
    lines.push("No instances found in assembly.".into());
    return lines.join("\n");
  }
  lines.push(format!("Found {} instance(s):\n", parts.len()));
  lines.push("Rotations are about the assembly's fixed X axis, then Y, then Z.\n".into());
  // Python looks for " > " in all of an unmeasured part's text, but only its ID can have one.
  if parts.iter().any(|part| part.path.len() > 1) {
    lines.push(
      "IDs with '>' are inside a subassembly. Tools that move or mate instances need the first \
       ID, which is the whole subassembly.\n"
        .into(),
    );
  }
  let mut unmeasured = Vec::new();
  for part in parts {
    let [x, y, z] = position(&part.transform).map(|meters| meters * METERS_TO_INCHES);
    let [rx, ry, rz] = get_rotation_from_transform(&part.transform);
    let start = format!(
      "**{}** (ID: {})\n  Position: X={x:.3}\", Y={y:.3}\", Z={z:.3}\"\n  \
       Rotation: X={rx:.3}, Y={ry:.3}, Z={rz:.3} degrees",
      part.name,
      part.path_text()
    );
    let Some(local) = boxes.get(&part.path) else {
      let problem = problems.get(&part.path).map_or("", String::as_str);
      unmeasured.push(format!("{start}\n  Size unknown: {problem}\n"));
      continue;
    };
    let world = get_world_aabb(local, &part.transform);
    let [wide, deep, high] = sub(world.high, world.low).map(|meters| meters * METERS_TO_INCHES);
    let [low, top] = [world.low, world.high].map(|v| v.map(|meters| meters * METERS_TO_INCHES));
    lines.push(start);
    lines.push(format!(
      "  Size: {wide:.3}\" W x {deep:.3}\" D x {high:.3}\" H"
    ));
    lines.push(format!(
      "  World bounds: X=[{:.3}\", {:.3}\"], Y=[{:.3}\", {:.3}\"], Z=[{:.3}\", {:.3}\"]",
      low[0], top[0], low[1], top[1], low[2], top[2]
    ));
    lines.push(String::new());
  }
  if !unmeasured.is_empty() {
    lines.push(format!(
      "Size could not be read for {} instance(s):\n",
      unmeasured.len()
    ));
    lines.extend(unmeasured);
  }
  lines.join("\n")
}
