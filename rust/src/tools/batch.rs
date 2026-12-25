//! Tool that changes mates, groups and instances together, and undoes all of it if
//! anything else is affected.

use std::collections::HashSet;

use indexmap::IndexMap;
use serde_json::{Value, json};

use super::edit::{Changes, Edit};
use super::errors::describe_error;
use super::reasons::is_problem;
use super::{Args, Context, ids, texts};
use crate::analysis::compare::{AssemblyDifference, find_differences};
use crate::analysis::connections::{
  connected_instances, feature_name, group_warnings, instances_by_id, lost_connections, overlaps,
  related_features,
};
use crate::analysis::folders::{Kind, Tree};
use crate::analysis::{Names, bullets, unique};
use crate::api::Ids;
use crate::api::assemblies::AssemblyManager;
use crate::api::documents::DocumentManager;
use crate::api::organize::{OrganizeManager, feature_status};
use crate::error::{Error, Result};
use crate::json::{Json, truthy};

const MAX_CHANGES: usize = 40;
const ACTIONS: [&str; 3] = ["delete", "suppress", "unsuppress"];

/// Instance IDs by what happens to them.
type InstanceChanges = IndexMap<&'static str, Vec<String>>;

/// One request that changes the assembly.
#[derive(Clone, Default)]
pub struct Step {
  pub description: String,
  pub instance_ids: Vec<String>, // for a new group
  pub target: String,            // a feature to delete, or the name of a new group
  pub changes: InstanceChanges,  // to instances
}

/// Onshape accepted a request, but the result isn't what was asked for.
pub fn step_failed(problem: impl Into<String>) -> Error {
  Error::other("StepFailed", problem)
}

/// Whether an error leaves it open if Onshape made the change.
pub fn is_unanswered(error: &Error) -> bool {
  error.status().is_none_or(|status| status >= 500)
}

pub fn describe_problems(difference: AssemblyDifference) -> Vec<String> {
  let mut problems = difference.moved;
  let gone = difference.removed.iter();
  problems.extend(gone.map(|name| format!("{name}: part disappeared")));
  let new = difference.added.iter();
  problems.extend(new.map(|name| format!("{name}: part appeared")));
  problems.extend(difference.new_problems);
  problems
}

/// Leave out what some top-level instances place.
pub fn without(mut definition: Value, instance_ids: &HashSet<&String>) -> Value {
  let occurrences = definition
    .pointer_mut("/rootAssembly/occurrences")
    .and_then(Value::as_array_mut);
  if let Some(occurrences) = occurrences {
    occurrences.retain(|occurrence| {
      let first = occurrence.list("path").first();
      let first = first.and_then(Value::as_str).unwrap_or("");
      !instance_ids.iter().any(|id| *id == first)
    });
  }
  definition
}

/// Whether anyone else changed the document since a state.
///
/// `states` has the states our own changes led to. If a request went unanswered, one more
/// change on top may be ours.
pub async fn others_edited(
  documents: &DocumentManager<'_>,
  ids: Ids<'_>,
  start: &str,
  states: &[String],
  unanswered: bool,
) -> Result<bool> {
  let history = documents.get_history(ids.0, ids.1).await?;
  let state = |entry: &Value| entry.text("microversionId").to_string();
  let Some(end) = history.iter().position(|entry| state(entry) == start) else {
    return Ok(true);
  };
  let since: Vec<String> = history[..end].iter().map(state).collect();
  let unknown = since.iter().filter(|state| !states.contains(state));
  let unknown: Vec<&String> = unknown.collect();
  if unanswered && unknown == since.iter().take(1).collect::<Vec<_>>() {
    return Ok(false);
  }
  Ok(!unknown.is_empty())
}

/// Keeps track of a set of changes, so that they can be checked and undone together.
pub struct Batch<'a> {
  pub context: &'a Context,
  pub ids: Ids<'a>,
  pub start: String,          // state before any change
  pub before: (Value, Value), // definition and features at the start
  pub states: Vec<String>,    // state after each change
  pub changes: InstanceChanges,
  pub unanswered: bool, // whether Onshape may have made a change we don't know of
  deleted: HashSet<String>,
}

impl<'a> Batch<'a> {
  pub async fn start(context: &'a Context, ids: Ids<'a>) -> Result<Self> {
    let documents = DocumentManager(&context.client);
    let start = documents.get_current_microversion(ids.0, ids.1).await?;
    let mut batch = Self {
      context,
      ids,
      start,
      before: Default::default(),
      states: Vec::new(),
      changes: InstanceChanges::new(),
      unanswered: false,
      deleted: HashSet::new(),
    };
    batch.before = batch.read(&batch.start).await?;
    batch.before.0.need("rootAssembly")?;
    Ok(batch)
  }

  /// Only knows what the assembly's list in the page shows.
  fn from_page(context: &'a Context, ids: Ids<'a>, tree: &Tree) -> Self {
    let nodes = tree.all().into_iter().map(|(node, _)| node);
    let instances = nodes.filter(|node| node.kind == Kind::Instance && node.members.is_none());
    let instances = instances
      .map(|node| json!({"id": node.id, "name": node.name, "suppressed": node.suppressed}));
    let definition = json!({"rootAssembly": {"instances": instances.collect::<Vec<_>>()}});
    let mates = Tree(
      tree
        .0
        .iter()
        .filter(|node| node.kind == Kind::Mate)
        .cloned()
        .collect(),
    );
    Self {
      context,
      ids,
      start: String::new(),
      before: (definition, mates.feature_list()),
      states: Vec::new(),
      changes: InstanceChanges::new(),
      unanswered: false,
      deleted: HashSet::new(),
    }
  }

  /// Get the definition and features at a state.
  pub async fn read(&self, state: &str) -> Result<(Value, Value)> {
    let params = [
      ("includeMateFeatures", "true".to_string()),
      ("includeNonSolids", "true".into()),
    ];
    let assemblies = AssemblyManager(&self.context.client);
    let (definition, features) = tokio::join!(
      assemblies.get_assembly_definition(self.ids, &params, Some(state)),
      assemblies.get_features(self.ids, Some(state))
    );
    Ok((definition?, features?))
  }

  fn last_state(&self) -> &str {
    self.states.last().map_or("", String::as_str)
  }

  fn changes(&self, action: &str) -> &[String] {
    self.changes.get(action).map_or(&[], Vec::as_slice)
  }

  /// What is wrong at a state, compared to the start and leaving out what was asked for.
  async fn problems_at(&self, state: &str, undone: bool) -> Result<Vec<String>> {
    let (definition, features) = self.read(state).await?;
    let (before, before_features) = &self.before;
    if undone {
      return Ok(describe_problems(find_differences(
        before,
        &definition,
        before_features,
        &features,
        &HashSet::new(),
      )));
    }
    let requested: HashSet<&String> = self.changes.values().flatten().collect();
    let paused = self.holding(self.changes("suppress")).into_keys().collect();
    Ok(describe_problems(find_differences(
      &without(before.clone(), &requested),
      &without(definition, &requested),
      before_features,
      &features,
      &paused,
    )))
  }

  /// What is wrong after the last change.
  pub async fn problems(&self) -> Result<Vec<String>> {
    self.problems_at(self.last_state(), false).await
  }

  /// The names of the features that hold some instances, by ID.
  fn holding(&self, instance_ids: &[String]) -> Names {
    let features = self.before.0.at("rootAssembly").list("features").iter();
    features
      .filter(|feature| overlaps(&connected_instances(feature), instance_ids))
      .map(|feature| (feature.text("id").into(), feature_name(feature)))
      .collect()
  }

  /// The instances that Onshape didn't change as asked.
  async fn not_done(&self) -> Result<Vec<String>> {
    if self.changes.is_empty() {
      return Ok(Vec::new());
    }
    let (definition, _) = self.read(self.last_state()).await?;
    definition.need("rootAssembly")?;
    let now = instances_by_id(&definition);
    let is_suppressed = |id: &str| {
      now
        .get(id)
        .map(|instance| truthy(instance.at("suppressed")))
    };
    let mut left: Vec<&String> = Vec::new();
    let deleted = self.changes("delete").iter();
    left.extend(deleted.filter(|id| now.contains_key(id.as_str())));
    for (action, wanted) in [("suppress", true), ("unsuppress", false)] {
      let changed = self.changes(action).iter();
      left.extend(changed.filter(|id| is_suppressed(id) != Some(wanted)));
    }
    let describe = |id: &String| {
      let name = now
        .get(id.as_str())
        .map_or(id.clone(), |i| i.shown("name", id));
      format!("{name}: the requested change didn't happen")
    };
    Ok(left.into_iter().map(describe).collect())
  }

  async fn run(&mut self, args: &Args) -> Result<String> {
    let steps = self.plan(args)?;
    let notes = self.predict(&steps);
    if truthy(args.at("checkOnly")) {
      let mut lines = vec![format!(
        "Checked {} change(s). Nothing was changed.",
        steps.len()
      )];
      lines.extend(if notes.is_empty() {
        vec!["No conflicts predicted.".into()]
      } else {
        notes
      });
      return Ok(lines.join("\n"));
    }
    let mut current = &steps[0];
    let result = async {
      for step in &steps {
        current = step;
        self.apply(step).await?;
      }
      let mut problems = self.not_done().await?;
      problems.extend(self.problems().await?);
      Ok(problems)
    };
    let result: Result<Vec<String>> = result.await;
    let mut lines;
    match result {
      Err(error) => {
        lines = self.undo().await;
        let problem = describe_error(&error);
        lines.push(format!("\nFailed at: {}: {problem}", current.description));
        lines.extend(notes);
        lines.extend(self.why(current));
      }
      Ok(problems) if !problems.is_empty() => {
        lines = self.undo().await;
        lines.extend(self.explain(&steps, problems).await);
        lines.extend(notes);
      }
      Ok(_) => {
        lines = vec![format!(
          "Applied all {} change(s). No other part moved and no other mate broke.",
          steps.len()
        )];
        lines.extend(steps.iter().map(|step| format!("- {}", step.description)));
        lines.extend(notes);
        lines.push(format!(
          "\nState ID before the changes, for compare_assembly: {}",
          self.start
        ));
      }
    }
    Ok(lines.join("\n"))
  }

  /// Say what will probably go wrong, and what won't be held any more.
  fn predict(&self, steps: &[Step]) -> Vec<String> {
    let definition = &self.before.0;
    let groups: Vec<&Step> = steps
      .iter()
      .filter(|step| !step.instance_ids.is_empty())
      .collect();
    let mut warnings: Vec<String> = groups
      .iter()
      .flat_map(|step| group_warnings(definition, &step.target, &step.instance_ids, &self.deleted))
      .collect();
    for (action, effect) in [
      (
        "delete",
        "will probably break; delete them too or remove the instance from the group",
      ),
      ("suppress", "will stop working until it is unsuppressed"),
    ] {
      let mut holding = self.holding(self.changes(action));
      holding.retain(|id, _| !self.deleted.contains(id));
      if !holding.is_empty() {
        let holding: Vec<String> = holding.into_values().collect();
        warnings.push(format!(
          "To {action}: these hold it and {effect}: {}",
          holding.join(", ")
        ));
      }
    }
    // A feature between two instances doesn't matter any more when one of them goes.
    let gone = self.changes("delete");
    let mut deleted = self.deleted.clone();
    for feature in definition.at("rootAssembly").list("features") {
      let connected = connected_instances(feature);
      if connected.len() <= 2 && overlaps(&connected, gone) {
        deleted.remove(feature.text("id"));
      }
    }
    let groups: Vec<&[String]> = groups.iter().map(|step| &step.instance_ids[..]).collect();
    let loose = lost_connections(definition, &deleted, &groups);
    let mut notes = bullets("Warnings", warnings);
    notes.extend(bullets("Nothing will hold these together any more", loose));
    notes
  }

  /// Turn the arguments into steps, refusing anything that can't work.
  fn plan(&mut self, args: &Args) -> Result<Vec<Step>> {
    let (definition, features) = &self.before;
    let names: Names = features
      .list("features")
      .iter()
      .map(|feature| {
        let id = feature.text("featureId").to_string();
        let name = match feature.text("name") {
          "" => id.clone(),
          name => name.into(),
        };
        (id, name)
      })
      .collect();
    let instances = instances_by_id(definition);
    let mut wrong = Vec::new();
    let mut steps = Vec::new();
    let deleted = unique(&texts(args, "deleteFeatureIds"));
    for id in &deleted {
      let name = names.get(id);
      if name.is_none() {
        wrong.push(format!("no mate, connector or group with ID {id}"));
      }
      steps.push(Step {
        description: format!("delete '{}'", name.map_or("None", String::as_str)),
        target: id.clone(),
        ..Default::default()
      });
    }

    let name_of = |id: &str| instances[id].shown("name", "None");
    let is_suppressed = |id: &str| truthy(instances[id].at("suppressed"));
    let mut changes = InstanceChanges::new();
    let mut seen: HashSet<String> = HashSet::new();
    for action in ACTIONS {
      let ids = unique(&texts(args, &format!("{action}InstanceIds")));
      for id in &ids {
        if !instances.contains_key(id.as_str()) {
          wrong.push(format!("no top-level instance with ID {id}"));
        } else if seen.contains(id) {
          let name = name_of(id);
          wrong.push(format!("{name} is listed for more than one change"));
        } else if action != "delete" && is_suppressed(id) == (action == "suppress") {
          wrong.push(format!("{} is already {action}ed", name_of(id)));
        }
      }
      seen.extend(ids.iter().cloned());
      if !ids.is_empty() {
        changes.insert(action, ids);
      }
    }
    if !changes.is_empty() {
      let actions: Vec<String> = changes
        .iter()
        .map(|(action, ids)| {
          let names: Vec<String> = ids
            .iter()
            .map(|id| {
              let instance = instances.get(id.as_str());
              instance.map_or(id.clone(), |i| i.shown("name", id))
            })
            .collect();
          format!("{action} {}", names.join(", "))
        })
        .collect();
      steps.push(Step {
        description: actions.join("; "),
        changes: changes.clone(),
        ..Default::default()
      });
    }

    let is_changed =
      |action: &str, id: &String| changes.get(action).is_some_and(|c| c.contains(id));
    for group in args.list("createGroups") {
      let name = group.need_text("name")?;
      let members: Vec<String> = group
        .list("instanceIds")
        .iter()
        .filter_map(|id| id.as_str().map(String::from))
        .collect();
      let members = unique(&members);
      for id in &members {
        if !instances.contains_key(id.as_str()) {
          wrong.push(format!("no top-level instance with ID {id}"));
        } else if is_changed("delete", id) || is_changed("suppress", id) {
          wrong.push(format!("{} can't be removed and grouped", name_of(id)));
        } else if is_suppressed(id) && !is_changed("unsuppress", id) {
          wrong.push(format!("{} is suppressed", name_of(id)));
        }
      }
      if members.is_empty() {
        wrong.push(format!("group '{name}' has no instances"));
      }
      steps.push(Step {
        description: format!("create group '{name}'"),
        instance_ids: members,
        target: name.into(),
        ..Default::default()
      });
    }
    if steps.is_empty() {
      wrong.push("give createGroups, deleteFeatureIds or instances to change".into());
    }
    if steps.len() > MAX_CHANGES {
      wrong.push(format!(
        "{} changes is more than the limit of {MAX_CHANGES}",
        steps.len()
      ));
    }
    if !wrong.is_empty() {
      return Err(Error::value(wrong.join("; ")));
    }
    self.changes = changes;
    self.deleted = deleted.into_iter().collect();
    Ok(steps)
  }

  /// Get the state after a change that doesn't return it.
  pub async fn state_now(&mut self) -> Result<String> {
    self.unanswered = true;
    let documents = DocumentManager(&self.context.client);
    let state = documents
      .get_current_microversion(self.ids.0, self.ids.1)
      .await?;
    self.unanswered = false;
    Ok(state)
  }

  async fn send(&mut self, step: &Step) -> Result<Value> {
    let client = &self.context.client;
    let assemblies = AssemblyManager(client);
    let response = if !step.changes.is_empty() {
      let [delete, suppress, unsuppress] =
        ACTIONS.map(|action| step.changes.get(action).map_or(&[][..], Vec::as_slice));
      assemblies
        .modify_instances(self.ids, delete, suppress, unsuppress)
        .await?;
      json!({"sourceMicroversion": self.state_now().await?})
    } else if !step.instance_ids.is_empty() {
      OrganizeManager(client)
        .create_group(self.ids, &step.target, &step.instance_ids)
        .await?
    } else {
      assemblies.delete_feature(self.ids, &step.target).await?
    };
    let state = response.need_text("sourceMicroversion")?;
    self.states.push(state.into());
    Ok(response)
  }

  async fn apply(&mut self, step: &Step) -> Result<()> {
    let response = self
      .send(step)
      .await
      .inspect_err(|error| self.unanswered |= is_unanswered(error));
    // The closure can't borrow what `send` still holds, so the result is looked at here.
    let status = feature_status(&response?, "OK");
    if is_problem(&status) {
      return Err(step_failed(format!("Onshape reports {status}")));
    }
    Ok(())
  }

  /// Put the assembly back as it was, unless someone else edited the document since.
  pub async fn undo(&self) -> Vec<String> {
    if self.states.is_empty() && !self.unanswered {
      return vec!["Nothing was changed.".into()];
    }
    let by_hand = format!(
      "THE ASSEMBLY IS STILL CHANGED. To undo it, restore the entry from before these changes in \
       Onshape's version history (state ID {}).",
      self.start
    );
    let documents = DocumentManager(&self.context.client);
    let restore = async {
      let states = &self.states;
      if others_edited(&documents, self.ids, &self.start, states, self.unanswered).await? {
        return Ok(None);
      }
      documents.restore_element(self.ids, &self.start).await?;
      let state = documents
        .get_current_microversion(self.ids.0, self.ids.1)
        .await?;
      self.problems_at(&state, true).await.map(Some)
    };
    match restore.await {
      Err(error) => {
        let problem = describe_error(&error);
        vec![format!("UNDO FAILED OR UNCONFIRMED: {problem}. {by_hand}")]
      }
      Ok(None) => vec![format!(
        "NOT UNDONE: the document was also edited by someone else. {by_hand}"
      )],
      Ok(Some(left)) if left.is_empty() => {
        vec!["UNDONE: the assembly is back as it was, with every part in its old position.".into()]
      }
      Ok(Some(left)) => {
        let mut lines = vec!["Undone, but the assembly still differs from before:".into()];
        lines.extend(left);
        lines.push(by_hand);
        lines
      }
    }
  }

  /// Find the first step that caused a problem, by halving.
  pub async fn explain(&self, steps: &[Step], problems: Vec<String>) -> Vec<String> {
    let mut lines = bullets("What went wrong", problems);
    let (mut good, mut bad) = (-1, self.states.len() as i64 - 1);
    while bad - good > 1 {
      let middle = (good + bad) / 2;
      match self.problems_at(&self.states[middle as usize], false).await {
        Ok(problems) if problems.is_empty() => good = middle,
        Ok(_) => bad = middle,
        Err(error) => {
          let problem = describe_error(&error);
          lines.push(format!("\nCouldn't find which step caused it: {problem}"));
          return lines;
        }
      }
    }
    let step = &steps[bad as usize];
    lines.push(format!("\nCaused by: {}", step.description));
    lines.extend(self.why(step));
    lines
  }

  /// What else holds the parts of a step.
  pub fn why(&self, step: &Step) -> Vec<String> {
    let definition = &self.before.0;
    let mut held = step.instance_ids.clone();
    held.extend(step.changes.values().flatten().cloned());
    if held.is_empty() {
      let features = definition.at("rootAssembly").list("features").iter();
      let target = features.filter(|feature| feature.text("id") == step.target);
      held = target.flat_map(connected_instances).collect();
    }
    bullets(
      "Onshape gives no reason. These also hold the same parts",
      related_features(definition, &held, &self.deleted),
    )
  }
}

async fn apply_in_browser(context: &Context, args: &Args) -> Result<String> {
  let ids = ids(args)?;
  let mut edit = Edit::open(context, ids, "assembly").await?;
  let check_only = truthy(args.at("checkOnly"));
  if !check_only {
    edit.record().await?;
  }
  let mut batch = Batch::from_page(context, ids, &edit.tree);
  let steps = batch.plan(args)?;
  if check_only {
    let mut lines = vec![format!(
      "Checked {} change(s). Nothing was changed. The changes would be:",
      steps.len()
    )];
    lines.extend(steps.iter().map(|step| format!("- {}", step.description)));
    lines.push(
      "The page doesn't say what each mate holds, so it can't warn about conflicts or about parts \
       that would come loose."
        .into(),
    );
    return Ok(lines.join("\n"));
  }
  let mut current = &steps[0];
  let result = async {
    for step in &steps {
      current = step;
      apply_step(&edit, step).await?;
    }
    let now = edit.export().await?;
    let changed: HashSet<&String> = batch.changes.values().flatten().collect();
    // Mates of suppressed instances stop working, as asked for.
    let paused = !batch.changes("suppress").is_empty();
    let mates = edit.tree.all().into_iter().map(|(node, _)| node.id.clone());
    let paused = if paused {
      mates.collect()
    } else {
      HashSet::new()
    };
    edit.compare(&now, &changed, &paused)
  };
  let result: Result<Changes> = result.await;
  let mut lines;
  match result.map(Changes::all) {
    Err(error) => {
      let problem = describe_error(&edit.job.explain(error));
      lines = edit.undo().await;
      lines.push(format!("\nFailed at: {}: {problem}", current.description));
    }
    Ok(problems) if !problems.is_empty() => {
      lines = edit.undo().await;
      lines.extend(bullets("What went wrong", problems));
    }
    Ok(_) => {
      lines = vec![format!(
        "Applied all {} change(s). No other part moved{}.",
        steps.len(),
        if batch.changes("suppress").is_empty() {
          " and no other mate broke"
        } else {
          ". Mates weren't checked, because those of suppressed parts always show errors"
        }
      )];
      lines.extend(steps.iter().map(|step| format!("- {}", step.description)));
      lines.push(format!(
        "\nState ID before the changes, for compare_assembly: {}",
        edit.model()?.state
      ));
    }
  }
  Ok(lines.join("\n"))
}

async fn apply_step(edit: &Edit<'_>, step: &Step) -> Result<()> {
  for (action, ids) in &step.changes {
    match *action {
      "delete" => edit.job.delete(ids).await?,
      action => edit.job.suppress(ids, action == "suppress").await?,
    };
  }
  if !step.instance_ids.is_empty() {
    let group = edit.job.create_group(&step.target, &step.instance_ids);
    if group.await?.broken {
      return Err(step_failed("Onshape gives the group an error"));
    }
  } else if step.changes.is_empty() {
    let target = [step.target.clone()];
    edit.job.delete(&target).await?;
  }
  Ok(())
}

pub async fn apply(context: &Context, args: &Args) -> Result<String> {
  if !context.client.api_enabled() {
    return apply_in_browser(context, args).await;
  }
  let mut batch = Batch::start(context, ids(args)?).await?;
  batch.run(args).await
}
