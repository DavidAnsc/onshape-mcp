//! Changes a tab in the browser, checks that nothing else changed, and undoes it if it did.

use std::collections::HashSet;

use serde_json::Value;

use super::Context;
use super::batch::{describe_problems, without};
use super::errors::describe_error;
use super::model::{Model, export_open};
use super::rename::changed_parts;
use crate::analysis::compare::find_differences;
use crate::analysis::folders::Tree;
use crate::api::Ids;
use crate::browser::Job;
use crate::error::{Error, Result};
use crate::json::Json;

/// What the tab was like before, to compare with.
enum Before {
  Nothing,
  Parts(Value),
  Assembly(Model),
}

/// What else changed in a tab.
#[derive(Default)]
pub struct Changes {
  /// What has a problem now that it didn't have.
  pub broken: Vec<String>,
  /// What moved, appeared, disappeared or got another shape.
  pub moved: Vec<String>,
}

impl Changes {
  pub fn all(self) -> Vec<String> {
    [self.broken, self.moved].concat()
  }
}

pub struct Edit<'a> {
  pub context: &'a Context,
  pub ids: Ids<'a>,
  pub job: Job<'a>,
  /// The tab's list before.
  pub tree: Tree,
  icon: &'static str,
  before: Before,
}

impl<'a> Edit<'a> {
  /// Load a tab again, so that undoing everything ends here.
  pub async fn open(context: &'a Context, ids: Ids<'a>, icon: &'static str) -> Result<Self> {
    let job = context.browser.open(ids).await?;
    let tree = job.read_element_tree(ids, icon).await;
    let tree = tree.map_err(|error| job.explain(error))?;
    Ok(Self {
      context,
      ids,
      job,
      tree,
      icon,
      before: Before::Nothing,
    })
  }

  /// Remember the shape and place of every part, to compare with.
  pub async fn record(&mut self) -> Result<()> {
    self.before = if self.icon == "assembly" {
      Before::Assembly(self.export().await?)
    } else {
      Before::Parts(self.job.measure(&[], false, false).await?)
    };
    Ok(())
  }

  /// Export the assembly as it is now.
  pub async fn export(&self) -> Result<Model> {
    export_open(self.context, &self.job, self.ids, self.icon).await
  }

  /// The recorded assembly.
  pub fn model(&self) -> Result<&Model> {
    match &self.before {
      Before::Assembly(model) => Ok(model),
      _ => Err(Error::other("RuntimeError", "the assembly wasn't recorded")),
    }
  }

  /// Compare an assembly with the recorded one, leaving out some instances, and the new states of
  /// some mates.
  pub fn compare(
    &self,
    now: &Model,
    instance_ids: &HashSet<&String>,
    paused: &HashSet<String>,
  ) -> Result<Changes> {
    let before = self.model()?;
    // The page lists instances like mates.
    let mut features = (*now.features).clone();
    if let Some(list) = features["features"].as_array_mut() {
      list.retain(|row| !instance_ids.iter().any(|id| *id == row.text("featureId")));
    }
    let mut difference = find_differences(
      &without((*before.definition).clone(), instance_ids),
      &without((*now.definition).clone(), instance_ids),
      &before.features,
      &features,
      paused,
    );
    Ok(Changes {
      broken: std::mem::take(&mut difference.new_problems),
      moved: describe_problems(difference),
    })
  }

  /// What is different now, apart from the list's order and names.
  pub async fn changes(&mut self) -> Result<Changes> {
    if let Before::Assembly(_) = self.before {
      let now = self.export().await?;
      return self.compare(&now, &HashSet::new(), &HashSet::new());
    }
    let now = self.job.measure(&[], false, false).await?;
    let broken = self.job.read().await?.newly_broken(&self.tree);
    let names = self.job.part_names().await?;
    let Before::Parts(before) = &self.before else {
      return Ok(Changes::default());
    };
    Ok(Changes {
      broken,
      moved: changed_parts(before, &now, &names),
    })
  }

  /// Put the tab back as it was, and say if that worked.
  pub async fn undo(&mut self) -> Vec<String> {
    let place = match self.icon {
      "assembly" => "assembly",
      _ => "Part Studio",
    };
    let by_hand = format!(
      "THE {} MAY STILL BE CHANGED. To undo it, restore the entry from before these changes in \
       Onshape's version history.",
      place.to_uppercase()
    );
    let undone = async {
      self.job.undo_all(&self.tree).await?;
      Ok(self.changes().await?.all())
    };
    let undone: Result<Vec<String>> = undone.await;
    match undone.map_err(|error| self.job.explain(error)) {
      Err(error) => {
        let problem = describe_error(&error);
        vec![format!("UNDO FAILED OR UNCONFIRMED: {problem}. {by_hand}")]
      }
      Ok(left) if left.is_empty() => {
        vec![format!("UNDONE: the {place} is back as it was.")]
      }
      Ok(left) => {
        let mut lines = vec![format!(
          "Undone, but the {place} still differs from before:"
        )];
        lines.extend(left);
        lines.push(by_hand);
        lines
      }
    }
  }
}
