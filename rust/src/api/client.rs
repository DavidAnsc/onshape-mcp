//! Onshape REST client. Never logs request or response bodies: they can be tens of megabytes.

use std::cell::Cell;
use std::future::Future;
use std::io::{self, BufReader, Read};
use std::path::Path;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use futures_util::StreamExt;
use reqwest::{Method, RequestBuilder, Response, redirect};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::{Semaphore, mpsc};

use crate::error::{Error, Result, file_error};

/// How many responses with geometry to read at once, since they are large.
const MAX_GEOMETRY_REQUESTS: usize = 4;
/// Parts of a response that may wait to be parsed.
const WAITING_CHUNKS: usize = 4;

pub type Params<'a> = &'a [(&'a str, String)];

#[derive(Clone, Copy, Default)]
struct Usage {
  attempts: usize,
  counted: usize,
}

tokio::task_local! {
  static USAGE: Cell<Usage>;
}

pub(crate) async fn track_usage<T>(tool: &str, call: impl Future<Output = T>) -> T {
  USAGE
    .scope(Cell::default(), async {
      let result = call.await;
      let usage = USAGE.with(Cell::get);
      crate::log::debug(&format!(
        "{tool}: {} Onshape API request(s), {} successful or redirected",
        usage.attempts, usage.counted
      ));
      result
    })
    .await
}

pub struct OnshapeClient {
  base_url: String,
  authorization: Option<String>,
  http: reqwest::Client,
  files: reqwest::Client,
  geometry: Semaphore,
}

impl OnshapeClient {
  /// `timeout` is for each answer to start; exports get ten times as long.
  pub fn new(
    access_key: &str,
    secret_key: &str,
    base_url: &str,
    timeout: Duration,
  ) -> Result<Self> {
    Self::with_credentials(Some((access_key, secret_key)), base_url, timeout)
  }

  pub fn with_credentials(
    credentials: Option<(&str, &str)>,
    base_url: &str,
    timeout: Duration,
  ) -> Result<Self> {
    let client = |timeout: Duration, redirects: redirect::Policy| {
      reqwest::Client::builder()
        .connect_timeout(timeout)
        .read_timeout(timeout)
        .redirect(redirects)
        .build()
        .map_err(transport_error)
    };
    Ok(Self {
      base_url: base_url.trim_end_matches('/').into(),
      authorization: credentials.map(|(access_key, secret_key)| {
        format!(
          "Basic {}",
          STANDARD.encode(format!("{access_key}:{secret_key}"))
        )
      }),
      http: client(timeout, redirect::Policy::none())?,
      // Exports can be large. A redirect to another host doesn't get the credentials.
      files: client(timeout * 10, redirect::Policy::limited(20))?,
      geometry: Semaphore::new(MAX_GEOMETRY_REQUESTS),
    })
  }

  pub(crate) fn require_api(&self) -> Result<&str> {
    self.authorization.as_deref().ok_or_else(|| {
      Error::other(
        "ApiDisabled",
        "This operation needs the Onshape API. Set ONSHAPE_API_ENABLED=1 and configure both API keys on the server to allow API calls.",
      )
    })
  }

  pub(crate) fn api_enabled(&self) -> bool {
    self.authorization.is_some()
  }

  async fn send(
    &self,
    method: Method,
    path: &str,
    params: Params<'_>,
    data: Option<&Value>,
  ) -> Result<Response> {
    let mut request = self
      .http
      .request(method.clone(), format!("{}{path}", self.base_url))
      .header("Accept", "application/json;charset=UTF-8; qs=0.09");
    if !params.is_empty() {
      request = request.query(params);
    }
    if method == Method::POST {
      request = request.header("Content-Type", "application/json;charset=UTF-8; qs=0.09");
    }
    if let Some(data) = data {
      request = request.body(data.to_string());
    }
    self.run(method, path, request).await
  }

  async fn run(&self, method: Method, path: &str, request: RequestBuilder) -> Result<Response> {
    let authorization = self.require_api()?;
    let _ = USAGE.try_with(|usage| {
      let mut current = usage.get();
      current.attempts += 1;
      usage.set(current);
    });
    let result = request.header("Authorization", authorization).send().await;
    let response = result.map_err(|error| {
      let error = transport_error(error);
      crate::log::error(&format!("{method} {path}: {}", error.kind()));
      error
    })?;
    let status = response.status();
    if status.is_success() || status.is_redirection() {
      let _ = USAGE.try_with(|usage| {
        let mut current = usage.get();
        current.counted += 1;
        usage.set(current);
      });
    }
    if status.is_success() {
      crate::log::debug(&format!("{method} {path}: {}", status.as_u16()));
      return Ok(response);
    }
    crate::log::error(&format!("{method} {path}: {}", status.as_u16()));
    let retry_after = response.headers().get("Retry-After");
    let retry_after = retry_after
      .and_then(|value| value.to_str().ok())
      .map(String::from);
    let url = response.url().to_string();
    let body = response.text().await.unwrap_or_default();
    Err(Error::Http {
      status: status.as_u16(),
      url,
      body,
      retry_after,
    })
  }

  pub async fn get(&self, path: &str, params: Params<'_>) -> Result<Value> {
    let response = self.send(Method::GET, path, params, None).await?;
    parse(&response.bytes().await.map_err(transport_error)?)
  }

  pub async fn post(&self, path: &str, data: Option<&Value>, params: Params<'_>) -> Result<Value> {
    let response = self.send(Method::POST, path, params, data).await?;
    parse_or_empty(&response.bytes().await.map_err(transport_error)?)
  }

  pub async fn delete(&self, path: &str) -> Result<Value> {
    let response = self.send(Method::DELETE, path, &[], None).await?;
    parse_or_empty(&response.bytes().await.map_err(transport_error)?)
  }

  /// Read a large response while it downloads, without ever holding all of its text.
  pub async fn get_streamed<T: DeserializeOwned + Send + 'static>(
    &self,
    path: &str,
    params: Params<'_>,
  ) -> Result<T> {
    let _permit = self.geometry.acquire().await.expect("never closed");
    let response = self.send(Method::GET, path, params, None).await?;
    let (sender, receiver) = mpsc::channel(WAITING_CHUNKS);
    let parsing = tokio::task::spawn_blocking(move || {
      serde_json::from_reader(BufReader::new(ChunkReader {
        receiver,
        chunk: Default::default(),
      }))
      .map_err(|error| Error::value(error.to_string()))
    });
    let mut chunks = response.bytes_stream();
    let mut failure = None;
    while let Some(chunk) = chunks.next().await {
      let chunk = chunk.map_err(|error| {
        failure = Some(transport_error(error));
        io::Error::other("the download stopped")
      });
      let failed = chunk.is_err();
      // Sending only fails if parsing has already stopped with an error of its own.
      if sender.send(chunk).await.is_err() || failed {
        break;
      }
    }
    drop(sender);
    let parsed = parsing
      .await
      .map_err(|error| Error::other("RuntimeError", error.to_string()))?;
    failure.map_or(parsed, Err)
  }

  /// Download a file straight to disk, returning its size in bytes. Never overwrites a file.
  pub async fn download(&self, path: &str, output: &Path) -> Result<u64> {
    use tokio::io::AsyncWriteExt;

    let request = self
      .files
      .get(format!("{}{path}", self.base_url))
      .header("Accept", "*/*");
    let response = self.run(Method::GET, path, request).await?;
    let mut chunks = response.bytes_stream();
    let mut file = tokio::fs::File::create_new(output)
      .await
      .map_err(|error| file_error(error, output))?;
    let saved = async {
      let mut size = 0;
      while let Some(chunk) = chunks.next().await {
        let chunk = chunk.map_err(transport_error)?;
        size += chunk.len() as u64;
        file.write_all(&chunk).await?;
      }
      file.flush().await?;
      Ok(size)
    }
    .await;
    if saved.is_err() {
      // Half a file would look like a finished one.
      tokio::fs::remove_file(output).await?;
    }
    saved
  }
}

fn parse(body: &[u8]) -> Result<Value> {
  serde_json::from_slice(body).map_err(|_| {
    Error::other(
      "JSONDecodeError",
      "Expecting value: line 1 column 1 (char 0)",
    )
  })
}

fn parse_or_empty(body: &[u8]) -> Result<Value> {
  if body.is_empty() {
    Ok(Value::Object(Default::default()))
  } else {
    parse(body)
  }
}

fn transport_error(error: reqwest::Error) -> Error {
  if error.is_timeout() {
    return Error::other(
      if error.is_connect() {
        "ConnectTimeout"
      } else {
        "ReadTimeout"
      },
      "",
    );
  }
  if error.is_connect() {
    return Error::other("ConnectError", "All connection attempts failed");
  }
  Error::other("ReadError", error.without_url().to_string())
}

/// Lets the parser, which isn't async, wait for the next part of a download.
struct ChunkReader<B> {
  receiver: mpsc::Receiver<io::Result<B>>,
  chunk: io::Cursor<Vec<u8>>,
}

impl<B: AsRef<[u8]>> Read for ChunkReader<B> {
  fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
    loop {
      let size = self.chunk.read(buffer)?;
      if size > 0 || buffer.is_empty() {
        return Ok(size);
      }
      match self.receiver.blocking_recv() {
        Some(chunk) => self.chunk = io::Cursor::new(chunk?.as_ref().to_vec()),
        None => return Ok(0),
      }
    }
  }
}
