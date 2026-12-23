//! Logging to stderr, because stdout carries the MCP protocol.

use std::sync::OnceLock;

fn show_debug() -> bool {
  static DEBUG: OnceLock<bool> = OnceLock::new();
  *DEBUG.get_or_init(|| std::env::var("ONSHAPE_LOG").is_ok_and(|level| level == "debug"))
}

pub fn debug(text: &str) {
  if show_debug() {
    eprintln!("DEBUG {text}");
  }
}

pub fn info(text: &str) {
  eprintln!("INFO {text}");
}

pub fn error(text: &str) {
  eprintln!("ERROR {text}");
}
