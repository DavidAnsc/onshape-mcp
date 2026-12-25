//! Starts the server over stdio, or over streamable HTTP with `--http`.
//!
//! Settings come from the environment, or from a `.env` file in the current folder.

use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use onshape_mcp::api::client::OnshapeClient;
use onshape_mcp::browser::{self, Browser};
use onshape_mcp::log;
use onshape_mcp::server::Server;
use onshape_mcp::tools::{Context, EXPORT_WAITS};
use rmcp::ServiceExt;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use tokio::sync::Semaphore;

const USAGE: &str = "Usage: onshape-mcp [--http] [--host 127.0.0.1] [--port 3000]";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const SESSION_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// Settings from the `.env` file. The real environment goes first.
struct Settings(Vec<(String, String)>);

impl Settings {
  fn load() -> Self {
    let text = std::fs::read_to_string(".env").unwrap_or_default();
    let lines = text
      .lines()
      .map(str::trim)
      .filter(|line| !line.starts_with('#'));
    let pairs = lines.filter_map(|line| line.trim_start_matches("export ").split_once('='));
    let clean = |text: &str| {
      let text = text.trim();
      let inside = |quote| text.strip_prefix(quote)?.strip_suffix(quote);
      inside('"').or(inside('\'')).unwrap_or(text).to_string()
    };
    Self(
      pairs
        .map(|(name, value)| (name.trim().to_string(), clean(value)))
        .collect(),
    )
  }

  fn get(&self, name: &str) -> Option<String> {
    let saved = || {
      self
        .0
        .iter()
        .rev()
        .find(|(key, _)| key == name)
        .map(|(_, v)| v.clone())
    };
    std::env::var(name)
      .ok()
      .or_else(saved)
      .filter(|value| !value.is_empty())
  }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
  let settings = Settings::load();
  let (mut http, mut host, mut port) = (false, "127.0.0.1".to_string(), 3000);
  let mut arguments = std::env::args().skip(1);
  while let Some(argument) = arguments.next() {
    match argument.as_str() {
      "--http" => http = true,
      "--host" => host = arguments.next().ok_or(USAGE)?,
      "--port" => port = arguments.next().ok_or(USAGE)?.parse()?,
      _ => return Err(USAGE.into()),
    }
  }

  let setting = |name: &str| settings.get(name).unwrap_or_default();
  let base_url = settings.get("ONSHAPE_BASE_URL");
  let access_key = setting("ONSHAPE_ACCESS_KEY");
  let secret_key = setting("ONSHAPE_SECRET_KEY");
  let credentials = match settings.get("ONSHAPE_API_ENABLED").as_deref() {
    None | Some("0") => None,
    Some("1") if !access_key.is_empty() && !secret_key.is_empty() => {
      Some((access_key.as_str(), secret_key.as_str()))
    }
    Some("1") => return Err("ONSHAPE_API_ENABLED=1 requires both Onshape API keys".into()),
    Some(_) => return Err("ONSHAPE_API_ENABLED must be 0 or 1".into()),
  };
  let client = OnshapeClient::with_credentials(
    credentials,
    base_url.as_deref().unwrap_or("https://cad.onshape.com"),
    REQUEST_TIMEOUT,
  )?;
  let browser = Arc::new(Browser::new(browser_settings(&settings)));
  let server = Server::new(Context {
    client,
    heavy: Semaphore::new(1),
    export_waits: EXPORT_WAITS.to_vec(),
    exports: Default::default(),
    models: Default::default(),
    browser: browser.clone(),
  });
  if !http {
    let running = server.serve(rmcp::transport::stdio()).await?;
    tokio::select! {
      result = running.waiting() => drop(result?),
      _ = stop_signal() => {}
    }
    browser.stop().await;
    // Reading from stdin can't be interrupted, so returning would wait for the client.
    std::process::exit(0);
  }

  // The path can be a secret, so it is a setting: arguments are visible to every user.
  let path = settings
    .get("ONSHAPE_MCP_PATH")
    .unwrap_or_else(|| "/mcp".into());
  let mut hosts = vec!["localhost".to_string(), "127.0.0.1".into(), "::1".into()];
  let extra = setting("ONSHAPE_MCP_ALLOWED_HOSTS");
  hosts.extend(
    extra
      .split(',')
      .map(str::trim)
      .filter(|h| !h.is_empty())
      .map(String::from),
  );
  let mut sessions = LocalSessionManager::default();
  sessions.session_config.keep_alive = Some(SESSION_TIMEOUT);
  let service = StreamableHttpService::new(
    move || Ok(server.clone()),
    Arc::new(sessions),
    StreamableHttpServerConfig::default().with_allowed_hosts(hosts),
  );
  let app = axum::Router::new().route_service(&path, service);
  let listener = tokio::net::TcpListener::bind((host.as_str(), port)).await?;
  log::info(&format!("Listening on {}", listener.local_addr()?));
  // Clients keep a connection open all the time, so waiting for them to finish would never end.
  tokio::select! {
    result = axum::serve(listener, app) => result?,
    _ = stop_signal() => {}
  }
  browser.stop().await;
  Ok(())
}

/// None without the sign-in settings used by the browser tools.
fn browser_settings(settings: &Settings) -> Option<browser::Settings> {
  let home = std::env::var("HOME").unwrap_or_default();
  let profile = settings.get("ONSHAPE_BROWSER_PROFILE");
  let max_mb = settings.get("ONSHAPE_BROWSER_MAX_MB");
  Some(browser::Settings {
    email: settings.get("ONSHAPE_EMAIL")?,
    password: settings.get("ONSHAPE_PASSWORD")?,
    driver: settings
      .get("CHROMEDRIVER")
      .unwrap_or_else(|| "chromedriver".into()),
    chrome: settings.get("CHROME_BINARY"),
    profile: profile
      .unwrap_or_else(|| format!("{home}/.onshape-mcp-browser"))
      .into(),
    max_mb: browser::memory_limit(max_mb.as_deref()),
  })
}

async fn stop_signal() {
  use tokio::signal::unix::{SignalKind, signal};

  let mut terminate = signal(SignalKind::terminate()).expect("signals are available");
  tokio::select! {
    _ = terminate.recv() => {}
    _ = tokio::signal::ctrl_c() => {}
  }
}
