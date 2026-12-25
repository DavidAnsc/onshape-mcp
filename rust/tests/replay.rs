//! Replays recorded Onshape exchanges or stages candidate fixtures for review.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::Response;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use futures_util::{StreamExt, stream};
use onshape_mcp::api::client::OnshapeClient;
use onshape_mcp::browser::Browser;
use onshape_mcp::server::{Server, load_tools};
use onshape_mcp::tools::Context;
use serde_json::{Map, Value, json};
use tokio::sync::Semaphore;

/// For the cases where Onshape doesn't answer. The others get as long as the real server does.
const TIMEOUT: Duration = Duration::from_secs(2);
/// Ignore rounding differences in the last digits.
const TOLERANCE: f64 = 1e-12;
/// How many pixels may differ, for edges that fall between two of them.
const PIXELS: f64 = 0.005;

struct Exchange {
  recorded: Value,
  used: bool,
  observed: Option<Value>,
}

struct Call {
  exchanges: Vec<Exchange>,
  problems: Vec<String>,
  stage: bool,
}

type Calls = Arc<Mutex<HashMap<String, Call>>>;

/// Expand references to shared fixture values.
fn restore(value: &mut Value, values: &[Value]) {
  if let Some(number) = value.get("$").and_then(Value::as_u64) {
    *value = values[number as usize].clone();
    return;
  }
  match value {
    Value::Array(items) => items.iter_mut().for_each(|item| restore(item, values)),
    Value::Object(items) => items.values_mut().for_each(|item| restore(item, values)),
    _ => {}
  }
}

fn same(a: &Value, b: &Value) -> bool {
  match (a, b) {
    (Value::Number(a), Value::Number(b)) => {
      let (a, b) = (a.as_f64().unwrap(), b.as_f64().unwrap());
      a == b || (a - b).abs() <= TOLERANCE * a.abs().max(b.abs()).max(1.0)
    }
    (Value::Array(a), Value::Array(b)) => {
      a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
    }
    (Value::Object(a), Value::Object(b)) => {
      a.len() == b.len()
        && a
          .iter()
          .all(|(key, a)| b.get(key).is_some_and(|b| same(a, b)))
    }
    _ => a == b,
  }
}

/// The parts of a query, sorted because their order doesn't matter to Onshape.
fn sorted(mut query: Vec<(String, String)>) -> Vec<(String, String)> {
  query.sort();
  query
}

fn matches(recorded: &Value, method: &Method, uri: &str, query: &Value, body: &Value) -> bool {
  let pairs = |value: &Value| {
    let pairs: Vec<(String, String)> = serde_json::from_value(value.clone()).unwrap();
    sorted(pairs)
  };
  recorded["method"] == method.as_str()
    && recorded["path"] == uri
    && pairs(&recorded["query"]) == pairs(query)
    && same(&recorded["body"], body)
}

fn respond(recorded: &Value) -> Response {
  let status = StatusCode::from_u16(recorded["status"].as_u64().unwrap() as u16).unwrap();
  let mut response = Response::builder().status(status);
  if let Some(wait) = recorded["retryAfter"].as_str() {
    response = response.header("Retry-After", wait);
  }
  let body = match recorded["base64"].as_str() {
    Some(data) => STANDARD.decode(data).unwrap(),
    None => serde_json::to_vec(&recorded["json"]).unwrap(),
  };
  response.body(Body::from(body)).unwrap()
}

/// Answer with the first unused recorded exchange that has the same request.
async fn answer(
  State(calls): State<Calls>,
  method: Method,
  uri: Uri,
  headers: HeaderMap,
  body: Bytes,
) -> Response {
  let (id, path) = uri.path()[1..].split_once('/').unwrap();
  let path = format!("/{path}");
  let url = reqwest::Url::parse(&format!("http://x{uri}")).unwrap();
  let query: Vec<_> = url.query_pairs().into_owned().collect();
  let query = json!(query);
  let body = if body.is_empty() {
    Value::Null
  } else {
    serde_json::from_slice(&body).unwrap()
  };
  let found = {
    let mut calls = calls.lock().unwrap();
    let call = calls.get_mut(id).unwrap();
    if headers
      .get("Authorization")
      .and_then(|value| value.to_str().ok())
      != Some("Basic a2V5OnNlY3JldA==")
    {
      call
        .problems
        .push("incorrect Onshape authorization header".into());
    }
    let mut exchanges = call.exchanges.iter_mut();
    let found = exchanges.find(|e| !e.used && matches(&e.recorded, &method, &path, &query, &body));
    match found {
      Some(found) => {
        found.used = true;
        if call.stage {
          let mut observed = found.recorded.clone();
          observed["query"] = query;
          if !body.is_null() {
            observed["body"] = body;
          }
          found.observed = Some(observed);
        }
        found.recorded.clone()
      }
      None => {
        let mut body = body.to_string();
        body.truncate(body.floor_char_boundary(1500));
        let request = format!("unexpected request: {method} {path} {query} {body}");
        call.problems.push(request);
        json!({"status": 418, "json": {}})
      }
    }
  };
  if found["status"] == 0 {
    tokio::time::sleep(TIMEOUT * 30).await;
  }
  respond(&found)
}

fn pixels(png: &[u8]) -> (u32, u32, Vec<u8>) {
  let mut reader = png::Decoder::new(std::io::Cursor::new(png))
    .read_info()
    .unwrap();
  let mut data = vec![0; reader.output_buffer_size().unwrap()];
  let info = reader.next_frame(&mut data).unwrap();
  data.truncate(info.buffer_size());
  (info.width, info.height, data)
}

/// Compare base64 text of files or images.
fn compare_data(what: &str, expected: &str, got: &str) -> Option<String> {
  if expected == got {
    return None;
  }
  let (expected, got) = (
    STANDARD.decode(expected).unwrap(),
    STANDARD.decode(got).unwrap(),
  );
  if !(expected.starts_with(b"\x89PNG") && got.starts_with(b"\x89PNG")) {
    return Some(format!("{what} has other contents"));
  }
  let ((width, height, expected), (w, h, got)) = (pixels(&expected), pixels(&got));
  if (width, height) != (w, h) {
    return Some(format!("{what} is {w} x {h} instead of {width} x {height}"));
  }
  let channels = expected.len() / (width * height) as usize;
  let pairs = expected.chunks(channels).zip(got.chunks(channels));
  let close = |a: &[u8], b: &[u8]| a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 2);
  let different = pairs.filter(|(a, b)| !close(a, b)).count();
  let share = different as f64 / (width * height) as f64;
  (share > PIXELS).then(|| format!("{what}: {:.2}% of the pixels differ", share * 100.0))
}

fn compare_result(expected: &Value, got: &Value) -> Vec<String> {
  let mut problems = Vec::new();
  if expected["isError"] != got["isError"] {
    problems.push(format!("isError is {}", got["isError"]));
  }
  let (expected, got) = (
    expected["content"].as_array().unwrap(),
    got["content"].as_array().unwrap(),
  );
  if expected.len() != got.len() {
    problems.push(format!(
      "{} blocks instead of {}: {got:?}",
      got.len(),
      expected.len()
    ));
  }
  for (expected, got) in expected.iter().zip(got) {
    match (expected["image"].as_str(), got["image"].as_str()) {
      (Some(expected), Some(got)) => problems.extend(compare_data("the image", expected, got)),
      _ if expected == got => {}
      _ => problems.push(format!(
        "--- expected\n{}\n--- got\n{}",
        show(expected),
        show(got)
      )),
    }
  }
  problems
}

fn show(block: &Value) -> &str {
  block["text"].as_str().unwrap_or("(an image)")
}

fn read_files(folder: &Path) -> BTreeMap<String, String> {
  let mut files = BTreeMap::new();
  let mut folders = vec![folder.to_path_buf()];
  while let Some(next) = folders.pop() {
    for entry in std::fs::read_dir(next).unwrap() {
      let path = entry.unwrap().path();
      if path.is_dir() {
        folders.push(path);
      } else {
        let name = path.strip_prefix(folder).unwrap().display().to_string();
        files.insert(name, STANDARD.encode(std::fs::read(&path).unwrap()));
      }
    }
  }
  files
}

fn times_out(case: &Value) -> bool {
  let exchanges = case["exchanges"].as_array().unwrap();
  exchanges.iter().any(|exchange| exchange["status"] == 0)
}

/// Run one case and return what is different from the recording.
async fn replay(
  calls: Calls,
  host: String,
  id: String,
  tool: String,
  mut case: Value,
  stage: bool,
) -> Result<Option<Value>, Vec<String>> {
  let timeout = if times_out(&case) {
    TIMEOUT
  } else {
    Duration::from_secs(30)
  };
  let exchanges = case["exchanges"].take();
  let exchanges = exchanges.as_array().unwrap().iter().cloned();
  let call = Call {
    exchanges: exchanges
      .map(|recorded| Exchange {
        recorded,
        used: false,
        observed: None,
      })
      .collect(),
    problems: Vec::new(),
    stage,
  };
  calls.lock().unwrap().insert(id.clone(), call);

  let folder = tempfile::tempdir().unwrap();
  let root = folder.path().canonicalize().unwrap();
  let tmp = root.display().to_string();
  let existing = case["existing"].as_object().into_iter().flatten();
  for (name, text) in existing {
    std::fs::write(root.join(name), text.as_str().unwrap()).unwrap();
  }
  let arguments = case["arguments"].to_string().replace("{tmp}", &tmp);
  let arguments: Map<String, Value> = serde_json::from_str(&arguments).unwrap();
  let base = format!("{host}/{id}");
  let server = Server::new(Context {
    client: OnshapeClient::new("key", "secret", &base, timeout).unwrap(),
    heavy: Semaphore::new(1),
    export_waits: vec![Duration::ZERO; 6],
    exports: Default::default(),
    models: Default::default(),
    browser: Arc::new(Browser::new(None)),
  });
  let result = server.run(&tool, Some(&arguments)).await;
  let mut result = serde_json::to_value(result).unwrap();
  let tidy = |text: &str| {
    let text = text.replace(&base, "https://cad.onshape.com");
    text.replace(&tmp, "{tmp}")
  };
  for block in result["content"].as_array_mut().unwrap() {
    *block = match block["data"].as_str() {
      Some(data) => json!({"image": data}),
      None => json!({"text": tidy(block["text"].as_str().unwrap())}),
    };
  }

  let mut problems = Vec::new();
  let mut call = calls.lock().unwrap().remove(&id).unwrap();
  problems.append(&mut call.problems);
  for unused in call.exchanges.iter().filter(|exchange| !exchange.used) {
    let mut request = unused.recorded.clone();
    for key in ["json", "base64"] {
      request.as_object_mut().unwrap().remove(key);
    }
    let mut request = request.to_string();
    request.truncate(request.floor_char_boundary(1500));
    problems.push(format!("missing request: {request}"));
  }
  let files = read_files(&root);
  if stage {
    if problems.is_empty() {
      case["exchanges"] = json!(
        call
          .exchanges
          .into_iter()
          .map(|e| e.observed.unwrap())
          .collect::<Vec<_>>()
      );
      case["result"] = result;
      if files.is_empty() {
        case.as_object_mut().unwrap().remove("files");
      } else {
        case["files"] = json!(files);
      }
      return Ok(Some(case));
    }
    return Err(problems);
  }

  problems.extend(compare_result(&case["result"], &result));
  let expected: BTreeMap<String, String> =
    serde_json::from_value(case["files"].take()).unwrap_or_default();
  if files.keys().ne(expected.keys()) {
    problems.push(format!("files are {:?}", files.keys()));
  }
  for (name, data) in &expected {
    problems.extend(
      files
        .get(name)
        .and_then(|got| compare_data(name, data, got)),
    );
  }
  if problems.is_empty() {
    Ok(None)
  } else {
    Err(problems)
  }
}

#[tokio::test(flavor = "multi_thread")]
async fn replays_recorded_tools() {
  run_cases(None).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "writes candidate fixtures for review"]
async fn record_candidates() {
  let stage =
    PathBuf::from(std::env::var_os("RECORD_TO").expect("set RECORD_TO to a new directory"));
  assert!(
    !std::env::var("CASE").unwrap_or_default().is_empty(),
    "set CASE to select fixtures"
  );
  run_cases(Some(stage)).await;
}

async fn run_cases(stage: Option<PathBuf>) {
  let calls = Calls::default();
  let app = Router::new().fallback(answer).with_state(calls.clone());
  // Several ports, because each can only have 128 connections waiting on macOS.
  let mut hosts = Vec::new();
  for _ in 0..16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    hosts.push(format!("http://{}", listener.local_addr().unwrap()));
    let app = app.clone();
    tokio::spawn(async move { axum::serve(listener, app).await });
  }

  // Only the cases whose name contains this, such as "rename_item / tab"
  let only = std::env::var("CASE").unwrap_or_default();
  let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../parity/cases");
  let source = stage
    .as_ref()
    .and_then(|_| std::env::var_os("RECORD_FROM"))
    .map(PathBuf::from);
  let mut jobs = Vec::new();
  let mut waiting = Vec::new();
  for tool in load_tools() {
    let name = format!("{}.json", tool.name);
    let fallback = folder.join(&name);
    let override_path = source.as_ref().map(|source| source.join(name));
    let path = override_path
      .as_ref()
      .filter(|path| path.is_file())
      .unwrap_or(&fallback);
    let text = std::fs::read_to_string(path)
      .unwrap_or_else(|_| panic!("{} has no recorded cases", tool.name));
    let mut recorded: Value = serde_json::from_str(&text).unwrap();
    let values = recorded["values"].take();
    let values = values.as_array().unwrap();
    for (number, case) in recorded["cases"]
      .as_array_mut()
      .unwrap()
      .iter_mut()
      .enumerate()
    {
      let name = format!("{} / {}", tool.name, case["name"].as_str().unwrap());
      if !name.contains(&only) {
        continue;
      }
      restore(case, values);
      let id = format!("{}-{number}", tool.name);
      let (calls, host) = (calls.clone(), hosts[number % hosts.len()].clone());
      let list = if times_out(case) {
        &mut waiting
      } else {
        &mut jobs
      };
      let case = replay(
        calls,
        host,
        id,
        tool.name.to_string(),
        case.take(),
        stage.is_some(),
      );
      let tool = tool.name.to_string();
      list.push(async move { (tool, number, name, tokio::spawn(case).await) });
    }
  }
  let count = jobs.len() + waiting.len();
  assert!(count > 0, "no fixtures match {only:?}");
  let mut results: Vec<_> = stream::iter(jobs).buffered(64).collect().await;
  results.extend(
    stream::iter(waiting)
      .buffered(100)
      .collect::<Vec<_>>()
      .await,
  );
  let mut failed = 0;
  let mut candidates = BTreeMap::<String, BTreeMap<usize, Value>>::new();
  for (tool, number, name, result) in results {
    match result.unwrap_or_else(|error| Err(vec![error.to_string()])) {
      Ok(Some(candidate)) => {
        candidates
          .entry(tool)
          .or_default()
          .insert(number, candidate);
      }
      Ok(None) => {}
      Err(problems) => {
        failed += 1;
        println!("\n===== {name}\n{}", problems.join("\n"));
      }
    }
  }
  assert_eq!(failed, 0, "of {count} cases are different");
  if let Some(stage) = stage {
    std::fs::create_dir(&stage).expect("RECORD_TO must name a new directory");
    for (tool, cases) in candidates {
      let fixture = json!({"values": [], "cases": cases.into_values().collect::<Vec<_>>()});
      let text = serde_json::to_string_pretty(&fixture).unwrap();
      std::fs::write(stage.join(format!("{tool}.json")), format!("{text}\n")).unwrap();
    }
  }
}
