//! Tool that outlines the parts of a Part Studio.

use indexmap::IndexMap;
use serde_json::Value;

use super::errors::describe_error;
use super::organize::feature_ids;
use super::{Args, Context, ids};
use crate::analysis::part_outline::{Uses, find_uses, format_part_outline};
use crate::api::assemblies::AssemblyManager;
use crate::api::documents::DocumentManager;
use crate::api::history::HistoryManager;
use crate::api::organize::{ElementType, OrganizeManager};
use crate::api::{Ids, gather};
use crate::error::Result;
use crate::json::truthy;

async fn outline_in_browser(context: &Context, args: &Args) -> Result<String> {
  let ids = ids(args)?;
  let feature_list = read_features(context, ids).await?;
  let names = context.browser.part_names(ids).await?;
  let feature_ids = feature_ids(&feature_list)?;
  let measured = context
    .browser
    .measure(ids, &feature_ids, false, false)
    .await?;
  let mut outline = format_part_outline(&measured, &names, &feature_list, None);
  if args.get("includeAssemblies").is_none_or(truthy) {
    outline.push_str("\n\nAPI access adds which assemblies use each part.");
  }
  Ok(outline)
}

/// The Part Studio's features as the page lists them.
pub async fn read_features(context: &Context, ids: Ids<'_>) -> Result<Value> {
  let job = context.browser.open_tree(ids).await?;
  let tree = job.read_element_tree(ids, "partstudio").await;
  Ok(tree.map_err(|error| job.explain(error))?.feature_list())
}

pub async fn outline(context: &Context, args: &Args) -> Result<String> {
  if !context.client.api_enabled() {
    return outline_in_browser(context, args).await;
  }
  let ids = ids(args)?;
  let feature_list = OrganizeManager(&context.client)
    .get_features(ids, ElementType::PartStudio)
    .await?;
  let feature_ids = feature_ids(&feature_list)?;
  let history = HistoryManager(&context.client);
  let (measured, names) = tokio::join!(
    history.measure(ids, &feature_ids, -1),
    history.get_part_names(ids)
  );
  let (measured, names) = (measured?, names?);
  let (mut uses, mut notes) = (None, Vec::new());
  if args.get("includeAssemblies").is_none_or(truthy) {
    match read_uses(context, ids).await {
      Ok((found, problems)) => (uses, notes) = (Some(found), problems),
      Err(error) => notes.push(format!(
        "Couldn't list the document's assemblies: {}",
        describe_error(&error)
      )),
    }
  }
  notes.insert(
    0,
    format_part_outline(&measured, &names, &feature_list, uses.as_ref()),
  );
  Ok(notes.join("\n"))
}

/// Read every assembly in the workspace. Also says which couldn't be read.
async fn read_uses(
  context: &Context,
  (did, wid, eid): Ids<'_>,
) -> Result<(IndexMap<String, Uses>, Vec<String>)> {
  let documents = DocumentManager(&context.client);
  let tabs = documents.get_elements(did, wid, "ASSEMBLY").await?;
  let assemblies = AssemblyManager(&context.client);
  let params = [("includeMateFeatures", "true".to_string())];
  let read = |tab: &str| {
    let (tab, assemblies, params) = (tab.to_string(), &assemblies, &params);
    async move {
      let definition = assemblies
        .get_assembly_definition((did, wid, &tab), params, None)
        .await?;
      Ok(find_uses(&definition, did, eid))
    }
  };
  let results: Vec<Result<Uses>> = gather(tabs.iter().map(|tab| read(&tab.id)).collect()).await;
  let (mut uses, mut notes) = (IndexMap::new(), Vec::new());
  for (tab, result) in tabs.iter().zip(results) {
    match result {
      Ok(found) => {
        let name = if uses.contains_key(&tab.name) {
          format!("{} ({})", tab.name, tab.id)
        } else {
          tab.name.clone()
        };
        uses.insert(name, found);
      }
      Err(error) => notes.push(format!(
        "\nCouldn't read assembly '{}': {}",
        tab.name,
        describe_error(&error)
      )),
    }
  }
  Ok((uses, notes))
}
