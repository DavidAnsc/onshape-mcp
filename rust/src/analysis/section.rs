//! Cut tessellated geometry with planes and draw what is left as a shaded PNG.
//!
//! Onshape's `/shadedviews` endpoints have no way to apply a section, so sectioned
//! screenshots are drawn here from the triangles Onshape returns. No API calls.
//!
//! Triangles are cut and drawn one at a time, so the only large thing here is one small
//! record per pixel, however many triangles there are.

use std::collections::HashMap;
use std::sync::Arc;

use super::geometry::{
  Mat3, Mat4, Vec3, add, cross, dot, norm, normalized, rotate, scale, sub, transform,
};
use crate::error::{Error, Result};

const SUPERSAMPLE: usize = 2;
const MARGIN: f64 = 0.04;
pub const HIGHLIGHT_COLOR: Vec3 = [1.0, 0.5, 0.0];
const LIGHT: Vec3 = [-0.3, 0.5, 0.8];
/// Marks a pixel's face number when the pixel shows cut material.
const CUT: u32 = 1 << 31;
const BACKGROUND: u32 = u32::MAX;

pub type Triangle = [Vec3; 3];

#[derive(Debug, Default)]
pub struct Face {
  pub id: String,
  pub triangles: Vec<Triangle>, // counter-clockwise seen from outside
}

/// One part's geometry in meters, in the part's own coordinates. Copies of a part share it.
#[derive(Debug)]
pub struct Mesh {
  pub part_id: String,
  pub faces: Vec<Face>,
  pub color: Vec3,
  pub solid: bool, // false for surfaces, which have no inside to fill
}

/// A mesh, placed in the world and with the colors to draw it in.
#[derive(Clone, Debug)]
pub struct Body {
  pub mesh: Arc<Mesh>,
  pub transform: Option<Mat4>,
  pub color: Option<Vec3>,               // instead of the part's own
  pub face_colors: HashMap<usize, Vec3>, // by face number
}

impl Body {
  pub fn new(mesh: Arc<Mesh>) -> Self {
    Self {
      mesh,
      transform: None,
      color: None,
      face_colors: HashMap::new(),
    }
  }

  /// Color the faces with these IDs.
  pub fn color_faces(&mut self, colors: &HashMap<&str, Vec3>) {
    for (number, face) in self.mesh.faces.iter().enumerate() {
      if let Some(color) = colors.get(face.id.as_str()) {
        self.face_colors.insert(number, *color);
      }
    }
  }

  fn main_color(&self) -> Vec3 {
    self.color.unwrap_or(self.mesh.color)
  }

  /// Every triangle in world coordinates, with the number of its face.
  pub fn triangles(&self) -> impl Iterator<Item = (usize, Triangle)> + '_ {
    self
      .mesh
      .faces
      .iter()
      .enumerate()
      .flat_map(move |(number, face)| {
        face
          .triangles
          .iter()
          .map(move |triangle| match &self.transform {
            Some(matrix) => (number, triangle.map(|corner| transform(matrix, corner))),
            None => (number, *triangle),
          })
      })
  }
}

/// A section plane through `point`, in meters.
#[derive(Clone, Copy, Debug)]
pub struct Plane {
  pub point: Vec3,
  pub normal: Vec3,
}

/// 3x3 rotation from model to view axes, for the same views as the plain screenshots.
///
/// Its rows are which way is right, up, and towards the viewer.
pub fn view_rotation(view: &str) -> Result<Mat3> {
  let rows: Mat3 = match view.trim().to_lowercase().as_str() {
    "front" => [[1., 0., 0.], [0., 0., 1.], [0., -1., 0.]],
    "back" => [[-1., 0., 0.], [0., 0., 1.], [0., 1., 0.]],
    "left" => [[0., -1., 0.], [0., 0., 1.], [-1., 0., 0.]],
    "right" => [[0., 1., 0.], [0., 0., 1.], [1., 0., 0.]],
    "top" => [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
    "bottom" => [[1., 0., 0.], [0., -1., 0.], [0., 0., -1.]],
    "iso" | "isometric" => [[1., 1., 0.], [-1., 1., 2.], [1., -1., 1.]],
    _ => {
      let values: std::result::Result<Vec<f64>, _> =
        view.split(',').map(|v| v.trim().parse()).collect();
      match values {
        Ok(v) if v.len() == 12 => [[v[0], v[1], v[2]], [v[4], v[5], v[6]], [v[8], v[9], v[10]]],
        _ => {
          return Err(Error::value(format!(
            "Unknown view '{view}': use front, back, left, right, top, bottom, iso, isometric, \
             or a 12-number view matrix"
          )));
        }
      }
    }
  };
  Ok(rows.map(normalized))
}

/// Remove the part of some triangles on the viewer's side of a plane.
///
/// `normal` must have length 1 and point towards the viewer.
fn cut(triangles: &[Triangle], point: Vec3, normal: Vec3, out: &mut Vec<Triangle>) {
  for triangle in triangles {
    let distance = triangle.map(|corner| dot(sub(corner, point), normal));
    let kept = distance.map(|d| d <= 0.0);
    let count = kept.iter().filter(|&&k| k).count();
    if count == 3 {
      out.push(*triangle);
    }
    if count == 0 || count == 3 {
      continue;
    }
    // Turn the triangle so the corner that is alone on its side comes first.
    let alone = (0..3).find(|&i| kept[i] == (count == 1)).unwrap_or(0);
    let order = [alone, (alone + 1) % 3, (alone + 2) % 3];
    let [a, b, c] = order.map(|i| triangle[i]);
    let [da, db, dc] = order.map(|i| distance[i]);
    let ab = add(a, scale(sub(b, a), da / (da - db)));
    let ac = add(a, scale(sub(c, a), da / (da - dc)));
    if count == 1 {
      out.push([a, ab, ac]);
    } else {
      out.push([ab, b, c]);
      out.push([ab, c, ac]);
    }
  }
}

/// Call `draw` with the body number, face number and view coordinates of all that is left.
fn each_visible(
  bodies: &[Body],
  planes: &[Plane],
  rotation: &Mat3,
  mut draw: impl FnMut(usize, usize, Triangle),
) {
  let planes: Vec<(Vec3, Vec3)> = planes
    .iter()
    .map(|plane| {
      let normal = normalized(plane.normal);
      let away = dot(normal, rotation[2]) < -1e-9;
      (plane.point, if away { scale(normal, -1.0) } else { normal })
    })
    .collect();
  let (mut pieces, mut next) = (Vec::new(), Vec::new());
  for (index, body) in bodies.iter().enumerate() {
    for (face, triangle) in body.triangles() {
      pieces.clear();
      pieces.push(triangle);
      for (point, normal) in &planes {
        next.clear();
        cut(&pieces, *point, *normal, &mut next);
        std::mem::swap(&mut pieces, &mut next);
      }
      for piece in &pieces {
        draw(index, face, piece.map(|corner| rotate(rotation, corner)));
      }
    }
  }
}

#[derive(Clone, Copy)]
struct Pixel {
  depth: f64,
  face: u32, // number among all bodies' faces, with CUT added for cut material
  light: f32,
}

/// Visit every pixel whose center is inside a triangle, with its depth there.
///
/// `corners` has x and y in pixels and z growing towards the viewer.
fn fill(corners: &Triangle, width: usize, height: usize, mut paint: impl FnMut(usize, f64)) {
  let [a, b, c] = *corners;
  let area = (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1]);
  if area.is_nan() || area.abs() <= 1e-12 {
    return;
  }
  let slope_x = ((b[2] - a[2]) * (c[1] - a[1]) - (c[2] - a[2]) * (b[1] - a[1])) / area;
  let slope_y = ((c[2] - a[2]) * (b[0] - a[0]) - (b[2] - a[2]) * (c[0] - a[0])) / area;
  // Pixel centers are at +0.5.
  let first = |from: f64, limit: usize| (from - 0.5).ceil().clamp(0.0, limit as f64) as i64;
  let last = |to: f64, limit: usize| (to - 0.5).floor().clamp(-1.0, limit as f64 - 1.0) as i64;
  let low = a[1].min(b[1]).min(c[1]);
  let high = a[1].max(b[1]).max(c[1]);
  for row in first(low, height)..=last(high, height) {
    let y = row as f64 + 0.5;
    let (mut left, mut right) = (f64::NEG_INFINITY, f64::INFINITY);
    for (from, to) in [(a, b), (b, c), (c, a)] {
      // Inside this edge when slope * x + offset >= 0.
      let slope = -(to[1] - from[1]) * area.signum();
      let offset = (to[0] - from[0]) * area.signum() * (y - from[1]) - slope * from[0];
      if slope > 0.0 {
        left = left.max(-offset / slope);
      } else if slope < 0.0 {
        right = right.min(-offset / slope);
      }
    }
    for column in first(left, width)..=last(right, width) {
      let depth = a[2] + slope_x * (column as f64 + 0.5 - a[0]) + slope_y * (y - a[1]);
      paint(row as usize * width + column as usize, depth);
    }
  }
}

/// Draw bodies cut by planes, scaled to fit the image, as a PNG.
///
/// The side of each plane facing the viewer is removed, so the cut is always visible.
/// Cut material is hatched.
pub fn render_section(
  bodies: &[Body],
  planes: &[Plane],
  rotation: &Mat3,
  width: usize,
  height: usize,
) -> Result<Vec<u8>> {
  let (mut low, mut top) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
  each_visible(bodies, planes, rotation, |_, _, triangle| {
    for corner in triangle {
      for axis in 0..3 {
        low[axis] = low[axis].min(corner[axis]);
        top[axis] = top[axis].max(corner[axis]);
      }
    }
  });
  if low[0] > top[0] {
    return Err(Error::value(
      "The section removes everything: move the plane or change the view",
    ));
  }

  let (wide, high) = (width * SUPERSAMPLE, height * SUPERSAMPLE);
  let extent = sub(top, low).map(|size| size.max(1e-9));
  let size = (1.0 - 2.0 * MARGIN) * (wide as f64 / extent[0]).min(high as f64 / extent[1]);
  let middle = scale(add(low, top), 0.5);
  let light = normalized(LIGHT);
  let bias = 1e-5 * size * norm(extent);

  // Faces are numbered across all bodies.
  let mut first_face = Vec::with_capacity(bodies.len());
  let mut face_info: Vec<(u32, Vec3)> = Vec::new();
  for (index, body) in bodies.iter().enumerate() {
    first_face.push(face_info.len());
    for number in 0..body.mesh.faces.len() {
      let own = body.face_colors.get(&number).copied();
      let color = own.unwrap_or(body.main_color());
      face_info.push((index as u32, color));
    }
  }

  let empty = Pixel {
    depth: f64::NEG_INFINITY,
    face: BACKGROUND,
    light: 0.0,
  };
  let mut pixels = vec![empty; wide * high];
  each_visible(bodies, planes, rotation, |index, face, triangle| {
    let normal = normalized(cross(
      sub(triangle[1], triangle[0]),
      sub(triangle[2], triangle[0]),
    ));
    // Looking into a solid through its cut, the first thing met is the back of one of its
    // walls. So wherever that happens, the pixel shows cut material. The small bias settles
    // ties between parts that touch.
    let cut_open = bodies[index].mesh.solid && normal[2] < 0.0;
    let bias = if cut_open { bias } else { 0.0 };
    let face = (first_face[index] + face) as u32 | if cut_open { CUT } else { 0 };
    let light = (0.45 + 0.55 * dot(normal, light).abs()) as f32;
    let corners = triangle.map(|corner| {
      let [x, y, z] = scale(sub(corner, middle), size);
      [x + wide as f64 / 2.0, high as f64 / 2.0 - y, z]
    });
    fill(&corners, wide, high, |at, depth| {
      let depth = depth + bias;
      if depth >= pixels[at].depth {
        pixels[at] = Pixel { depth, face, light };
      }
    });
  });

  // What a pixel belongs to, for drawing an outline wherever it changes.
  let region = |face: u32| match face {
    BACKGROUND => (0, 0),
    face if face & CUT != 0 => (1, face_info[(face ^ CUT) as usize].0),
    face => (2, face),
  };
  let color = |row: usize, column: usize| -> Vec3 {
    let pixel = pixels[row * wide + column];
    let here = region(pixel.face);
    let differs = |row: usize, column: usize| region(pixels[row * wide + column].face) != here;
    if (column > 0 && differs(row, column - 1))
      || (column + 1 < wide && differs(row, column + 1))
      || (row > 0 && differs(row - 1, column))
      || (row + 1 < high && differs(row + 1, column))
    {
      return [0.1; 3];
    }
    if pixel.face == BACKGROUND {
      return [1.0; 3];
    }
    if pixel.face & CUT == 0 {
      return scale(face_info[pixel.face as usize].1, pixel.light as f64);
    }
    // Neighboring parts usually differ in number, so alternate the hatch direction.
    let owner = face_info[(pixel.face ^ CUT) as usize].0 as usize;
    let direction = if owner % 2 == 1 { 1 } else { -1 };
    let along = (column as i64 + direction * row as i64).rem_euclid(8 * SUPERSAMPLE as i64);
    let fill = bodies[owner].main_color().map(|value| 0.5 + 0.5 * value);
    if along < SUPERSAMPLE as i64 {
      scale(fill, 0.5)
    } else {
      fill
    }
  };

  let mut image = Vec::with_capacity(width * height * 3);
  for row in 0..height {
    for column in 0..width {
      let mut sum = [0.0; 3];
      for y in 0..SUPERSAMPLE {
        for x in 0..SUPERSAMPLE {
          sum = add(sum, color(row * SUPERSAMPLE + y, column * SUPERSAMPLE + x));
        }
      }
      let share = 1.0 / (SUPERSAMPLE * SUPERSAMPLE) as f64;
      image
        .extend(sum.map(|value| ((value * share).clamp(0.0, 1.0) * 255.0).round_ties_even() as u8));
    }
  }
  encode_png(&image, width, height)
}

fn encode_png(image: &[u8], width: usize, height: usize) -> Result<Vec<u8>> {
  let failed = |error: png::EncodingError| Error::other("RuntimeError", error.to_string());
  let mut out = Vec::new();
  let mut encoder = png::Encoder::new(&mut out, width as u32, height as u32);
  encoder.set_color(png::ColorType::Rgb);
  encoder.set_depth(png::BitDepth::Eight);
  let mut writer = encoder.write_header().map_err(failed)?;
  writer.write_image_data(image).map_err(failed)?;
  writer.finish().map_err(failed)?;
  Ok(out)
}
