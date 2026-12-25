//! The folders of a tab, and what changing them leads to.

use std::collections::HashSet;
use std::fmt;

use serde_json::{Map, Value, json};

use crate::error::{Error, Result};
use crate::json::{Json, truthy};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
  Feature,
  Instance,
  Mate,
}

impl Kind {
  /// What a folder of this kind has.
  pub fn plural(self) -> &'static str {
    match self {
      Self::Feature => "features",
      Self::Instance => "instances",
      Self::Mate => "mate features",
    }
  }
}

/// A row in a tab's list.
#[derive(Clone, Debug)]
pub struct Node {
  pub id: String, // empty for a folder that doesn't exist yet
  pub name: String,
  pub kind: Kind,
  /// Such as "extrude" or "fastened", or empty if the page doesn't say it.
  pub detail: String,
  pub suppressed: bool,
  pub broken: bool,
  /// What is inside, if this is a folder.
  pub members: Option<Vec<Node>>,
}

impl Node {
  fn is_folder(&self) -> bool {
    self.members.is_some()
  }
}

/// Everything in a tab's list, in order.
#[derive(Clone, Debug, Default)]
pub struct Tree(pub Vec<Node>);

/// One change that Onshape makes.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
  /// Remove a folder, but not what is inside.
  Unpack { id: String, name: String },
  Rename {
    id: String,
    old: String,
    name: String,
  },
  /// `ids` are in the order of the list.
  Create { name: String, ids: Vec<String> },
}

impl fmt::Display for Step {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self {
      Self::Unpack { name, .. } => write!(f, "unpack '{name}'"),
      Self::Rename { old, name, .. } => write!(f, "rename '{old}' to '{name}'"),
      Self::Create { name, ids } => write!(f, "create '{name}' with {} item(s)", ids.len()),
    }
  }
}

/// A folder that should get another name or other members.
#[derive(Clone, Debug, Default)]
pub struct Update {
  pub id: String,
  pub name: Option<String>,
  pub add: Vec<String>,
  pub remove: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Request {
  pub create: Vec<(String, Vec<String>)>,
  pub update: Vec<Update>,
  pub unpack: Vec<String>,
}

/// Leave out the number of members that Onshape shows after a folder's name.
fn without_count(name: &str) -> &str {
  let base = name.strip_suffix(')').and_then(|n| n.rsplit_once(" ("));
  match base {
    Some((base, count)) if !count.is_empty() && count.bytes().all(|b| b.is_ascii_digit()) => base,
    _ => name,
  }
}

impl Tree {
  /// Read the rows that the browser found.
  pub fn parse(rows: &Value) -> Self {
    // The folders that are open at this point, with how far they are indented. None is something
    // else with rows of its own, such as a subassembly, which don't count.
    let mut open: Vec<(f64, Option<Node>)> = Vec::new();
    let mut tree = Self::default();
    let mut last = "";
    for row in rows.as_array().into_iter().flatten() {
      let depth = row.at("depth").as_f64().unwrap_or(0.0);
      let changed = row.text("kind") != last;
      last = row.text("kind");
      while open.last().is_some_and(|(d, _)| changed || *d >= depth) {
        tree.shut(&mut open);
      }
      let kind = match last {
        "feature" => Kind::Feature,
        "instance" => Kind::Instance,
        "mate" => Kind::Mate,
        _ => continue,
      };
      if open.iter().any(|(_, folder)| folder.is_none()) {
        continue;
      }
      let folder = truthy(row.at("folder"));
      let name = row.text("name");
      let node = Node {
        id: row.text("id").into(),
        name: if folder { without_count(name) } else { name }.into(),
        kind,
        detail: row.text("type").into(),
        suppressed: truthy(row.at("suppressed")),
        broken: truthy(row.at("broken")),
        members: folder.then(Vec::new),
      };
      if folder {
        open.push((depth, Some(node)));
      } else {
        tree.place(&mut open, node);
        open.push((depth, None));
      }
    }
    while !open.is_empty() {
      tree.shut(&mut open);
    }
    tree
  }

  fn place(&mut self, open: &mut [(f64, Option<Node>)], node: Node) {
    let folder = open
      .iter_mut()
      .rev()
      .find_map(|(_, folder)| folder.as_mut());
    match folder.and_then(|folder| folder.members.as_mut()) {
      Some(members) => members.push(node),
      None => self.0.push(node),
    }
  }

  fn shut(&mut self, open: &mut Vec<(f64, Option<Node>)>) {
    if let Some((_, Some(folder))) = open.pop() {
      self.place(open, folder);
    }
  }

  /// Every row with the folder it is in, folders before their members.
  pub fn all(&self) -> Vec<(&Node, Option<&Node>)> {
    fn add<'a>(
      nodes: &'a [Node],
      folder: Option<&'a Node>,
      all: &mut Vec<(&'a Node, Option<&'a Node>)>,
    ) {
      for node in nodes {
        all.push((node, folder));
        add(node.members.as_deref().unwrap_or(&[]), Some(node), all);
      }
    }
    let mut all = Vec::new();
    add(&self.0, None, &mut all);
    all
  }

  /// The items like Onshape's API lists features, without what the page doesn't show.
  pub fn feature_list(&self) -> Value {
    let items = self.all().into_iter().map(|(node, _)| node);
    let items: Vec<&Node> = items.filter(|node| !node.is_folder()).collect();
    let features = items.iter().map(|node| {
      json!({
        "featureId": node.id,
        "name": node.name,
        "featureType": node.detail,
        "suppressed": node.suppressed,
      })
    });
    let broken = items.iter().filter(|node| node.broken);
    let states: Map<String, Value> = broken
      .map(|node| (node.id.clone(), json!({"featureStatus": "ERROR"})))
      .collect();
    json!({"features": features.collect::<Vec<_>>(), "featureStates": states})
  }

  fn find(&self, id: &str) -> Option<(&Node, Option<&Node>)> {
    self.all().into_iter().find(|(node, _)| node.id == id)
  }

  pub fn folders(&self) -> Vec<&Node> {
    let nodes = self.all().into_iter().map(|(node, _)| node);
    nodes.filter(|node| node.is_folder()).collect()
  }

  /// The items of every folder by its name, and those in none, which is all that a step may
  /// change. Doesn't depend on the order or on the IDs of folders.
  fn shape(&self) -> Vec<(Option<&str>, Vec<&str>)> {
    let folders = self.folders().into_iter();
    let folders = folders.map(|f| (Some(f.name.as_str()), f.members.as_deref().unwrap_or(&[])));
    let mut shape: Vec<_> = std::iter::once((None, self.0.as_slice()))
      .chain(folders)
      .map(|(name, nodes)| {
        let items = nodes.iter().filter(|node| !node.is_folder());
        let mut ids: Vec<&str> = items.map(|node| node.id.as_str()).collect();
        ids.sort_unstable();
        (name, ids)
      })
      .collect();
    shape.sort_unstable();
    shape
  }

  /// Whether two trees have the same items in the same folders.
  pub fn matches(&self, other: &Self) -> bool {
    self.shape() == other.shape()
  }

  /// Whether two trees have the same rows, in the same places and with the same names and states.
  pub fn same(&self, other: &Self) -> bool {
    let rows = |tree: &Self| -> Vec<_> {
      let all = tree.all().into_iter();
      all
        .map(|(node, folder)| {
          let folder = folder.map(|folder| folder.id.clone());
          let states = (node.suppressed, node.broken);
          (node.id.clone(), node.name.clone(), states, folder)
        })
        .collect()
    };
    rows(self) == rows(other)
  }

  /// The folders and their members' names in one line.
  pub fn summary(&self) -> String {
    let folders = self.folders().into_iter().map(|folder| {
      let members = folder.members.iter().flatten();
      let names: Vec<&str> = members.map(|member| member.name.as_str()).collect();
      format!("'{}' with {}", folder.name, names.join(", "))
    });
    let folders: Vec<String> = folders.collect();
    if folders.is_empty() {
      return "no folders".into();
    }
    folders.join("; ")
  }

  /// The names of what has a problem that it didn't have in an earlier tree.
  pub fn newly_broken(&self, before: &Self) -> Vec<String> {
    let old: HashSet<&str> = before
      .all()
      .into_iter()
      .filter(|(node, _)| node.broken)
      .map(|(node, _)| node.id.as_str())
      .collect();
    let new = self.all().into_iter().map(|(node, _)| node);
    let new = new.filter(|node| !node.is_folder() && node.broken && !old.contains(&*node.id));
    new
      .map(|node| format!("{}: now has a problem", node.name))
      .collect()
  }

  /// Do what Onshape will do for a step that `plan` made.
  fn apply(&mut self, step: &Step) {
    match step {
      Step::Unpack { id, .. } => {
        let Some(index) = self.0.iter().position(|node| node.id == *id) else {
          return;
        };
        let members = self.0[index].members.take().unwrap_or_default();
        self.0.splice(index..=index, members);
      }
      Step::Rename { id, name, .. } => {
        if let Some(folder) = self.0.iter_mut().find(|node| node.id == *id) {
          folder.name = name.clone();
        }
      }
      Step::Create { name, ids } => {
        let Some(index) = self.0.iter().position(|node| ids.contains(&node.id)) else {
          return;
        };
        let nodes = std::mem::take(&mut self.0).into_iter();
        let (members, rest): (Vec<Node>, Vec<Node>) = nodes.partition(|n| ids.contains(&n.id));
        self.0 = rest;
        let folder = Node {
          id: String::new(),
          name: name.clone(),
          kind: members[0].kind,
          detail: String::new(),
          suppressed: false,
          broken: false,
          members: Some(members),
        };
        self.0.insert(index, folder);
      }
    }
  }

  /// Turn a request into steps, each with the tree it leads to. Refuses the whole request if any
  /// of it can't work.
  pub fn plan(&self, request: &Request) -> Result<Vec<(Step, Self)>> {
    let mut wrong = Vec::new();
    let mut unpacks = Vec::new();
    let mut renames = Vec::new();
    let mut creates: Vec<(String, Vec<String>)> = Vec::new();
    let mut changed: HashSet<&str> = HashSet::new();
    let updates = request
      .update
      .iter()
      .map(|update| (&update.id, Some(update)));
    let unpacked = request.unpack.iter().map(|id| (id, None));
    for (id, update) in unpacked.chain(updates) {
      let (folder, parent) = match self.find(id) {
        Some((node, parent)) if node.is_folder() => (node, parent),
        Some((node, _)) => {
          wrong.push(format!("'{}' ({id}) isn't a folder", node.name));
          continue;
        }
        None => {
          wrong.push(format!("no folder with ID {id}"));
          continue;
        }
      };
      let name = &folder.name;
      if !changed.insert(id) {
        wrong.push(format!("folder '{name}' is listed more than once"));
        continue;
      }
      let members = folder.members.as_deref().unwrap_or(&[]);
      if parent.is_some() || members.iter().any(Node::is_folder) {
        wrong.push(format!(
          "folder '{name}' is inside another folder or has one inside, which isn't supported"
        ));
        continue;
      }
      let unpack = Step::Unpack {
        id: id.clone(),
        name: name.clone(),
      };
      let Some(update) = update else {
        unpacks.push(unpack);
        continue;
      };
      let new_name = update.name.as_ref().unwrap_or(name);
      let inside = |id: &String| members.iter().any(|member| member.id == *id);
      for id in update.remove.iter().filter(|id| !inside(id)) {
        wrong.push(format!("{id} isn't in folder '{name}'"));
      }
      for id in update.add.iter().filter(|id| inside(id)) {
        wrong.push(format!("{id} is already in folder '{name}'"));
      }
      if !update.add.is_empty() || !update.remove.is_empty() {
        if folder.suppressed {
          wrong.push(format!(
            "folder '{name}' is suppressed, so its members can't be changed"
          ));
        }
        let kept = members.iter().map(|member| &member.id);
        let mut ids: Vec<String> = kept
          .filter(|id| !update.remove.contains(id))
          .cloned()
          .collect();
        if ids.is_empty() && update.add.is_empty() {
          wrong.push(format!(
            "folder '{name}' would be empty; use unpack to remove it"
          ));
        }
        ids.extend(update.add.iter().cloned());
        unpacks.push(unpack);
        creates.push((new_name.clone(), ids));
      } else if new_name == name {
        wrong.push(format!("nothing would change in folder '{name}'"));
      } else {
        renames.push(Step::Rename {
          id: id.clone(),
          old: name.clone(),
          name: new_name.clone(),
        });
      }
    }
    creates.extend(request.create.iter().cloned());

    let mut listed: HashSet<&String> = HashSet::new();
    for id in creates.iter().flat_map(|(_, ids)| ids) {
      if !listed.insert(id) {
        wrong.push(format!("{id} is listed more than once"));
      }
    }
    let mut tree = self.clone();
    let mut steps = Vec::new();
    for step in unpacks.into_iter().chain(renames) {
      tree.apply(&step);
      steps.push((step, tree.clone()));
    }
    for (name, ids) in &creates {
      match tree.new_folder(name, ids) {
        Ok(step) => {
          tree.apply(&step);
          steps.push((step, tree.clone()));
        }
        Err(problems) => wrong.extend(problems),
      }
    }
    if !wrong.is_empty() {
      return Err(Error::value(wrong.join("; ")));
    }
    Ok(steps)
  }

  /// Check that some items can become a folder, and put them in order.
  fn new_folder(&self, name: &str, ids: &[String]) -> std::result::Result<Step, Vec<String>> {
    let mut wrong = Vec::new();
    let mut kinds = HashSet::new();
    for id in ids {
      match self.find(id) {
        None => wrong.push(format!(
          "no feature, mate or top-level instance with ID {id}"
        )),
        Some((node, _)) if node.is_folder() => wrong.push(format!(
          "'{}' is a folder, and folders inside folders aren't supported",
          node.name
        )),
        Some((node, Some(folder))) => wrong.push(format!(
          "'{}' is already in folder '{}'",
          node.name, folder.name
        )),
        Some((node, None)) => {
          kinds.insert(node.kind);
        }
      }
    }
    if kinds.len() > 1 {
      wrong.push(format!(
        "folder '{name}' can't have both instances and mate features"
      ));
    }
    if !wrong.is_empty() {
      return Err(wrong);
    }
    let is_member = |node: &Node| ids.contains(&node.id);
    if kinds.contains(&Kind::Feature) {
      // Features are built in order, so Onshape takes everything from the first to the last.
      let first = self.0.iter().position(is_member).unwrap_or(0);
      let last = self.0.iter().rposition(is_member).unwrap_or(0);
      let between = self.0[first..=last].iter().filter(|node| !is_member(node));
      let between: Vec<String> = between
        .map(|node| format!("'{}' ({})", node.name, node.id))
        .collect();
      if !between.is_empty() {
        return Err(vec![format!(
          "folder '{name}' must have features that follow each other, because their order matters. \
           These are in between: {}",
          between.join(", ")
        )]);
      }
    }
    let members = self.0.iter().filter(|node| is_member(node));
    Ok(Step::Create {
      name: name.into(),
      ids: members.map(|node| node.id.clone()).collect(),
    })
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn row(id: &str, kind: &str, depth: i32, folder: bool) -> Value {
    let name = if folder {
      format!("{id} (2)")
    } else {
      id.into()
    };
    json!({"id": id, "name": name, "kind": kind, "depth": depth, "folder": folder})
  }

  /// a, F(b, c), d, e
  fn features() -> Tree {
    Tree::parse(&json!([
      row("a", "feature", 0, false),
      row("F", "feature", 0, true),
      row("b", "feature", 19, false),
      row("c", "feature", 19, false),
      row("d", "feature", 0, false),
      row("e", "feature", 0, false),
    ]))
  }

  #[test]
  fn lists_features_like_the_api() {
    let mut broken = row("b", "feature", 19, false);
    broken["broken"] = true.into();
    let tree = Tree::parse(&json!([
      row("a", "feature", 0, false),
      row("F", "feature", 0, true),
      broken,
    ]));
    let list = tree.feature_list();
    let features = list.list("features").iter();
    let ids: Vec<&str> = features.map(|f| f.text("featureId")).collect();
    assert_eq!(ids, ["a", "b"]);
    assert_eq!(
      list["featureStates"],
      json!({"b": {"featureStatus": "ERROR"}})
    );
  }

  #[test]
  fn keeps_what_the_page_calls_a_type() {
    let mut mate = row("m", "mate", 0, false);
    mate["type"] = "fastened".into();
    let tree = Tree::parse(&json!([row("i", "instance", 0, false), mate]));
    let details: Vec<&str> = tree.0.iter().map(|node| node.detail.as_str()).collect();
    assert_eq!(details, ["", "fastened"]);
  }

  #[test]
  fn notices_every_visible_difference() {
    let base = json!([row("F", "feature", 0, true), row("a", "feature", 19, false)]);
    let changed = |key: &str, value: Value| {
      let mut rows = base.clone();
      rows[1][key] = value;
      Tree::parse(&rows).same(&Tree::parse(&base))
    };
    assert!(changed("id", json!("a")));
    for (key, value) in [
      ("id", json!("b")),
      ("name", json!("b")),
      ("suppressed", json!(true)),
      ("broken", json!(true)),
      ("depth", json!(0)),
    ] {
      assert!(!changed(key, value), "{key}");
    }
  }

  /// i1, i2 with a part inside, I(i3), m1, m2 with a connector inside, M(m3)
  fn assembly() -> Tree {
    Tree::parse(&json!([
      row("i1", "instance", 0, false),
      row("i2", "instance", 0, false),
      row("inside", "instance", 19, false),
      row("I", "instance", 0, true),
      row("i3", "instance", 19, false),
      row("rootMateItem", "mates", 0, true),
      row("m1", "mate", 19, false),
      row("m2", "mate", 19, false),
      row("connector", "mate", 38, false),
      row("M", "mate", 19, true),
      row("m3", "mate", 38, false),
    ]))
  }

  fn ids(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|id| id.to_string()).collect()
  }

  fn create(name: &str, members: &[&str]) -> Request {
    Request {
      create: vec![(name.into(), ids(members))],
      ..Default::default()
    }
  }

  fn update(id: &str, name: Option<&str>, add: &[&str], remove: &[&str]) -> Request {
    Request {
      update: vec![Update {
        id: id.into(),
        name: name.map(String::from),
        add: ids(add),
        remove: ids(remove),
      }],
      ..Default::default()
    }
  }

  /// The tree as text, such as "a F(b c) d".
  fn show(nodes: &[Node]) -> String {
    let shown = nodes.iter().map(|node| match &node.members {
      Some(members) => format!("{}({})", node.name, show(members)),
      None => node.id.clone(),
    });
    shown.collect::<Vec<_>>().join(" ")
  }

  fn after(tree: &Tree, request: &Request) -> String {
    match tree.plan(request) {
      Ok(steps) => show(&steps.last().unwrap().1.0),
      Err(error) => error.to_string(),
    }
  }

  #[test]
  fn reads_folders_and_skips_what_is_inside_other_things() {
    assert_eq!(show(&features().0), "a F(b c) d e");
    assert_eq!(show(&assembly().0), "i1 i2 I(i3) m1 m2 M(m3)");
    let nested = Tree::parse(&json!([
      row("F", "feature", 0, true),
      row("G", "feature", 19, true),
      row("a", "feature", 38, false),
      row("b", "feature", 19, false),
      row("c", "feature", 0, false),
    ]));
    assert_eq!(show(&nested.0), "F(G(a) b) c");
    assert!(after(&nested, &update("G", Some("H"), &[], &[])).contains("isn't supported"));
    assert!(after(&nested, &update("F", Some("H"), &[], &[])).contains("isn't supported"));
  }

  #[test]
  fn creates_only_from_features_next_to_each_other() {
    let tree = features();
    assert_eq!(after(&tree, &create("N", &["e", "d"])), "a F(b c) N(d e)");
    let steps = tree.plan(&create("N", &["e", "d"])).unwrap();
    let expected = Step::Create {
      name: "N".into(),
      ids: ids(&["d", "e"]),
    };
    assert_eq!(steps[0].0, expected);
    assert!(after(&tree, &create("N", &["a", "d"])).ends_with("in between: 'F' (F)"));
  }

  #[test]
  fn assemblies_can_group_anything_of_one_kind() {
    let tree = assembly();
    let mates = after(&tree, &create("N", &["m1", "m2"]));
    assert_eq!(mates, "i1 i2 I(i3) N(m1 m2) M(m3)");
    let mixed = after(&tree, &create("N", &["i1", "m1"]));
    assert!(mixed.contains("both instances and mate features"));
    assert!(after(&tree, &create("N", &["inside"])).contains("no feature, mate or top-level"));
  }

  #[test]
  fn refuses_what_is_taken_or_repeated() {
    let tree = features();
    assert!(after(&tree, &create("N", &["b"])).contains("'b' is already in folder 'F'"));
    assert!(after(&tree, &create("N", &["F"])).contains("folders inside folders"));
    assert!(after(&tree, &create("N", &["a", "a"])).contains("a is listed more than once"));
    assert!(after(&tree, &create("N", &["zz"])).contains("ID zz"));
    let mut twice = update("F", Some("G"), &[], &[]);
    twice.unpack = ids(&["F"]);
    assert!(after(&tree, &twice).contains("'F' is listed more than once"));
  }

  #[test]
  fn updates_members_by_making_the_folder_again() {
    let tree = features();
    assert_eq!(
      after(&tree, &update("F", None, &["d"], &["b"])),
      "a b F(c d) e"
    );
    assert_eq!(
      after(&tree, &update("F", Some("G"), &["a"], &[])),
      "G(a b c) d e"
    );
    assert_eq!(
      after(&tree, &update("F", Some("G"), &[], &[])),
      "a G(b c) d e"
    );
    assert!(after(&tree, &update("F", None, &["e"], &[])).contains("'d' (d)"));
    assert!(after(&tree, &update("F", None, &[], &["b", "c"])).contains("would be empty"));
    assert!(after(&tree, &update("F", None, &["b"], &["a"])).contains("a isn't in folder 'F'"));
    assert!(after(&tree, &update("F", None, &[], &[])).contains("nothing would change"));
    assert!(after(&tree, &update("a", None, &[], &[])).contains("isn't a folder"));
  }

  #[test]
  fn moves_an_item_between_folders() {
    let mut request = update("I", Some("J"), &["i1"], &["i3"]);
    request.create = vec![("K".into(), ids(&["i3", "i2"]))];
    assert_eq!(after(&assembly(), &request), "J(i1) K(i2 i3) m1 m2 M(m3)");
  }

  #[test]
  fn leaves_suppressed_folders_as_they_are() {
    let mut tree = features();
    tree.0[1].suppressed = true;
    assert!(after(&tree, &update("F", None, &["a"], &[])).contains("is suppressed"));
    assert_eq!(
      after(&tree, &update("F", Some("G"), &[], &[])),
      "a G(b c) d e"
    );
  }

  #[test]
  fn compares_trees_without_folder_ids() {
    let tree = features();
    let steps = tree.plan(&create("N", &["d", "e"])).unwrap();
    let mut real = steps[0].1.clone();
    real.0[2].id = "new".into();
    assert!(real.matches(&steps[0].1));
    assert!(!real.matches(&tree));
    real.0[2].name = "Other".into();
    assert!(!real.matches(&steps[0].1));
  }

  #[test]
  fn notices_new_problems() {
    let before = features();
    let mut after = features();
    after.0[0].broken = true;
    assert_eq!(after.newly_broken(&before), ["a: now has a problem"]);
    assert!(after.newly_broken(&after).is_empty());
  }
}
