//! Tools that read a Part Studio, or make a new one.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::organize::browser_outline;
use super::{Args, Context, ids};
use crate::analysis::METERS_TO_INCHES;
use crate::analysis::explain::limits;
use crate::analysis::geometry::Vec3;
use crate::api::partstudio::PartStudioManager;
use crate::error::{Error, Result};
use crate::json::{Json, truthy};
use crate::pyfmt;

pub async fn create(context: &Context, args: &Args) -> Result<String> {
  let name = args.need_text("name")?;
  let (did, wid) = (
    args.need_text("documentId")?,
    args.need_text("workspaceId")?,
  );
  let id = if context.client.api_enabled() {
    let manager = PartStudioManager(&context.client);
    let result = manager.create_part_studio(did, wid, name).await?;
    result.shown("id", "unknown")
  } else {
    let browser = &context.browser;
    browser.create_tab(did, wid, "partstudio", name).await?
  };
  Ok(format!(
    "Created Part Studio '{name}'\nElement ID: {id}\nUse this ID with sketch and feature commands."
  ))
}

pub async fn get_features(context: &Context, args: &Args) -> Result<String> {
  let ids = ids(args)?;
  if !context.client.api_enabled() {
    return browser_outline(context, ids, "partstudio").await;
  }
  let manager = PartStudioManager(&context.client);
  let features = manager.get_features(ids).await?;
  Ok(format!("Features data: {}", pyfmt::repr(&features)))
}

pub async fn get_parts(context: &Context, args: &Args) -> Result<String> {
  let ids = ids(args)?;
  let browser = !context.client.api_enabled();
  let parts = if browser {
    context.browser.parts(ids).await?
  } else {
    PartStudioManager(&context.client).get_parts(ids).await?
  };
  let parts = parts.as_array().map_or(&[][..], Vec::as_slice);
  if parts.is_empty() {
    return Ok("No parts found in Part Studio".into());
  }
  let list: Vec<String> = parts
    .iter()
    .enumerate()
    .map(|(index, part)| {
      let mut text = format!("**Part {}: {}**", index + 1, part.shown("name", "Unnamed"));
      for (key, label) in [
        ("partId", "Part ID"),
        ("bodyType", "Body Type"),
        ("state", "State"),
      ] {
        if let Some(value) = part.get(key) {
          text.push_str(&format!("\n  {label}: {}", pyfmt::str(value)));
        }
      }
      text
    })
    .collect();
  let note = if browser {
    "\n\nBrowser parts list. API access adds body type and state."
  } else {
    ""
  };
  Ok(format!(
    "Found {} part(s):\n\n{}{note}",
    parts.len(),
    list.join("\n\n")
  ))
}

pub async fn evaluate(context: &Context, args: &Args) -> Result<String> {
  let manager = PartStudioManager(&context.client);
  let script = args.need_text("script")?;
  let result = manager.evaluate(ids(args)?, script).await?;
  Ok(format!(
    "FeatureScript result:\n{}",
    pyfmt::dumps(&result, Some(2), true)
  ))
}

/// The box around every solid that the browser measured.
fn solid_bounds(measured: &Value) -> Option<Value> {
  let bodies = measured.at("bodies").as_object()?.values();
  let solids = bodies.filter(|body| body.text("type") == "solid");
  let boxes = solids.filter_map(limits);
  let all = boxes.reduce(|a, b| {
    std::array::from_fn(|i| {
      if i < 3 {
        a[i].min(b[i])
      } else {
        a[i].max(b[i])
      }
    })
  })?;
  Some(json!({"minCorner": all[..3], "maxCorner": all[3..]}))
}

/// What the browser measured, like the API's body details.
fn body_details(measured: &Value) -> Value {
  let point = |value: &Value| {
    let axis = |i: usize| value.get(i).and_then(Value::as_f64).unwrap_or(0.0) + 0.0; // -0 becomes 0
    json!({"x": axis(0), "y": axis(1), "z": axis(2)})
  };
  let face = |face: &Value| {
    let mut surface = json!({"type": face.at("kind"), "radius": face.at("radius")});
    for key in ["origin", "normal"] {
      surface[key] = point(face.at(key));
    }
    json!({"id": face.at("id"), "surface": surface})
  };
  let bodies = measured.at("bodies").as_object().into_iter().flatten();
  let bodies = bodies.map(|(id, body)| {
    let faces: Vec<Value> = body.list("surfaces").iter().map(face).collect();
    json!({"id": id, "type": body.at("type"), "faces": faces, "edges": body.at("edges")})
  });
  json!({"bodies": bodies.collect::<Vec<_>>()})
}

pub async fn get_bounding_box(context: &Context, args: &Args) -> Result<String> {
  let ids = ids(args)?;
  if !context.client.api_enabled() {
    let measured = context.browser.measure(ids, &[], false, false).await?;
    let Some(bounds) = solid_bounds(&measured) else {
      return Ok("No solid parts found in Part Studio".into());
    };
    return Ok(format!(
      "Bounding box, in meters:\n{}",
      pyfmt::dumps(&bounds, Some(2), true)
    ));
  }
  let manager = PartStudioManager(&context.client);
  let script = include_str!("../api/scripts/bounding_box.fs").trim_end();
  let result = manager.evaluate(ids, script).await?;
  Ok(format!(
    "Bounding box:\n{}",
    pyfmt::dumps(&result, Some(2), true)
  ))
}

fn vector(value: &Value) -> Vec3 {
  ["x", "y", "z"].map(|axis| value.at(axis).as_f64().unwrap_or(0.0))
}

/// A box, with what is known about each of its faces.
struct Cuboid {
  size: Vec3,                                // inches
  faces: HashMap<String, Vec<&'static str>>, // label, then outward normal
  axes: HashMap<String, usize>,
}

/// Recognize a body with two flat faces across each axis, as (face ID, normal, origin).
fn read_cuboid(faces: &[(String, Vec3, Vec3)]) -> Option<Cuboid> {
  const LABELS: [[[&str; 2]; 2]; 3] = [
    [["-X", "(-1, 0, 0)"], ["+X", "(+1, 0, 0)"]],
    [["-Y", "(0, -1, 0)"], ["+Y", "(0, +1, 0)"]],
    [["-Z", "(0, 0, -1)"], ["+Z", "(0, 0, +1)"]],
  ];
  if faces.len() != 6 {
    return None;
  }
  let mut across: [Vec<(&String, f64)>; 3] = Default::default();
  for (id, normal, origin) in faces {
    let [x, y, z] = normal.map(f64::abs);
    let axis = if x >= y && x >= z {
      0
    } else if y >= x && y >= z {
      1
    } else {
      2
    };
    across[axis].push((id, origin[axis]));
  }
  let mut found = Cuboid {
    size: [0.0; 3],
    faces: HashMap::new(),
    axes: HashMap::new(),
  };
  for (axis, mut pair) in across.into_iter().enumerate() {
    pair.sort_by(|a, b| a.1.total_cmp(&b.1));
    let [(low_id, low), (high_id, high)] = pair[..] else {
      return None;
    };
    found.size[axis] = (high - low) * METERS_TO_INCHES;
    for (id, label) in [low_id, high_id].into_iter().zip(LABELS[axis]) {
      found.faces.insert(id.clone(), label.to_vec());
      found.axes.insert(id.clone(), axis);
    }
  }
  Some(found)
}

/// An edge that the browser measured in meters.
fn describe_edge(edge: &Value) -> String {
  let point = |key: &str| {
    let part = |i: usize| edge.at(key)[i].as_f64().unwrap_or(0.0) * METERS_TO_INCHES;
    // Adding 0 turns -0 into 0.
    let [x, y, z] = [0, 1, 2].map(|i| (part(i) * 1e4).round() / 1e4 + 0.0);
    format!("({x}, {y}, {z})")
  };
  let (id, kind) = (edge.text("id"), edge.text("kind").to_lowercase());
  let mut line = format!(
    "  Edge `{id}`: {kind} | from {} to {}",
    point("start"),
    point("end")
  );
  if let Some(radius) = edge.at("radius").as_f64() {
    let radius = (radius * METERS_TO_INCHES * 1e4).round() / 1e4;
    line.push_str(&format!(" | radius={radius} | center={}", point("center")));
  }
  line + " in"
}

fn describe_body(body: &Value) -> String {
  let faces = body.list("faces");
  let is_kind =
    |surface: &Value, kind: &str| surface.shown("type", "unknown").to_lowercase() == kind;
  let flat: Vec<(String, Vec3, Vec3)> = faces
    .iter()
    .map(|face| (face, face.at("surface")))
    .filter(|(_, surface)| is_kind(surface, "plane"))
    .map(|(face, surface)| {
      (
        face.shown("id", "N/A"),
        vector(surface.at("normal")),
        vector(surface.at("origin")),
      )
    })
    .collect();
  let cuboid = read_cuboid(&flat);
  let mut lines = vec![format!(
    "**Body: {}** (type: {})",
    body.shown("id", "N/A"),
    body.shown("type", "N/A")
  )];
  if let Some(cuboid) = &cuboid {
    let [x, y, z] = cuboid.size;
    lines.push(format!(
      "  Bounding box: {x:.3}\" x {y:.3}\" x {z:.3}\" (X x Y x Z)"
    ));
  }
  for face in faces {
    let (id, surface) = (face.shown("id", "N/A"), face.at("surface"));
    let mut line = format!("  Face `{id}`: {}", surface.shown("type", "unknown"));
    match &cuboid {
      Some(cuboid) => {
        if let Some(label) = cuboid.faces.get(&id) {
          let [x, y, z] = cuboid.size;
          let (wide, high) = [(y, z), (x, z), (x, y)][cuboid.axes[&id]];
          line.push_str(&format!(
            " | {} face | {wide:.2}\" x {high:.2}\" | outward normal={}",
            label[0], label[1]
          ));
        }
      }
      None if is_kind(surface, "plane") => {
        let [nx, ny, nz] = vector(surface.at("normal"));
        let [ox, oy, oz] = vector(surface.at("origin"));
        line.push_str(&format!(
          " | normal=({nx:.4}, {ny:.4}, {nz:.4}) | origin=({ox:.6}, {oy:.6}, {oz:.6})m"
        ));
      }
      None if is_kind(surface, "cylinder") => {
        let radius = surface.at("radius").as_f64().unwrap_or(0.0);
        line.push_str(&format!(" | radius={radius:.6}m"));
      }
      None => {}
    }
    lines.push(line);
  }
  lines.extend(body.list("edges").iter().map(describe_edge));
  if cuboid.is_some() {
    lines.push(String::new());
    lines.push(
      "  MC axes: Z=outward normal, X=world+X (for Y/Z faces). offsetZ>0 moves AWAY from body, <0 \
       moves INTO body."
        .into(),
    );
  }
  if faces.is_empty() {
    lines.push(String::new());
  }
  lines.join("\n")
}

pub async fn get_body_details(context: &Context, args: &Args) -> Result<String> {
  let ids = ids(args)?;
  let edges = truthy(args.at("includeEdges"));
  let result = if context.client.api_enabled() {
    if edges {
      return Err(Error::value(
        "includeEdges only works with the API off. Use eval_featurescript to find edges",
      ));
    }
    PartStudioManager(&context.client)
      .get_body_details(ids)
      .await?
  } else {
    body_details(&context.browser.measure(ids, &[], true, edges).await?)
  };
  let bodies = result.list("bodies");
  if bodies.is_empty() {
    return Ok("No bodies found in Part Studio.".into());
  }
  if edges && bodies[0].at("edges").is_null() {
    return Err(Error::other(
      "BrowserError",
      "the installed 'MCP probe' is too old to list edges. The server's README says how to update it",
    ));
  }
  let list: Vec<String> = bodies.iter().map(describe_body).collect();
  Ok(format!(
    "Body Details ({} bodies):\n\n{}",
    bodies.len(),
    list.join("\n\n")
  ))
}
