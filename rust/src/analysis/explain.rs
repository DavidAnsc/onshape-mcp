//! Describe faces, and what a feature did to a Part Studio's parts.
//!
//! Works on what `HistoryManager.measure` returns, in meters.

use indexmap::IndexMap;
use serde_json::Value;

use super::geometry::{Vec3, add, dot, scale, sub};
use super::{METERS_TO_INCHES, Names, count, first_max, unique};
use crate::json::Json;
use crate::pyfmt;

const TOLERANCE: f64 = 1e-7;
const VOLUME_TOLERANCE: f64 = 1e-6;
const LETTERS: [&str; 3] = ["X", "Y", "Z"];
const SIDES: [[&str; 2]; 3] = [["left", "right"], ["front", "back"], ["bottom", "top"]];

/// Lowest x, y and z, then highest.
pub type Limits = [f64; 6];

fn numbers<const N: usize>(value: &Value) -> Option<[f64; N]> {
  let numbers: Vec<f64> = value.as_array()?.iter().filter_map(Value::as_f64).collect();
  numbers.try_into().ok()
}

pub fn limits(item: &Value) -> Option<Limits> {
  numbers(item.at("limits"))
}

fn axis(face: &Value) -> Vec3 {
  numbers(face.at("axis")).unwrap_or([0.0; 3])
}

fn length(meters: f64) -> String {
  format!(
    "{:.3}\" ({:.2} mm)",
    meters * METERS_TO_INCHES,
    meters * 1000.0
  )
}

fn union(boxes: &[Limits]) -> Limits {
  let mut all = boxes[0];
  for limits in boxes {
    for i in 0..3 {
      all[i] = all[i].min(limits[i]);
      all[i + 3] = all[i + 3].max(limits[i + 3]);
    }
  }
  all
}

pub fn size(limits: &Limits) -> Vec3 {
  [0, 1, 2].map(|i| limits[i + 3] - limits[i])
}

pub fn cubic_inches(cubic_meters: f64) -> f64 {
  cubic_meters * METERS_TO_INCHES.powi(3)
}

fn volume_text(cubic_meters: f64) -> String {
  format!("{:.4} cubic inches", cubic_inches(cubic_meters))
}

/// Identifies the line that a cylinder goes around, whichever way its axis points.
fn axis_key(face: &Value) -> [u64; 6] {
  let mut axis = axis(face);
  let origin = numbers(face.at("origin")).unwrap_or([0.0; 3]);
  let largest = first_max(0..3, |&i| axis[i].abs()).unwrap_or(0);
  if axis[largest] < 0.0 {
    axis = scale(axis, -1.0);
  }
  let nearest = sub(origin, scale(axis, dot(axis, origin)));
  // Adding 0 turns -0 into 0.
  let key = |i: usize| pyfmt::round(if i < 3 { axis[i] } else { nearest[i - 3] }, 5) + 0.0;
  std::array::from_fn(|i| key(i).to_bits())
}

/// Whether faces of a cylinder make a full circle, going by how much room they take.
fn goes_all_round(faces: &[&Value]) -> bool {
  let boxes: Vec<Limits> = faces.iter().filter_map(|face| limits(face)).collect();
  let size = size(&union(&boxes));
  let (axis, radius) = (axis(faces[0]), radius(faces[0]));
  (0..3)
    .filter(|&i| axis[i].abs() < 0.9)
    .all(|i| size[i] >= 1.98 * radius * (1.0 - axis[i] * axis[i]).sqrt())
}

fn radius(face: &Value) -> f64 {
  face.at("radius").as_f64().unwrap_or(0.0)
}

/// Count faces by shape, such as "2 holes, 0.250" (6.35 mm) diameter; 1 flat face".
pub fn describe_faces(faces: &[&Value]) -> String {
  let mut cylinders: IndexMap<(u64, bool, [u64; 6]), Vec<&Value>> = IndexMap::new();
  let mut others = Vec::new();
  for &face in faces {
    match face.at("concave").as_bool() {
      Some(concave) if limits(face).is_some() => {
        let radius = pyfmt::round(radius(face), 7).to_bits();
        let key = (radius, concave, axis_key(face));
        cylinders.entry(key).or_default().push(face);
      }
      _ => others.push(match face.text("kind") {
        "PLANE" => ("flat face", "", String::new()),
        "CONE" => (
          "cone face",
          " (such as a chamfered or countersunk hole)",
          String::new(),
        ),
        "SPHERE" => ("sphere face", "", String::new()),
        "TORUS" => ("torus face", "", String::new()),
        _ => ("curved face", "", String::new()),
      }),
    }
  }
  let round_shapes = cylinders.iter().map(|((_, concave, _), group)| {
    let radius = radius(group[0]);
    let (noun, detail) = match (goes_all_round(group), concave) {
      (false, true) => ("inside curve", format!(", {} radius", length(radius))),
      (false, false) => ("outside curve", format!(", {} radius", length(radius))),
      (true, true) => ("hole", format!(", {} diameter", length(2.0 * radius))),
      (true, false) => (
        "round outside",
        format!(", {} diameter", length(2.0 * radius)),
      ),
    };
    (noun, "", detail)
  });
  let shapes = count(round_shapes).into_iter().chain(count(others));
  let parts: Vec<String> = shapes
    .map(|((noun, note, detail), count)| {
      let plural = if count > 1 { "s" } else { "" };
      format!("{count} {noun}{plural}{note}{detail}")
    })
    .collect();
  parts.join("; ")
}

/// Say which side of a part a region is near, if it is small enough for that.
fn place(region: &Limits, part: &Limits) -> String {
  let (region_size, part_size) = (size(region), size(part));
  let mut places = Vec::new();
  for i in [2, 0, 1] {
    if part_size[i] < TOLERANCE || region_size[i] > part_size[i] / 2.0 {
      continue;
    }
    let position = ((region[i] + region[i + 3]) / 2.0 - part[i]) / part_size[i];
    if !(1.0 / 3.0..=2.0 / 3.0).contains(&position) {
      places.push(SIDES[i][usize::from(position > 0.5)]);
    }
  }
  if places.is_empty() {
    return String::new();
  }
  format!("near the {} of the part", places.join(", "))
}

fn change(before: &Value, after: &Value) -> String {
  let volume = |body: &Value| body.at("volume").as_f64().unwrap_or(0.0);
  let (old, new) = (volume(before), volume(after));
  let difference = (new - old).abs();
  if difference > VOLUME_TOLERANCE * old.max(new) {
    let verb = if new > old { "Adds" } else { "Removes" };
    let share = if old == 0.0 {
      String::new()
    } else {
      format!(" ({:.1}% of the part)", difference / old * 100.0)
    };
    return format!("{verb} {}{share}", volume_text(difference));
  }
  if let (Some(before), Some(after)) = (limits(before), limits(after)) {
    let shift: Limits = std::array::from_fn(|i| after[i] - before[i]);
    if shift.iter().any(|value| value.abs() > TOLERANCE) {
      if (0..3).any(|i| (shift[i] - shift[i + 3]).abs() > TOLERANCE) {
        return "Turns or reshapes the part without changing its volume".into();
      }
      let [x, y, z] = [shift[0], shift[1], shift[2]].map(|value| value * METERS_TO_INCHES);
      return format!("Moves the part by X {x:+.3}\", Y {y:+.3}\", Z {z:+.3}\"");
    }
  }
  if before.at("faces") == after.at("faces") {
    String::new()
  } else {
    "Changes the part's faces".into()
  }
}

/// Group faces by the part they are on.
fn by_part(faces: &[Value]) -> IndexMap<&str, Vec<&Value>> {
  let mut parts: IndexMap<&str, Vec<&Value>> = IndexMap::new();
  for face in faces {
    parts.entry(face.text("body")).or_default().push(face);
  }
  parts
}

/// Describe what happened to each part between two measurements around one feature.
pub fn describe_change(
  before: &Value,
  after: &Value,
  feature_id: &str,
  names: &Names,
) -> Vec<String> {
  let (old, new) = (before.at("bodies"), after.at("bodies"));
  let made = by_part(after.at("created").list(feature_id));
  let mut lines = Vec::new();
  for part_id in body_ids(new, old) {
    let name = match names.get(part_id).filter(|name| !name.is_empty()) {
      Some(name) => name.clone(),
      None => format!("part {part_id} (not in the finished model)"),
    };
    let Some(body) = new.get(part_id) else {
      lines.push(format!(
        "- {name}: Removes this part, or merges it into another"
      ));
      continue;
    };
    let faces = made.get(part_id).map_or(&[][..], Vec::as_slice);
    let is_new = old.get(part_id).is_none();
    let mut effect = if is_new {
      let size = limits(body).map_or([0.0; 3], |limits| size(&limits));
      let volume = body.at("volume").as_f64().unwrap_or(0.0);
      format!(
        "Creates this part, {} (X x Y x Z), {}",
        size_text(size),
        volume_text(volume)
      )
    } else {
      change(old.at(part_id), body)
    };
    if effect.is_empty() {
      if faces.is_empty() {
        continue;
      }
      effect = "Makes new faces".into();
    }
    lines.push(format!("- {name}: {effect}"));
    if !faces.is_empty() {
      lines.push(format!("  New faces: {}", describe_faces(faces)));
    }
    let boxes: Vec<Limits> = faces.iter().filter_map(|face| limits(face)).collect();
    if !boxes.is_empty() && !is_new {
      let region = union(&boxes);
      let span: Vec<String> = (0..3)
        .map(|i| {
          let [low, high] = [region[i], region[i + 3]].map(|value| value * METERS_TO_INCHES);
          format!("{} {low:.3} to {high:.3}", LETTERS[i])
        })
        .collect();
      let place = limits(body).map_or(String::new(), |part| place(&region, &part));
      let separator = if place.is_empty() { "" } else { "; " };
      lines.push(format!(
        "  Where, in inches: {}{separator}{place}",
        span.join(", ")
      ));
    }
  }
  lines
}

/// Part IDs in the first measurement, then those only in the second.
pub fn body_ids<'a>(first: &'a Value, second: &'a Value) -> Vec<&'a str> {
  let ids = [first, second].into_iter().filter_map(Value::as_object);
  let ids: Vec<&str> = ids.flat_map(|map| map.keys()).map(String::as_str).collect();
  unique(&ids)
}

/// Lengths in inches, such as `1.000" x 2.000" x 0.500"`.
pub fn size_text(meters: Vec3) -> String {
  let sizes = meters.map(|value| format!("{:.3}\"", value * METERS_TO_INCHES));
  sizes.join(" x ")
}

/// Say on one line what a feature made, for an outline.
pub fn summarize_created(faces: &[Value], names: &Names) -> String {
  let parts: Vec<String> = by_part(faces)
    .iter()
    .map(|(&id, group)| {
      let name = names.get(id).map_or(id, String::as_str);
      format!("{name}: {}", describe_faces(group))
    })
    .collect();
  parts.join(" | ")
}

/// Pick the axis and position of a cut through as many of some faces as possible.
pub fn best_section(faces: &[Value]) -> (usize, f64) {
  let boxes: Vec<(Limits, Vec3)> = faces
    .iter()
    .filter_map(|face| Some((limits(face)?, self::axis(face))))
    .collect();
  let mut best = ((1, 0.0), -1);
  for axis in [1, 0, 2] {
    for (candidate, _) in &boxes {
      let position = (candidate[axis] + candidate[axis + 3]) / 2.0;
      // A cut across a hole shows less than one along it.
      let hits = boxes.iter().filter(|(limits, direction)| {
        limits[axis] + TOLERANCE < position
          && position < limits[axis + 3] - TOLERANCE
          && direction[axis].abs() < 0.9
      });
      let hits = hits.count() as i64;
      if hits > best.1 {
        best = ((axis, position), hits);
      }
    }
  }
  best.0
}

/// The middle of a box.
pub fn middle(low: Vec3, high: Vec3) -> Vec3 {
  scale(add(low, high), 0.5)
}
