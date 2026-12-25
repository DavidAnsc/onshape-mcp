//! The MCP side: lists the tools and passes calls on to them.

use std::sync::Arc;

use rmcp::ErrorData;
use rmcp::ServerHandler;
use rmcp::model::{
  CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
  ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::{RequestContext, RoleServer};

use crate::api::client::track_usage;
use crate::tools::{self, Context};
use crate::validate;

const INSTRUCTIONS: &str = include_str!("../instructions.txt");

pub fn load_tools() -> Vec<Tool> {
  serde_json::from_str(include_str!("../tools.json")).expect("tools.json is part of the program")
}

/// Cheap to copy, since every session gets its own.
#[derive(Clone)]
pub struct Server {
  tools: Arc<Vec<Tool>>,
  context: Arc<Context>,
}

impl Server {
  pub fn new(context: Context) -> Self {
    Self {
      tools: Arc::new(load_tools()),
      context: Arc::new(context),
    }
  }

  pub async fn run(&self, name: &str, arguments: Option<&tools::Args>) -> CallToolResult {
    let empty = tools::Args::new();
    let arguments = arguments.unwrap_or(&empty);
    let failed = |text: String| CallToolResult::error(vec![ContentBlock::text(text)]);
    if let Some(tool) = self.tools.iter().find(|tool| tool.name == name) {
      if let Err(problem) = validate::check(arguments, &tool.input_schema) {
        return failed(format!("Input validation error: {problem}"));
      }
      if !tools::has_browser_route(name, arguments)
        && let Err(error) = self.context.client.require_api()
      {
        return failed(error.to_string());
      }
    }
    match track_usage(name, tools::call(&self.context, name, arguments)).await {
      Ok(content) => CallToolResult::success(content),
      Err(error) => failed(error.to_string()),
    }
  }
}

impl ServerHandler for Server {
  fn get_info(&self) -> ServerConfig {
    ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
      .with_server_info(Implementation::new(
        "onshape-mcp",
        env!("CARGO_PKG_VERSION"),
      ))
      .with_instructions(INSTRUCTIONS)
  }

  async fn list_tools(
    &self,
    _request: Option<PaginatedRequestParams>,
    _context: RequestContext<RoleServer>,
  ) -> Result<ListToolsResult, ErrorData> {
    Ok(ListToolsResult::with_all_items(self.tools.to_vec()))
  }

  async fn call_tool(
    &self,
    request: CallToolRequestParams,
    _context: RequestContext<RoleServer>,
  ) -> Result<CallToolResponse, ErrorData> {
    Ok(
      self
        .run(&request.name, request.arguments.as_ref())
        .await
        .into(),
    )
  }
}
