//! Small vector and matrix helpers.

pub type Vec3 = [f64; 3];
pub type Mat3 = [Vec3; 3];
pub type Mat4 = [f64; 16];

pub const IDENTITY: Mat4 = [
  1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
];

pub fn add(a: Vec3, b: Vec3) -> Vec3 {
  [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub fn sub(a: Vec3, b: Vec3) -> Vec3 {
  [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn scale(a: Vec3, by: f64) -> Vec3 {
  [a[0] * by, a[1] * by, a[2] * by]
}

pub fn dot(a: Vec3, b: Vec3) -> f64 {
  a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn cross(a: Vec3, b: Vec3) -> Vec3 {
  [
    a[1] * b[2] - a[2] * b[1],
    a[2] * b[0] - a[0] * b[2],
    a[0] * b[1] - a[1] * b[0],
  ]
}

pub fn norm(a: Vec3) -> f64 {
  dot(a, a).sqrt()
}

/// Scale to length 1. A zero vector stays as it is.
pub fn normalized(a: Vec3) -> Vec3 {
  let length = norm(a);
  if length == 0.0 {
    a
  } else {
    [a[0] / length, a[1] / length, a[2] / length]
  }
}

/// Multiply a 3x3 matrix, given as rows, with a vector.
pub fn rotate(rows: &Mat3, v: Vec3) -> Vec3 {
  [dot(rows[0], v), dot(rows[1], v), dot(rows[2], v)]
}

/// Move a point by a row-major 4x4 matrix.
pub fn transform(m: &Mat4, v: Vec3) -> Vec3 {
  [0, 4, 8].map(|i| m[i] * v[0] + m[i + 1] * v[1] + m[i + 2] * v[2] + m[i + 3])
}
