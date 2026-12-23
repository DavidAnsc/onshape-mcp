//! Check an assembly for parts whose bounding boxes overlap.

use std::collections::HashMap;

use super::METERS_TO_INCHES;
use super::assembly_parts::{BoundingBox, PartPath, PlacedPart};
use super::geometry::{Mat4, Vec3, transform};

const MAX_OVERLAPS_SHOWN: usize = 50;
const TOLERANCE: f64 = 1e-8;

/// The box around a box after moving it, which is larger if it was turned.
pub fn get_world_aabb(local: &BoundingBox, matrix: &Mat4) -> BoundingBox {
  let mut world = BoundingBox {
    low: [f64::INFINITY; 3],
    high: [f64::NEG_INFINITY; 3],
  };
  for corner in 0..8 {
    let corner = [0, 1, 2].map(|axis| {
      if corner >> axis & 1 == 1 {
        local.high[axis]
      } else {
        local.low[axis]
      }
    });
    let corner = transform(matrix, corner);
    for (axis, value) in corner.into_iter().enumerate() {
      world.low[axis] = world.low[axis].min(value);
      world.high[axis] = world.high[axis].max(value);
    }
  }
  world
}

/// How far two boxes overlap along each axis, or None if they don't.
pub fn check_overlap(a: &BoundingBox, b: &BoundingBox) -> Option<Vec3> {
  let overlap = [0, 1, 2].map(|axis| a.high[axis].min(b.high[axis]) - a.low[axis].max(b.low[axis]));
  overlap
    .iter()
    .all(|&size| size > TOLERANCE)
    .then_some(overlap)
}

struct Overlap<'a> {
  first: &'a PlacedPart,
  second: &'a PlacedPart,
  size: Vec3, // inches
}

impl Overlap<'_> {
  fn volume(&self) -> f64 {
    self.size[0] * self.size[1] * self.size[2]
  }
}

/// Compare the boxes of all parts, and say which overlap.
pub fn report(
  parts: &[PlacedPart],
  boxes: &HashMap<PartPath, BoundingBox>,
  problems: &HashMap<PartPath, String>,
) -> String {
  if parts.len() < 2 {
    let warnings = vec!["Need at least 2 instances for interference check.".into()];
    return format(parts.len(), 0, Vec::new(), warnings);
  }
  let placed: Vec<(&PlacedPart, BoundingBox)> = parts
    .iter()
    .filter_map(|part| {
      Some((
        part,
        get_world_aabb(boxes.get(&part.path)?, &part.transform),
      ))
    })
    .collect();
  let warnings = parts
    .iter()
    .filter_map(|part| {
      let problem = problems.get(&part.path)?;
      Some(format!("NOT CHECKED: {} ({problem})", part.name))
    })
    .collect();
  let mut overlaps = Vec::new();
  for (index, (first, first_box)) in placed.iter().enumerate() {
    for (second, second_box) in &placed[index + 1..] {
      if let Some(size) = check_overlap(first_box, second_box) {
        overlaps.push(Overlap {
          first,
          second,
          size: size.map(|meters| meters * METERS_TO_INCHES),
        });
      }
    }
  }
  let pairs = placed.len() * placed.len().saturating_sub(1) / 2;
  format(placed.len(), pairs, overlaps, warnings)
}

fn format(
  instances: usize,
  pairs: usize,
  mut overlaps: Vec<Overlap<'_>>,
  warnings: Vec<String>,
) -> String {
  let mut lines = vec![
    "Assembly Interference Check Results".to_string(),
    "=".repeat(40),
  ];
  if !warnings.is_empty() {
    lines.extend(warnings.iter().map(|warning| format!("Warning: {warning}")));
    lines.push(String::new());
  }
  lines.push(format!("Checked {instances} instances ({pairs} pairs)"));
  lines.push(String::new());
  if overlaps.is_empty() {
    lines.push(if warnings.is_empty() {
      "No overlaps detected. All parts are properly spaced.".into()
    } else {
      "No overlaps detected among the instances that were checked.".into()
    });
  } else {
    lines.push(format!("FOUND {} OVERLAP(S):", overlaps.len()));
    if overlaps.len() > MAX_OVERLAPS_SHOWN {
      overlaps.sort_by(|a, b| b.volume().total_cmp(&a.volume()));
      overlaps.truncate(MAX_OVERLAPS_SHOWN);
      lines.push(format!("Showing only the {MAX_OVERLAPS_SHOWN} largest."));
    }
    lines.push(String::new());
    for (number, overlap) in overlaps.iter().enumerate() {
      let [x, y, z] = overlap.size;
      lines.push(format!(
        "Overlap {}: \"{}\" and \"{}\"",
        number + 1,
        overlap.first.name,
        overlap.second.name
      ));
      lines.push(format!("  Penetration: X={x:.3}\", Y={y:.3}\", Z={z:.3}\""));
      lines.push(format!(
        "  Overlap volume: {:.3} cubic inches",
        overlap.volume()
      ));
      let least = x.min(y).min(z);
      let axis = if least == x {
        "X"
      } else if least == y {
        "Y"
      } else {
        "Z"
      };
      lines.push(format!(
        "  Suggestion: Move one part {least:.3}\" along {axis} to resolve"
      ));
      lines.push(String::new());
    }
  }
  lines.push(String::new());
  lines.push(
    "Note: Uses AABB (axis-aligned bounding box) detection. Exact for axis-aligned rectangular \
     parts. For rotated or hollow parts, and fasteners in holes, may report false positives."
      .into(),
  );
  lines.join("\n")
}
