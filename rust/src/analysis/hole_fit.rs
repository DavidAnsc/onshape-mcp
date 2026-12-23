//! Check whether screws, bolts and nuts fit the holes they are in.

use std::sync::LazyLock;

use base64::Engine;
use base64::alphabet::STANDARD;
use base64::engine::{GeneralPurpose, GeneralPurposeConfig};
use indexmap::IndexMap;
use regex_lite::{Match, Regex};
use serde_json::Value;

use super::assembly_parts::PlacedPart;
use super::geometry::{Mat4, Vec3, add, dot, norm, scale, sub, transform};
use super::{bullets, first_max, without_number};
use crate::json::{Json, truthy};
use crate::pyfmt;

/// ISO 273 close, medium and coarse clearance holes in mm, by nominal diameter.
const CLEARANCE: [(f64, [f64; 3]); 10] = [
  (1.6, [1.7, 1.8, 2.0]),
  (2.0, [2.2, 2.4, 2.6]),
  (2.5, [2.7, 2.9, 3.1]),
  (3.0, [3.2, 3.4, 3.6]),
  (4.0, [4.3, 4.5, 4.8]),
  (5.0, [5.3, 5.5, 5.8]),
  (6.0, [6.4, 6.6, 7.0]),
  (8.0, [8.4, 9.0, 10.0]),
  (10.0, [10.5, 11.0, 12.0]),
  (12.0, [13.0, 13.5, 14.5]),
];
/// Coarse thread pitch in mm, by nominal diameter.
const PITCH: [(f64, f64); 10] = [
  (1.6, 0.35),
  (2.0, 0.4),
  (2.5, 0.45),
  (3.0, 0.5),
  (4.0, 0.7),
  (5.0, 0.8),
  (6.0, 1.0),
  (8.0, 1.25),
  (10.0, 1.5),
  (12.0, 1.75),
];
/// Clearance for sizes that aren't in the table, as a share of the diameter.
const APPROXIMATE_CLEARANCE: [f64; 3] = [1.06, 1.12, 1.2];
const ROUNDING: f64 = 0.02;
const TAP_TOLERANCE: f64 = 0.15;
const TOUCHING: f64 = 0.0001;

fn regex(pattern: &str) -> Regex {
  Regex::new(pattern).expect("a valid pattern")
}

static FASTENER: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)\b(screw|bolt|nut|stud)s?\b"));
static METRIC: LazyLock<Regex> = LazyLock::new(|| regex(r"M(\d+(?:\.\d+)?)"));
static INCH: LazyLock<Regex> = LazyLock::new(|| regex(r"(?:(\d+)/(\d+)|#(\d+))-(\d+)"));
static LENGTH: LazyLock<Regex> =
  LazyLock::new(|| regex(r"^\s*([\d.]+(?:[eE]-?\d+)?)\s*\*?\s*(\w*)"));

/// A thread, in mm. A pitch of 0 is unknown.
#[derive(Clone, Debug, PartialEq)]
pub struct Size {
  pub name: String,
  pub diameter: f64,
  pub pitch: f64,
}

/// A round hole or shaft where the assembly has it, in meters.
#[derive(Clone, Debug)]
pub struct Cylinder {
  pub face_id: String,
  pub radius: f64,
  pub center: Vec3,
  pub axis: Vec3,
  pub length: f64,
  pub concave: bool,
}

/// An instance's configuration as Onshape's requests need it, or "" for the default.
///
/// Definitions may have it in base64.
pub fn encoded_configuration(instance: &Value) -> String {
  let text = match instance.text("fullConfiguration") {
    "" => instance.text("configuration"),
    text => text,
  };
  if text.is_empty() || text == "default" {
    return String::new();
  }
  let config = GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true);
  let padded = format!("{text}{}", "=".repeat((4 - text.len() % 4) % 4));
  let decoded = GeneralPurpose::new(&STANDARD, config).decode(padded).ok();
  let decoded = decoded.and_then(|bytes| String::from_utf8(bytes).ok());
  decoded.unwrap_or(text.into())
}

/// Python's `unquote_plus`.
fn unquote(text: &str) -> String {
  let bytes = text.as_bytes();
  let mut out = Vec::new();
  let mut at = 0;
  while at < bytes.len() {
    let code = text
      .get(at + 1..at + 3)
      .and_then(|code| u8::from_str_radix(code, 16).ok());
    match (bytes[at], code) {
      (b'%', Some(byte)) => {
        out.push(byte);
        at += 2;
      }
      (b'+', _) => out.push(b' '),
      (byte, _) => out.push(byte),
    }
    at += 1;
  }
  String::from_utf8_lossy(&out).into_owned()
}

/// The settings of a configured part, such as {"Size": "M3", "Length": "10 mm"}.
pub fn read_configuration(instance: &Value) -> IndexMap<String, String> {
  encoded_configuration(instance)
    .split(';')
    .filter_map(|item| item.split_once('='))
    .map(|(key, value)| (unquote(key), unquote(value)))
    .collect()
}

fn number(found: Option<Match<'_>>) -> f64 {
  found.map_or(0.0, |found| found.as_str().parse().unwrap_or(0.0))
}

/// Read a length such as "3 mm" or "0.003*meter", or 0 if there is none.
fn millimeters(expression: &str) -> f64 {
  let Some(found) = LENGTH.captures(expression) else {
    return 0.0;
  };
  let unit = match found[2].to_lowercase().as_str() {
    "mm" | "millimeter" => 1.0,
    "in" | "inch" => 25.4,
    _ => 1000.0,
  };
  number(found.get(1)) * unit
}

/// Find a metric size such as "M3" that isn't part of a longer word or number.
fn metric_size(text: &str) -> Option<String> {
  let mut found = METRIC.captures_iter(text);
  let found = found.find(|found| {
    let whole = found.get(0).expect("the whole match");
    let before = text[..whole.start()].chars().next_back();
    let after = text[whole.end()..].chars().next();
    !before.is_some_and(|c| c.is_ascii_alphanumeric())
      && !after.is_some_and(|c| c.is_ascii_digit() || c == '.')
  })?;
  Some(found[1].into())
}

/// Work out a fastener's thread from its name or configuration.
pub fn thread_size(instance: &Value) -> Option<Size> {
  let name = instance.shown("name", "");
  let name = without_number(&name);
  let configuration = read_configuration(instance);
  let settings: Vec<&str> = configuration
    .iter()
    .filter(|(key, _)| !key.starts_with('@'))
    .map(|(_, value)| value.as_str())
    .collect();
  let setting = |key: &str| millimeters(configuration.get(key).map_or("", String::as_str));
  let (diameter, pitch) = (setting("MajorDiameter"), setting("Pitch"));
  if let Some(metric) = metric_size(name).or_else(|| metric_size(&settings.join(" "))) {
    let nominal: f64 = metric.parse().unwrap_or(0.0);
    let usual = PITCH.iter().find(|(size, _)| *size == nominal);
    return Some(Size {
      name: format!("M{metric}"),
      diameter: nominal,
      pitch: if pitch == 0.0 {
        usual.map_or(0.0, |(_, pitch)| *pitch)
      } else {
        pitch
      },
    });
  }
  let mut inch = INCH.captures_iter(name);
  let inch = inch.find(|found| {
    let start = found.get(0).expect("the whole match").start();
    let before = name[..start].chars().next_back();
    !before.is_some_and(|c| c.is_ascii_digit() || c == '/')
  });
  if let Some(inch) = inch {
    let nominal = if inch.get(1).is_some() {
      number(inch.get(1)) / number(inch.get(2))
    } else {
      0.06 + 0.013 * number(inch.get(3))
    };
    return Some(Size {
      name: inch[0].into(),
      diameter: if diameter == 0.0 {
        nominal * 25.4
      } else {
        diameter
      },
      pitch: 25.4 / number(inch.get(4)),
    });
  }
  (diameter != 0.0).then(|| Size {
    name: format!("{diameter:.2} mm"),
    diameter,
    pitch,
  })
}

pub fn is_washer(instance: &Value) -> bool {
  let name = instance.shown("name", "");
  name.to_lowercase().contains("washer") && !FASTENER.is_match(&name)
}

pub fn is_fastener(instance: &Value) -> bool {
  FASTENER.is_match(&instance.shown("name", ""))
}

/// Say whether a hole, in mm, suits a thread, and why.
pub fn judge(size: &Size, hole: f64) -> (bool, String) {
  let known = CLEARANCE
    .iter()
    .find(|(diameter, _)| *diameter == size.diameter);
  let [low, medium, high] = known.map_or(
    APPROXIMATE_CLEARANCE.map(|factor| size.diameter * factor),
    |(_, range)| *range,
  );
  let advice = format!("a clearance hole should be {low:.1} to {high:.1} mm, ideally {medium:.1}");
  let tap = if size.pitch == 0.0 {
    0.0
  } else {
    size.diameter - size.pitch
  };
  if hole >= size.diameter - ROUNDING {
    if hole < low - ROUNDING {
      return (false, format!("TIGHT: hardly any clearance; {advice}"));
    }
    if hole > high + ROUNDING {
      return (
        true,
        format!("loose for a clearance hole; fine for an insert or a recess ({advice})"),
      );
    }
    return (true, "good clearance hole".into());
  }
  if tap != 0.0 && (hole - tap).abs() <= TAP_TOLERANCE {
    return (
      true,
      "right for cutting a thread, but the screw can't pass through freely".into(),
    );
  }
  let cut = if tap == 0.0 {
    String::new()
  } else {
    format!(", and to cut a thread it should be {tap:.2} mm")
  };
  (
    false,
    format!("TOO SMALL for the screw to pass through: {advice}{cut}"),
  )
}

/// Place a part's cylinder faces in the assembly, leaving out those that aren't all round.
///
/// Onshape often splits a hole into two half faces, so faces on the same line are joined.
pub fn place_cylinders(faces: &[Value], matrix: &Mat4) -> Vec<Cylinder> {
  let vector = |value: &Value| -> Vec3 {
    std::array::from_fn(|i| value.get(i).and_then(Value::as_f64).unwrap_or(0.0))
  };
  let radius = |face: &Value| face.at("radius").as_f64().unwrap_or(0.0);
  let mut groups: Vec<Vec<(&Value, Vec3, Vec3)>> = Vec::new();
  for face in faces {
    let (origin, axis) = (vector(face.at("origin")), vector(face.at("axis")));
    let group = groups.iter_mut().find(|group| {
      let (other, other_origin, other_axis) = group[0];
      let apart = sub(origin, other_origin);
      (radius(face) - radius(other)).abs() < 1e-7
        && face.at("concave") == other.at("concave")
        && dot(axis, other_axis).abs() > 1.0 - 1e-9
        && norm(sub(apart, scale(other_axis, dot(apart, other_axis)))) < 1e-7
        && !(truthy(face.at("round")) || truthy(other.at("round")))
    });
    match group {
      Some(group) => group.push((face, origin, axis)),
      None => groups.push(vec![(face, origin, axis)]),
    }
  }
  let mut cylinders = Vec::new();
  for group in groups {
    let (first, origin, axis) = group[0];
    if group.len() == 1 && !truthy(first.at("round")) {
      continue;
    }
    let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
    for (face, face_origin, face_axis) in &group {
      for end in ["from", "to"] {
        let along = scale(*face_axis, face.at(end).as_f64().unwrap_or(0.0));
        let end = dot(sub(add(*face_origin, along), origin), axis);
        (low, high) = (low.min(end), high.max(end));
      }
    }
    let middle = add(origin, scale(axis, (low + high) / 2.0));
    cylinders.push(Cylinder {
      face_id: first.text("id").into(),
      radius: radius(first),
      center: transform(matrix, middle),
      axis: sub(transform(matrix, axis), transform(matrix, [0.0; 3])),
      length: high - low,
      concave: truthy(first.at("concave")),
    });
  }
  cylinders
}

/// How far the middle of a hole is from a fastener's axis.
pub fn offset(hole: &Cylinder, fastener: &Cylinder) -> f64 {
  let apart = sub(hole.center, fastener.center);
  norm(sub(apart, scale(fastener.axis, dot(apart, fastener.axis))))
}

fn is_parallel(a: &Cylinder, b: &Cylinder) -> bool {
  dot(a.axis, b.axis).abs() >= 1f64.to_radians().cos()
}

/// The thread or shank of a fastener: its cylinder with the most surface.
pub fn main_cylinder(fastener: &[Cylinder]) -> &Cylinder {
  first_max(fastener, |c| c.radius * c.length).expect("a fastener with round faces")
}

/// The holes of a part that a fastener is in, smallest first.
pub fn matching_holes<'a>(
  fastener: &[Cylinder],
  part: &'a [Cylinder],
  size: &Size,
) -> Vec<&'a Cylinder> {
  let main = main_cylinder(fastener);
  let along = |cylinder: &Cylinder| dot(sub(cylinder.center, main.center), main.axis);
  let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
  for own in fastener.iter().filter(|own| is_parallel(own, main)) {
    low = low.min(along(own) - own.length / 2.0);
    high = high.max(along(own) + own.length / 2.0);
  }
  let mut found: Vec<&Cylinder> = part
    .iter()
    .filter(|hole| hole.concave && is_parallel(hole, main))
    .filter(|hole| {
      let (along, half) = (along(hole), hole.length / 2.0);
      low - TOUCHING <= along + half
        && along - half <= high + TOUCHING
        && offset(hole, main) * 1000.0 <= size.diameter / 2.0
    })
    .collect();
  found.sort_by(|a, b| a.radius.total_cmp(&b.radius));
  found
}

/// A fastener, its thread, and the hole it is in in each part around it.
pub struct Fit<'a> {
  pub fastener: &'a PlacedPart,
  pub size: Size,
  pub holes: Vec<(&'a PlacedPart, &'a Cylinder, f64)>, // with how far off center, in meters
}

pub fn format_hole_fit(results: &[Fit<'_>], unchecked: &[String]) -> String {
  let mut bad: IndexMap<String, Vec<&str>> = IndexMap::new();
  let mut good: IndexMap<String, Vec<&str>> = IndexMap::new();
  let mut alone = Vec::new();
  for fit in results {
    let (name, size) = (fit.fastener.name.as_str(), &fit.size);
    if fit.holes.is_empty() {
      alone.push(format!("{name} ({})", size.name));
    }
    for (part, hole, apart) in &fit.holes {
      let diameter = hole.radius * 2000.0;
      let (mut fine, mut reason) = judge(size, diameter);
      let room = (diameter - size.diameter).max(0.0) / 2.0;
      let apart = apart * 1000.0;
      if apart > room + 0.05 {
        fine = false;
        reason.push_str(&format!(". It is also {apart:.2} mm off center"));
      }
      let text = format!(
        "{} in a {diameter:.2} mm hole in {}: {reason}",
        size.name, part.name
      );
      let found = if fine { &mut good } else { &mut bad };
      found.entry(text).or_default().push(name);
    }
  }
  let grouped = |found: IndexMap<String, Vec<&str>>| -> Vec<String> {
    let found = found.into_iter();
    found
      .map(|(text, names)| format!("{text}\n  Fasteners: {}", names.join(", ")))
      .collect()
  };
  let verdict = if bad.is_empty() {
    "No size problems found".into()
  } else {
    format!("{} PROBLEM(S)", bad.values().map(Vec::len).sum::<usize>())
  };
  let mut lines = vec![format!("{verdict}. Checked {} fastener(s).", results.len())];
  lines.extend(bullets("Problems", grouped(bad)));
  lines.extend(bullets("Fine", grouped(good)));
  lines.extend(bullets("No hole found around these", alone));
  lines.extend(bullets("NOT CHECKED", unchecked));
  if !results.is_empty() {
    lines.push(String::new());
    lines.push("Printed holes usually come out slightly smaller than drawn.".into());
  }
  lines.join("\n")
}

/// Holes of the same size, to describe each size once.
pub fn radius_key(hole: &Cylinder) -> u64 {
  pyfmt::round(hole.radius, 6).to_bits()
}
