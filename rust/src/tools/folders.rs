//! Tools that list and change the folders of a tab, and undo it if anything else is affected.

use std::time::Duration;

use serde_json::Value;
use tokio::time::sleep;

use super::batch::{Batch, others_edited};
use super::edit::Edit;
use super::errors::describe_error;
use super::rename::changed_parts;
use super::{Args, Context, ids, texts};
use crate::analysis::folders::{Node, Request, Step, Tree, Update};
use crate::analysis::{Names, bullets};
use crate::api::Ids;
use crate::api::documents::DocumentManager;
use crate::api::history::HistoryManager;
use crate::browser::Job;
use crate::error::{Error, Result};
use crate::json::{Json, truthy};

const MAX_FOLDERS: usize = 20;
/// How often to look if Onshape saved the last change, once a second.
const SAVE_CHECKS: usize = 10;

/// Open the tab, and make sure that it is what the request says.
async fn open<'a>(context: &'a Context, args: &Args, edit: bool) -> Result<(Job<'a>, Tree)> {
  let target = ids(args)?;
  let job = if edit {
    context.browser.open(target).await?
  } else {
    context.browser.open_tree(target).await?
  };
  let read = async {
    let assembly = job.is_assembly().await?;
    if assembly != (args.text("elementType") == "ASSEMBLY") {
      let found = if assembly { "ASSEMBLY" } else { "PARTSTUDIO" };
      return Err(Error::value(format!("this tab's elementType is {found}")));
    }
    job.read().await
  };
  let tree = read.await.map_err(|error| job.explain(error))?;
  Ok((job, tree))
}

fn show(node: &Node, depth: usize) -> Vec<String> {
  let indent = "  ".repeat(depth);
  let Some(members) = &node.members else {
    return vec![format!("{indent}- {} [{}]", node.name, node.id)];
  };
  let state = if node.suppressed { ", suppressed" } else { "" };
  let count = members.len();
  let mut lines = vec![format!(
    "{indent}- Folder '{}' [{}] ({count} {}{state})",
    node.name,
    node.id,
    node.kind.plural()
  )];
  lines.extend(members.iter().flat_map(|member| show(member, depth + 1)));
  lines
}

pub async fn list(context: &Context, args: &Args) -> Result<String> {
  let (job, tree) = open(context, args, false).await?;
  let folders: Vec<&Node> = tree.0.iter().filter(|n| n.members.is_some()).collect();
  let loose = tree.0.len() - folders.len();
  let mut lines = vec![match folders.len() {
    0 => "This tab has no folders.".into(),
    _ => format!("Folders: {}", tree.folders().len()),
  }];
  lines.extend(folders.iter().flat_map(|folder| show(folder, 0)));
  lines.push(format!("\nNot in a folder: {loose}"));
  lines.push(job.memory());
  Ok(lines.join("\n"))
}

/// Read the request, refusing what can't be right in any tab.
fn read_request(args: &Args) -> Result<Request> {
  let mut wrong = Vec::new();
  let mut name = |text: &str| {
    if text.trim().is_empty() {
      wrong.push("a folder's name is blank".to_string());
    }
    text.trim().to_string()
  };
  let mut request = Request {
    unpack: texts(args, "unpack"),
    ..Default::default()
  };
  let mut empty = Vec::new();
  for folder in args.list("create") {
    let name = name(folder.need_text("name")?);
    let ids = items(folder, "itemIds");
    if ids.is_empty() {
      empty.push(format!("folder '{name}' has no items"));
    }
    request.create.push((name, ids));
  }
  for folder in args.list("update") {
    request.update.push(Update {
      id: folder.need_text("folderId")?.into(),
      name: folder.at("name").as_str().map(&mut name),
      add: items(folder, "add"),
      remove: items(folder, "remove"),
    });
  }
  wrong.extend(empty);
  let count = request.create.len() + request.update.len() + request.unpack.len();
  if count == 0 {
    wrong.push("give create, update or unpack".into());
  }
  if count > MAX_FOLDERS {
    wrong.push(format!(
      "{count} folders is more than the limit of {MAX_FOLDERS}"
    ));
  }
  if !wrong.is_empty() {
    return Err(Error::value(wrong.join("; ")));
  }
  Ok(request)
}

fn items(folder: &Value, key: &str) -> Vec<String> {
  let items = folder.list(key).iter();
  items.filter_map(Value::as_str).map(String::from).collect()
}

/// Whether an entry in the document's history is what a step leads to.
fn is_entry_of(entry: &Value, step: &Step) -> bool {
  let (actions, name): (&[&str], _) = match step {
    Step::Unpack { name, .. } => (&["Unpack folder"], name),
    Step::Rename { name, .. } => (&["Rename"], name),
    Step::Create { name, .. } => (&["Create folder", "Insert folder"], name),
  };
  let description = entry.text("description");
  let endings = actions.iter().map(|action| format!(":: {action} : {name}"));
  endings
    .into_iter()
    .any(|ending| description.ends_with(&ending))
}

/// The states that some steps led to, oldest first, and whether there are others.
fn own_states(history: &[Value], start: &str, steps: &[Step]) -> (Vec<String>, bool) {
  let since = history
    .iter()
    .take_while(|entry| entry.text("microversionId") != start);
  let since: Vec<&Value> = since.collect();
  let mut left = steps.iter();
  let mut states = Vec::new();
  for entry in since.iter().rev() {
    if left.any(|step| is_entry_of(entry, step)) {
      states.push(entry.text("microversionId").to_string());
    } else {
      return (states, true);
    }
  }
  (states, false)
}

/// What the tab was like before, to compare with.
enum Before<'a> {
  Assembly(Box<Batch<'a>>),
  Parts { start: String, measured: Value },
}

struct Changer<'a> {
  context: &'a Context,
  ids: Ids<'a>,
  before: Before<'a>,
}

fn describe_result(steps: &[Step], now: &Tree) -> Vec<String> {
  let mut lines = vec![format!(
    "Made all {} folder change(s). Nothing moved, changed shape or broke.",
    steps.len()
  )];
  lines.extend(steps.iter().map(|step| format!("- {step}")));
  let folders = now.folders().into_iter();
  let folders = folders.map(|folder| format!("'{}' [{}]", folder.name, folder.id));
  lines.extend(bullets(
    "Folders now, with their IDs. A folder with other members has a new ID",
    folders,
  ));
  lines
}

/// Change folders, and check and undo it in the page too.
async fn apply_in_browser(context: &Context, args: &Args, request: &Request) -> Result<String> {
  let icon = match args.text("elementType") {
    "ASSEMBLY" => "assembly",
    _ => "partstudio",
  };
  let mut edit = Edit::open(context, ids(args)?, icon).await?;
  let plan = edit.tree.plan(request)?;
  let steps: Vec<Step> = plan.iter().map(|(step, _)| step.clone()).collect();
  edit.record().await?;
  let mut done = 0;
  let result = async {
    let mut now = edit.tree.clone();
    for (step, expected) in &plan {
      now = edit.job.change(step, expected).await?;
      done += 1;
    }
    Ok((now, edit.changes().await?.all()))
  };
  let result: Result<(Tree, Vec<String>)> = result.await;
  let mut lines = match result {
    Ok((now, problems)) if problems.is_empty() => describe_result(&steps, &now),
    Ok((_, problems)) => {
      let mut lines = edit.undo().await;
      lines.extend(bullets("What went wrong", problems));
      lines
    }
    Err(error) => {
      let problem = describe_error(&edit.job.explain(error));
      let mut lines = edit.undo().await;
      let step = steps.get(done);
      let step = step.map_or("checking the result".into(), Step::to_string);
      lines.push(format!("\nFailed at: {step}: {problem}"));
      lines
    }
  };
  lines.push(format!("\n{}", edit.job.memory()));
  Ok(lines.join("\n"))
}

pub async fn apply(context: &Context, args: &Args) -> Result<String> {
  let request = read_request(args)?;
  let ids = ids(args)?;
  let check_only = truthy(args.at("checkOnly"));
  if !check_only && !context.client.api_enabled() {
    return apply_in_browser(context, args, &request).await;
  }
  let (mut job, tree) = open(context, args, !check_only).await?;
  let plan = tree.plan(&request)?;
  let steps: Vec<Step> = plan.iter().map(|(step, _)| step.clone()).collect();
  if check_only {
    let mut lines = vec![format!(
      "Checked {} step(s). Nothing was changed. The steps would be:",
      steps.len()
    )];
    lines.extend(steps.iter().map(|step| format!("- {step}")));
    lines.push(format!("\n{}", job.memory()));
    return Ok(lines.join("\n"));
  }
  let mut changer = Changer::start(context, ids, args).await?;
  let mut done = 0;
  let result = async {
    let mut now = tree.clone();
    for (step, expected) in &plan {
      if done > 0 && job.is_large() {
        // What isn't saved yet would be lost.
        changer.wait_until_saved(&steps[..done]).await?;
        job.refresh_if_large().await?;
      }
      now = job.change(step, expected).await?;
      done += 1;
    }
    changer.wait_until_saved(&steps).await?;
    let mut problems = now.newly_broken(&tree);
    problems.extend(changer.problems().await?);
    Ok((now, problems))
  };
  let result: Result<(Tree, Vec<String>)> = result.await;
  let mut lines = match result {
    Ok((now, problems)) if problems.is_empty() => describe_result(&steps, &now),
    Ok((_, problems)) => {
      let mut lines = changer.undo(&steps).await;
      lines.extend(bullets("What went wrong", problems));
      lines
    }
    Err(error) => {
      let problem = describe_error(&job.explain(error));
      let mut lines = changer.undo(&steps).await;
      let step = steps.get(done);
      let step = step.map_or("checking the result".into(), Step::to_string);
      lines.push(format!("\nFailed at: {step}: {problem}"));
      lines
    }
  };
  lines.push(format!("\n{}", job.memory()));
  Ok(lines.join("\n"))
}

impl<'a> Changer<'a> {
  async fn start(context: &'a Context, ids: Ids<'a>, args: &Args) -> Result<Self> {
    let before = if args.text("elementType") == "ASSEMBLY" {
      Before::Assembly(Box::new(Batch::start(context, ids).await?))
    } else {
      let documents = DocumentManager(&context.client);
      let start = documents.get_current_microversion(ids.0, ids.1).await?;
      let history = HistoryManager(&context.client);
      Before::Parts {
        start,
        measured: history.measure(ids, &[], -1).await?,
      }
    };
    Ok(Self {
      context,
      ids,
      before,
    })
  }

  fn start_state(&self) -> &str {
    match &self.before {
      Before::Assembly(batch) => &batch.start,
      Before::Parts { start, .. } => start,
    }
  }

  /// Wait until Onshape's server has the steps, which the page shows before that.
  async fn wait_until_saved(&mut self, steps: &[Step]) -> Result<()> {
    let documents = DocumentManager(&self.context.client);
    for _ in 0..SAVE_CHECKS {
      let history = documents.get_history(self.ids.0, self.ids.1).await?;
      let (states, _) = own_states(&history, self.start_state(), steps);
      if states.len() == steps.len() {
        if let Before::Assembly(batch) = &mut self.before {
          batch.states = states;
        }
        return Ok(());
      }
      sleep(Duration::from_secs(1)).await;
    }
    Err(Error::other(
      "RuntimeError",
      "Onshape's history doesn't show all the changes, or someone else is editing the document",
    ))
  }

  /// What is different apart from the folders.
  async fn problems(&self) -> Result<Vec<String>> {
    match &self.before {
      Before::Assembly(batch) => batch.problems().await,
      Before::Parts { measured, .. } => {
        let history = HistoryManager(&self.context.client);
        let now = history.measure(self.ids, &[], -1).await?;
        let mut problems = changed_parts(measured, &now, &Names::new());
        if !problems.is_empty()
          && let Ok(names) = history.get_part_names(self.ids).await
        {
          problems = changed_parts(measured, &now, &names);
        }
        Ok(problems)
      }
    }
  }

  /// Put the tab back as it was, unless someone else edited the document since.
  async fn undo(&mut self, steps: &[Step]) -> Vec<String> {
    // The last change may still be on its way.
    sleep(Duration::from_secs(2)).await;
    let documents = DocumentManager(&self.context.client);
    let history = documents.get_history(self.ids.0, self.ids.1).await;
    let states = history.map(|history| own_states(&history, self.start_state(), steps).0);
    let unknown = states.is_err();
    let states = states.unwrap_or_default();
    if let Before::Assembly(batch) = &mut self.before {
      batch.states = states;
      batch.unanswered = unknown;
      return batch.undo().await;
    }
    if states.is_empty() && !unknown {
      return vec!["Nothing was changed.".into()];
    }
    let start = self.start_state();
    let by_hand = format!(
      "THE FOLDERS ARE STILL CHANGED. To undo it, restore the entry from before these changes in \
       Onshape's version history (state ID {start})."
    );
    let restore = async {
      if others_edited(&documents, self.ids, start, &states, false).await? {
        return Ok(None);
      }
      documents.restore_element(self.ids, start).await?;
      self.problems().await.map(Some)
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
        vec!["UNDONE: the Part Studio is back as it was.".into()]
      }
      Ok(Some(left)) => {
        let mut lines = vec!["Undone, but the Part Studio still differs from before:".into()];
        lines.extend(left);
        lines.push(by_hand);
        lines
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::json;

  fn entry(id: &str, description: &str) -> Value {
    json!({"microversionId": id, "description": description})
  }

  #[test]
  fn recognizes_its_own_changes_in_the_history() {
    let steps = [
      Step::Unpack {
        id: "F".into(),
        name: "Old".into(),
      },
      Step::Create {
        name: "New: a".into(),
        ids: vec!["a".into()],
      },
    ];
    let mut history = vec![
      entry("3", "body :: Create folder : New: a"),
      entry("2", "body :: Unpack folder : Old"),
      entry("1", "body :: Unpack folder : Old"),
    ];
    let own = |history: &[Value]| own_states(history, "1", &steps);
    assert_eq!(own(&history), (vec!["2".into(), "3".into()], false));
    assert_eq!(own(&history[1..]), (vec!["2".into()], false));
    assert_eq!(own(&history[2..]), (vec![], false));
    history.insert(1, entry("x", "body :: Rename : Old"));
    assert_eq!(own(&history), (vec!["2".into()], true));
  }
}
