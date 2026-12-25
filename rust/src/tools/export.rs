//! Tools that export a model and save the file.

use std::fs::File;
use std::path::{Path, PathBuf};

use super::{Args, Context, ids, text_or};
use crate::api::export::ExportManager;
use crate::browser::Export;
use crate::error::{Error, Result};
use crate::json::Json;
use crate::pyfmt;

/// How the IDs of exports from the browser start.
pub const BROWSER_ID: &str = "browser-";
const MOST_EXPORTS: usize = 5;

/// Start an export of "partstudios" or "assemblies".
pub async fn start(context: &Context, args: &Args, kind: &str) -> Result<String> {
  let part_id = if kind == "partstudios" {
    args.text("partId")
  } else {
    ""
  };
  let format = text_or(args, "format", "STL");
  if !context.client.api_enabled() {
    return start_in_browser(context, args, kind, format, part_id).await;
  }
  let result = ExportManager(&context.client)
    .export(kind, ids(args)?, format, part_id)
    .await?;
  Ok(format!(
    "Export started. Translation ID: {}\nState: {}",
    result.shown("id", "unknown"),
    result.shown("requestState", "unknown")
  ))
}

async fn start_in_browser(
  context: &Context,
  args: &Args,
  kind: &str,
  format: &str,
  part_id: &str,
) -> Result<String> {
  let options = Export {
    icon: if kind == "partstudios" {
      "partstudio"
    } else {
      "assembly"
    },
    format,
    part_id,
    hidden: true,
  };
  let file = context.browser.export(ids(args)?, &options).await?;
  let id = format!(
    "{BROWSER_ID}{}",
    file.path.file_stem().unwrap_or_default().display()
  );
  let mut exports = context.exports.lock().expect("never poisoned");
  exports.push_back((id.clone(), file));
  if exports.len() > MOST_EXPORTS {
    exports.pop_front();
  }
  Ok(format!(
    "Export finished. Translation ID: {id}\nState: DONE"
  ))
}

/// Save a file that the browser exported.
fn save_exported(context: &Context, id: &str, path: &Path) -> Result<String> {
  let mut exports = context.exports.lock().expect("never poisoned");
  let Some(index) = exports.iter().position(|(known, _)| known == id) else {
    return Err(Error::value(
      "this export was already saved or isn't kept any more. Export it again",
    ));
  };
  // Checked before, but it must never replace a file.
  let mut output = File::create_new(path)?;
  let copied = File::open(&exports[index].1.path)
    .and_then(|mut source| std::io::copy(&mut source, &mut output));
  if copied.is_err() {
    let _ = std::fs::remove_file(path);
  }
  let saved = describe_saved(path, copied?)?;
  exports.remove(index);
  Ok(saved)
}

/// Replace a leading "~", and leave out "." and repeated slashes.
fn clean(path: &str) -> PathBuf {
  let home = std::env::var("HOME").unwrap_or_default();
  let path = match path.strip_prefix('~') {
    Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("{home}{rest}"),
    _ => path.into(),
  };
  Path::new(&path).components().collect()
}

pub async fn download(context: &Context, args: &Args) -> Result<String> {
  let (id, output) = (
    args.need_text("translationId")?,
    args.need_text("outputPath")?,
  );
  let path = clean(output);
  if !path.is_absolute() {
    return Err(Error::value(format!(
      "outputPath must be an absolute path, not {output}"
    )));
  }
  let folder = path.parent().unwrap_or(&path);
  if !folder.is_dir() {
    let folder = folder.display();
    return Err(Error::value(format!("the folder {folder} doesn't exist")));
  }
  if path.exists() {
    let path = path.display();
    return Err(Error::value(format!(
      "{path} already exists, so nothing was downloaded"
    )));
  }

  if id.starts_with(BROWSER_ID) {
    return save_exported(context, id, &path);
  }
  let exports = ExportManager(&context.client);
  let mut status = exports.get_translation_status(id).await?;
  for wait in &context.export_waits {
    if status.at("requestState") != "ACTIVE" {
      break;
    }
    tokio::time::sleep(*wait).await;
    status = exports.get_translation_status(id).await?;
  }
  let state = status.at("requestState");
  if state == "ACTIVE" {
    return Ok(format!(
      "NOT SAVED: Onshape is still working on this export. Call download_export again later with \
       the same translationId ({id})."
    ));
  }
  if state != "DONE" {
    let reason = match status.text("failureReason") {
      "" => pyfmt::str(state),
      reason => reason.into(),
    };
    let problem = format!("the export failed: {reason}");
    return Err(Error::other("RuntimeError", problem));
  }
  let files = status.list("resultExternalDataIds");
  if files.is_empty() {
    let problem = "the export finished, but Onshape gave no file to download";
    return Err(Error::other("RuntimeError", problem));
  }
  let mut saved = Vec::new();
  for (index, file) in files.iter().enumerate() {
    let target = if index == 0 {
      path.clone()
    } else {
      numbered(&path, index + 1)
    };
    let did = status.need_text("documentId")?;
    let size = exports.download(did, &pyfmt::str(file), &target).await?;
    saved.push(describe_saved(&target, size)?);
  }
  Ok(saved.join("\n"))
}

fn describe_saved(target: &Path, size: u64) -> Result<String> {
  let note = if is_zip(target)? && !names_an_archive(target) {
    ". It is a ZIP archive, so rename it to end in .zip and open it"
  } else {
    ""
  };
  let kilobytes = size as f64 / 1024.0;
  let target = target.display();
  Ok(format!("Saved {target} ({kilobytes:.1} KB){note}"))
}

/// The path with a number after the file's name, before its extension.
fn numbered(path: &Path, number: usize) -> PathBuf {
  let text = |part: Option<&std::ffi::OsStr>| part.unwrap_or_default().display().to_string();
  let mut name = format!("{} {number}", text(path.file_stem()));
  if let Some(extension) = path.extension() {
    name.push_str(&format!(".{}", extension.display()));
  }
  path.with_file_name(name)
}

fn is_zip(path: &Path) -> Result<bool> {
  use std::io::Read;

  let mut start = Vec::new();
  std::fs::File::open(path)?.take(4).read_to_end(&mut start)?;
  Ok(start == b"PK\x03\x04")
}

fn names_an_archive(path: &Path) -> bool {
  let extension = path.extension().unwrap_or_default().to_ascii_lowercase();
  extension == "zip" || extension == "3mf"
}
