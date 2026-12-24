//! Signs in to Onshape with the email and password from the settings.

use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use serde_json::{Value, json};
use thirtyfour::{Key, WebElement};

use super::{Job, SITE, failed, from_driver};
use crate::error::Result;

const FIND: &str = "return [...document.querySelectorAll(arguments[0])]
  .find(e => e.getClientRects().length && !e.disabled) || null";
const SIGNED_IN: &str = "return location.origin === arguments[0]
  && location.pathname !== '/signin' && !document.querySelector('input[type=password]')";

/// Fill in the sign-in page that is open. Only one try, because more could lock the account.
pub async fn sign_in(job: &Job<'_>) -> Result<()> {
  let refused = &job.browser.refused;
  if refused.load(Relaxed) {
    return Err(failed(
      "an earlier sign-in to Onshape didn't work, so it isn't tried again. Check ONSHAPE_EMAIL \
       and ONSHAPE_PASSWORD, and restart the server",
    ));
  }
  crate::log::info("Signing in to Onshape");
  let settings = job.settings;
  let Some(email) = find(job, "input[name=username]", 30).await? else {
    return Err(stuck(job, "the sign-in page has no box for the email").await);
  };
  fill(job, &email, &settings.email).await?;
  let Some(next) = find(job, "button.continue-button", 10).await? else {
    return Err(stuck(job, "the email wasn't accepted").await);
  };
  next.click().await.map_err(from_driver)?;
  let Some(password) = find(job, "input[type=password]", 20).await? else {
    return Err(stuck(job, "Onshape didn't ask for a password").await);
  };
  refused.store(true, Relaxed);
  let text = format!("{}{}", settings.password, char::from(Key::Enter));
  fill(job, &password, &text).await?;
  let signed_in = job.wait(SIGNED_IN, vec![json!(SITE)], Duration::from_secs(30));
  if signed_in.await?.is_none() {
    return Err(stuck(job, "the sign-in to Onshape didn't work").await);
  }
  refused.store(false, Relaxed);
  Ok(())
}

async fn find(job: &Job<'_>, selector: &str, seconds: u64) -> Result<Option<WebElement>> {
  let longest = Duration::from_secs(seconds);
  job.element(FIND, vec![json!(selector)], longest).await
}

async fn fill(job: &Job<'_>, element: &WebElement, text: &str) -> Result<()> {
  if job.run("return location.origin", vec![]).await? != SITE {
    return Err(failed(
      "the sign-in page isn't Onshape's, so nothing was typed",
    ));
  }
  // The driver's own error might repeat the text.
  let typed = element.send_keys(text).await;
  typed.map_err(|_| failed("the browser couldn't type into the sign-in page"))
}

/// Say what the page shows, such as a wrong password, a CAPTCHA or a request for a code.
async fn stuck(job: &Job<'_>, problem: &str) -> crate::error::Error {
  let shown = job.run("return document.body.innerText", vec![]).await;
  let shown = shown.as_ref().ok().and_then(Value::as_str).unwrap_or("");
  let shown = hide(shown, &[&job.settings.password, &job.settings.email]);
  let shown: Vec<&str> = shown.split_whitespace().collect();
  let shown: String = shown.join(" ").chars().take(300).collect();
  failed(format!(
    "{problem}. If Onshape asks for a code or a CAPTCHA, only you can do that. The page says: \
     {shown}"
  ))
}

fn hide(text: &str, secrets: &[&str]) -> String {
  let secrets = secrets.iter().filter(|secret| !secret.is_empty());
  secrets.fold(text.to_string(), |text, secret| {
    text.replace(secret, "(hidden)")
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn hides_the_sign_in() {
    let shown = hide("Wrong password pa55 for a@b.c", &["pa55", "a@b.c", ""]);
    assert_eq!(shown, "Wrong password (hidden) for (hidden)");
  }
}
