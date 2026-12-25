//! Tool that renames features, parts and a tab together, and undoes it if anything changes.

use std::collections::{HashMap, HashSet};
use std::fmt;

use indexmap::{IndexMap, IndexSet};
use serde_json::Value;

use super::errors::{describe_error, is_rate_limited};
use super::reasons::is_problem;
use super::{Args, Context, ids};
use crate::analysis::explain::{body_ids, limits};
use crate::analysis::outline::feature_names;
use crate::analysis::{Names, bullets, count};
use crate::api::Ids;
use crate::api::documents::DocumentManager;
use crate::api::history::HistoryManager;
use crate::api::organize::{ElementType, OrganizeManager, find_feature};
use crate::browser::Named;
use crate::error::{Error, Result};
use crate::json::{Json, truthy};

const MAX_RENAMES: usize = 40;
const TOLERANCE: f64 = 1e-7;
const VOLUME_TOLERANCE: f64 = 1e-6;

/// "feature", "part" or "tab", and an ID.
type Key = (&'static str, String);

#[derive(Clone)]
struct Rename {
  key: Key,
  old: String,
  new: String,
}

impl fmt::Display for Rename {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    write!(f, "{} '{}' -> '{}'", self.key.0, self.old, self.new)
  }
}

/// The features that have a problem, with their status, by ID.
pub fn broken_features(feature_list: &Value) -> Names {
  let states = feature_list.at("featureStates").as_object();
  let states = states.into_iter().flatten();
  states
    .map(|(id, state)| (id.clone(), state.shown("featureStatus", "OK")))
    .filter(|(_, status)| is_problem(status))
    .collect()
}

/// Describe the features that have a problem they didn't have before.
pub fn newly_broken(
  before: &Names,
  after: &Names,
  name: impl Fn(&str) -> Option<String>,
) -> Vec<String> {
  let new = after
    .iter()
    .filter(|(id, status)| before.get(*id) != Some(status));
  new
    .map(|(id, status)| {
      let name = name(id).unwrap_or(id.clone());
      format!("{name}: now has the state {status}")
    })
    .collect()
}

/// Describe the parts that differ between two measurements.
pub fn changed_parts(before: &Value, after: &Value, names: &Names) -> Vec<String> {
  let (old, new) = (before.at("bodies"), after.at("bodies"));
  let mut lines = Vec::new();
  for id in body_ids(old, new) {
    let name = names.get(id).map_or(id, String::as_str);
    let (a, b) = match (old.get(id), new.get(id)) {
      (Some(a), Some(b)) => (a, b),
      (None, _) => {
        lines.push(format!("{name}: part appeared"));
        continue;
      }
      _ => {
        lines.push(format!("{name}: part disappeared"));
        continue;
      }
    };
    let volume = |body: &Value| body.at("volume").as_f64().unwrap_or(0.0);
    let (first, second) = (volume(a), volume(b));
    let moved = limits(a).zip(limits(b)).is_some_and(|(a, b)| {
      let mut pairs = a.iter().zip(b);
      pairs.any(|(x, y)| (x - y).abs() > TOLERANCE)
    });
    if a.at("faces") != b.at("faces")
      || (first - second).abs() > VOLUME_TOLERANCE * first.max(second)
      || moved
    {
      lines.push(format!("{name}: shape or position changed"));
    }
  }
  lines
}

struct Renamer<'a> {
  context: &'a Context,
  ids: Ids<'a>,
}

type KnownNames = IndexMap<Key, String>;

pub async fn rename(context: &Context, args: &Args) -> Result<String> {
  let ids = ids(args)?;
  Renamer { context, ids }.run(args).await
}

/// A title with a list under it, without the blank line `bullets` starts with.
fn listed(title: &str, renames: &[Rename]) -> Vec<String> {
  let mut lines = bullets(title, renames);
  lines.remove(0);
  lines
}

impl Renamer<'_> {
  fn in_browser(&self) -> bool {
    !self.context.client.api_enabled()
  }

  /// Read the features, and all names.
  async fn read(&self) -> Result<(Value, KnownNames)> {
    let (feature_list, parts, tab) = if self.in_browser() {
      let job = self.context.browser.open_tree(self.ids).await?;
      let read = async {
        let tree = job.read_element_tree(self.ids, "partstudio").await?;
        let names = job.part_names().await?;
        Ok((tree.feature_list(), names, Some(job.tab_name().await?)))
      };
      let read: Result<_> = read.await;
      read.map_err(|error| job.explain(error))?
    } else {
      self.read_from_api().await?
    };
    let features = feature_names(&feature_list).into_iter();
    let mut names: KnownNames = features.map(|(id, name)| (("feature", id), name)).collect();
    names.extend(parts.into_iter().map(|(id, name)| (("part", id), name)));
    names.extend(tab.map(|name| (("tab", self.ids.2.to_string()), name)));
    Ok((feature_list, names))
  }

  async fn read_from_api(&self) -> Result<(Value, Names, Option<String>)> {
    let client = &self.context.client;
    let (organize, history) = (OrganizeManager(client), HistoryManager(client));
    let documents = DocumentManager(client);
    let (feature_list, parts, tabs) = tokio::join!(
      organize.get_features(self.ids, ElementType::PartStudio),
      history.get_part_names(self.ids),
      documents.get_elements(self.ids.0, self.ids.1, "")
    );
    let (feature_list, parts, tabs) = (feature_list?, parts?, tabs?);
    let own = tabs.into_iter().find(|tab| tab.id == self.ids.2);
    Ok((feature_list, parts, own.map(|tab| tab.name)))
  }

  async fn measure(&self) -> Result<Value> {
    if self.in_browser() {
      let browser = &self.context.browser;
      return browser.measure(self.ids, &[], false, false).await;
    }
    let history = HistoryManager(&self.context.client);
    history.measure(self.ids, &[], -1).await
  }

  async fn run(&self, args: &Args) -> Result<String> {
    let (mut feature_list, names) = self.read().await?;
    let renames = self.plan(args, &feature_list, &names)?;
    let notes = bullets("Warnings", duplicates(&renames, &names));
    if truthy(args.at("checkOnly")) {
      let title = format!("Would rename {}. Nothing was changed", renames.len());
      let mut lines = listed(&title, &renames);
      lines.extend(notes);
      return Ok(lines.join("\n"));
    }
    let before = self.measure().await?;
    for (done, rename) in renames.iter().enumerate() {
      let result = self.apply(rename, &rename.new, &mut feature_list).await;
      let Err(error) = result else {
        continue;
      };
      let failure = format!("Failed at {rename}: {}", describe_error(&error));
      if is_rate_limited(&error) {
        // Undoing needs requests too.
        let mut lines = vec![format!("STOPPED, NOT UNDONE. {failure}")];
        lines.extend(bullets("Renamed", &renames[..done]));
        lines.extend(bullets("Not renamed", &renames[done..]));
        return Ok(lines.join("\n"));
      }
      let mut lines = self.undo(&renames).await;
      lines.push(format!("\n{failure}"));
      return Ok(lines.join("\n"));
    }
    let title = match self
      .problems(&renames, &before, &feature_list, &names)
      .await
    {
      Err(error) => format!(
        "Renamed {}, but COULDN'T CHECK the result ({})",
        renames.len(),
        describe_error(&error)
      ),
      Ok(problems) if !problems.is_empty() => {
        let mut lines = self.undo(&renames).await;
        lines.extend(bullets("What went wrong", problems));
        return Ok(lines.join("\n"));
      }
      Ok(_) => format!(
        "Renamed {}. No part changed and no feature broke",
        renames.len()
      ),
    };
    let mut lines = listed(&title, &renames);
    lines.extend(notes);
    Ok(lines.join("\n"))
  }

  /// List the renames that change something, refusing anything that can't work.
  fn plan(&self, args: &Args, feature_list: &Value, names: &KnownNames) -> Result<Vec<Rename>> {
    let mut wanted: Vec<(Key, &str)> = Vec::new();
    for (list, kind, id) in [
      ("features", "feature", "featureId"),
      ("parts", "part", "partId"),
    ] {
      for item in args.list(list) {
        let key = (kind, item.need_text(id)?.to_string());
        wanted.push((key, item.need_text("name")?));
      }
    }
    let tab_name = args.text("tabName");
    if !tab_name.is_empty() {
      wanted.push((("tab", self.ids.2.into()), tab_name));
    }
    let variables: HashSet<&str> = feature_list
      .list("features")
      .iter()
      .filter(|feature| feature.at("featureType") == "assignVariable")
      .map(|feature| feature.text("featureId"))
      .collect();
    let repeated = count(wanted.iter().map(|(key, _)| key)).into_iter();
    let mut wrong: Vec<String> = repeated
      .filter(|(_, count)| *count > 1)
      .map(|((kind, id), count)| format!("{kind} {id} is listed {count} times"))
      .collect();
    for (key, new) in &wanted {
      let (kind, id) = key;
      match names.get(key) {
        None => wrong.push(format!("no {kind} with ID {id}")),
        Some(name) if *kind == "feature" && variables.contains(id.as_str()) => {
          wrong.push(format!(
            "'{name}' is a variable, whose name Onshape generates"
          ));
        }
        Some(_) => {}
      }
      if new.trim().is_empty() {
        wrong.push(format!("the new name for {kind} {id} is blank"));
      }
    }
    if wanted.len() > MAX_RENAMES {
      wrong.push(format!(
        "{} renames is more than the limit of {MAX_RENAMES}",
        wanted.len()
      ));
    }
    if !wrong.is_empty() {
      return Err(Error::value(wrong.join("; ")));
    }
    let renames = wanted.into_iter().map(|(key, new)| Rename {
      old: names[&key].clone(),
      new: new.trim().into(),
      key,
    });
    let renames: Vec<Rename> = renames.filter(|rename| rename.old != rename.new).collect();
    if renames.is_empty() {
      return Err(Error::value(
        "there is nothing to rename: give features, parts or tabName",
      ));
    }
    Ok(renames)
  }

  async fn apply(&self, rename: &Rename, name: &str, feature_list: &mut Value) -> Result<()> {
    let organize = OrganizeManager(&self.context.client);
    let (kind, id) = &rename.key;
    if self.in_browser() {
      let item = match *kind {
        "feature" => Named::Row(id),
        "part" => Named::Part(id),
        _ => Named::Tab,
      };
      let browser = &self.context.browser;
      return browser.rename(self.ids, "partstudio", item, name).await;
    }
    if *kind == "feature" {
      let feature = find_feature(feature_list, id)?;
      feature["name"] = name.into();
      let feature = feature.clone();
      let element_type = ElementType::PartStudio;
      let update = organize.update_feature(self.ids, element_type, &feature, feature_list);
      return update.await.map(drop);
    }
    let part_id = (*kind == "part").then_some(id.as_str());
    organize.rename_element(self.ids, name, part_id).await
  }

  /// What is wrong after renaming, compared to before.
  async fn problems(
    &self,
    renames: &[Rename],
    before: &Value,
    feature_list: &Value,
    old_names: &KnownNames,
  ) -> Result<Vec<String>> {
    let (after, read) = tokio::join!(self.measure(), self.read());
    let (after, (new_list, names)) = (after?, read?);
    let failed = renames
      .iter()
      .filter(|rename| names.get(&rename.key) != Some(&rename.new));
    let mut problems: Vec<String> = failed
      .map(|rename| format!("{rename} didn't take effect"))
      .collect();
    let parts = old_names.iter().filter(|((kind, _), _)| *kind == "part");
    let parts: Names = parts
      .map(|((_, id), name)| (id.clone(), name.clone()))
      .collect();
    problems.extend(changed_parts(before, &after, &parts));
    problems.extend(newly_broken(
      &broken_features(feature_list),
      &broken_features(&new_list),
      |id| names.get(&("feature", id.into())).cloned(),
    ));
    Ok(problems)
  }

  /// Give everything that has a new name its old one back.
  async fn undo(&self, renames: &[Rename]) -> Vec<String> {
    let mut failed: HashMap<&Key, String> = HashMap::new();
    let undone = async {
      let (mut feature_list, names) = self.read().await?;
      for rename in renames.iter().rev() {
        if names.get(&rename.key) != Some(&rename.new) {
          continue;
        }
        if let Err(error) = self.apply(rename, &rename.old, &mut feature_list).await {
          failed.insert(&rename.key, describe_error(&error));
          if is_rate_limited(&error) {
            break;
          }
        }
      }
      Ok(self.read().await?.1)
    };
    let undone: Result<KnownNames> = undone.await;
    let names = match undone {
      Ok(names) => names,
      Err(error) => {
        let problem = describe_error(&error);
        let title = format!("UNDO UNCONFIRMED ({problem}). Check these names in Onshape");
        return listed(&title, renames);
      }
    };
    let left = renames
      .iter()
      .filter(|rename| names.get(&rename.key) == Some(&rename.new));
    let left: Vec<String> = left
      .map(|rename| match failed.get(&rename.key) {
        Some(problem) => format!("{rename}: {problem}"),
        None => rename.to_string(),
      })
      .collect();
    if left.is_empty() {
      return vec!["UNDONE: the old names are back.".into()];
    }
    let mut lines = bullets("UNDO INCOMPLETE. Still renamed", left);
    lines.remove(0);
    lines
  }
}

/// Warn about names that several things of the same kind will have.
fn duplicates(renames: &[Rename], names: &KnownNames) -> Vec<String> {
  let mut names = names.clone();
  names.extend(renames.iter().map(|r| (r.key.clone(), r.new.clone())));
  let counts = count(names.iter().map(|((kind, _), name)| (*kind, name.as_str())));
  let new: IndexSet<(&str, &str)> = renames
    .iter()
    .map(|rename| (rename.key.0, rename.new.as_str()))
    .collect();
  let clashes = new.into_iter().filter(|key| counts[key] > 1);
  clashes
    .map(|key| format!("{} {}s will be named '{}'", counts[&key], key.0, key.1))
    .collect()
}
