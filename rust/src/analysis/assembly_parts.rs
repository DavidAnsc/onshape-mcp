//! Read every part in an assembly, at any depth and from any document.
//!
//! Everything that needs a complete list of parts should start here, so that no part is
//! left out without being reported.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::Value;

use super::geometry::{IDENTITY, Mat4, Vec3};
use crate::json::{Json, truthy};

/// Instance IDs from the root assembly down to a part.
pub type PartPath = Vec<String>;

/// One part, placed where the root assembly has it.
#[derive(Clone, Debug)]
pub struct PlacedPart {
  pub path: PartPath,
  pub name: String, // includes the subassemblies it is in, e.g. "Lid <1> / Screw <2>"
  pub transform: Mat4, // row-major, in meters
  pub instance: Arc<Value>, // empty if Onshape didn't describe the instance
}

/// A box in meters, in the part's own coordinates unless something says otherwise.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoundingBox {
  pub low: Vec3,
  pub high: Vec3,
}

impl PlacedPart {
  /// Whether Onshape said which part this is, so that its geometry can be fetched.
  pub fn is_known(&self) -> bool {
    !self.instance.text("elementId").is_empty() && !self.part_id().is_empty()
  }

  pub fn part_id(&self) -> &str {
    self.instance.text("partId")
  }

  /// The part's ID for tools, with the subassemblies it is in.
  pub fn path_text(&self) -> String {
    self.path.join(" > ")
  }
}

/// Where a part's geometry is stored, which may be a version of another document.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PartSource {
  pub document_id: String,
  pub state: String, // "w/...", "v/..." or "m/..."
  pub element_id: String,
  pub configuration: String,    // empty for the default
  pub link_document_id: String, // empty unless the part comes from another document
}

pub fn definition_key(item: &Value) -> String {
  [
    "documentId",
    "elementId",
    "documentMicroversion",
    "fullConfiguration",
  ]
  .map(|key| item.at(key).to_string())
  .join("\n")
}

type Level = HashMap<String, Arc<Value>>;

fn level(assembly: &Value) -> Level {
  let instances = assembly.list("instances").iter();
  instances
    .map(|i| (i.text("id").to_string(), Arc::new(i.clone())))
    .collect()
}

pub fn path_of(occurrence: &Value) -> PartPath {
  occurrence
    .list("path")
    .iter()
    .filter_map(Value::as_str)
    .map(String::from)
    .collect()
}

/// List every unsuppressed part in an assembly definition, including subassemblies.
///
/// Instances that Onshape places but doesn't describe are kept, with an empty `instance`.
pub fn placed_parts(definition: &Value, include_hidden: bool) -> Vec<PlacedPart> {
  read_parts(definition, include_hidden, false).0
}

/// Placement for inspection, with the unresolved paths reported to the caller.
pub fn verified_parts(definition: &Value) -> (Vec<PlacedPart>, Vec<PartPath>) {
  read_parts(definition, true, true)
}

fn read_parts(
  definition: &Value,
  include_hidden: bool,
  require_placement: bool,
) -> (Vec<PlacedPart>, Vec<PartPath>) {
  let root = definition.at("rootAssembly");
  let subassemblies = definition.list("subAssemblies");
  // Instance IDs are only unique within one assembly, so look them up level by level.
  // The combined lookup is for subassemblies that can't be matched to their definition.
  let levels: HashMap<String, Level> = subassemblies
    .iter()
    .map(|assembly| (definition_key(assembly), level(assembly)))
    .collect();
  let top_level = level(root);
  let anywhere = if require_placement {
    Level::new()
  } else {
    let mut anywhere = top_level.clone();
    subassemblies
      .iter()
      .for_each(|assembly| anywhere.extend(level(assembly)));
    anywhere
  };

  let occurrences = root.list("occurrences");
  let hidden: HashSet<PartPath> = occurrences
    .iter()
    .filter(|item| truthy(item.at("hidden")))
    .map(path_of)
    .collect();
  let parents: HashSet<PartPath> = occurrences
    .iter()
    .map(path_of)
    .filter_map(|mut path| path.pop().map(|_| path))
    .collect();

  let unknown = Arc::new(Value::Object(Default::default()));
  let mut parts = Vec::new();
  let mut unresolved = Vec::new();
  for item in occurrences {
    let path = path_of(item);
    if path.is_empty() || parents.contains(&path) {
      continue;
    }
    if !include_hidden && (1..=path.len()).any(|end| hidden.contains(&path[..end])) {
      continue;
    }
    let mut level = Some(&top_level);
    let mut chain: Vec<&Arc<Value>> = Vec::new();
    for id in &path {
      let found = level
        .and_then(|level| level.get(id))
        .or_else(|| anywhere.get(id));
      let instance = found.unwrap_or(&unknown);
      chain.push(instance);
      level = levels.get(&definition_key(instance));
    }
    let instance = chain[chain.len() - 1];
    if chain
      .iter()
      .any(|instance| truthy(instance.at("suppressed")))
      || (truthy(instance) && instance.at("type") != "Part")
    {
      continue;
    }
    let pose = item.at("transform");
    let transform = if require_placement && pose.as_array().is_none_or(|values| values.len() != 16)
    {
      None
    } else {
      matrix(pose)
    };
    if require_placement && (Arc::ptr_eq(instance, &unknown) || transform.is_none()) {
      unresolved.push(path);
      continue;
    }
    let names: Vec<&str> = chain
      .iter()
      .zip(&path)
      .map(|(instance, id)| {
        if instance.text("name").is_empty() {
          id
        } else {
          instance.text("name")
        }
      })
      .collect();
    parts.push(PlacedPart {
      name: names.join(" / "),
      transform: transform.unwrap_or(IDENTITY),
      instance: instance.clone(),
      path,
    });
  }
  (parts, unresolved)
}

pub fn matrix(value: &Value) -> Option<Mat4> {
  let numbers: Vec<f64> = value.as_array()?.iter().filter_map(Value::as_f64).collect();
  numbers.try_into().ok()
}

/// Find where an instance's geometry is stored.
pub fn part_source(document_id: &str, workspace_id: &str, instance: &Value) -> PartSource {
  let or = |text: &str, other: &str| if text.is_empty() { other } else { text }.to_string();
  let source_document = or(instance.text("documentId"), document_id);
  let (version, microversion) = (
    instance.text("documentVersion"),
    instance.text("documentMicroversion"),
  );
  let state = if !version.is_empty() {
    format!("v/{version}")
  } else if !microversion.is_empty() {
    format!("m/{microversion}")
  } else {
    format!("w/{workspace_id}")
  };
  let configuration = or(
    instance.text("fullConfiguration"),
    instance.text("configuration"),
  );
  PartSource {
    state,
    element_id: instance.text("elementId").into(),
    configuration: if configuration == "default" {
      String::new()
    } else {
      configuration
    },
    link_document_id: if source_document != document_id {
      document_id.into()
    } else {
      String::new()
    },
    document_id: source_document,
  }
}
