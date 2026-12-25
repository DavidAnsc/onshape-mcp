//! Reads a model that Onshape exported as glTF: where every part is, and its shape.
//!
//! The file has one mesh piece per face, but not the faces' IDs or exact surfaces. So planes and
//! cylinders are recognized from their triangles.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use serde_json::{Value, json};

use super::assembly_parts::{BoundingBox, PartPath};
use super::folders::{Kind, Tree};
use super::geometry::{IDENTITY, Mat4, Vec3, add, cross, dot, norm, normalized, scale, sub};
use super::section::{Body, Face, Mesh, Triangle};
use crate::error::{Error, Result};
use crate::json::Json;

/// How far, in meters, the corners of a mesh may be from the surface they are on.
const FIT: f64 = 2e-6;
/// How far the box around a mesh may be from the box around the exact face.
const BOX_FIT: f64 = 2e-4;
/// Positions have 24 bits, so rounding them brings back the exact value of most.
const ROUNDING: f64 = 1e7;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Document {
  #[serde(default)]
  scenes: Vec<Scene>,
  #[serde(default)]
  nodes: Vec<Node>,
  #[serde(default)]
  meshes: Vec<RawMesh>,
  #[serde(default)]
  accessors: Vec<Accessor>,
  #[serde(default)]
  buffer_views: Vec<BufferView>,
  #[serde(default)]
  buffers: Vec<Buffer>,
  #[serde(default)]
  materials: Vec<Material>,
}

#[derive(Deserialize)]
struct Scene {
  #[serde(default)]
  nodes: Vec<usize>,
}

#[derive(Deserialize)]
struct Node {
  #[serde(default)]
  name: String,
  #[serde(default)]
  children: Vec<usize>,
  matrix: Option<Mat4>, // column-major
  mesh: Option<usize>,
  #[serde(default)]
  extensions: Extensions,
}

#[derive(Default, Deserialize)]
struct Extensions {
  #[serde(rename = "PTC_onshape_metadata", default)]
  onshape: Metadata,
}

#[derive(Default, Deserialize)]
struct Metadata {
  #[serde(default)]
  entity_type: String,
  #[serde(default)]
  id: Vec<String>,
}

#[derive(Deserialize)]
struct RawMesh {
  #[serde(default)]
  primitives: Vec<Primitive>,
}

#[derive(Deserialize)]
struct Primitive {
  attributes: Attributes,
  indices: Option<usize>,
  material: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "UPPERCASE")]
struct Attributes {
  position: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Accessor {
  buffer_view: usize,
  #[serde(default)]
  byte_offset: usize,
  component_type: u32,
  count: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BufferView {
  buffer: usize,
  #[serde(default)]
  byte_offset: usize,
  byte_stride: Option<usize>,
}

#[derive(Deserialize)]
struct Buffer {
  uri: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Material {
  pbr_metallic_roughness: Option<Color>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Color {
  base_color_factor: Option<[f64; 4]>,
}

/// The shapes of the parts, by where they are. In a Part Studio, that is just the part's ID.
#[derive(Default)]
pub struct Geometry {
  pub bodies: BTreeMap<PartPath, Body>,
  /// What is known about each face of a body, in the order of its mesh.
  pub surfaces: HashMap<PartPath, Arc<Vec<Value>>>,
}

pub struct Exported {
  /// Like the assembly definitions of Onshape's API, with what the file has of them.
  pub definition: Value,
  pub geometry: Geometry,
}

fn broken(problem: &str) -> Error {
  Error::value(format!("the exported file can't be read: {problem}"))
}

impl Document {
  /// Read an accessor's values, with some numbers of 4 bytes each.
  fn values<const N: usize>(&self, buffers: &[Vec<u8>], index: usize) -> Result<Vec<[[u8; 4]; N]>> {
    let find = || -> Option<Vec<[[u8; 4]; N]>> {
      let accessor = self.accessors.get(index)?;
      let view = self.buffer_views.get(accessor.buffer_view)?;
      let bytes = buffers.get(view.buffer)?;
      let start = view.byte_offset + accessor.byte_offset;
      let step = view.byte_stride.unwrap_or(4 * N);
      let item = |number: usize| -> Option<[[u8; 4]; N]> {
        let item = bytes.get(start + number * step..)?.get(..4 * N)?;
        item.as_chunks::<4>().0.try_into().ok()
      };
      (0..accessor.count).map(item).collect()
    };
    find().ok_or_else(|| broken("some of its data is missing"))
  }

  fn triangles(&self, buffers: &[Vec<u8>], primitive: &Primitive) -> Result<Vec<Triangle>> {
    let position = primitive.attributes.position;
    let corners: Vec<Vec3> = self
      .values::<3>(buffers, position)?
      .into_iter()
      .map(|corner| {
        corner.map(|bytes| (f64::from(f32::from_le_bytes(bytes)) * ROUNDING).round() / ROUNDING)
      })
      .collect();
    let index = primitive
      .indices
      .ok_or_else(|| broken("a face has no triangles"))?;
    // 5125 is an unsigned number of 4 bytes, the only kind that Onshape writes.
    if self.accessors.get(index).map(|a| a.component_type) != Some(5125) {
      return Err(broken("its triangles are in an unknown format"));
    }
    let numbers = self.values::<1>(buffers, index)?;
    let corner = |[bytes]: &[[u8; 4]; 1]| corners.get(u32::from_le_bytes(*bytes) as usize).copied();
    let triangles: Option<Vec<Triangle>> = numbers
      .as_chunks::<3>()
      .0
      .iter()
      .map(|[a, b, c]| Some([corner(a)?, corner(b)?, corner(c)?]))
      .collect();
    triangles.ok_or_else(|| broken("a triangle has no corners"))
  }

  fn color(&self, mesh: &RawMesh) -> Vec3 {
    let material = mesh.primitives.first().and_then(|face| face.material);
    let material = material.and_then(|index| self.materials.get(index));
    let color = material.and_then(|m| m.pbr_metallic_roughness.as_ref()?.base_color_factor);
    color.map_or([0.7; 3], |[red, green, blue, _]| [red, green, blue])
  }
}

fn row_major(m: &Mat4) -> Mat4 {
  let mut rows: Mat4 = std::array::from_fn(|i| m[i % 4 * 4 + i / 4]);
  for i in [3, 7, 11] {
    rows[i] = (rows[i] * ROUNDING).round() / ROUNDING;
  }
  rows
}

pub fn multiply(a: &Mat4, b: &Mat4) -> Mat4 {
  std::array::from_fn(|i| (0..4).map(|k| a[i / 4 * 4 + k] * b[k * 4 + i % 4]).sum())
}

/// A mesh, with what is known about each of its faces.
type Shape = (Arc<Mesh>, Arc<Vec<Value>>);

/// Reads the nodes of a file one by one.
struct Reader<'a> {
  document: &'a Document,
  meshes: Vec<Option<Shape>>,
  buffers: Vec<Vec<u8>>,
  geometry: Geometry,
  occurrences: Vec<Value>,
  subassemblies: Vec<Value>,
}

impl Reader<'_> {
  fn mesh(&mut self, index: usize, part_id: &str) -> Result<Shape> {
    let known = self.meshes.get(index).cloned().flatten();
    // The same shape can be in parts with different IDs.
    if let Some(known) = known.filter(|(mesh, _)| mesh.part_id == part_id) {
      return Ok(known);
    }
    let raw = self.document.meshes.get(index);
    let raw = raw.ok_or_else(|| broken("a part has no shape"))?;
    let mut faces = Vec::new();
    for primitive in &raw.primitives {
      faces.push(self.document.triangles(&self.buffers, primitive)?);
    }
    let (faces, surfaces) = recognize(faces);
    let mesh = Arc::new(Mesh {
      part_id: part_id.into(),
      faces,
      color: self.document.color(raw),
      solid: true, // the file doesn't say
    });
    let read = (mesh, Arc::new(surfaces));
    self.meshes[index] = Some(read.clone());
    Ok(read)
  }

  /// Read what is in a node, returning the instances and the ID of a part.
  fn walk(&mut self, index: usize, placed: &Mat4, path: &[String]) -> Result<(Vec<Value>, String)> {
    let document = self.document;
    let node = document.nodes.get(index);
    let node = node.ok_or_else(|| broken("a part is missing"))?;
    let own = node.matrix.as_ref().map(row_major);
    let placed = own.map_or(*placed, |own| multiply(placed, &own));
    let onshape = &node.extensions.onshape;
    let is_instance = onshape.entity_type == "Instance";
    // The ID has the whole path.
    let path = if is_instance { &onshape.id } else { path };
    let mut part_id = String::new();
    if let Some(mesh) = node.mesh {
      part_id = onshape.id.last().cloned().unwrap_or_default();
      let (mesh, surfaces) = self.mesh(mesh, &part_id)?;
      let path = if path.is_empty() {
        vec![part_id.clone()]
      } else {
        path.to_vec()
      };
      self.add_body(path, mesh, surfaces, &placed);
    }
    let mut instances = Vec::new();
    for child in &node.children {
      let (found, id) = self.walk(*child, &placed, path)?;
      instances.extend(found);
      if part_id.is_empty() {
        part_id = id;
      }
    }
    if !is_instance {
      return Ok((instances, part_id));
    }
    let name = node.name.strip_prefix("occurrence of ");
    let mut instance = json!({
      "id": path.last(),
      "name": name.unwrap_or(&node.name),
      "type": if instances.is_empty() { "Part" } else { "Assembly" },
    });
    if instances.is_empty() {
      if !part_id.is_empty() {
        instance["partId"] = part_id.into();
      }
      self
        .occurrences
        .push(json!({"path": path, "transform": placed}));
    } else {
      // Only has to tell this subassembly from the others.
      let key = path.join(" > ");
      instance["documentMicroversion"] = key.clone().into();
      self
        .subassemblies
        .push(json!({"documentMicroversion": key, "instances": instances}));
    }
    Ok((vec![instance], String::new()))
  }

  fn add_body(
    &mut self,
    path: PartPath,
    mesh: Arc<Mesh>,
    surfaces: Arc<Vec<Value>>,
    placed: &Mat4,
  ) {
    let (mut mesh, mut surfaces) = (mesh, surfaces);
    // A composite part has several bodies in one instance.
    if let Some(other) = self.geometry.bodies.get(&path) {
      let faces = other.mesh.faces.iter().chain(&mesh.faces);
      let faces = faces.enumerate().map(|(number, face)| Face {
        id: face_id(number),
        triangles: face.triangles.clone(),
      });
      mesh = Arc::new(Mesh {
        part_id: other.mesh.part_id.clone(),
        faces: faces.collect(),
        ..*other.mesh
      });
      let known = self.geometry.surfaces[&path].iter();
      surfaces = Arc::new(known.chain(surfaces.iter()).cloned().collect());
    }
    let mut body = Body::new(mesh);
    body.transform = Some(*placed);
    self.geometry.surfaces.insert(path.clone(), surfaces);
    self.geometry.bodies.insert(path, body);
  }
}

fn face_id(number: usize) -> String {
  format!("mesh-{}", number + 1)
}

/// Read a glTF file as Onshape writes it, with the names and suppressed instances of the page.
pub fn read(file: &[u8], tree: &Tree) -> Result<Exported> {
  let mut document: Document =
    serde_json::from_slice(file).map_err(|error| broken(&error.to_string()))?;
  let mut buffers = Vec::new();
  for buffer in std::mem::take(&mut document.buffers) {
    let data = buffer.uri.split_once("base64,").map(|(_, data)| data);
    let data = data.and_then(|data| STANDARD.decode(data).ok());
    buffers.push(data.ok_or_else(|| broken("its data isn't inside"))?);
  }
  let mut reader = Reader {
    document: &document,
    meshes: vec![None; document.meshes.len()],
    buffers,
    geometry: Geometry::default(),
    occurrences: Vec::new(),
    subassemblies: Vec::new(),
  };
  let mut found = Vec::new();
  for root in document.scenes.iter().flat_map(|scene| &scene.nodes) {
    found.extend(reader.walk(*root, &IDENTITY, &[])?.0);
  }

  // The file has the instances in another order, and most without their number.
  let mut instances = Vec::new();
  for (node, _) in tree.all() {
    if node.kind != Kind::Instance || node.members.is_some() {
      continue;
    }
    if let Some(index) = found.iter().position(|i| i.text("id") == node.id) {
      let mut instance = found.remove(index);
      instance["name"] = node.name.clone().into();
      instances.push(instance);
    } else if node.suppressed {
      instances.push(json!({"id": node.id, "name": node.name, "suppressed": true}));
    }
  }
  instances.append(&mut found);
  let order: HashMap<&str, usize> = instances
    .iter()
    .enumerate()
    .map(|(index, instance)| (instance.text("id"), index))
    .collect();
  let mut occurrences = reader.occurrences;
  occurrences.sort_by_key(|item| {
    let id = item.list("path").first().and_then(Value::as_str);
    order.get(id.unwrap_or("")).copied()
  });
  Ok(Exported {
    definition: json!({
      "rootAssembly": {"instances": instances, "occurrences": occurrences},
      "subAssemblies": reader.subassemblies,
    }),
    geometry: reader.geometry,
  })
}

/// The box around some triangles, or None if there are none.
fn bounds<'a>(triangles: impl IntoIterator<Item = &'a Triangle>) -> Option<BoundingBox> {
  let corners = triangles.into_iter().flatten();
  corners.fold(None, |bounds: Option<BoundingBox>, corner| {
    let known = bounds.unwrap_or(BoundingBox {
      low: *corner,
      high: *corner,
    });
    Some(BoundingBox {
      low: std::array::from_fn(|i| known.low[i].min(corner[i])),
      high: std::array::from_fn(|i| known.high[i].max(corner[i])),
    })
  })
}

/// Make a box large enough for a whole cylinder, whose mesh has flat sides.
fn include_cylinder(bounds: &mut BoundingBox, face: &Value) {
  let number = |key: &str| face.at(key).as_f64().unwrap_or(0.0);
  let (Some(origin), Some(axis)) = (vector(face.at("origin")), vector(face.at("axis"))) else {
    return;
  };
  for end in ["from", "to"] {
    let center = add(origin, scale(axis, number(end)));
    for i in 0..3 {
      let reach = number("radius") * (1.0 - axis[i] * axis[i]).max(0.0).sqrt();
      bounds.low[i] = bounds.low[i].min(center[i] - reach);
      bounds.high[i] = bounds.high[i].max(center[i] + reach);
    }
  }
}

impl Geometry {
  /// The box around each part, in the part's own coordinates.
  ///
  /// It is exact for flat and cylindrical sides. Other curves can be a little too small.
  pub fn boxes(&self) -> HashMap<PartPath, BoundingBox> {
    let boxes = self.bodies.iter().filter_map(|(path, body)| {
      let faces = body.mesh.faces.iter();
      let mut bounds = bounds(faces.flat_map(|face| &face.triangles))?;
      for face in self.surfaces[path].iter() {
        if face.at("round") == true {
          include_cylinder(&mut bounds, face);
        }
      }
      Some((path.clone(), bounds))
    });
    boxes.collect()
  }

  /// The bodies of a Part Studio, with Onshape's IDs for the faces that were measured.
  pub fn with_face_ids(&self, measured: &[Value]) -> Vec<Body> {
    let bodies = self.bodies.iter().map(|(path, body)| {
      let own = measured.iter();
      let own: Vec<&Value> = own
        .filter(|face| face.text("body") == body.mesh.part_id)
        .collect();
      if own.is_empty() {
        return body.clone();
      }
      let faces = body.mesh.faces.iter().zip(self.surfaces[path].iter());
      let faces = faces.map(|(face, surface)| Face {
        id: match_face(face, surface, &own).unwrap_or(&face.id).into(),
        triangles: face.triangles.clone(),
      });
      let mut named = body.clone();
      named.mesh = Arc::new(Mesh {
        part_id: body.mesh.part_id.clone(),
        faces: faces.collect(),
        ..*body.mesh
      });
      named
    });
    bodies.collect()
  }
}

/// Says how many measured faces no body has, so that a picture can't show them.
pub fn describe_unmatched(measured: &[Value], bodies: &[Body]) -> Option<String> {
  let known = bodies.iter().flat_map(|body| &body.mesh.faces);
  let known: HashSet<&str> = known.map(|face| face.id.as_str()).collect();
  let missing = measured
    .iter()
    .filter(|face| !known.contains(face.text("id")));
  let missing = missing.count();
  (missing > 0).then(|| {
    format!(
      "{missing} of the features' faces aren't colored, because they weren't found in the export."
    )
  })
}

fn vector(value: &Value) -> Option<Vec3> {
  let numbers: Vec<f64> = value.as_array()?.iter().filter_map(Value::as_f64).collect();
  numbers.try_into().ok()
}

/// Find the measured face that a face of the mesh shows.
fn match_face<'a>(face: &Face, surface: &Value, measured: &[&'a Value]) -> Option<&'a str> {
  let own = bounds(&face.triangles)?;
  let own = [own.low, own.high].concat();
  let kind = surface.text("kind");
  let score = |other: &Value| -> Option<f64> {
    let limits = super::explain::limits(other)?;
    let apart = own.iter().zip(limits).map(|(a, b)| (a - b).abs());
    let apart = apart.fold(0.0, f64::max);
    let known = ["PLANE", "CYLINDER"].contains(&other.text("kind"));
    if !known {
      // It may be only a part of the face, because Onshape splits those that go all around.
      let inside =
        (0..3).all(|i| own[i] > limits[i] - BOX_FIT && own[i + 3] < limits[i + 3] + BOX_FIT);
      return (kind == "OTHER" && inside).then_some(apart);
    }
    if kind != other.text("kind") || apart > BOX_FIT {
      return None;
    }
    let shift = sub(vector(surface.at("origin"))?, vector(other.at("origin"))?);
    let same = if kind == "PLANE" {
      dot(shift, vector(other.at("normal"))?).abs() < 1e-5
    } else {
      let radius = |face: &Value| face.at("radius").as_f64().unwrap_or(0.0);
      norm(cross(shift, vector(other.at("axis"))?)) < 1e-4
        && (radius(surface) - radius(other)).abs() < 1e-5
    };
    same.then_some(apart)
  };
  let found = measured
    .iter()
    .filter_map(|other| Some((score(other)?, *other)));
  let best = found.min_by(|a, b| a.0.total_cmp(&b.0));
  best.map(|(_, face)| face.text("id"))
}

/// Say what each face is, and join the halves of cylinders.
fn recognize(faces: Vec<Vec<Triangle>>) -> (Vec<Face>, Vec<Value>) {
  let mut known: Vec<(Vec<Triangle>, Option<Cylinder>)> = Vec::new();
  for triangles in faces {
    let own = Cylinder::fit(&triangles);
    let half = own.as_ref().and_then(|own| {
      known.iter_mut().find(|(others, other)| {
        let same = other.as_ref().is_some_and(|other| other.is_same(own));
        same && share_an_edge(others, &triangles)
      })
    });
    match half {
      Some((others, _)) => others.extend(triangles),
      None => known.push((triangles, own)),
    }
  }
  let mut result = (Vec::new(), Vec::new());
  for (number, (triangles, cylinder)) in known.into_iter().enumerate() {
    let id = face_id(number);
    let mut surface = match cylinder {
      Some(cylinder) => cylinder.describe(&triangles),
      None => describe_plane(&triangles).unwrap_or_else(|| json!({"kind": "OTHER"})),
    };
    surface["id"] = id.clone().into();
    result.0.push(Face { id, triangles });
    result.1.push(surface);
  }
  result
}

fn share_an_edge(first: &[Triangle], second: &[Triangle]) -> bool {
  let key = |corner: &Vec3| corner.map(|value| (value + 0.0).to_bits());
  let corners: HashSet<_> = first.iter().flatten().map(key).collect();
  let shared: HashSet<_> = second.iter().flatten().map(key).collect();
  shared.intersection(&corners).count() >= 2
}

/// The normal of a triangle, with twice its area as its length.
fn area([a, b, c]: &Triangle) -> Vec3 {
  cross(sub(*b, *a), sub(*c, *a))
}

fn largest(triangles: &[Triangle], score: impl Fn(Vec3) -> f64) -> Option<Vec3> {
  let areas = triangles.iter().map(area);
  areas.max_by(|a, b| score(*a).total_cmp(&score(*b)))
}

fn describe_plane(triangles: &[Triangle]) -> Option<Value> {
  let normal = normalized(largest(triangles, norm)?);
  let bounds = bounds(triangles)?;
  let origin = triangles[0][0];
  let mut corners = triangles.iter().flatten();
  let flat = corners.all(|corner| dot(sub(*corner, origin), normal).abs() < FIT);
  let middle = scale(add(bounds.low, bounds.high), 0.5);
  let middle = sub(middle, scale(normal, dot(sub(middle, origin), normal)));
  flat.then(|| json!({"kind": "PLANE", "origin": middle, "direction": normal}))
}

struct Cylinder {
  origin: Vec3,
  axis: Vec3,
  radius: f64,
  concave: bool,
}

impl Cylinder {
  /// Find the cylinder that all corners are on, or None if there isn't one.
  fn fit(triangles: &[Triangle]) -> Option<Self> {
    let first = largest(triangles, norm)?;
    let direction = normalized(first);
    // The sides of a cylinder's triangles that face different ways are along its axis.
    let second = largest(triangles, |area| norm(cross(direction, area)))?;
    let axis = cross(direction, second);
    if norm(axis) < 1e-3 * norm(second) || norm(second) == 0.0 {
      return None;
    }
    let axis = normalized(axis);
    let right = normalized(cross(axis, direction));
    let up = cross(axis, right);
    let start = triangles[0][0];
    let flat = |corner: &Vec3| {
      let corner = sub(*corner, start);
      [dot(corner, right), dot(corner, up)]
    };
    let points: Vec<[f64; 2]> = triangles.iter().flatten().map(flat).collect();
    // Any three points are on a circle.
    let places: HashSet<[i64; 2]> = points
      .iter()
      .map(|point| point.map(|value| (value / FIT).round() as i64))
      .collect();
    if places.len() < 4 {
      return None;
    }
    let ([x, y], radius) = fit_circle(&points)?;
    let near = |[a, b]: &[f64; 2]| ((a - x).hypot(b - y) - radius).abs() < FIT;
    if radius > 10.0 || !points.iter().all(near) {
      return None;
    }
    let origin = add(start, add(scale(right, x), scale(up, y)));
    let outward = triangles.iter().map(|triangle| {
      let middle = scale(add(add(triangle[0], triangle[1]), triangle[2]), 1.0 / 3.0);
      dot(area(triangle), sub(middle, origin))
    });
    let outward: f64 = outward.sum();
    Some(Self {
      origin,
      axis,
      radius,
      concave: outward < 0.0,
    })
  }

  fn is_same(&self, other: &Self) -> bool {
    self.concave == other.concave
      && (self.radius - other.radius).abs() < 2.0 * FIT
      && norm(cross(self.axis, other.axis)) < 1e-4
      && norm(cross(sub(self.origin, other.origin), self.axis)) < 2.0 * FIT
  }

  fn describe(&self, triangles: &[Triangle]) -> Value {
    let right = normalized(area(&triangles[0]));
    let right = normalized(sub(right, scale(self.axis, dot(right, self.axis))));
    let up = cross(self.axis, right);
    let (mut from, mut to) = (f64::INFINITY, f64::NEG_INFINITY);
    let mut angles = Vec::new();
    for corner in triangles.iter().flatten() {
      let corner = sub(*corner, self.origin);
      let along = dot(corner, self.axis);
      (from, to) = (from.min(along), to.max(along));
      angles.push(dot(corner, up).atan2(dot(corner, right)));
    }
    angles.sort_by(f64::total_cmp);
    let around = angles[0] + std::f64::consts::TAU - angles[angles.len() - 1];
    let gaps = angles.windows(2).map(|two| two[1] - two[0]);
    let round = gaps.fold(around, f64::max) < std::f64::consts::FRAC_PI_3;
    json!({
      "kind": "CYLINDER", "origin": self.origin, "direction": self.axis, "axis": self.axis,
      "radius": self.radius, "concave": self.concave, "from": from, "to": to, "round": round,
    })
  }
}

/// The circle that fits points best.
fn fit_circle(points: &[[f64; 2]]) -> Option<([f64; 2], f64)> {
  let count = points.len() as f64;
  let mean = |value: &dyn Fn(f64, f64) -> f64| {
    points.iter().map(|[x, y]| value(*x, *y)).sum::<f64>() / count
  };
  let (mx, my) = (mean(&|x, _| x), mean(&|_, y| y));
  let centered = |value: &dyn Fn(f64, f64) -> f64| mean(&|x, y| value(x - mx, y - my));
  let (xx, yy, xy) = (
    centered(&|x, _| x * x),
    centered(&|_, y| y * y),
    centered(&|x, y| x * y),
  );
  let a = centered(&|x, y| x * (x * x + y * y)) / 2.0;
  let b = centered(&|x, y| y * (x * x + y * y)) / 2.0;
  let determinant = xx * yy - xy * xy;
  if determinant <= 1e-9 * (xx + yy) * (xx + yy) {
    return None;
  }
  let (x, y) = (
    (a * yy - b * xy) / determinant,
    (b * xx - a * xy) / determinant,
  );
  let radius = (x * x + y * y + xx + yy).sqrt();
  radius.is_finite().then_some(([x + mx, y + my], radius))
}

#[cfg(test)]
mod tests {
  use super::super::assembly_parts::placed_parts;
  use super::super::interference::get_world_aabb;
  use super::*;

  /// Two copies of a plate of 4 x 2 x 0.5 inches, with a hole and a rounded corner.
  fn plates() -> Exported {
    let tree = Tree::parse(&json!([
      {"id": "MsvwCF6P5VTEvc2T2", "name": "Lid <2>", "kind": "instance", "depth": 0},
      {"id": "gone", "name": "Old <1>", "kind": "instance", "depth": 0, "suppressed": true},
    ]));
    read(include_bytes!("../../tests/data/two_plates.gltf"), &tree).unwrap()
  }

  #[test]
  fn places_parts_like_a_definition() {
    let plates = plates();
    let parts = placed_parts(&plates.definition, true);
    let names: Vec<&str> = parts.iter().map(|part| part.name.as_str()).collect();
    assert_eq!(names, ["Lid <2>", "Part 1"]);
    assert_eq!(parts[0].part_id(), "JHD");
    assert_eq!(
      plates.definition["rootAssembly"]["instances"][1]["suppressed"],
      true
    );
    let boxes = plates.geometry.boxes();
    let world = get_world_aabb(&boxes[&parts[0].path], &parts[0].transform);
    assert_eq!(world.low, [0.03175, 0.0, 0.00635]);
    let size = sub(world.high, world.low);
    let expected = [0.1016, 0.0508, 0.0127];
    assert!(size.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-9));
  }

  #[test]
  fn recognizes_faces_and_joins_halves() {
    let geometry = plates().geometry;
    let faces = geometry.surfaces.values().next().unwrap();
    let count = |kind: &str| faces.iter().filter(|face| face["kind"] == kind).count();
    assert_eq!((count("PLANE"), count("CYLINDER"), faces.len()), (6, 2, 8));
    let hole = faces.iter().find(|face| face["round"] == true).unwrap();
    assert_eq!(hole["concave"], true);
    assert!((hole["radius"].as_f64().unwrap() - 0.00635).abs() < 1e-7);
    let corner = faces.iter().find(|face| face["round"] == false).unwrap();
    assert_eq!(corner["concave"], false);
  }

  #[test]
  fn gives_measured_faces_their_ids() {
    let measured = [
      json!({"id": "JHa", "body": "JHD", "kind": "CYLINDER", "radius": 0.00635,
        "origin": [0.0381, 0.0254, 0.0127], "axis": [0, 0, -1],
        "limits": [0.03175, 0.01905, 0, 0.04445, 0.03175, 0.0127]}),
      json!({"id": "JIG", "body": "JHD", "kind": "PLANE", "origin": [0.0508, 0.0254, 0],
        "normal": [0, 0, -1], "limits": [0, 0, 0, 0.1016, 0.0508, 0]}),
      json!({"id": "none", "body": "JHD", "kind": "PLANE", "origin": [0.0508, 0.0254, 0.005],
        "normal": [0, 0, -1], "limits": [0, 0, 0.005, 0.1016, 0.0508, 0.005]}),
    ];
    let bodies = plates().geometry.with_face_ids(&measured);
    let ids = bodies[0].mesh.faces.iter().map(|face| face.id.as_str());
    let mut named: Vec<&str> = ids.filter(|id| !id.starts_with("mesh-")).collect();
    named.sort_unstable();
    assert_eq!(named, ["JHa", "JIG"]);
    let note = describe_unmatched(&measured, &bodies).unwrap();
    assert!(note.starts_with("1 of"));
    assert!(describe_unmatched(&measured[..2], &bodies).is_none());
  }

  #[test]
  fn refuses_what_it_cannot_read() {
    let file = include_bytes!("../../tests/data/two_plates.gltf");
    assert!(read(&file[..file.len() / 2], &Tree::default()).is_err());
    let missing = br#"{"scenes": [{"nodes": [0]}], "nodes": [{"mesh": 3}]}"#;
    assert!(read(missing, &Tree::default()).is_err());
  }
}
