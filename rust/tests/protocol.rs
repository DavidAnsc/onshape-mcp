use std::collections::BTreeSet;
use std::process::Stdio;
use std::time::{Duration, Instant};

use reqwest::{Client, Response, StatusCode};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

const VERSION: &str = "2025-11-25";
const ACCEPT: &str = "application/json, text/event-stream";
const SESSION: &str = "mcp-session-id";
const DEADLINE: Duration = Duration::from_secs(60);

fn server() -> Command {
  let mut command = Command::new(env!("CARGO_BIN_EXE_onshape-mcp"));
  command
    .kill_on_drop(true)
    .env_clear()
    .envs(std::env::vars_os().filter(|(name, _)| name == "LLVM_PROFILE_FILE"))
    .env("ONSHAPE_ACCESS_KEY", "test")
    .env("ONSHAPE_SECRET_KEY", "test");
  command
}

fn initialize() -> Value {
  request(
    1,
    "initialize",
    json!({
      "protocolVersion": VERSION,
      "capabilities": {},
      "clientInfo": {"name": "onshape-mcp-test", "version": "1"}
    }),
  )
}

fn request(id: u32, method: &str, params: Value) -> Value {
  json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

fn initialized() -> Value {
  json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
}

fn check_info(info: &Value) {
  assert_eq!(info["serverInfo"]["name"], "onshape-mcp");
  assert_eq!(info["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));
  assert_eq!(info["protocolVersion"], VERSION);
  assert!(
    info["instructions"]
      .as_str()
      .is_some_and(|text| !text.is_empty())
  );
}

fn check_tools(result: &Value) {
  let actual: BTreeSet<_> = result["tools"]
    .as_array()
    .unwrap()
    .iter()
    .map(|tool| tool["name"].as_str().unwrap())
    .collect();
  let tools = onshape_mcp::server::load_tools();
  let expected: BTreeSet<_> = tools.iter().map(|tool| tool.name.as_ref()).collect();
  assert_eq!(actual, expected);
}

fn invalid_call() -> Value {
  request(
    3,
    "tools/call",
    json!({"name": "list_documents", "arguments": {"limit": "x"}}),
  )
}

fn check_validation(result: &Value) {
  assert_eq!(result["isError"], true);
  assert!(
    result["content"][0]["text"]
      .as_str()
      .unwrap()
      .contains("Input validation error")
  );
}

struct Pipe {
  input: ChildStdin,
  output: BufReader<ChildStdout>,
}

impl Pipe {
  fn start(directory: &std::path::Path, base: &str, api_enabled: bool) -> (Child, Self) {
    let mut command = server();
    if api_enabled {
      command.env("ONSHAPE_API_ENABLED", "1");
    }
    let mut child = command
      .current_dir(directory)
      .env("ONSHAPE_BASE_URL", base)
      .stdin(Stdio::piped())
      .stdout(Stdio::piped())
      .spawn()
      .unwrap();
    let input = child.stdin.take().unwrap();
    let output = BufReader::new(child.stdout.take().unwrap());
    (child, Self { input, output })
  }

  async fn send(&mut self, message: Value) {
    self
      .input
      .write_all(format!("{message}\n").as_bytes())
      .await
      .unwrap();
  }

  async fn call(&mut self, message: Value) -> Value {
    let id = message["id"].clone();
    self.send(message).await;
    let mut line = String::new();
    tokio::time::timeout(DEADLINE, self.output.read_line(&mut line))
      .await
      .unwrap()
      .unwrap();
    result(serde_json::from_str(&line).unwrap(), &id)
  }
}

fn result(reply: Value, id: &Value) -> Value {
  assert_eq!(&reply["id"], id, "{reply}");
  assert!(reply.get("error").is_none(), "{reply}");
  reply["result"].clone()
}

async fn wait(child: &mut Child) {
  let status = tokio::time::timeout(DEADLINE, child.wait())
    .await
    .unwrap()
    .unwrap();
  assert!(status.success(), "{status}");
}

#[tokio::test]
async fn stdio_serves_tools() {
  let directory = tempfile::tempdir().unwrap();
  let (mut child, mut pipe) = Pipe::start(directory.path(), "http://127.0.0.1:1", false);
  check_info(&pipe.call(initialize()).await);
  pipe.send(initialized()).await;
  check_tools(&pipe.call(request(2, "tools/list", json!({}))).await);
  check_validation(&pipe.call(invalid_call()).await);
  let calls = [
    ("list_documents", json!({"sortBy": "createdAt"})),
    ("create_document", json!({"name": "Test"})),
    (
      "eval_featurescript",
      json!({"documentId": "d", "workspaceId": "w", "elementId": "e", "script": "s"}),
    ),
    (
      "get_face_coordinate_system",
      json!({"documentId": "d", "workspaceId": "w", "elementId": "e", "instanceId": "i", "faceId": "f"}),
    ),
    (
      "apply_folders",
      json!({"documentId": "d", "workspaceId": "w", "elementId": "e", "elementType": "PARTSTUDIO", "create": [{"name": "Hardware", "itemIds": ["feature"]}]}),
    ),
    (
      "download_export",
      json!({"translationId": "t", "outputPath": directory.path().join("model.step")}),
    ),
  ];
  for (index, (name, arguments)) in calls.into_iter().enumerate() {
    let call = request(
      4 + index as u32,
      "tools/call",
      json!({"name": name, "arguments": arguments}),
    );
    let result = pipe.call(call).await;
    let message = result["content"][0]["text"].as_str().unwrap();
    assert!(
      message.contains("ONSHAPE_API_ENABLED=1"),
      "{name}: {message}"
    );
  }
  assert!(!directory.path().join("model.step").exists());
  drop(pipe);
  wait(&mut child).await;
}

async fn start_http(directory: &std::path::Path) -> (Child, String) {
  let mut child = server()
    .current_dir(directory)
    .args(["--http", "--port", "0"])
    .env("ONSHAPE_MCP_PATH", "/test/mcp")
    .env("ONSHAPE_MCP_ALLOWED_HOSTS", "allowed.example")
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
  let stderr = child.stderr.take().unwrap();
  let mut stderr = BufReader::new(stderr);
  let address = tokio::time::timeout(DEADLINE, async {
    let mut line = String::new();
    loop {
      assert!(
        stderr.read_line(&mut line).await.unwrap() > 0,
        "server did not start"
      );
      if let Some(address) = line.trim().strip_prefix("INFO Listening on ") {
        break address.to_string();
      }
      eprint!("{line}");
      line.clear();
    }
  })
  .await
  .unwrap();
  tokio::spawn(async move {
    let mut lines = stderr.lines();
    while let Ok(Some(line)) = lines.next_line().await {
      eprintln!("{line}");
    }
  });
  (child, format!("http://{address}"))
}

async fn stop_http(child: &mut Child) {
  // SAFETY: this is the PID of the live child owned by this test.
  assert_eq!(
    unsafe { libc::kill(child.id().unwrap() as i32, libc::SIGTERM) },
    0
  );
  wait(child).await;
}

fn http_client() -> Client {
  Client::builder()
    .no_proxy()
    .timeout(DEADLINE)
    .build()
    .unwrap()
}

async fn http_post(
  client: &Client,
  url: &str,
  host: Option<&str>,
  session: Option<&str>,
  message: Value,
) -> Response {
  let mut request = client.post(url).header("accept", ACCEPT).json(&message);
  if let Some(host) = host {
    request = request.header("host", host);
  }
  if let Some(session) = session {
    request = request
      .header(SESSION, session)
      .header("mcp-protocol-version", VERSION);
  }
  request.send().await.unwrap()
}

async fn http_result(response: Response, id: u32) -> Value {
  let response = response.error_for_status().unwrap();
  let sse = response.headers()["content-type"]
    .to_str()
    .unwrap()
    .starts_with("text/event-stream");
  let text = response.text().await.unwrap();
  let reply = if sse {
    text
      .lines()
      .filter_map(|line| line.strip_prefix("data:"))
      .filter_map(|data| serde_json::from_str::<Value>(data.trim()).ok())
      .find(|message| message["id"] == id)
      .unwrap_or_else(|| panic!("missing response to {id}: {text}"))
  } else {
    serde_json::from_str(&text).unwrap()
  };
  result(reply, &json!(id))
}

async fn http_sessions(benchmark: bool) {
  let directory = tempfile::tempdir().unwrap();
  let (mut child, base) = start_http(directory.path()).await;
  let url = format!("{base}/test/mcp");
  let client = http_client();
  let pid = child.id().unwrap();
  if benchmark {
    println!("HTTP idle: {:.1} MiB RSS", rss(pid));
  }
  let mut sessions = BTreeSet::new();
  for count in 1..=10 {
    let response = http_post(&client, &url, Some("allowed.example"), None, initialize()).await;
    let session = response.headers()[SESSION].to_str().unwrap().to_string();
    assert!(sessions.insert(session.clone()));
    check_info(&http_result(response, 1).await);
    let response = http_post(&client, &url, None, Some(&session), initialized()).await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    if benchmark && [1, 3, 10].contains(&count) {
      println!("HTTP {count} sessions: {:.1} MiB RSS", rss(pid));
    }
  }
  let calls = sessions.iter().map(|session| async {
    let response = http_post(
      &client,
      &url,
      None,
      Some(session),
      request(2, "tools/list", json!({})),
    )
    .await;
    check_tools(&http_result(response, 2).await);
    let response = http_post(&client, &url, None, Some(session), invalid_call()).await;
    check_validation(&http_result(response, 3).await);
  });
  futures_util::future::join_all(calls).await;
  let wrong_path = http_post(&client, &format!("{base}/mcp"), None, None, initialize()).await;
  assert_eq!(wrong_path.status(), StatusCode::NOT_FOUND);
  let blocked = http_post(&client, &url, Some("blocked.example"), None, initialize()).await;
  assert_eq!(blocked.status(), StatusCode::FORBIDDEN);
  for session in sessions {
    let response = client
      .delete(&url)
      .header(SESSION, session)
      .header("mcp-protocol-version", VERSION)
      .send()
      .await
      .unwrap();
    assert!(response.status().is_success(), "{}", response.status());
  }
  stop_http(&mut child).await;
}

#[tokio::test]
async fn http_serves_concurrent_sessions() {
  http_sessions(false).await;
}

#[tokio::test]
#[ignore = "memory benchmark"]
async fn benchmark_http_sessions() {
  http_sessions(true).await;
}

fn rss(pid: u32) -> f64 {
  let output = std::process::Command::new("/bin/ps")
    .args(["-o", "rss=", "-p", &pid.to_string()])
    .output()
    .unwrap();
  assert!(output.status.success());
  String::from_utf8(output.stdout)
    .unwrap()
    .trim()
    .parse::<f64>()
    .unwrap()
    / 1024.0
}

fn sphere(steps: usize) -> Value {
  let point = |i: usize, j: usize| {
    let a = std::f64::consts::TAU * (i % steps) as f64 / steps as f64;
    let b = 0.01 + (std::f64::consts::PI - 0.02) * j as f64 / steps as f64;
    [
      0.05 * a.cos() * b.sin(),
      0.05 * a.sin() * b.sin(),
      0.05 * b.cos(),
    ]
  };
  let vector = |p: [f64; 3]| json!({"x": p[0], "y": p[1], "z": p[2]});
  let faces: Vec<_> = (0..steps)
    .map(|i| {
      let facets: Vec<_> = (0..steps)
        .flat_map(|j| {
          let [a, b, c, d] = [
            point(i, j),
            point(i + 1, j),
            point(i + 1, j + 1),
            point(i, j + 1),
          ];
          [[a, c, b], [a, d, c]].map(|corners| {
            let normal =
              std::array::from_fn(|axis| corners.iter().map(|p| p[axis]).sum::<f64>() * 6.6);
            json!({"normal": vector(normal), "vertices": corners.map(vector)})
          })
        })
        .collect();
      json!({"id": format!("F{i}"), "facets": facets})
    })
    .collect();
  json!({"bodies": [{"id": "P1", "bodyType": "solid", "faces": faces}]})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "memory benchmark"]
async fn benchmark_section() {
  let triangles: usize = std::env::var("TRIANGLES").map_or(20000, |value| value.parse().unwrap());
  let steps = (triangles / 2).isqrt();
  assert!(steps >= 3, "TRIANGLES must be at least 18");
  let data = axum::body::Bytes::from(serde_json::to_vec(&sphere(steps)).unwrap());
  let app = axum::Router::new().fallback(move || {
    let data = data.clone();
    async move { data }
  });
  let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
  let base = format!("http://{}", listener.local_addr().unwrap());
  tokio::spawn(async { axum::serve(listener, app).await.unwrap() });

  let directory = tempfile::tempdir().unwrap();
  let (mut child, mut pipe) = Pipe::start(directory.path(), &base, true);
  check_info(&pipe.call(initialize()).await);
  pipe.send(initialized()).await;
  check_tools(&pipe.call(request(2, "tools/list", json!({}))).await);
  let pid = child.id().unwrap();
  let idle = rss(pid);
  let start = Instant::now();
  let mut peak = idle;
  let result = {
    let render = pipe.call(request(
      3,
      "tools/call",
      json!({
        "name": "capture_section_screenshot",
        "arguments": {"documentId": "d", "workspaceId": "w", "elementId": "e", "plane": "Right"}
      }),
    ));
    tokio::pin!(render);
    let mut samples = tokio::time::interval(Duration::from_millis(25));
    loop {
      tokio::select! {
        result = &mut render => break result,
        _ = samples.tick() => peak = peak.max(rss(pid)),
      }
    }
  };
  let seconds = start.elapsed().as_secs_f64();
  assert_ne!(result["isError"], true, "{result}");
  assert!(
    result["content"]
      .as_array()
      .unwrap()
      .iter()
      .any(|block| block["type"] == "image")
  );
  let after = rss(pid);
  println!(
    "{} triangles: {idle:.1} MiB idle RSS, {:.1} MiB sampled peak RSS, {after:.1} MiB after, {:.2} s",
    steps * steps * 2,
    peak.max(after),
    seconds
  );
  drop(pipe);
  wait(&mut child).await;
}
