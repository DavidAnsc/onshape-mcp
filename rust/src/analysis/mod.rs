//! Works things out from what Onshape sends. No API calls.

pub mod assembly_parts;
pub mod attention;
pub mod compare;
pub mod connections;
pub mod explain;
pub mod exported;
pub mod face_cs;
pub mod face_gap;
pub mod folders;
pub mod geometry;
pub mod hardware;
pub mod hole_fit;
pub mod interference;
pub mod mesh_overlap;
pub mod outline;
pub mod part_outline;
pub mod positioning;
pub mod section;

use indexmap::{IndexMap, IndexSet};

pub const METERS_TO_INCHES: f64 = 1.0 / 0.0254;

/// Names by ID, in Onshape's order.
pub type Names = IndexMap<String, String>;

/// A blank line, a title and a bullet for each line, or nothing if there are no lines.
pub fn bullets<T: std::fmt::Display>(
  title: &str,
  lines: impl IntoIterator<Item = T>,
) -> Vec<String> {
  let lines: Vec<String> = lines.into_iter().map(|line| format!("- {line}")).collect();
  if lines.is_empty() {
    return lines;
  }
  let mut section = vec![String::new(), format!("{title}:")];
  section.extend(lines);
  section
}

/// The first item with the highest score, like Python's `max`.
pub fn first_max<T>(items: impl IntoIterator<Item = T>, score: impl Fn(&T) -> f64) -> Option<T> {
  items.into_iter().reduce(|best, item| {
    if score(&item) > score(&best) {
      item
    } else {
      best
    }
  })
}

/// Drop repeats, keeping the order.
pub fn unique<T: Clone + std::hash::Hash + Eq>(items: &[T]) -> Vec<T> {
  let items: IndexSet<T> = items.iter().cloned().collect();
  items.into_iter().collect()
}

/// Count how often each item occurs, in order of first appearance.
pub fn count<T: std::hash::Hash + Eq>(items: impl IntoIterator<Item = T>) -> IndexMap<T, usize> {
  let mut counts = IndexMap::new();
  for item in items {
    *counts.entry(item).or_insert(0) += 1;
  }
  counts
}

/// Remove the number Onshape adds to an instance's name, such as " <2>".
pub fn without_number(name: &str) -> &str {
  let base = name
    .strip_suffix('>')
    .and_then(|rest| rest.rsplit_once(" <"));
  match base {
    Some((base, number)) if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) => {
      base
    }
    _ => name,
  }
}
