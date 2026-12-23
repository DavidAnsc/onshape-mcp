//! Tools that add mates and mate connectors.

use super::reasons::{assembly_reasons, is_problem};
use super::{Args, Context, ids, text_or};
use crate::api::assemblies::AssemblyManager;
use crate::api::organize::feature_status;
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

pub async fn create_connector(context: &Context, args: &Args) -> Result<String> {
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
