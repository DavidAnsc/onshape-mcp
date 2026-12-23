//! Fetch what a sectioned screenshot needs: tessellated geometry and saved section views.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use futures_util::future::join_all;
use serde::Deserialize;
use serde::de::{Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::Value;

use super::client::OnshapeClient;
use crate::analysis::assembly_parts::{
  PartPath, PartSource, PlacedPart, part_source, placed_parts,
};
use crate::analysis::geometry::{Mat3, Vec3, cross, dot, norm, sub};
use crate::analysis::section::{Body, Face, Mesh, Plane, Triangle};
use crate::error::{Error, Result};
use crate::json::{Json, truthy};
use crate::pyfmt;

const DEFAULT_COLOR: Vec3 = [0.7, 0.7, 0.7];

/// Onshape sends vectors as either {x, y, z} or [x, y, z].
struct Vector(Vec3);

impl<'de> Deserialize<'de> for Vector {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
    struct Reader;
    impl<'de> Visitor<'de> for Reader {
      type Value = Vector;

      fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a vector")
      }

      fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Vector, A::Error> {
        let mut vector = [0.0; 3];
        while let Some(axis) = map.next_key::<Axis>()? {
          match axis {
            Axis::X => vector[0] = map.next_value()?,
            Axis::Y => vector[1] = map.next_value()?,
            Axis::Z => vector[2] = map.next_value()?,
            Axis::Other => drop(map.next_value::<IgnoredAny>()?),
          }
        }
        Ok(Vector(vector))
      }

      fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> std::result::Result<Vector, A::Error> {
        let mut vector = [0.0; 3];
        for value in &mut vector {
          *value = items.next_element()?.unwrap_or(0.0);
        }
        while items.next_element::<IgnoredAny>()?.is_some() {}
        Ok(Vector(vector))
      }
    }
    deserializer.deserialize_any(Reader)
  }
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Axis {
  X,
  Y,
  Z,
  #[serde(other)]
  Other,
}

#[derive(Deserialize)]
struct RawFacet {
  vertices: [Vector; 3],
  normal: Vector,
}

#[derive(Deserialize)]
struct RawFace {
  #[serde(default)]
  id: Option<String>,
  #[serde(default, deserialize_with = "read_facets")]
  facets: Vec<Triangle>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawBody {
  #[serde(default)]
  id: String,
  #[serde(default)]
  appearance: Value,
  #[serde(default)]
  body_type: Option<Value>,
  #[serde(default)]
  faces: Option<Vec<RawFace>>,
}

/// The response of `/tessellatedfaces`.
#[derive(Deserialize)]
pub struct Tessellation {
  #[serde(default)]
  bodies: Option<Vec<RawBody>>,
}

/// Turn facets into triangles as they are read, so that nothing larger is ever kept.
fn read_facets<'de, D: Deserializer<'de>>(
  deserializer: D,
) -> std::result::Result<Vec<Triangle>, D::Error> {
  struct Reader;
  impl<'de> Visitor<'de> for Reader {
    type Value = Vec<Triangle>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
      f.write_str("a list of facets")
    }

    fn visit_unit<E>(self) -> std::result::Result<Self::Value, E> {
      Ok(Vec::new())
    }

    fn visit_seq<A: SeqAccess<'de>>(
      self,
      mut items: A,
    ) -> std::result::Result<Self::Value, A::Error> {
      let mut triangles = Vec::new();
      while let Some(facet) = items.next_element::<RawFacet>()? {
        let [Vector(a), Vector(b), Vector(c)] = facet.vertices;
        let inward = dot(cross(sub(b, a), sub(c, a)), facet.normal.0) < 0.0;
        triangles.push(if inward { [c, b, a] } else { [a, b, c] });
      }
      triangles.shrink_to_fit();
      Ok(triangles)
    }
  }
  deserializer.deserialize_any(Reader)
}

fn parse_color(appearance: &Value) -> Vec3 {
  let numbers: Option<Vec<i64>> = match appearance.at("color") {
    Value::String(text) => STANDARD
      .decode(text)
      .ok()
      .map(|bytes| bytes.into_iter().map(i64::from).collect()),
    Value::Array(items) => items.iter().map(Value::as_i64).collect(),
    _ => None,
  };
  match numbers.as_deref() {
    // Bytes may be signed.
    Some([red, green, blue, ..]) => {
      [red, green, blue].map(|value| value.rem_euclid(256) as f64 / 255.0)
    }
    _ => DEFAULT_COLOR,
  }
}

impl Tessellation {
  /// The meshes with anything in them, in order.
  pub fn into_meshes(self) -> Vec<Arc<Mesh>> {
    let mut meshes: Vec<Arc<Mesh>> = Vec::new();
    for body in self.bodies.unwrap_or_default() {
      let faces: Vec<Face> = body
        .faces
        .unwrap_or_default()
        .into_iter()
        .map(|face| Face {
          id: face.id.unwrap_or_default(),
          triangles: face.facets,
        })
        .collect();
      if faces.iter().all(|face| face.triangles.is_empty()) {
        continue;
      }
      let solid = body
        .body_type
        .is_none_or(|kind| pyfmt::str(&kind).to_uppercase() == "SOLID");
      let color = parse_color(&body.appearance);
      let mesh = Arc::new(Mesh {
        part_id: body.id,
        faces,
        color,
        solid,
      });
      match meshes
        .iter_mut()
        .find(|other| other.part_id == mesh.part_id)
      {
        Some(other) => *other = mesh,
        None => meshes.push(mesh),
      }
    }
    meshes
  }
}

/// The geometry of some placed parts.
pub struct PlacedBodies {
  pub bodies: HashMap<PartPath, Body>,
  /// Why parts couldn't be read, or None if Onshape didn't send any geometry.
  pub problems: HashMap<PartPath, Option<Error>>,
}

/// Manager for the geometry and named views behind sectioned screenshots.
pub struct SectionManager<'a>(pub &'a OnshapeClient);

impl SectionManager<'_> {
  /// Get the section planes and view rotation saved in a named view.
  pub async fn get_named_view(
    &self,
    did: &str,
    eid: &str,
    element_type: &str,
    name: &str,
  ) -> Result<(Vec<Plane>, Mat3)> {
    let kind = if element_type == "ASSEMBLY" {
      "assemblies"
    } else {
      "partstudios"
    };
    let response = self
      .0
      .get(
        &format!("/api/v10/{kind}/d/{did}/e/{eid}/namedViews"),
        &[
          ("includeSectionCutViews", "true".into()),
          ("skipPerspective", "false".into()),
        ],
      )
      .await?;
    let empty = Default::default();
    let views = response.at("namedViews").as_object().unwrap_or(&empty);
    let sectioned: Vec<&str> = views
      .iter()
      .filter(|(_, view)| truthy(view.at("sectionPlanes")))
      .map(|(key, _)| key.as_str())
      .collect();
    if !sectioned.contains(&name) {
      let problem = if views.contains_key(name) {
        "has no section applied"
      } else {
        "was not found"
      };
      let known = if sectioned.is_empty() {
        "none".into()
      } else {
        sectioned.join(", ")
      };
      return Err(Error::value(format!(
        "Named view '{name}' {problem}. Named views with a section: {known}"
      )));
    }
    let view = &views[name];
    let vector = |value: &Value| -> Result<Vec3> {
      Vector::deserialize(value)
        .map(|v| v.0)
        .map_err(|e| Error::value(e.to_string()))
    };
    let mut planes = Vec::new();
    for plane in view.list("sectionPlanes") {
      planes.push(Plane {
        point: vector(plane.need("center")?)?,
        normal: vector(plane.need("normal")?)?,
      });
    }
    let camera = crate::analysis::assembly_parts::matrix(view.need("viewMatrix")?)
      .ok_or_else(|| Error::value("The named view has no usable camera"))?;
    // Camera axes are the columns of a row-major frame, whose last row is 0, 0, 0, 1.
    // If the position is in the last row instead, the frame is column-major.
    let column_major = camera[12..15].iter().any(|&value| value != 0.0);
    let axes: Mat3 = [0, 1, 2].map(|axis| {
      let row = [0, 1, 2].map(|i| {
        if column_major {
          camera[axis * 4 + i]
        } else {
          camera[i * 4 + axis]
        }
      });
      let length = norm(row);
      row.map(|value| value / length)
    });
    Ok((planes, axes))
  }

  /// Get the bodies in a Part Studio: all of them, or just some parts.
  pub async fn get_part_studio_bodies(
    &self,
    did: &str,
    wid: &str,
    eid: &str,
    part_ids: &[String],
  ) -> Result<Vec<Body>> {
    let params: Vec<(&str, String)> = part_ids.iter().map(|id| ("partId", id.clone())).collect();
    let path = format!("/api/v10/partstudios/d/{did}/w/{wid}/e/{eid}/tessellatedfaces");
    let geometry: Tessellation = self.0.get_streamed(&path, &params).await?;
    Ok(geometry.into_meshes().into_iter().map(Body::new).collect())
  }

  /// Get every part in an assembly, placed where the assembly has it.
  ///
  /// Returns the bodies, and how many parts were left out because their geometry couldn't be read.
  pub async fn get_assembly_bodies(
    &self,
    did: &str,
    definition: &Value,
    show_all_parts: bool,
    leave_out: &[PartPath],
  ) -> Result<(Vec<Body>, usize)> {
    let mut placed = placed_parts(definition, show_all_parts);
    placed.retain(|part| !leave_out.iter().any(|path| part.path.starts_with(path)));
    let mut result = self.get_placed_bodies(did, &placed).await;
    let error = placed
      .iter()
      .find_map(|part| result.problems.get(&part.path).cloned().flatten());
    if let (Some(error), true) = (error, result.bodies.is_empty()) {
      return Err(error);
    }
    let missing = placed.len() - result.bodies.len();
    Ok((
      placed
        .iter()
        .filter_map(|part| result.bodies.remove(&part.path))
        .collect(),
      missing,
    ))
  }

  /// Get the geometry of parts, placed where the assembly has them.
  ///
  /// Copies share a source, so each source is fetched once, for just the parts used.
  pub async fn get_placed_bodies(&self, did: &str, placed: &[PlacedPart]) -> PlacedBodies {
    let mut result = PlacedBodies {
      bodies: HashMap::new(),
      problems: HashMap::new(),
    };
    let mut needed: Vec<(PartSource, Vec<&PlacedPart>)> = Vec::new();
    let mut known: HashMap<PartSource, usize> = HashMap::new();
    for part in placed {
      if part.instance.text("elementId").is_empty() || part.instance.text("partId").is_empty() {
        result.problems.insert(part.path.clone(), None);
        continue;
      }
      let source = part_source(did, "", &part.instance);
      let index = *known.entry(source.clone()).or_insert_with(|| {
        needed.push((source, Vec::new()));
        needed.len() - 1
      });
      needed[index].1.push(part);
    }
    let responses = join_all(
      needed
        .iter()
        .map(|(source, parts)| self.get_source(source, parts)),
    )
    .await;
    for ((_, parts), response) in needed.iter().zip(responses) {
      for part in parts {
        let path = part.path.clone();
        match &response {
          Err(error) => drop(result.problems.insert(path, Some(error.clone()))),
          Ok(meshes) => match meshes
            .iter()
            .find(|m| m.part_id == part.instance.text("partId"))
          {
            Some(mesh) => {
              let mut body = Body::new(mesh.clone());
              body.transform = Some(part.transform);
              result.bodies.insert(path, body);
            }
            None => drop(result.problems.insert(path, None)),
          },
        }
      }
    }
    result
  }

  async fn get_source(&self, source: &PartSource, parts: &[&PlacedPart]) -> Result<Vec<Arc<Mesh>>> {
    let mut seen = HashSet::new();
    let mut params: Vec<(&str, String)> = parts
      .iter()
      .map(|part| part.instance.text("partId"))
      .filter(|id| seen.insert(*id))
      .map(|id| ("partId", id.to_string()))
      .collect();
    if !source.configuration.is_empty() {
      params.push(("configuration", source.configuration.clone()));
    }
    if !source.link_document_id.is_empty() {
      params.push(("linkDocumentId", source.link_document_id.clone()));
    }
    let path = format!(
      "/api/v10/partstudios/d/{}/{}/e/{}/tessellatedfaces",
      source.document_id, source.state, source.element_id
    );
    let geometry: Tessellation = self.0.get_streamed(&path, &params).await?;
    Ok(geometry.into_meshes())
  }
}
