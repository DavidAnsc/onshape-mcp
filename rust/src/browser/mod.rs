//! A headless browser, signed in to Onshape, for what its API can't do.
//!
//! It only runs while it is needed, for one job at a time, and never uses more memory than allowed.

mod assembly;
mod documents;
mod edit;
mod export;
pub mod folders;
mod memory;
mod page;
mod parts;
mod probe;
mod sign_in;
mod step;
mod tabs;
mod variables;

pub use assembly::Placement;
pub use documents::ListedDocument;
pub use edit::Named;
pub use export::{Export, ExportedFile};
pub use step::{Added, Field};
pub(crate) use tabs::tab_icon;

use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::Relaxed};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use thirtyfour::prelude::*;
use thirtyfour::{ChromiumLikeCapabilities, WebElement};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::{Child, Command};
use tokio::sync::{Mutex, MutexGuard};
use tokio::time::{sleep, timeout};

use self::memory::Watch;
use crate::api::Ids;
use crate::error::{Error, Result};

/// The only place where the password is typed.
const SITE: &str = "https://cad.onshape.com";
const IDLE_TIME: Duration = Duration::from_secs(30);
/// Long enough for another server to finish a short job and close its browser.
const PROFILE_WAIT: Duration = Duration::from_secs(75);
const PAGE_TIMEOUT: Duration = Duration::from_secs(90);
const DEFAULT_MB: u64 = 3500;
const MOST_MB: u64 = 3900;
/// Share of the memory limit, in percent, above which a fresh browser takes over.
const LARGE: u64 = 70;

pub struct Settings {
  pub email: String,
  pub password: String,
  pub driver: String,
  pub chrome: Option<String>,
  pub profile: PathBuf,
  pub max_mb: u64,
}

/// Read the memory limit, which can't be raised to 4 GB or more.
pub fn memory_limit(setting: Option<&str>) -> u64 {
  let wanted = setting.and_then(|text| text.trim().parse().ok());
  wanted.unwrap_or(DEFAULT_MB).min(MOST_MB)
}

fn failed(problem: impl Into<String>) -> Error {
  Error::other("BrowserError", problem)
}

fn from_driver(error: WebDriverError) -> Error {
  let text = error.to_string();
  let line = text.lines().find(|line| !line.trim().is_empty());
  failed(format!(
    "the browser failed: {}",
    line.unwrap_or("no reason")
  ))
}

/// A running browser.
struct Page {
  driver: WebDriver,
  process: Child,
  watch: Arc<Watch>,
  tab: String,
  signed_in: bool,
  last_used: Instant,
}

impl Page {
  async fn close(mut self) {
    // Closing it properly saves the sign-in.
    let closing = async {
      let _ = self.driver.goto("about:blank").await;
      self.driver.clone().quit().await
    };
    let closed = matches!(timeout(Duration::from_secs(8), closing).await, Ok(Ok(())));
    self.watch.end();
    if !closed {
      let _ = self.driver.leak();
    }
    memory::kill(self.watch.root);
    let _ = self.process.wait().await;
  }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
  FeatureTree,
  EditableFeatureTree,
  TabStrip,
  VariableStudio,
  Documents,
}

impl View {
  fn ready(self) -> &'static str {
    match self {
      Self::FeatureTree | Self::EditableFeatureTree => folders::STATE,
      Self::TabStrip => tabs::STATE,
      Self::VariableStudio => variables::STATE,
      Self::Documents => documents::STATE,
    }
  }
}

pub struct Browser {
  settings: Option<Settings>,
  page: Mutex<Option<Page>>,
  /// The ChromeDriver that runs now, or 0.
  process: AtomicI32,
  /// Set after a failed sign-in, because trying again and again could lock the account.
  refused: AtomicBool,
}

impl Browser {
  pub fn new(settings: Option<Settings>) -> Self {
    Self {
      settings,
      page: Mutex::new(None),
      process: AtomicI32::new(0),
      refused: AtomicBool::new(false),
    }
  }

  pub(crate) fn is_configured(&self) -> bool {
    self.settings.is_some()
  }

  /// Open a tab, once whoever is using the browser is done.
  pub async fn open(self: &Arc<Self>, (did, wid, eid): Ids<'_>) -> Result<Job<'_>> {
    self
      .open_document(did, wid, Some(eid), View::EditableFeatureTree)
      .await
  }

  pub(crate) async fn open_tree(self: &Arc<Self>, (did, wid, eid): Ids<'_>) -> Result<Job<'_>> {
    self
      .open_document(did, wid, Some(eid), View::FeatureTree)
      .await
  }

  async fn open_document(
    self: &Arc<Self>,
    did: &str,
    wid: &str,
    eid: Option<&str>,
    view: View,
  ) -> Result<Job<'_>> {
    if ![did, wid]
      .into_iter()
      .chain(eid)
      .all(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
      return Err(Error::value(
        "the document, workspace or element ID is wrong",
      ));
    }
    let mut tab = format!("{SITE}/documents/{did}/w/{wid}");
    if let Some(eid) = eid {
      tab.push_str("/e/");
      tab.push_str(eid);
    }
    self.open_page(tab, view).await
  }

  async fn open_page(self: &Arc<Self>, tab: String, view: View) -> Result<Job<'_>> {
    let settings = self.settings.as_ref().ok_or_else(|| {
      let reason = if matches!(view, View::FeatureTree | View::EditableFeatureTree) {
        "folders need the browser, which has to sign in to Onshape."
      } else {
        "this tool needs the Onshape browser."
      };
      failed(format!(
        "{reason} Set ONSHAPE_EMAIL and ONSHAPE_PASSWORD in the server's .env file, and restart the server"
      ))
    })?;
    let page = self.page.lock().await;
    if page.is_none() {
      tokio::spawn(self.clone().close_when_idle());
    }
    let mut job = Job {
      browser: self,
      settings,
      page,
      tab,
      view,
      peak: 0,
    };
    let result = job.show().await;
    result.map_err(|error| job.explain(error))?;
    Ok(job)
  }

  async fn close_when_idle(self: Arc<Self>) {
    loop {
      sleep(IDLE_TIME / 6).await;
      let Ok(mut page) = self.page.try_lock() else {
        continue;
      };
      match &*page {
        None => return,
        Some(open) if open.last_used.elapsed() >= IDLE_TIME => {
          let open = page.take().expect("just seen");
          open.close().await;
          self.process.store(0, Relaxed);
          return;
        }
        Some(_) => {}
      }
    }
  }

  /// Close the browser because the server stops.
  pub async fn stop(&self) {
    if let Ok(mut page) = self.page.try_lock()
      && let Some(page) = page.take()
    {
      page.close().await;
      return;
    }
    let process = self.process.load(Relaxed);
    if process > 0 {
      memory::kill(process);
    }
  }
}

/// Exclusive use of the browser, with one tab open.
pub struct Job<'a> {
  browser: &'a Browser,
  settings: &'a Settings,
  page: MutexGuard<'a, Option<Page>>,
  tab: String,
  view: View,
  peak: u64, // of the browsers that this job already closed
}

impl Drop for Job<'_> {
  fn drop(&mut self) {
    if let Some(page) = &mut *self.page {
      page.last_used = Instant::now();
    }
  }
}

impl Job<'_> {
  fn page(&self) -> Result<&Page> {
    self
      .page
      .as_ref()
      .ok_or_else(|| failed("the browser isn't running"))
  }

  fn driver(&self) -> Result<&WebDriver> {
    Ok(&self.page()?.driver)
  }

  /// Replace an error that is only a consequence of running out of memory.
  pub fn explain(&self, error: Error) -> Error {
    let exceeded = self.page.as_ref().is_some_and(|p| p.watch.exceeded());
    if !exceeded {
      return error;
    }
    failed(format!(
      "this tab needs more than the {} MB of memory that the browser may use, so it was stopped",
      self.settings.max_mb
    ))
  }

  /// A sentence on how much memory the browser needed.
  pub fn memory(&self) -> String {
    let now = self.page.as_ref().map_or(0, |page| page.watch.peak());
    format!(
      "Browser memory: {} MB at most, of the {} MB allowed.",
      self.peak.max(now),
      self.settings.max_mb
    )
  }

  async fn close(&mut self) {
    if let Some(page) = self.page.take() {
      self.peak = self.peak.max(page.watch.peak());
      page.close().await;
      self.browser.process.store(0, Relaxed);
    }
  }

  pub fn is_large(&self) -> bool {
    let used = self.page.as_ref().map_or(0, |page| page.watch.now());
    used * 100 > self.settings.max_mb * LARGE
  }

  /// Continue in a fresh browser if this one has grown a lot.
  pub async fn refresh_if_large(&mut self) -> Result<()> {
    if self.is_large() {
      self.close().await;
      self.show().await?;
    }
    Ok(())
  }

  /// Load the tab, starting the browser and signing in if needed.
  async fn show(&mut self) -> Result<()> {
    let large = self.is_large();
    if let Some(page) = &*self.page {
      // Every tab gets a browser of its own, so that the last model can't stay in memory.
      let usable = page.tab == self.tab && !large;
      // It may have crashed since.
      let read_only = self.view != View::EditableFeatureTree;
      let test = if read_only {
        self.view.ready()
      } else {
        "return 1"
      };
      if usable && let Ok(state) = self.run(test, vec![]).await {
        if read_only && state == "list" {
          return Ok(());
        }
      } else {
        // What the last tab needed doesn't count for this job.
        let peak = self.peak;
        self.close().await;
        self.peak = peak;
      }
    }
    if self.page.is_none() {
      let page = self.start().await?;
      *self.page = Some(page);
    }
    self.load().await?;
    if self.view != View::EditableFeatureTree || self.page()?.signed_in {
      return Ok(());
    }
    // Anyone can see a public document, but not change it.
    let session = "return fetch('/api/users/sessioninfo').then(answer => answer.status)";
    if self.run(session, vec![]).await? != 200 {
      let driver = self.driver()?;
      let address = format!("{SITE}/signin");
      driver.goto(address).await.map_err(from_driver)?;
      sign_in::sign_in(self).await?;
      self.load().await?;
    }
    if let Some(page) = &mut *self.page {
      page.signed_in = true;
    }
    Ok(())
  }

  /// Go to the tab, and wait for its list. Signs in if Onshape asks for it.
  async fn load(&self) -> Result<()> {
    let ready = self.view.ready();
    for attempt in 0..2 {
      let driver = self.driver()?;
      driver.goto(self.tab.as_str()).await.map_err(from_driver)?;
      let state = self.wait(ready, vec![], PAGE_TIMEOUT).await?;
      match state.as_ref().and_then(Value::as_str) {
        Some("list") => return Ok(()),
        Some("sign in") if attempt == 0 => sign_in::sign_in(self).await?,
        Some("sign in") => return Err(failed("Onshape asks to sign in again and again")),
        Some(problem) => return Err(failed(problem)),
        None => {
          return Err(failed(
            "the tab didn't open. Check the document, workspace and element IDs",
          ));
        }
      }
    }
    unreachable!("the second attempt always returns")
  }

  async fn start(&self) -> Result<Page> {
    let settings = self.settings;
    if let Some(free) = memory::free_mb()
      && free < settings.max_mb
    {
      return Err(failed(format!(
        "only {free} MB of memory is free, and the browser may need {} MB. Close something, or \
         lower ONSHAPE_BROWSER_MAX_MB",
        settings.max_mb
      )));
    }
    std::fs::create_dir_all(&settings.profile)?;
    // It holds the sign-in.
    std::fs::set_permissions(&settings.profile, Permissions::from_mode(0o700))?;
    self.wait_for_profile().await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    drop(listener);
    let process = Command::new(&settings.driver)
      .arg(format!("--port={port}"))
      .stdin(Stdio::null())
      .stdout(Stdio::null())
      .stderr(Stdio::null())
      .process_group(0) // so that Ctrl-C lets the server close it properly
      .kill_on_drop(true)
      .spawn()
      .map_err(|error| {
        failed(format!(
          "ChromeDriver ({}) didn't start: {error}. Install it, or set CHROMEDRIVER to its path",
          settings.driver
        ))
      })?;
    let root = process.id().map_or(0, |id| id as i32);
    self.browser.process.store(root, Relaxed);
    let watch = Watch::start(root, settings.max_mb);
    let driver = self.connect(port).await;
    let driver = driver.inspect_err(|_| {
      watch.end();
      memory::kill(root);
    })?;
    Ok(Page {
      driver,
      process,
      watch,
      tab: self.tab.clone(),
      signed_in: false,
      last_used: Instant::now(),
    })
  }

  async fn connect(&self, port: u16) -> Result<WebDriver> {
    let mut capabilities = DesiredCapabilities::chrome();
    let profile = format!("--user-data-dir={}", self.settings.profile.display());
    let options = [
      "--headless=new",
      "--use-angle=swiftshader",
      "--enable-unsafe-swiftshader",
      "--window-size=800,1000",
      "--force-device-scale-factor=1",
      "--no-first-run",
      "--disable-extensions",
      "--disable-background-networking",
      "--disable-component-update",
      "--disable-sync",
      "--renderer-process-limit=1",
      &profile,
    ];
    let mut prepare = || {
      for option in options {
        capabilities.add_arg(option)?;
      }
      if let Some(chrome) = &self.settings.chrome {
        capabilities.set_binary(chrome)?;
      }
      // Onshape's sign-in only lasts until the browser closes, unless it opens as it was left.
      capabilities.add_experimental_option("prefs", json!({"session.restore_on_startup": 1}))
    };
    prepare().map_err(from_driver)?;

    let started = Instant::now();
    while TcpStream::connect(("127.0.0.1", port)).await.is_err() {
      if started.elapsed() > Duration::from_secs(15) {
        return Err(failed("ChromeDriver started, but doesn't answer"));
      }
      sleep(Duration::from_millis(100)).await;
    }
    let driver = WebDriver::builder(format!("http://127.0.0.1:{port}"), capabilities)
      .request_timeout(PAGE_TIMEOUT)
      .connect()
      .await
      .map_err(from_driver)?;
    let script = include_str!("no_drawing.js");
    let tools = driver.cdp();
    let added = tools
      .page()
      .add_script_to_evaluate_on_new_document(script)
      .await;
    added.map_err(from_driver)?;
    Ok(driver)
  }

  /// Wait while another server uses the browser's profile, since only one browser can.
  async fn wait_for_profile(&self) -> Result<()> {
    let lock = self.settings.profile.join("SingletonLock");
    let started = Instant::now();
    loop {
      // A link to a text such as "computer-1234", with the browser's process.
      let owner = std::fs::read_link(&lock).ok();
      let owner = owner.and_then(|owner| owner.to_str()?.rsplit_once('-')?.1.parse().ok());
      let Some(owner) = owner.filter(|owner| memory::is_running(*owner)) else {
        return Ok(());
      };
      if started.elapsed() > PROFILE_WAIT {
        return Err(failed(format!(
          "another Onshape MCP server is using the browser (process {owner}). Try again later"
        )));
      }
      sleep(Duration::from_millis(500)).await;
    }
  }

  async fn run(&self, script: &str, arguments: Vec<Value>) -> Result<Value> {
    let result = self.driver()?.execute(script, arguments).await;
    Ok(result.map_err(from_driver)?.json().clone())
  }

  /// Run a script until it returns something, or None if that takes too long.
  async fn wait(
    &self,
    script: &str,
    arguments: Vec<Value>,
    longest: Duration,
  ) -> Result<Option<Value>> {
    let started = Instant::now();
    loop {
      let value = self.run(script, arguments.clone()).await?;
      if !(value.is_null() || value == false) {
        return Ok(Some(value));
      }
      if started.elapsed() > longest {
        return Ok(None);
      }
      sleep(Duration::from_millis(200)).await;
    }
  }

  /// Wait for a script to return an element of the page.
  async fn element(
    &self,
    script: &str,
    arguments: Vec<Value>,
    longest: Duration,
  ) -> Result<Option<WebElement>> {
    let driver = self.driver()?;
    match self.wait(script, arguments, longest).await? {
      None => Ok(None),
      Some(value) => {
        let element = WebElement::from_json(value, driver.handle().clone());
        element.map(Some).map_err(from_driver)
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn never_allows_4_gb() {
    assert_eq!(memory_limit(None), 3500);
    assert_eq!(memory_limit(Some("2500")), 2500);
    assert_eq!(memory_limit(Some("8000")), 3900);
    assert_eq!(memory_limit(Some("a lot")), 3500);
  }
}
