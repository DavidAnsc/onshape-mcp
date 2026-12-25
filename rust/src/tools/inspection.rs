//! Read an assembly occurrence, show it in context, or measure selected faces.

use std::collections::{HashMap, HashSet, hash_map::Entry};
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use reqwest::Url;
use rmcp::model::ContentBlock;
use serde_json::{Map, Value, json};

use super::highlight::OTHERS;
use super::{Args, Content, Context, model, text_or};
use crate::analysis::assembly_parts::{
  PartPath, PartSource, PlacedPart, definition_key, part_source, path_of, verified_parts,
};
use crate::analysis::connections::feature_name;
use crate::analysis::exported::Geometry;
use crate::analysis::face_gap::{CONTACT_EPSILON, closest};
use crate::analysis::geometry::{Mat4, Vec3, cross, dot, norm, normalized, sub, transform};
use crate::analysis::interference::{check_overlap, get_world_aabb};
use crate::analysis::section::{
  Body, HIGHLIGHT_COLOR, Plane, Triangle, render_section, view_rotation,
};
use crate::api::assemblies::AssemblyManager;
use crate::api::documents::DocumentManager;
use crate::api::history::HistoryManager;
use crate::api::section::{PlacedBodies, SectionManager};
use crate::error::{Error, Result};
use crate::json::{Json, truthy};

const MM_PER_METER: f64 = 1000.0;
const PARALLEL_TOLERANCE: f64 = 1e-8;
const CANDIDATE_PAGE_SIZE: usize = 30;

struct AssemblyTarget {
  document: String,
  workspace: String, // empty for versions and past states
  state: String,
  element: String,
  configuration: String,
}

impl AssemblyTarget {
  fn parse(args: &Args) -> Result<Self> {
    let url = Url::parse(args.need_text("assemblyUrl")?)
      .map_err(|_| Error::value("Give a valid Onshape assembly URL."))?;
    let host = url.host_str().unwrap_or_default();
    if url.scheme() != "https" || !(host == "onshape.com" || host.ends_with(".onshape.com")) {
      return Err(Error::value("Give an HTTPS URL for an Onshape document."));
    }
    let [prefix, document, kind, state_id, element_prefix, element] = url
      .path()
      .trim_end_matches('/')
      .split('/')
      .skip(1)
      .collect::<Vec<_>>()[..]
    else {
      return Err(Error::value(
        "Give an Onshape URL to a specific assembly tab.",
      ));
    };
    if prefix != "documents"
      || element_prefix != "e"
      || !matches!(kind, "w" | "v" | "m")
      || ![document, state_id, element].into_iter().all(valid_id)
    {
      return Err(Error::value(
        "Give an Onshape URL to a specific assembly tab.",
      ));
    }
    let url_state = format!("{kind}/{state_id}");
    let state = text_or(args, "assemblyState", &url_state);
    if state != url_state && !(kind == "w" && state.strip_prefix("m/").is_some_and(valid_id)) {
      return Err(Error::value(
        "Use the m/<id> state returned by occurrence inspection with the same workspace URL.",
      ));
    }
    let configuration = url.query_pairs().find(|(key, _)| key == "configuration");
    let configuration = configuration
      .map(|(_, value)| value.into_owned())
      .unwrap_or_default();
    Ok(Self {
      document: document.into(),
      workspace: if kind == "w" { state_id } else { "" }.into(),
      state: state.into(),
      element: element.into(),
      configuration: if configuration == "default" {
        String::new()
      } else {
        configuration
      },
    })
  }

  fn evidence(&self) -> Value {
    json!({
      "documentId": self.document, "state": self.state, "elementId": self.element,
      "configuration": if self.configuration.is_empty() { "default" } else { &self.configuration },
    })
  }
}

fn valid_id(id: &str) -> bool {
  !id.is_empty()
    && id
      .bytes()
      .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

struct Inspection {
  target: AssemblyTarget,
  definition: Arc<Value>,
  parts: Vec<PlacedPart>,
  unresolved: Vec<PartPath>,
  /// The shapes of the parts, if the browser exported them.
  exported: Option<Arc<Geometry>>,
}

impl Inspection {
  async fn open(context: &Context, args: &Args) -> Result<Self> {
    let mut target = AssemblyTarget::parse(args)?;
    if !context.client.api_enabled() {
      return Self::open_in_browser(context, target).await;
    }
    if let Some(workspace) = target.state.strip_prefix("w/") {
      let state = DocumentManager(&context.client)
        .get_current_microversion(&target.document, workspace)
        .await?;
      if !valid_id(&state) {
        return Err(Error::value("Onshape returned an invalid workspace state."));
      }
      target.state = format!("m/{state}");
    }
    let definition = AssemblyManager(&context.client)
      .inspect_definition(
        &target.document,
        &target.state,
        &target.element,
        &target.configuration,
      )
      .await?;
    if !definition.at("rootAssembly").is_object() {
      return Err(Error::value(
        "Onshape did not return an assembly definition for this tab.",
      ));
    }
    let (parts, unresolved) = verified_parts(&definition);
    Ok(Self {
      target,
      definition: Arc::new(definition),
      parts,
      unresolved,
      exported: None,
    })
  }

  /// Export the assembly, or use an earlier export if the target has its state.
  async fn open_in_browser(context: &Context, mut target: AssemblyTarget) -> Result<Self> {
    if !target.configuration.is_empty() || target.workspace.is_empty() {
      return Err(Error::value(
        "Without API access, only the default configuration in a workspace (/w/ in the URL) can \
         be inspected.",
      ));
    }
    let ids = (
      target.document.as_str(),
      target.workspace.as_str(),
      target.element.as_str(),
    );
    let model = match target.state.strip_prefix("m/") {
      Some(state) => model::find(context, ids, state)?,
      None => model::export(context, ids, "assembly", true).await?,
    };
    let exported = Some(model.geometry()?.clone());
    target.state = format!("m/{}", model.state);
    let (parts, unresolved) = verified_parts(&model.definition);
    Ok(Self {
      target,
      definition: model.definition,
      parts,
      unresolved,
      exported,
    })
  }

  /// The parts whose boxes overlap a part's box, for exports, which don't say what is mated.
  fn nearby(&self, part: &PlacedPart) -> HashSet<PartPath> {
    let Some(exported) = &self.exported else {
      return HashSet::new();
    };
    let boxes = exported.boxes();
    let place = |part: &PlacedPart| {
      let own = boxes.get(&part.path)?;
      Some(get_world_aabb(own, &part.transform))
    };
    let Some(own) = place(part) else {
      return HashSet::new();
    };
    let others = self.parts.iter().filter(|other| other.path != part.path);
    let near =
      others.filter(|other| place(other).is_some_and(|b| check_overlap(&own, &b).is_some()));
    near.map(|other| other.path.clone()).collect()
  }

  /// Make sure that a part's geometry can be read.
  fn check_source(&self, part: &PlacedPart) -> Result<()> {
    if self.exported.is_some() {
      return Ok(());
    }
    self.source(part).map(drop)
  }

  fn part(&self, value: &Value) -> Result<&PlacedPart> {
    let path = read_path(value)?;
    self
      .parts
      .iter()
      .find(|part| part.path == path)
      .ok_or_else(|| {
        let reason = if self.unresolved.contains(&path) {
          "its instance or placement could not be resolved"
        } else {
          "no active part has this full path in the observed assembly"
        };
        Error::value(format!("Cannot inspect {}: {reason}.", path.join(" > ")))
      })
  }

  fn source(&self, part: &PlacedPart) -> Result<PartSource> {
    if self.exported.is_some() {
      return Err(Error::value(
        "Finding a part's Part Studio needs API access.",
      ));
    }
    let source = part_source(&self.target.document, "", &part.instance);
    if !part.is_known() || source.state == "w/" {
      return Err(Error::value(format!(
        "No immutable part source was reported for {}.",
        part.name
      )));
    }
    Ok(source)
  }

  fn connections(&self, part: &PlacedPart) -> (Vec<Value>, HashSet<PartPath>) {
    let (mut found, mut neighbors) = (Vec::new(), HashSet::new());
    let mut assembly = self.definition.at("rootAssembly");
    for depth in 0..part.path.len() {
      let prefix = &part.path[..depth];
      for feature in assembly.list("features") {
        let kind = feature.text("featureType");
        if !matches!(kind, "mate" | "mateGroup") {
          continue;
        }
        let data = feature.at("featureData");
        let endpoints = data
          .list("matedEntities")
          .iter()
          .map(|e| e.at("matedOccurrence"))
          .chain(data.list("occurrences").iter().map(|e| e.at("occurrence")));
        let endpoints: Vec<PartPath> = endpoints
          .filter_map(|endpoint| read_path(endpoint).ok())
          .map(|path| prefix.iter().cloned().chain(path).collect())
          .collect();
        if !endpoints.iter().any(|p| part.path.starts_with(p)) {
          continue;
        }
        let suppressed = truthy(feature.at("suppressed"));
        if !suppressed {
          neighbors.extend(
            endpoints
              .iter()
              .filter(|p| !part.path.starts_with(p.as_slice()))
              .cloned(),
          );
        }
        found.push(json!({
          "name": feature_name(feature), "featureId": feature.at("id"), "type": kind,
          "mateType": data.get("mateType"), "suppressed": suppressed,
          "scope": if endpoints.contains(&part.path) { "part" } else { "ancestor" },
          "endpointPaths": endpoints,
        }));
      }
      if let Some(instance) = assembly
        .list("instances")
        .iter()
        .find(|i| i.text("id") == part.path[depth])
      {
        let key = definition_key(instance);
        if let Some(next) = self
          .definition
          .list("subAssemblies")
          .iter()
          .find(|a| definition_key(a) == key)
        {
          assembly = next;
          continue;
        }
      }
      break;
    }
    (found, neighbors)
  }

  async fn faces(&self, context: &Context, part: &PlacedPart) -> Result<Value> {
    if let Some(exported) = &self.exported {
      let surfaces = exported.surfaces.get(&part.path);
      let surfaces =
        surfaces.ok_or_else(|| Error::value("The export has no shape for this part."))?;
      let faces = surfaces.iter();
      let faces = faces.map(|face| (face.text("id").to_string(), face.clone()));
      return Ok(Value::Object(faces.collect()));
    }
    let source = self.source(part)?;
    let result = HistoryManager(&context.client)
      .inspect_faces(&source, part.part_id())
      .await?;
    if result.at("found") != true || !result.at("faces").is_object() {
      return Err(Error::value(format!(
        "Onshape did not resolve the source faces for {}.",
        part.name
      )));
    }
    Ok(result["faces"].clone())
  }

  async fn meshes(&self, context: &Context, parts: Vec<PlacedPart>) -> PlacedBodies {
    if let Some(exported) = &self.exported {
      let bodies = parts.iter().filter_map(|part| {
        let body = exported.bodies.get(&part.path)?;
        Some((part.path.clone(), body.clone()))
      });
      return PlacedBodies {
        bodies: bodies.collect(),
        problems: HashMap::new(),
      };
    }
    SectionManager(&context.client)
      .get_placed_bodies(&self.target.document, &parts)
      .await
  }
}

fn read_path(value: &Value) -> Result<PartPath> {
  let path: Option<PartPath> = value
    .as_array()
    .into_iter()
    .flatten()
    .map(|id| id.as_str().filter(|s| !s.is_empty()).map(String::from))
    .collect();
  path
    .filter(|path| !path.is_empty())
    .ok_or_else(|| Error::value("Use a full occurrence path from occurrence inspection."))
}

fn occurrence(part: &PlacedPart) -> Value {
  json!({
    "name": part.name, "occurrencePath": part.path,
    "originMm": transform(&part.transform, [0.0; 3]).map(|v| v * MM_PER_METER),
  })
}

fn search_score(name: &str, search: &str) -> usize {
  let words = |text: &str| {
    text
      .split(|ch: char| !ch.is_alphanumeric())
      .filter(|word| !word.is_empty())
      .count()
  };
  let name = name.to_lowercase();
  let search = search.to_lowercase();
  if search.is_empty() {
    return 1;
  }
  if name.contains(&search) {
    return words(&search) + 1;
  }
  search
    .split(|ch: char| !ch.is_alphanumeric())
    .filter(|word| word.chars().count() > 1 && name.contains(word))
    .count()
}

fn candidates(assembly: &Inspection, args: &Args) -> Value {
  let search = args.text("search").trim();
  let mut matches: Vec<_> = assembly
    .parts
    .iter()
    .map(|part| (search_score(&part.name, search), part))
    .filter(|(score, _)| *score > 0)
    .collect();
  matches.sort_by(|(a, _), (b, _)| b.cmp(a));
  let offset = args.at("offset").as_u64().unwrap_or(0) as usize;
  let entries: Vec<_> = matches
    .iter()
    .skip(offset)
    .take(CANDIDATE_PAGE_SIZE)
    .map(|(_, part)| occurrence(part))
    .collect();
  let next = offset.saturating_add(entries.len());
  json!({
    "assembly": assembly.target.evidence(), "candidates": entries, "matchCount": matches.len(),
    "nextOffset": (next < matches.len()).then_some(next),
    "unresolvedOccurrencePaths": assembly.unresolved,
  })
}

pub async fn inspect(context: &Context, args: &Args) -> Result<String> {
  let assembly = Inspection::open(context, args).await?;
  if args.at("occurrencePath").is_null() {
    return Ok(candidates(&assembly, args).to_string());
  }
  let part = assembly.part(args.at("occurrencePath"))?;
  let source = assembly.source(part);
  let (connections, neighbors) = assembly.connections(part);
  let neighbors: Vec<_> = assembly
    .parts
    .iter()
    .filter(|p| neighbors.iter().any(|path| p.path.starts_with(path)))
    .map(occurrence)
    .collect();
  let mut details = occurrence(part);
  details["transform"] = json!({"rowMajor": part.transform, "translationUnit": "m"});
  if let Some(placement) = assembly
    .definition
    .at("rootAssembly")
    .list("occurrences")
    .iter()
    .find(|placement| path_of(placement) == part.path)
  {
    for key in ["fixed", "hidden"] {
      if let Some(value) = placement.at(key).as_bool() {
        details[key] = json!(value);
      }
    }
  }
  match source {
    Ok(source) => {
      details["source"] = json!({
        "documentId": source.document_id, "state": source.state, "elementId": source.element_id,
        "partId": part.part_id(), "configuration": source.configuration,
      })
    }
    Err(error) => details["sourceIssue"] = json!(error.to_string()),
  }
  let mut result = json!({
    "assembly": assembly.target.evidence(), "occurrence": details,
    "connections": connections, "mateNeighbors": neighbors,
    "unresolvedOccurrencePaths": assembly.unresolved,
  });
  if assembly.exported.is_some() {
    result["connectionsIssue"] = json!(
      "Mates need API access. get_assembly_outline lists their names, and mateNeighbors has none."
    );
    result["faceIdsNote"] =
      json!("Face IDs are only for measuring and viewing this state. Other tools don't know them.");
  }
  if truthy(args.at("includeFaces")) {
    match assembly.faces(context, part).await {
      Ok(faces) => {
        let faces = faces.as_object().expect("faces were validated");
        let offset = args.at("offset").as_u64().unwrap_or(0) as usize;
        let entries: Map<String, Value> = faces
          .iter()
          .skip(offset)
          .take(CANDIDATE_PAGE_SIZE)
          .map(|(id, face)| (id.clone(), describe_face(face, &part.transform)))
          .collect();
        let next = offset.saturating_add(entries.len());
        result["faces"] = json!(entries);
        result["faceCount"] = json!(faces.len());
        result["nextFaceOffset"] = json!((next < faces.len()).then_some(next));
      }
      Err(error) => result["facesIssue"] = json!(error.to_string()),
    }
  }
  Ok(result.to_string())
}

fn report_geometry_issue(read: &PlacedBodies, part: &PlacedPart) -> String {
  read
    .problems
    .get(&part.path)
    .and_then(Option::as_ref)
    .map_or_else(
      || "Onshape returned no tessellation for this occurrence.".into(),
      ToString::to_string,
    )
}

pub async fn capture(context: &Context, args: &Args) -> Result<Content> {
  let rotation = view_rotation(text_or(args, "view", "iso"))?;
  let assembly = Inspection::open(context, args).await?;
  let selected = assembly.part(args.at("occurrencePath"))?;
  assembly.check_source(selected)?;
  let explicit = args
    .list("contextPaths")
    .iter()
    .map(|path| assembly.part(path))
    .collect::<Result<Vec<_>>>()?;
  let section = args.text("sectionPlane");
  let section_face = args.text("sectionFaceId");
  if !section_face.is_empty() && section.is_empty() {
    return Err(Error::value("sectionFaceId requires sectionPlane."));
  }
  let anchor = if args.at("sectionOccurrencePath").is_null() {
    selected
  } else {
    if section.is_empty() {
      return Err(Error::value("sectionOccurrencePath requires sectionPlane."));
    }
    assembly.part(args.at("sectionOccurrencePath"))?
  };
  let mut parts = vec![selected.clone()];
  let mut included = HashSet::from([&selected.path]);
  let mut notes = Vec::new();
  if anchor.path != selected.path {
    assembly.check_source(anchor)?;
    parts.push(anchor.clone());
    included.insert(&anchor.path);
  }
  let maximum_neighbors = 8;
  let neighbors = if assembly.exported.is_some() {
    assembly.nearby(selected)
  } else {
    assembly.connections(selected).1
  };
  let automatic: Vec<_> = assembly
    .parts
    .iter()
    .filter(|p| {
      !included.contains(&p.path) && neighbors.iter().any(|path| p.path.starts_with(path))
    })
    .collect();
  let isolate = truthy(args.at("isolate"));
  if !isolate && explicit.is_empty() && automatic.len() > maximum_neighbors {
    let kind = if assembly.exported.is_some() {
      "parts nearby"
    } else {
      "mate neighbors"
    };
    notes.push(json!({"note": format!("Automatic context limited to the first eight {kind}. Pass contextPaths to choose specific parts.")}));
  }
  let extras: Vec<&PlacedPart> = if isolate {
    Vec::new()
  } else if explicit.is_empty() {
    automatic.into_iter().take(maximum_neighbors).collect()
  } else {
    explicit
  };
  for part in extras {
    if included.insert(&part.path) {
      match assembly.check_source(part) {
        Ok(()) => parts.push(part.clone()),
        Err(error) => {
          notes.push(json!({"occurrence": occurrence(part), "issue": error.to_string()}))
        }
      }
    }
  }
  let mut read = assembly.meshes(context, parts.clone()).await;
  let target = read.bodies.get(&selected.path).ok_or_else(|| {
    Error::value(format!(
      "{}: {}",
      selected.name,
      report_geometry_issue(&read, selected)
    ))
  })?;
  let mut planes = Vec::new();
  let mut cut = Value::Null;
  if !section.is_empty() {
    let body = read.bodies.get(&anchor.path).ok_or_else(|| {
      Error::value(format!(
        "{}: {}",
        anchor.name,
        report_geometry_issue(&read, anchor)
      ))
    })?;
    let section_triangles = face_triangles(body, section_face)?;
    let axis = match section {
      "Right" => 0,
      "Front" => 1,
      "Top" => 2,
      _ => return Err(Error::value("Use Right, Front, or Top for sectionPlane.")),
    };
    let (low, high) = section_triangles
      .iter()
      .flatten()
      .map(|point| point[axis])
      .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), value| {
        (low.min(value), high.max(value))
      });
    let mut normal = [0.0; 3];
    normal[axis] = 1.0;
    let position = (low + high) / 2.0;
    let point = normal.map(|coordinate| coordinate * position);
    planes.push(Plane { point, normal });
    cut = json!({
      "plane": section, "positionMm": position * MM_PER_METER,
      "anchor": occurrence(anchor), "faceId": (!section_face.is_empty()).then_some(section_face),
    });
  }

  if let Some(plane) = planes.first() {
    let normal = if dot(plane.normal, rotation[2]) < -1e-9 {
      plane.normal.map(|v| -v)
    } else {
      plane.normal
    };
    if target.triangles().all(|(_, triangle)| {
      triangle
        .iter()
        .all(|point| dot(sub(*point, plane.point), normal) > 0.0)
    }) {
      notes.push(
        json!({"note": "The section removes the entire highlighted occurrence from this view."}),
      );
    }
  }

  let mut bodies = Vec::new();
  let mut legend = Vec::new();
  for part in &parts {
    if isolate && part.path != selected.path {
      continue;
    }
    let Some(mut body) = read.bodies.remove(&part.path) else {
      notes
        .push(json!({"occurrence": occurrence(part), "issue": report_geometry_issue(&read, part)}));
      continue;
    };
    let highlighted = part.path == selected.path;
    body.color = Some(if highlighted { HIGHLIGHT_COLOR } else { OTHERS });
    legend.push(
      json!({"color": if highlighted { "orange" } else { "gray" }, "occurrence": occurrence(part)}),
    );
    bodies.push(body);
  }
  let width = args.at("outputWidth").as_u64().unwrap_or(800) as usize;
  let height = args.at("outputHeight").as_u64().unwrap_or(600) as usize;
  let image = context
    .heavy(move || render_section(&bodies, &planes, &rotation, width, height))
    .await??;
  let evidence = json!({
    "assembly": assembly.target.evidence(), "legend": legend, "section": cut, "notes": notes,
    "unresolvedOccurrencePaths": assembly.unresolved,
  });
  Ok(vec![
    ContentBlock::text(evidence.to_string()),
    ContentBlock::image(STANDARD.encode(image), "image/png"),
  ])
}

fn face_triangles(body: &Body, face_id: &str) -> Result<Vec<Triangle>> {
  let triangles: Vec<_> = body
    .triangles()
    .filter(|(i, _)| face_id.is_empty() || body.mesh.faces[*i].id == face_id)
    .map(|(_, triangle)| triangle)
    .collect();
  if triangles.is_empty() {
    return Err(Error::value(format!(
      "No tessellated triangles were available for face '{face_id}'."
    )));
  }
  Ok(triangles)
}

fn vector(value: &Value) -> Option<Vec3> {
  let [x, y, z] = value.as_array()?.as_slice() else {
    return None;
  };
  Some([x.as_f64()?, y.as_f64()?, z.as_f64()?])
}

fn direction(matrix: &Mat4, direction: Vec3) -> Vec3 {
  normalized([0, 4, 8].map(|i| dot([matrix[i], matrix[i + 1], matrix[i + 2]], direction)))
}

fn describe_face(face: &Value, matrix: &Mat4) -> Value {
  let mut placed = json!({"kind": face.at("kind")});
  if let Some(origin) = vector(face.at("origin")) {
    placed["originMm"] = json!(transform(matrix, origin).map(|v| v * MM_PER_METER));
  }
  if let Some(axis) = vector(face.at("direction")) {
    placed["direction"] = json!(direction(matrix, axis));
  }
  if let Some(radius) = face.at("radius").as_f64() {
    placed["radiusMm"] = json!(radius * MM_PER_METER);
  }
  placed
}

fn analytic(first: &Value, second: &Value) -> Option<Value> {
  let (a, b) = (
    vector(first.at("direction"))?,
    vector(second.at("direction"))?,
  );
  if norm(a) == 0.0 || norm(b) == 0.0 {
    return None;
  }
  let normal = cross(a, b);
  let sine = norm(normal);
  let parallel = sine <= PARALLEL_TOLERANCE;
  let angle = sine.atan2(dot(a, b).abs()).to_degrees();
  let delta = sub(
    vector(second.at("originMm"))?,
    vector(first.at("originMm"))?,
  );
  let mut result = json!({
    "method": "CAD surface references", "angleDegrees": angle,
    "angleConvention": "Acute angle between unoriented reference directions",
  });
  match (first.text("kind"), second.text("kind")) {
    ("PLANE", "PLANE") => {
      result["references"] = json!("planes");
      if parallel {
        result["parallelPlaneSeparationMm"] = json!(dot(delta, a).abs());
      }
    }
    ("CYLINDER", "CYLINDER") => {
      result["references"] = json!("cylinder axes");
      let distance = if parallel {
        norm(cross(delta, a))
      } else {
        dot(delta, normalized(normal)).abs()
      };
      result["axisOffsetMm"] = json!(distance);
    }
    _ => {
      result["references"] = json!("plane normal and cylinder axis");
    }
  }
  Some(result)
}

pub async fn measure(context: &Context, args: &Args) -> Result<String> {
  let assembly = Inspection::open(context, args).await?;
  let selectors = [args.at("first"), args.at("second")];
  let [first, second] = selectors.map(|selector| assembly.part(selector.at("occurrencePath")));
  let (first, second) = (first?, second?);
  let face_ids = [
    selectors[0].need_text("faceId")?,
    selectors[1].need_text("faceId")?,
  ];
  if face_ids.iter().any(|id| id.is_empty()) {
    return Err(Error::value("Give a face ID for each occurrence."));
  }
  let mode = text_or(args, "mode", "both");
  let mut measurements = json!({
    "assembly": assembly.target.evidence(),
    "first": {"occurrence": occurrence(first), "faceId": face_ids[0]},
    "second": {"occurrence": occurrence(second), "faceId": face_ids[1]},
    "coordinateFrame": "root assembly",
  });
  let mut issues = Vec::new();
  if mode != "gap" {
    let mut sources = HashMap::new();
    let mut faces = Vec::new();
    for (part, face_id) in [first, second].into_iter().zip(face_ids) {
      let source = if assembly.exported.is_some() {
        Ok((None, part.path_text()))
      } else {
        let source = assembly.source(part);
        source.map(|source| (Some(source), part.part_id().into()))
      };
      let found = match source {
        Ok(key) => {
          let read = match sources.entry(key) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(assembly.faces(context, part).await),
          };
          read.as_ref().map_err(ToString::to_string)
        }
        Err(error) => Err(error.to_string()),
      };
      match found {
        Ok(found) if found.get(face_id).is_some() => {
          faces.push(describe_face(&found[face_id], &part.transform))
        }
        Ok(_) => issues.push(format!(
          "{}: face '{face_id}' was not found in its CAD source.",
          part.name
        )),
        Err(error) => issues.push(error),
      }
    }
    if let [a, b] = faces.as_slice() {
      measurements["cadFaces"] = json!(faces);
      if let Some(mut result) = analytic(a, b) {
        if assembly.exported.is_some() {
          result["method"] = json!("Planes and cylinders fitted to the exported mesh");
        }
        measurements["analytic"] = result;
      } else {
        issues.push(
          "CAD-based comparison needs planar or cylindrical reference geometry for both faces."
            .into(),
        );
      }
    }
  }
  if mode != "analytic" {
    match gap(context, &assembly, first, second, face_ids).await {
      Ok(result) => measurements["closestGap"] = result,
      Err(error) => issues.push(error.to_string()),
    }
  }
  measurements["issues"] = json!(issues);
  Ok(measurements.to_string())
}

async fn gap(
  context: &Context,
  assembly: &Inspection,
  first: &PlacedPart,
  second: &PlacedPart,
  face_ids: [&str; 2],
) -> Result<Value> {
  assembly.check_source(first)?;
  assembly.check_source(second)?;
  let mut parts = vec![first.clone()];
  if first.path != second.path {
    parts.push(second.clone());
  }
  let read = assembly.meshes(context, parts).await;
  let triangles = |part: &PlacedPart, face_id: &str| {
    let mesh = read.bodies.get(&part.path).ok_or_else(|| {
      Error::value(format!(
        "{}: {}",
        part.name,
        report_geometry_issue(&read, part)
      ))
    })?;
    face_triangles(mesh, face_id)
  };
  let (a, b) = (
    triangles(first, face_ids[0])?,
    triangles(second, face_ids[1])?,
  );
  let best = context
    .heavy(move || closest(&a, &b))
    .await?
    .map_err(Error::value)?;
  let contact = best.distance <= CONTACT_EPSILON;
  let points = [best.first, best.second].map(|p| p.map(|v| v * MM_PER_METER));
  Ok(json!({
    "method": "Onshape tessellation, closest points on the two selected faces",
    "approximate": true,
    "status": if contact { "mesh_contact_or_crossing" } else { "mesh_faces_separated" },
    "distanceMm": (!contact).then_some(best.distance * MM_PER_METER),
    "closestPointsMm": points,
    "limitations": "No CAD accuracy bound. The result describes the two selected mesh faces. It does not establish solid interference or clearance elsewhere.",
  }))
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn cylinder_axes_use_each_occurrences_rotation_and_position() {
    let cylinder = json!({
      "kind": "CYLINDER", "origin": [0, 0, 0], "direction": [0, 0, 1], "radius": 0.01,
    });
    let world = crate::analysis::geometry::IDENTITY;
    let rotated = [
      0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.125, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];
    let first = describe_face(&cylinder, &world);
    let second = describe_face(&cylinder, &rotated);
    let measurement = analytic(&first, &second).unwrap();
    assert_eq!(second["direction"], json!([1.0, 0.0, 0.0]));
    assert_eq!(measurement["angleDegrees"], 90.0);
    assert_eq!(measurement["axisOffsetMm"], 125.0);
  }
}
