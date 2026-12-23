//! Tools that export a model and save the file.

use std::path::{Path, PathBuf};

use super::{Args, Context, ids, text_or};
use crate::api::export::ExportManager;
use crate::error::{Error, Result};
use crate::json::Json;
use crate::pyfmt;

/// Start an export of "partstudios" or "assemblies".
pub async fn start(context: &Context, args: &Args, kind: &str) -> Result<String> {
  let part_id = if kind == "partstudios" {
    args.text("partId")
  } else {
    ""
  };
  let format = text_or(args, "format", "STL");
  let result = ExportManager(&context.client)
    .export(kind, ids(args)?, format, part_id)
    .await?;
  Ok(format!(
    "Export started. Translation ID: {}\nState: {}",
    result.shown("id", "unknown"),
    result.shown("requestState", "unknown")
  ))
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
    let note = if is_zip(&target)? && !names_an_archive(&target) {
      ". It is a ZIP archive, so rename it to end in .zip and open it"
    } else {
      ""
    };
    let kilobytes = size as f64 / 1024.0;
    let target = target.display();
    saved.push(format!("Saved {target} ({kilobytes:.1} KB){note}"));
  }
  Ok(saved.join("\n"))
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
