//! Intersect the meshes of parts to find real overlaps. In mm.

use std::collections::HashMap;

use indexmap::IndexMap;
use manifold_rust::manifold::Manifold;
use manifold_rust::types::{Error as MeshError, MeshGLP};

use super::assembly_parts::{PartPath, PlacedPart};
use super::hole_fit::is_fastener;
use super::section::Body;

/// Overlaps thinner than this on average come from curves being approximated.
const MIN_THICKNESS_MM: f64 = 0.05;
const MAX_SHOWN: usize = 50;

/// Reasons that parts couldn't be checked, by name.
pub type Problems = IndexMap<String, String>;

pub struct Overlap {
  first: PlacedPart,
  second: PlacedPart,
  volume: f64,
  thickness: f64,
  low: [f64; 3],
  high: [f64; 3],
}

pub struct Overlaps {
  pub found: Vec<Overlap>,
  pub slivers: usize,
  pub problems: Problems,
}

fn solid(body: &Body) -> Result<Manifold, &'static str> {
  if !body.mesh.solid {
    return Err("it is a surface, not a solid");
  }
  // Faces are meshed separately, so corners are joined where they are the same to 1e-6 mm.
  let mut numbers: HashMap<[u64; 3], u32> = HashMap::new();
  let mut mesh = MeshGLP::<f64, u32> {
    num_prop: 3,
    ..Default::default()
  };
  for (_, triangle) in body.triangles() {
    let corners = triangle.map(|corner| {
      // Adding 0 turns -0 into 0.
      let corner = corner.map(|value| (value * 1000.0 * 1e6).round_ties_even() / 1e6 + 0.0);
      let next = numbers.len() as u32;
      *numbers.entry(corner.map(f64::to_bits)).or_insert_with(|| {
        mesh.vert_properties.extend(corner);
        next
      })
    });
    if corners[0] != corners[1] && corners[1] != corners[2] && corners[0] != corners[2] {
      mesh.tri_verts.extend(corners);
    }
  }
  mesh.merge();
  let solid = Manifold::from_mesh_glp(&mesh);
  // Written so that a volume that isn't a number counts as wrong.
  let has_volume = solid.volume() > 0.0;
  if solid.status() != MeshError::NoError || solid.is_empty() || !has_volume {
    return Err("its mesh isn't closed");
  }
  Ok(solid)
}

/// Intersect each pair of parts.
pub fn find_overlaps(
  pairs: &[(PlacedPart, PlacedPart)],
  bodies: &HashMap<PartPath, Body>,
) -> Overlaps {
  let mut result = Overlaps {
    found: Vec::new(),
    slivers: 0,
    problems: Problems::new(),
  };
  let mut solids: IndexMap<&PartPath, Option<Manifold>> = IndexMap::new();
  for part in pairs.iter().flat_map(|(first, second)| [first, second]) {
    solids
      .entry(&part.path)
      .or_insert_with(|| match solid(&bodies[&part.path]) {
        Ok(solid) => Some(solid),
        Err(problem) => {
          result.problems.insert(part.name.clone(), problem.into());
          None
        }
      });
  }
  for (first, second) in pairs {
    let (Some(a), Some(b)) = (&solids[&first.path], &solids[&second.path]) else {
      continue;
    };
    let shared = a.intersection(b);
    let volume = shared.volume();
    if shared.is_empty() || volume <= 0.0 {
      continue;
    }
    let thickness = 2.0 * volume / shared.surface_area();
    if thickness < MIN_THICKNESS_MM {
      result.slivers += 1;
      continue;
    }
    let space = shared.bounding_box();
    result.found.push(Overlap {
      first: first.clone(),
      second: second.clone(),
      volume,
      thickness,
      low: [space.min.x, space.min.y, space.min.z],
      high: [space.max.x, space.max.y, space.max.z],
    });
  }
  result.found.sort_by(|a, b| b.volume.total_cmp(&a.volume));
  result
}

fn describe(overlap: &Overlap) -> String {
  let place: Vec<String> = ["X", "Y", "Z"]
    .iter()
    .enumerate()
    .map(|(i, axis)| {
      let [low, high] = [overlap.low[i], overlap.high[i]].map(|value| value / 25.4);
      format!("{axis} {low:.3} to {high:.3}")
    })
    .collect();
  format!(
    "- {} and {}: {:.2} cubic mm, {:.2} mm thick on average\n  Where, in inches: {}",
    overlap.first.name,
    overlap.second.name,
    overlap.volume,
    overlap.thickness,
    place.join(", ")
  )
}

/// `checked` is how many pairs were intersected.
pub fn format_overlaps(overlaps: Overlaps, checked: usize) -> String {
  let Overlaps {
    found,
    slivers,
    problems,
  } = overlaps;
  let is_thread = |o: &Overlap| is_fastener(&o.first.instance) || is_fastener(&o.second.instance);
  let (threads, real): (Vec<Overlap>, Vec<Overlap>) = found.into_iter().partition(is_thread);
  let mut verdict = if real.is_empty() {
    "No parts truly overlap.".into()
  } else {
    format!("{} TRUE OVERLAP(S).", real.len())
  };
  if !problems.is_empty() {
    verdict.push_str(&format!(" {} part(s) NOT CHECKED.", problems.len()));
  }
  if !threads.is_empty() {
    verdict.push_str(&format!(" {} more involve a screw or nut.", threads.len()));
  }
  let mut lines = vec![
    verdict,
    format!("Intersected the meshes of {checked} pair(s) whose bounding boxes overlap."),
  ];
  for (title, found) in [
    ("Overlapping parts, largest first", real),
    (
      "Screws and nuts. Often just threads, but check_hole_fit shows if a hole is too small",
      threads,
    ),
  ] {
    if found.is_empty() {
      continue;
    }
    lines.push(format!("\n{title}:"));
    lines.extend(found.iter().take(MAX_SHOWN).map(describe));
    if found.len() > MAX_SHOWN {
      let left = found.len() - MAX_SHOWN;
      lines.push(format!("... and {left} smaller ones"));
    }
  }
  let problems = problems.iter().map(|(name, why)| format!("{name}: {why}"));
  lines.extend(super::bullets("NOT CHECKED", problems));
  if slivers > 0 {
    lines.push(format!(
      "\nIgnored {slivers} overlap(s) thinner than {MIN_THICKNESS_MM} mm on average. Curves are \
       approximated, so parts that only touch can look like that."
    ));
  }
  lines.join("\n")
}
