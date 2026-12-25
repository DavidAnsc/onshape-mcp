//! Tools for Variable Studios.

use super::{Args, Context, ids};
use crate::api::variables::VariableManager;
use crate::error::Result;
use crate::json::{Json, truthy};
use crate::pyfmt;

pub async fn create_studio(context: &Context, args: &Args) -> Result<String> {
  let name = args.need_text("name")?;
  let (did, wid) = (
    args.need_text("documentId")?,
    args.need_text("workspaceId")?,
  );
  let manager = VariableManager(&context.client);
  let result = manager.create_variable_studio(did, wid, name).await?;
  Ok(format!(
    "Created Variable Studio '{name}'. Element ID: {}",
    result.shown("id", "unknown")
  ))
}

pub async fn get(context: &Context, args: &Args) -> Result<String> {
  let ids = ids(args)?;
  let variables = if context.client.api_enabled() {
    VariableManager(&context.client).get_variables(ids).await?
  } else {
    context.browser.variables(ids).await?
  };
  let mut lines = Vec::new();
  for variable in variables {
    let mut line = format!(
      "- {} = {}",
      pyfmt::str(variable.need("name")?),
      pyfmt::str(variable.need("expression")?)
    );
    if truthy(variable.at("description")) {
      line.push_str(&format!(" ({})", pyfmt::str(variable.at("description"))));
    }
    lines.push(line);
  }
  if lines.is_empty() {
    return Ok("No variables found".into());
  }
  Ok(format!(
    "Variables in Variable Studio:\n{}",
    lines.join("\n")
  ))
}

pub async fn set(context: &Context, args: &Args) -> Result<String> {
  let (name, expression) = (args.need_text("name")?, args.need_text("expression")?);
  VariableManager(&context.client)
    .set_variable(ids(args)?, name, expression, args.text("description"))
    .await?;
  Ok(format!("Set variable '{name}' = {expression}"))
}
