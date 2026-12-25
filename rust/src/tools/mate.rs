//! Tools that add mates and mate connectors.

use std::collections::HashSet;

use serde_json::{Value, json};

use super::batch::step_failed;
use super::edit::Edit;
use super::errors::describe_error;
use super::model::Model;
use super::place::pose;
use super::reasons::{assembly_reasons, is_problem};
use super::{Args, Context, ids, step, text_or};
use crate::analysis::bullets;
use crate::analysis::exported::multiply;
use crate::analysis::geometry::{Mat4, Vec3, cross};
use crate::api::Ids;
use crate::api::assemblies::AssemblyManager;
use crate::api::organize::feature_status;
use crate::browser::Added;
use crate::builders::mate::{Connector, mate};
use crate::error::Result;
use crate::json::{Json, truthy};

/// Offsets such as `firstOffsetX`, or None if they are all 0.
fn offsets(args: &Args, prefix: &str) -> Option<[f64; 3]> {
  let offset = ["X", "Y", "Z"].map(|axis| {
    let key = format!("{prefix}{axis}");
    args.at(&key).as_f64().unwrap_or(0.0)
  });
  offset.iter().any(|&value| value != 0.0).then_some(offset)
}

/// Mate two faces, with a new mate connector on each.
pub async fn create(context: &Context, args: &Args, kind: &str) -> Result<String> {
  if !context.client.api_enabled() {
    return create_in_browser(context, args, kind).await;
  }
  let ids = ids(args)?;
  let assemblies = AssemblyManager(&context.client);
  let lowered = kind.to_lowercase();
  let default_name = format!("{}{} mate", &kind[..1], &lowered[1..]);
  let name = text_or(args, "name", &default_name);
  let instances = [
    args.need_text("firstInstanceId")?.to_string(),
    args.need_text("secondInstanceId")?.to_string(),
  ];
  let faces = [
    args.need_text("firstFaceId")?,
    args.need_text("secondFaceId")?,
  ];
  let mut connectors = Vec::new();
  for (index, prefix) in ["firstOffset", "secondOffset"].into_iter().enumerate() {
    let connector_name = format!("{name} - MC{}", index + 1);
    let mut connector = Connector::new(&connector_name, &instances[index], faces[index]);
    connector.offset = offsets(args, prefix);
    let result = assemblies.add_feature(ids, &connector.build()).await?;
    connectors.push(result.at("feature").shown("featureId", "unknown"));
  }
  let limits = args
    .at("minLimit")
    .as_f64()
    .zip(args.at("maxLimit").as_f64());
  let limits = limits.filter(|_| kind != "FASTENED");
  let feature = mate(name, kind, [&connectors[0], &connectors[1]], limits);
  let result = assemblies.add_feature(ids, &feature).await?;
  let id = result.at("feature").shown("featureId", "unknown");
  let created = format!("Created {lowered} mate '{name}'. Feature ID: {id}");
  let status = feature_status(&result, "OK");
  if !is_problem(&status) {
    return Ok(created);
  }
  let reasons = assembly_reasons(context, ids, &[&id], &instances).await;
  Ok(format!(
    "{created}\nIts state is {status}. {}",
    reasons[&id]
  ))
}

/// Add a connector to the part that an instance is from. The other values are as in `args`.
async fn add_to_part(
  context: &Context,
  (did, wid, eid): Ids<'_>,
  instance_id: &str,
  mut args: Args,
) -> Result<(String, Added)> {
  let browser = &context.browser;
  let source = browser.source((did, wid, eid), instance_id).await?;
  args.insert("faceIds".into(), json!([args["faceId"]]));
  let added = step::add_connector(context, (did, wid, &source), &args).await?;
  Ok((source, added))
}

async fn create_in_browser(context: &Context, args: &Args, kind: &str) -> Result<String> {
  let (did, wid, eid) = ids(args)?;
  let lowered = kind.to_lowercase();
  let label = format!("{}{}", &kind[..1], &lowered[1..]);
  let default_name = format!("{label} mate");
  let name = text_or(args, "name", &default_name);
  let instances = [
    args.need_text("firstInstanceId")?.to_string(),
    args.need_text("secondInstanceId")?.to_string(),
  ];
  let faces = [
    args.need_text("firstFaceId")?,
    args.need_text("secondFaceId")?,
  ];
  let mut connectors: Vec<PartConnector> = Vec::new();
  let result = async {
    for (index, prefix) in ["firstOffset", "secondOffset"].into_iter().enumerate() {
      let mut values = Args::new();
      values.insert("name".into(), json!(format!("{name} - MC{}", index + 1)));
      values.insert("faceId".into(), json!(faces[index]));
      for axis in ["X", "Y", "Z"] {
        let offset = args.at(&format!("{prefix}{axis}"));
        values.insert(
          format!("offset{axis}"),
          json!(offset.as_f64().unwrap_or(0.0)),
        );
      }
      let added = add_to_part(context, (did, wid, eid), &instances[index], values).await?;
      let (source, Added { id, frame: at, .. }) = added;
      let frame = frame(&at);
      connectors.push(PartConnector {
        source,
        step: id,
        frame: frame.ok_or_else(|| step_failed("the mate connector's place can't be read"))?,
      });
    }
    let mut edit = Edit::open(context, (did, wid, eid), "assembly").await?;
    edit.record().await?;
    let made = add_mate(&edit, args, kind, &label, name, &instances, &connectors).await;
    match made {
      Ok(made) => Ok(made),
      Err(error) => {
        let problem = describe_error(&edit.job.explain(error));
        let undone = edit.undo().await.join("\n");
        Err(step_failed(format!("{problem}\nIn the assembly: {undone}")))
      }
    }
  };
  let result: Result<(String, Vec<String>)> = result.await;
  match result {
    Ok((id, moved)) => {
      let mut lines = vec![
        format!("Created {lowered} mate '{name}'. Feature ID: {id}"),
        "Its two mate connectors are features at the end of the parts' Part Studios:".into(),
      ];
      for connector in &connectors {
        let PartConnector { source, step, .. } = connector;
        lines.push(format!("- {step} in {source}"));
      }
      lines.extend(bullets("These moved too", moved));
      Ok(lines.join("\n"))
    }
    Err(error) => {
      let mut problem = error.to_string();
      for PartConnector { source, step, .. } in connectors.iter().rev() {
        let step = [step.clone()];
        let ids = (did, wid, source.as_str());
        let removed = context.browser.delete(ids, "partstudio", &step).await;
        if let Err(error) = removed {
          problem.push_str(&format!(
            "\nThe mate connector {} in Part Studio {source} COULDN'T BE REMOVED: {}",
            step[0],
            describe_error(&error)
          ));
        }
      }
      Err(step_failed(problem))
    }
  }
}

/// Mate two connectors of the open assembly. Returns the mate's ID, and what else moved.
async fn add_mate(
  edit: &Edit<'_>,
  args: &Args,
  kind: &str,
  label: &str,
  name: &str,
  instances: &[String; 2],
  connectors: &[PartConnector],
) -> Result<(String, Vec<String>)> {
  let job = &edit.job;
  let between = |model: &Model| -> Result<Mat4> {
    let place = |index: usize| -> Result<Mat4> {
      let instance = pose(model, &instances[index])?;
      Ok(multiply(&instance, &connectors[index].frame))
    };
    Ok(seen_from(&place(1)?, &place(0)?))
  };
  let rows = [
    job
      .part_connector(&instances[0], &connectors[0].step)
      .await?,
    job
      .part_connector(&instances[1], &connectors[1].step)
      .await?,
  ];
  let limits = args
    .at("minLimit")
    .as_f64()
    .zip(args.at("maxLimit").as_f64())
    .filter(|_| kind != "FASTENED");
  let limits = limits.map_or(json!([]), |(low, high)| {
    let (axis, unit) = match kind {
      "REVOLUTE" => ("limitAxialZ", "deg"),
      _ => ("limitZ", "in"),
    };
    json!([
      ["limitsEnabled", true],
      [format!("{axis}Min"), format!("{low} {unit}")],
      [format!("{axis}Max"), format!("{high} {unit}")],
    ])
  });
  // Onshape turns a mate by quarters to where the part turns least.
  let turns = quarters(&between(edit.model()?)?);
  let mate = job.add_mate(Some(name), label, &rows, turns, limits);
  let mate = mate.await?;
  let mut now = edit.export().await?;
  let left = quarters(&between(&now)?);
  crate::log::debug(&format!("mate: turned {turns}, left {left}"));
  if !fits(kind, &between(&now)?) && left != 0 && ["FASTENED", "SLIDER"].contains(&kind) {
    job.turn_mate(&mate.id, left).await?;
    now = edit.export().await?;
  }
  if !fits(kind, &between(&now)?) {
    return Err(step_failed(
      "the faces didn't come together. Other mates may hold the instances, or both may be fixed",
    ));
  }
  let changes = edit.compare(&now, &instances.iter().collect(), &HashSet::new())?;
  if mate.broken || !changes.broken.is_empty() {
    let mut problems = changes.broken;
    problems.push(format!("Onshape gives '{name}' or another mate an error"));
    return Err(step_failed(problems.join("; ")));
  }
  Ok((mate.id, changes.moved))
}

async fn create_connector_in_browser(context: &Context, args: &Args) -> Result<String> {
  let ids = ids(args)?;
  let name = text_or(args, "name", "Mate connector");
  let instance_id = args.need_text("instanceId")?;
  args.need_text("faceId")?;
  let (source, added) = add_to_part(context, ids, instance_id, args.clone()).await?;
  Ok(format!(
    "Created mate connector '{name}' on instance {instance_id}. Feature ID: {}\nIt is a feature \
     of the Part Studio {source}, so every instance of the part has it.",
    added.id
  ))
}

pub async fn create_connector(context: &Context, args: &Args) -> Result<String> {
  if !context.client.api_enabled() {
    return create_connector_in_browser(context, args).await;
  }
  let name = text_or(args, "name", "Mate connector");
  let instance_id = args.need_text("instanceId")?;
  let mut connector = Connector::new(name, instance_id, args.need_text("faceId")?);
  connector.flip_primary = truthy(args.at("flipPrimary"));
  connector.secondary_axis = text_or(args, "secondaryAxisType", "PLUS_X");
  connector.offset = offsets(args, "offset");
  let assemblies = AssemblyManager(&context.client);
  let result = assemblies
    .add_feature(ids(args)?, &connector.build())
    .await?;
  Ok(format!(
    "Created mate connector '{name}' on instance {instance_id}. Feature ID: {}",
    result.at("feature").shown("featureId", "unknown")
  ))
}

/// The frame of a mate connector on a part, in meters.
fn frame(value: &Value) -> Option<Mat4> {
  let vector = |key: &str| -> Option<Vec3> {
    let numbers = value.list(key).iter().map(Value::as_f64);
    numbers.collect::<Option<Vec<f64>>>()?.try_into().ok()
  };
  let (origin, x, z) = (vector("origin")?, vector("x")?, vector("z")?);
  let y = cross(z, x);
  let row = |i: usize| [x[i], y[i], z[i], origin[i]];
  let rows = [row(0), row(1), row(2), [0.0, 0.0, 0.0, 1.0]];
  rows.concat().try_into().ok()
}

/// Where one frame is, seen from another.
fn seen_from(from: &Mat4, frame: &Mat4) -> Mat4 {
  let mut back = [0.0; 16];
  for row in 0..3 {
    for column in 0..3 {
      back[row * 4 + column] = from[column * 4 + row];
      back[row * 4 + 3] -= from[column * 4 + row] * from[column * 4 + 3];
    }
  }
  back[15] = 1.0;
  multiply(&back, frame)
}

/// How many quarter turns about z one connector is from the other, from 0 to 3.
fn quarters(between: &Mat4) -> usize {
  let turned = between[4].atan2(between[0]).to_degrees();
  (turned / 90.0).round().rem_euclid(4.0) as usize
}

/// Whether two connectors are placed as a kind of mate holds them.
fn fits(kind: &str, between: &Mat4) -> bool {
  let near = |value: f64, wanted: f64, by: f64| (value - wanted).abs() < by;
  let [x, y, z] = [3, 7, 11].map(|i| near(between[i], 0.0, 1e-5));
  let turned = near(between[0], 1.0, 1e-6);
  near(between[10], 1.0, 1e-6)
    && x
    && y
    && (z || ["SLIDER", "CYLINDRICAL"].contains(&kind))
    && (turned || ["REVOLUTE", "CYLINDRICAL"].contains(&kind))
}

/// The tab and ID of a feature that was added for a mate, and where it is on its part.
struct PartConnector {
  source: String,
  step: String,
  frame: Mat4,
}

#[cfg(test)]
mod tests {
  use super::*;

  /// A frame turned about z, and moved.
  fn turned(degrees: f64, at: [f64; 3]) -> Mat4 {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let x = json!([cos, sin, 0.0]);
    frame(&json!({"origin": at, "x": x, "z": [0.0, 0.0, 1.0]})).unwrap()
  }

  #[test]
  fn reads_the_frame_of_a_connector() {
    let read =
      frame(&json!({"origin": [1.0, 2.0, 3.0], "x": [0.0, 1.0, 0.0], "z": [1.0, 0.0, 0.0]}));
    #[rustfmt::skip]
    let wanted = [
      0.0, 0.0, 1.0, 1.0,
      1.0, 0.0, 0.0, 2.0,
      0.0, 1.0, 0.0, 3.0,
      0.0, 0.0, 0.0, 1.0,
    ];
    assert_eq!(read, Some(wanted));
    assert_eq!(frame(&json!({"origin": [1.0]})), None);
  }

  #[test]
  fn counts_quarter_turns_between_connectors() {
    let base = turned(30.0, [1.0, 2.0, 3.0]);
    let turns = [30.0, 122.0, 208.0, -60.0].map(|degrees| {
      let other = turned(degrees, [4.0, 5.0, 6.0]);
      quarters(&seen_from(&base, &other))
    });
    assert_eq!(turns, [0, 1, 2, 3]);
  }

  #[test]
  fn knows_what_each_mate_leaves_free() {
    let kinds = ["FASTENED", "REVOLUTE", "SLIDER", "CYLINDRICAL"];
    let fit = |between: Mat4| kinds.map(|kind| fits(kind, &between));
    assert_eq!(fit(turned(0.0, [0.0; 3])), [true; 4]);
    assert_eq!(fit(turned(40.0, [0.0; 3])), [false, true, false, true]);
    assert_eq!(
      fit(turned(0.0, [0.0, 0.0, 0.1])),
      [false, false, true, true]
    );
    assert_eq!(fit(turned(0.0, [0.1, 0.0, 0.0])), [false; 4]);
  }
}
