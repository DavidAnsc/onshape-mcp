//! Find empty holes like the one a fastener is in, and where copies of it would go.

use std::collections::{HashMap, HashSet};

use super::assembly_parts::{PartPath, PlacedPart};
use super::geometry::{IDENTITY, Mat3, Mat4, Vec3, add, cross, dot, normalized, rotate, sub};
use super::hole_fit::{Cylinder, Size, is_fastener, is_washer, main_cylinder, matching_holes};
use crate::json::Json;

/// How close radii and lengths must be to count as the same, in meters.
pub const SAME: f64 = 1e-5;

pub type Cylinders = HashMap<PartPath, Vec<Cylinder>>;
pub type Hole<'a> = (&'a PlacedPart, &'a Cylinder);

/// An empty hole, and the transform of a fastener in it.
#[derive(Clone)]
pub struct Spot<'a> {
  pub part: &'a PlacedPart,
  pub hole: &'a Cylinder,
  pub transform: Mat4,
}

fn is_nut(part: &PlacedPart) -> bool {
  let name = part.name.to_lowercase();
  let mut words = name.split(|c: char| !c.is_alphanumeric() && c != '_');
  words.any(|word| word == "nut" || word == "nuts")
}

/// Parts that can have holes for fasteners.
fn hosts(parts: &[PlacedPart]) -> impl Iterator<Item = &PlacedPart> {
  let is_hardware = |part: &PlacedPart| is_fastener(&part.instance) || is_washer(&part.instance);
  parts.iter().filter(move |part| !is_hardware(part))
}

fn of<'a>(cylinders: &'a Cylinders, part: &PlacedPart) -> &'a [Cylinder] {
  cylinders.get(&part.path).map_or(&[], Vec::as_slice)
}

/// The hole that a fastener is in, in each part around it.
pub fn holes_around<'a>(
  fastener: &PlacedPart,
  size: &Size,
  parts: &'a [PlacedPart],
  cylinders: &'a Cylinders,
) -> Vec<Hole<'a>> {
  let own = of(cylinders, fastener);
  hosts(parts)
    .filter_map(|part| {
      let holes = matching_holes(own, of(cylinders, part), size);
      Some((part, *holes.first()?))
    })
    .collect()
}

/// Which way along its axis a hole faces out of its part: 1, -1, or 0 if it isn't clear.
fn outward(part: &PlacedPart, hole: &Cylinder, centers: &HashMap<PartPath, Vec3>) -> f64 {
  let Some(center) = centers.get(&part.path) else {
    return 0.0;
  };
  let distance = dot(sub(hole.center, *center), hole.axis);
  if distance.abs() > hole.length / 2.0 {
    distance.signum()
  } else {
    0.0
  }
}

/// The shortest rotation from one direction to another.
fn turn(start: Vec3, end: Vec3) -> Mat3 {
  let cosine = dot(start, end);
  let unit = |i: usize, j: usize| if i == j { 1.0 } else { 0.0 };
  if cosine < -1.0 + 1e-9 {
    // Half a turn, about anything at a right angle.
    let mut least = 0;
    for axis in 1..3 {
      if start[axis].abs() < start[least].abs() {
        least = axis;
      }
    }
    let side = normalized(cross(start, std::array::from_fn(|i| unit(i, least))));
    return std::array::from_fn(|i| std::array::from_fn(|j| 2.0 * side[i] * side[j] - unit(i, j)));
  }
  let [x, y, z] = cross(start, end);
  let skew = [[0.0, -z, y], [z, 0.0, -x], [-y, x, 0.0]];
  let squared = |i: usize, j: usize| (0..3).map(|k| skew[i][k] * skew[k][j]).sum::<f64>();
  std::array::from_fn(|i| {
    std::array::from_fn(|j| unit(i, j) + skew[i][j] + squared(i, j) / (1.0 + cosine))
  })
}

/// Find empty holes like the ones a fastener is in, and where a copy would go in each.
///
/// Also returns the holes where it isn't clear which way round the copy goes.
pub fn find_spots<'a>(
  original: &PlacedPart,
  size: &Size,
  parts: &'a [PlacedPart],
  cylinders: &'a Cylinders,
  centers: &HashMap<PartPath, Vec3>,
  flip: bool,
) -> (Vec<Spot<'a>>, Vec<Hole<'a>>) {
  let references = holes_around(original, size, parts, cylinders);
  let mut taken: HashSet<(&PartPath, &str)> = HashSet::new();
  for fastener in parts.iter().filter(|part| is_fastener(&part.instance)) {
    let own = of(cylinders, fastener);
    if own.is_empty() || is_nut(fastener) != is_nut(original) {
      continue;
    }
    let around = Size {
      name: String::new(),
      diameter: main_cylinder(own).radius * 2000.0,
      pitch: 0.0,
    };
    for part in parts {
      let holes = matching_holes(own, of(cylinders, part), &around);
      taken.extend(holes.iter().map(|hole| (&part.path, hole.face_id.as_str())));
    }
  }

  let pose = &original.transform;
  let columns: [Vec3; 3] = std::array::from_fn(|j| std::array::from_fn(|i| pose[i * 4 + j]));
  let position = [pose[3], pose[7], pose[11]];
  let mut spots: Vec<Spot<'a>> = Vec::new();
  let mut unclear = Vec::new();
  for part in hosts(parts) {
    for hole in of(cylinders, part) {
      let alike: Vec<&Hole<'_>> = references
        .iter()
        .filter(|(_, reference)| {
          (reference.radius - hole.radius).abs() < SAME
            && (reference.length - hole.length).abs() < SAME
        })
        .collect();
      if !hole.concave || taken.contains(&(&part.path, hole.face_id.as_str())) {
        continue;
      }
      let own = alike.iter().find(|(other, _)| other.path == part.path);
      let Some((from_part, from_hole)) = own.or(alike.first()) else {
        continue;
      };
      let mut sign = outward(from_part, from_hole, centers) * outward(part, hole, centers);
      if sign == 0.0 {
        let cosine = dot(from_hole.axis, hole.axis);
        if cosine.abs() < 1.0 - 1e-6 {
          unclear.push((part, hole));
          continue;
        }
        sign = cosine.signum();
      }
      if flip {
        sign = -sign;
      }
      let turn = turn(from_hole.axis, hole.axis.map(|value| value * sign));
      let turned = columns.map(|column| rotate(&turn, column));
      let moved = add(rotate(&turn, sub(position, from_hole.center)), hole.center);
      let mut placed = IDENTITY;
      for i in 0..3 {
        for j in 0..3 {
          placed[i * 4 + j] = turned[j][i];
        }
        placed[i * 4 + 3] = moved[i];
      }
      // Holes that line up in several parts take one fastener.
      let differs = |spot: &Spot<'_>| {
        let mut pairs = spot.transform.iter().zip(&placed);
        pairs.any(|(a, b)| (a - b).abs() > 0.0001)
      };
      if spots.iter().all(differs) {
        spots.push(Spot {
          part,
          hole,
          transform: placed,
        });
      }
    }
  }
  (spots, unclear)
}

/// The top-level name of a part, without the subassembly it is in.
pub fn host_name(part: &PlacedPart) -> &str {
  part.name.split(" / ").next().unwrap_or("")
}

/// The name of a top-level instance in a definition's list.
pub fn instance_name(instances: &[serde_json::Value], id: &str) -> String {
  let instance = instances.iter().find(|instance| instance.text("id") == id);
  instance.map_or(id.into(), |instance| instance.shown("name", id))
}
