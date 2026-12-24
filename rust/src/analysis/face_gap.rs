//! Closest points between two sets of tessellated face triangles, in meters.

use super::geometry::{Vec3, add, cross, dot, norm, normalized, scale, sub};
use super::section::Triangle;

pub const CONTACT_EPSILON: f64 = 1e-9;
const MAX_PAIRS: usize = 2_000_000;

#[derive(Clone, Copy)]
pub struct Gap {
  pub first: Vec3,
  pub second: Vec3,
  pub distance: f64,
}

impl Gap {
  fn new(first: Vec3, second: Vec3) -> Self {
    Self {
      first,
      second,
      distance: norm(sub(first, second)),
    }
  }

  fn consider(&mut self, first: Vec3, second: Vec3) {
    let next = Self::new(first, second);
    if next.distance < self.distance {
      *self = next;
    }
  }
}

fn edges([a, b, c]: Triangle) -> [[Vec3; 2]; 3] {
  [[a, b], [b, c], [c, a]]
}

fn normal([a, b, c]: Triangle) -> Vec3 {
  normalized(cross(sub(b, a), sub(c, a)))
}

fn inside(point: Vec3, triangle: Triangle, normal: Vec3) -> bool {
  edges(triangle)
    .iter()
    .all(|&[start, end]| dot(cross(sub(end, start), sub(point, start)), normal) >= 0.0)
}

fn on_segment(point: Vec3, [start, end]: [Vec3; 2]) -> Vec3 {
  let along = sub(end, start);
  let length_squared = dot(along, along);
  if length_squared == 0.0 {
    return start;
  }
  let fraction = (dot(sub(point, start), along) / length_squared).clamp(0.0, 1.0);
  add(start, scale(along, fraction))
}

fn edge_face_gap(gap: &mut Gap, edge: [Vec3; 2], triangle: Triangle, flip: bool) {
  let normal = normal(triangle);
  if normal == [0.0; 3] {
    return;
  }
  let distances = edge.map(|p| dot(sub(p, triangle[0]), normal));
  for (point, distance) in edge.into_iter().zip(distances) {
    let projected = sub(point, scale(normal, distance));
    if inside(projected, triangle, normal) {
      if flip {
        gap.consider(projected, point);
      } else {
        gap.consider(point, projected);
      }
    }
  }
  let [from, to] = distances;
  if from.signum() != to.signum() {
    let crossing = add(edge[0], scale(sub(edge[1], edge[0]), from / (from - to)));
    if inside(crossing, triangle, normal) {
      gap.consider(crossing, crossing);
    }
  }
}

fn edge_gap(gap: &mut Gap, first: [Vec3; 2], second: [Vec3; 2]) {
  for point in first {
    gap.consider(point, on_segment(point, second));
  }
  for point in second {
    gap.consider(on_segment(point, first), point);
  }
  let u = sub(first[1], first[0]);
  let v = sub(second[1], second[0]);
  let delta = sub(second[0], first[0]);
  let n = cross(u, v);
  let squared = dot(n, n);
  if squared > 0.0 {
    let a = dot(cross(delta, v), n) / squared;
    let b = dot(cross(delta, u), n) / squared;
    if (0.0..=1.0).contains(&a) && (0.0..=1.0).contains(&b) {
      gap.consider(add(first[0], scale(u, a)), add(second[0], scale(v, b)));
    }
  }
}

fn bounds(triangle: Triangle) -> [Vec3; 2] {
  let [a, b, c] = triangle;
  [
    std::array::from_fn(|i| a[i].min(b[i]).min(c[i])),
    std::array::from_fn(|i| a[i].max(b[i]).max(c[i])),
  ]
}

pub fn closest(first: &[Triangle], second: &[Triangle]) -> Result<Gap, &'static str> {
  let (Some(a), Some(b)) = (first.first(), second.first()) else {
    return Err("One or both selected faces have no tessellated triangles.");
  };
  if first.len().saturating_mul(second.len()) > MAX_PAIRS {
    return Err("The selected faces exceed the triangle pair limit for a gap estimate.");
  }
  let mut best = Gap::new(a[0], b[0]);
  let second: Vec<_> = second.iter().map(|&t| (t, bounds(t))).collect();
  for &a in first {
    let [low_a, high_a] = bounds(a);
    for &(b, [low_b, high_b]) in &second {
      let lower_squared: f64 = (0..3)
        .map(|i| {
          (low_a[i] - high_b[i])
            .max(low_b[i] - high_a[i])
            .max(0.0)
            .powi(2)
        })
        .sum();
      if lower_squared > best.distance.powi(2) {
        continue;
      }
      for edge in edges(a) {
        edge_face_gap(&mut best, edge, b, false);
        for other in edges(b) {
          edge_gap(&mut best, edge, other);
        }
      }
      for edge in edges(b) {
        edge_face_gap(&mut best, edge, a, true);
      }
      if best.distance <= CONTACT_EPSILON {
        return Ok(best);
      }
    }
  }
  Ok(best)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn parallel_faces_report_closest_points() {
    let a = [[0., 0., 0.], [4., 0., 0.], [0., 4., 0.]];
    let b = [[1., 1., 2.], [2., 1., 2.], [1., 2., 2.]];
    let gap = closest(&[a], &[b]).unwrap();
    assert_eq!(gap.distance, 2.0);
    assert_eq!(gap.first, [1., 1., 0.]);
    assert_eq!(gap.second, [1., 1., 2.]);
  }

  #[test]
  fn detects_crossing_through_the_interior_of_a_face() {
    let a = [[0., 0., 0.], [4., 0., 0.], [0., 4., 0.]];
    let b = [[1., 1., -1.], [1., 1., 1.], [2., 1., 1.]];
    let gap = closest(&[a], &[b]).unwrap();
    assert_eq!(gap.distance, 0.0);
    assert_eq!(gap.first, gap.second);
  }

  #[test]
  fn gap_between_bounded_faces_differs_from_plane_separation() {
    let a = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]];
    let b = [[3., 0., 0.], [4., 0., 0.], [3., 1., 0.]];
    assert_eq!(closest(&[a], &[b]).unwrap().distance, 2.0);
  }
}
