//! Onshape requests, grouped like the Python version's managers.

pub mod assemblies;
pub mod client;
pub mod documents;
pub mod export;
pub mod history;
pub mod mass;
pub mod organize;
pub mod partstudio;
pub mod section;
pub mod variables;
pub mod visuals;

use std::future::Future;

use futures_util::StreamExt;
use futures_util::stream;
use indexmap::IndexMap;

use crate::analysis::assembly_parts::{PartSource, PlacedPart, part_source};

/// How many small requests to send at once.
const MAX_REQUESTS: usize = 8;

/// Run requests, a few at a time, and return their results in order.
pub async fn gather<F: Future>(requests: Vec<F>) -> Vec<F::Output> {
  stream::iter(requests)
    .buffered(MAX_REQUESTS)
    .collect()
    .await
}

/// Group parts by where their geometry is stored, so that copies share a request.
///
/// Also returns the parts for which Onshape didn't say.
pub fn by_source<'a>(
  did: &str,
  wid: &str,
  parts: &[&'a PlacedPart],
) -> (
  IndexMap<PartSource, Vec<&'a PlacedPart>>,
  Vec<&'a PlacedPart>,
) {
  let mut needed: IndexMap<PartSource, Vec<&PlacedPart>> = IndexMap::new();
  let mut unknown = Vec::new();
  for part in parts {
    if part.is_known() {
      let source = part_source(did, wid, &part.instance);
      needed.entry(source).or_default().push(part);
    } else {
      unknown.push(*part);
    }
  }
  (needed, unknown)
}

/// Document, workspace and element.
pub type Ids<'a> = (&'a str, &'a str, &'a str);

/// Python's `urllib.parse.quote(text, safe="")`.
pub fn quote(text: &str) -> String {
  let mut out = String::new();
  for byte in text.bytes() {
    if byte.is_ascii_alphanumeric() || b"_.-~".contains(&byte) {
      out.push(byte as char);
    } else {
      out.push_str(&format!("%{byte:02X}"));
    }
  }
  out
}
