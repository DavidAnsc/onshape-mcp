//! Tools for Variable Studios.

use super::{Args, Context, ids};
use crate::api::variables::{VariableManager, infer_type};
use crate::error::Result;
use crate::json::{Json, truthy};
use crate::pyfmt;

pub async fn create_studio(context: &Context, args: &Args) -> Result<String> {
  let name = args.need_text("name")?;
  let (did, wid) = (
    args.need_text("documentId")?,
    args.need_text("workspaceId")?,
  );
  if !context.client.api_enabled() {
    let icon = "variable-studio-element";
    let id = context.browser.create_tab(did, wid, icon, name).await?;
    return Ok(format!(
      "Created Variable Studio '{name}'. Element ID: {id}"
    ));
  }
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
  let (ids, description) = (ids(args)?, args.text("description"));
  if context.client.api_enabled() {
    VariableManager(&context.client)
      .set_variable(ids, name, expression, description)
      .await?;
  } else {
    let kind = match infer_type(expression) {
      "LENGTH" => "Length",
      "ANGLE" => "Angle",
      _ => "Any",
    };
    let browser = &context.browser;
    browser
      .set_variable(ids, name, kind, expression.trim(), description)
      .await?;
  }
  Ok(format!("Set variable '{name}' = {expression}"))
}
