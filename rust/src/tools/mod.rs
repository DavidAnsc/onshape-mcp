//! The tools themselves. Each function takes the arguments of one tool, already checked
//! against its schema, and reports failures as text like the Python version does.

mod assembly;
mod batch;
mod compare;
mod delete;
mod document;
mod edit;
pub mod errors;
mod explain;
mod export;
mod feature;
mod folders;
mod hardware;
mod highlight;
mod hole_fit;
mod inspection;
mod interference;
mod mass;
mod mate;
mod model;
mod organize;
mod parts;
mod partstudio;
mod place;
mod reasons;
mod rename;
mod section;
mod sketch;
mod step;
mod variable;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rmcp::model::ContentBlock;
use serde_json::{Map, Value};
use tokio::sync::Semaphore;

use self::errors::{describe_error, describe_plainly, is_quota_exhausted, shorten};
use self::model::Model;
use crate::api::Ids;
use crate::api::client::OnshapeClient;
use crate::browser::{Browser, ExportedFile};
use crate::error::{Error, Result};
use crate::json::Json;

pub type Args = Map<String, Value>;
pub type Content = Vec<ContentBlock>;

/// How long to wait before each new look at an export that isn't finished.
pub const EXPORT_WAITS: [Duration; 6] = [
  Duration::from_secs(1),
  Duration::from_secs(2),
  Duration::from_secs(4),
  Duration::from_secs(8),
  Duration::from_secs(15),
  Duration::from_secs(30),
];

pub struct Context {
  pub client: OnshapeClient,
  /// Lets one job at a time draw or intersect geometry, which needs a lot of memory.
  pub heavy: Semaphore,
  pub export_waits: Vec<Duration>,
  /// Runs tools that use the Onshape page.
  pub browser: Arc<Browser>,
  /// Files that the browser exported and that weren't saved yet, by ID.
  pub exports: Mutex<VecDeque<(String, ExportedFile)>>,
  /// What the browser exported to work on, oldest first.
  pub models: Mutex<VecDeque<Model>>,
}

impl Context {
  /// Run something slow off the event loop.
  pub async fn heavy<T: Send + 'static>(
    &self,
    job: impl FnOnce() -> T + Send + 'static,
  ) -> Result<T> {
    let _permit = self.heavy.acquire().await.expect("never closed");
    let result = tokio::task::spawn_blocking(job).await;
    result.map_err(|error| Error::other("RuntimeError", error.to_string()))
  }
}

/// The document, workspace and element that most tools work on.
pub fn ids(args: &Args) -> Result<Ids<'_>> {
  Ok((
    args.need_text("documentId")?,
    args.need_text("workspaceId")?,
    args.need_text("elementId")?,
  ))
}

/// Text that may be left out.
pub fn text_or<'a>(args: &'a Args, key: &str, default: &'a str) -> &'a str {
  args.at(key).as_str().unwrap_or(default)
}

/// A list of texts, or none if it is left out.
pub fn texts(args: &Args, key: &str) -> Vec<String> {
  let items = args.list(key).iter();
  items.filter_map(Value::as_str).map(String::from).collect()
}

/// Turn a result into text, with `hint` after the status if Onshape refused a request.
fn report(result: Result<String>, doing: &str, hint: &str) -> Content {
  let text = result.unwrap_or_else(|error| match error.status() {
    _ if is_quota_exhausted(&error) => format!("Error {doing}: {}", describe_error(&error)),
    Some(status) => format!("Error {doing}: API returned {status}{hint}"),
    None => format!("Error {doing}: {error}"),
  });
  vec![ContentBlock::text(text)]
}

/// Like `report`, with what Onshape said about a refused request.
fn report_details(result: Result<String>, doing: &str) -> Content {
  let hint = match &result {
    Err(Error::Http { body, .. }) => format!(". Details: {}", shorten(body, 500)),
    _ => String::new(),
  };
  report(result, doing, &hint)
}

/// Report inputs that make no sense differently from other errors.
fn invalid_input(result: Result<String>) -> Result<String> {
  match result {
    Err(error) if error.is_value() => Ok(format!("Invalid input: {error}")),
    result => result,
  }
}

/// Turn a result into text, with the tool's name and a description of what went wrong.
fn report_named(name: &str, result: Result<String>) -> Content {
  let text = result.unwrap_or_else(|error| format!("Error in {name}: {}", describe_error(&error)));
  vec![ContentBlock::text(text)]
}

/// The same for tools that change nothing unless everything works.
fn report_unchanged(name: &str, result: Result<String>) -> Content {
  let text = result.unwrap_or_else(|error| {
    let problem = describe_error(&error);
    format!("Error in {name}, nothing was changed: {problem}")
  });
  vec![ContentBlock::text(text)]
}

pub fn has_browser_route(name: &str, arguments: &Args) -> bool {
  match name {
    "get_folders"
    | "search_documents"
    | "get_document"
    | "get_document_summary"
    | "find_part_studios"
    | "get_variables"
    | "get_features"
    | "get_assembly_features"
    | "get_assembly_outline"
    | "get_feature_outline"
    | "get_parts"
    | "get_body_details"
    | "get_bounding_box"
    | "get_part_outline"
    | "explain_feature"
    | "export_part_studio"
    | "export_assembly"
    | "get_assembly"
    | "get_assembly_positions"
    | "check_assembly_interference"
    | "check_hole_fit"
    | "compare_assembly"
    | "inspect_assembly_occurrence"
    | "capture_occurrence_view"
    | "measure_occurrence_faces"
    | "capture_part_studio_screenshot"
    | "capture_assembly_screenshot"
    | "capture_highlighted_screenshot"
    | "create_sketch_rectangle"
    | "create_sketch_circle"
    | "create_sketch_line"
    | "create_sketch_arc"
    | "create_extrude"
    | "create_thicken"
    | "create_revolve"
    | "create_fillet"
    | "create_chamfer"
    | "create_linear_pattern"
    | "create_circular_pattern"
    | "create_boolean"
    | "create_document"
    | "create_part_studio"
    | "create_assembly"
    | "create_variable_studio"
    | "set_variable"
    | "create_version"
    | "rename_item"
    | "rename_features"
    | "apply_renames"
    | "delete_feature"
    | "delete_features"
    | "create_group"
    | "update_group"
    | "apply_assembly_changes"
    | "apply_folders"
    | "add_assembly_instance"
    | "transform_instance"
    | "set_instance_position"
    | "align_instance_to_face"
    | "create_mate_connector"
    | "create_fastened_mate"
    | "create_revolute_mate"
    | "create_slider_mate"
    | "create_cylindrical_mate"
    | "insert_hardware"
    | "get_elements" => true,
    "edit_feature" => arguments.text("elementType") != "ASSEMBLY",
    // The page doesn't say where the section of a named view is.
    "capture_section_screenshot" => arguments.text("namedView").is_empty(),
    "download_export" => arguments
      .text("translationId")
      .starts_with(export::BROWSER_ID),
    // The page doesn't show when a document was created.
    "list_documents" => arguments.text("sortBy") != "createdAt",
    _ => false,
  }
}

/// An error is for what the Python version doesn't catch itself.
pub async fn call(context: &Context, name: &str, args: &Args) -> Result<Content> {
  const CHECK_IDS: &str = ". Check that the document/workspace/element IDs are valid.";
  const CHECK_DOCUMENT: &str = ". Check that the document ID is valid.";
  const CHECK_WORKSPACE: &str = ". Check that the document/workspace IDs are valid.";
  let c = context;
  Ok(match name {
    "inspect_assembly_occurrence" => report_named(name, inspection::inspect(c, args).await),
    "capture_occurrence_view" => inspection::capture(c, args)
      .await
      .unwrap_or_else(|error| report_named(name, Err(error))),
    "measure_occurrence_faces" => report_named(name, inspection::measure(c, args).await),
    "list_documents" => report(
      document::list(c, args).await,
      "listing documents",
      ". Please check your API credentials.",
    ),
    "search_documents" => report(document::search(c, args).await, "searching documents", "."),
    "get_document" => report(
      document::get(c, args).await,
      "getting document",
      CHECK_DOCUMENT,
    ),
    "get_document_summary" => report(
      document::summarize(c, args).await,
      "getting document summary",
      CHECK_DOCUMENT,
    ),
    "find_part_studios" => report(
      document::find_part_studios(c, args).await,
      "finding part studios",
      CHECK_WORKSPACE,
    ),
    "get_elements" => report(
      document::get_elements(c, args).await,
      "getting elements",
      CHECK_WORKSPACE,
    ),
    "create_document" => report(
      document::create(c, args).await,
      "creating document",
      ". Check your API credentials and permissions.",
    ),

    "create_variable_studio" => report(
      variable::create_studio(c, args).await,
      "creating variable studio",
      ".",
    ),
    "get_variables" => report(variable::get(c, args).await, "getting variables", CHECK_IDS),
    "set_variable" => report(
      variable::set(c, args).await,
      "setting variable",
      ". Check the variable expression format (e.g., '0.75 in').",
    ),

    "edit_feature" if !c.client.api_enabled() => report_named(name, step::edit(c, args).await),
    "create_sketch_rectangle"
    | "create_sketch_circle"
    | "create_sketch_line"
    | "create_sketch_arc"
    | "create_extrude"
    | "create_thicken"
    | "create_revolve"
    | "create_fillet"
    | "create_chamfer"
    | "create_linear_pattern"
    | "create_circular_pattern"
    | "create_boolean"
      if !c.client.api_enabled() =>
    {
      report_named(name, step::create(c, name, args).await)
    }
    "create_sketch_rectangle"
    | "create_sketch_circle"
    | "create_sketch_line"
    | "create_sketch_arc" => sketch::create(c, name, args).await,
    "create_extrude" => feature::extrude(c, args).await,
    "create_thicken" => feature::thicken(c, args).await,
    "create_fillet" => report(feature::fillet(c, args).await, "creating fillet", "."),
    "create_chamfer" => report(feature::chamfer(c, args).await, "creating chamfer", "."),
    "create_revolve" => report(feature::revolve(c, args).await, "creating revolve", "."),
    "create_linear_pattern" => report(
      feature::linear_pattern(c, args).await,
      "creating pattern",
      ".",
    ),
    "create_circular_pattern" => report(
      feature::circular_pattern(c, args).await,
      "creating pattern",
      ".",
    ),
    "create_boolean" => report(feature::boolean(c, args).await, "creating boolean", "."),
    "delete_feature" => report(feature::delete(c, args).await, "deleting feature", ""),

    "create_part_studio" => report(
      partstudio::create(c, args).await,
      "creating Part Studio",
      ". Check the document/workspace IDs.",
    ),
    "get_features" => report(
      partstudio::get_features(c, args).await,
      "getting features",
      CHECK_IDS,
    ),
    "get_parts" => report(
      partstudio::get_parts(c, args).await,
      "getting parts",
      CHECK_IDS,
    ),
    "get_body_details" => report(
      partstudio::get_body_details(c, args).await,
      "getting body details",
      ".",
    ),
    "eval_featurescript" => report(
      partstudio::evaluate(c, args).await,
      "evaluating FeatureScript",
      ".",
    ),
    "get_bounding_box" => report(
      partstudio::get_bounding_box(c, args).await,
      "getting bounding box",
      ".",
    ),

    "create_assembly" => report(assembly::create(c, args).await, "creating assembly", "."),
    "get_assembly" => report(assembly::get(c, args).await, "getting assembly", CHECK_IDS),
    "add_assembly_instance" => report(
      assembly::add_instance(c, args).await,
      "adding instance",
      ".",
    ),
    "transform_instance" => report(
      assembly::transform(c, args).await,
      "transforming instance",
      ".",
    ),
    "get_assembly_positions" => report(
      assembly::get_positions(c, args).await,
      "getting positions",
      ".",
    ),
    "set_instance_position" => report(
      assembly::set_position(c, args).await,
      "setting position",
      ".",
    ),
    "align_instance_to_face" => {
      let result = assembly::align(c, args).await;
      report(invalid_input(result), "aligning instance", ".")
    }
    "get_assembly_features" => report(
      assembly::get_features(c, args).await,
      "getting assembly features",
      ".",
    ),
    "get_face_coordinate_system" => report(
      assembly::get_face_coordinate_system(c, args).await,
      "querying face CS",
      ".",
    ),
    "check_assembly_interference" => interference::check(c, args).await,

    "create_fastened_mate" => {
      report_details(mate::create(c, args, "FASTENED").await, "creating mate")
    }
    "create_revolute_mate" => report(
      mate::create(c, args, "REVOLUTE").await,
      "creating mate",
      ".",
    ),
    "create_slider_mate" => report(mate::create(c, args, "SLIDER").await, "creating mate", "."),
    "create_cylindrical_mate" => report(
      mate::create(c, args, "CYLINDRICAL").await,
      "creating mate",
      ".",
    ),
    "create_mate_connector" => {
      let result = mate::create_connector(c, args).await;
      report_details(invalid_input(result), "creating mate connector")
    }

    "export_part_studio" => report(
      export::start(c, args, "partstudios").await,
      "exporting",
      ".",
    ),
    "export_assembly" => report(export::start(c, args, "assemblies").await, "exporting", "."),
    "download_export" => report_named(name, export::download(c, args).await),
    "capture_part_studio_screenshot" => section::capture_plain(c, args, "partstudios").await,
    "capture_assembly_screenshot" => section::capture_plain(c, args, "assemblies").await,
    "capture_section_screenshot" => section::capture(c, args).await,
    "capture_highlighted_screenshot" => highlight::capture(c, name, args).await,

    "get_feature_outline"
    | "get_assembly_outline"
    | "rename_item"
    | "rename_features"
    | "edit_feature"
    | "create_group"
    | "update_group" => {
      let result = organize::run(c, name, args).await;
      let text = result.unwrap_or_else(|error| {
        let problem = describe_plainly(&error);
        format!("Error in {name}: {problem}")
      });
      vec![ContentBlock::text(text)]
    }
    "create_version" => report_named(name, compare::create_version(c, args).await),
    "compare_assembly" => report_named(name, compare::compare(c, args).await),
    "explain_feature" => explain::explain(c, name, args).await,
    "get_part_outline" => report_named(name, parts::outline(c, args).await),
    "get_mass_properties" => report_named(name, mass::measure(c, args).await),
    "check_hole_fit" => report_named(name, hole_fit::check(c, args).await),
    "apply_assembly_changes" => report_unchanged(name, batch::apply(c, args).await),
    "apply_renames" => report_unchanged(name, rename::rename(c, args).await),
    "delete_features" => report_unchanged(name, delete::delete(c, args).await),
    "get_folders" => report_named(name, folders::list(c, args).await),
    "apply_folders" => report_unchanged(name, folders::apply(c, args).await),
    "insert_hardware" => report_unchanged(name, hardware::insert(c, args).await),
    _ => return Err(Error::value(format!("Unknown tool: {name}"))),
  })
}
