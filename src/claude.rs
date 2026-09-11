//! IO against Claude Code's live state: `~/.claude/.credentials.json` and the
//! `oauthAccount` key of `~/.claude.json`. Everything else in those files is
//! left untouched.

use std::path::PathBuf;
use std::process::Command;

use anyhow::Context;
use anyhow::Result;
use serde_json::Value;

use crate::util;

fn home() -> PathBuf {
  dirs::home_dir().expect("$HOME not set")
}

pub fn credentials_path() -> PathBuf {
  home().join(".claude").join(".credentials.json")
}

pub fn claude_json_path() -> PathBuf {
  home().join(".claude.json")
}

#[derive(Default)]
pub struct LiveState {
  pub credentials: Option<Value>,
  pub oauth_account: Option<Value>,
}

impl LiveState {
  pub fn account_uuid(&self) -> Option<&str> {
    self.oauth_account.as_ref()?.get("accountUuid")?.as_str()
  }
  pub fn email(&self) -> Option<&str> {
    self.oauth_account.as_ref()?.get("emailAddress")?.as_str()
  }
}

/// Read whatever session Claude Code currently has. Missing or unparsable
/// files are treated as "no session", not errors.
pub fn read_live() -> LiveState {
  let credentials = std::fs::read_to_string(credentials_path()).ok().and_then(|s| serde_json::from_str(&s).ok());
  let oauth_account = std::fs::read_to_string(claude_json_path()).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).and_then(|v| v.get("oauthAccount").cloned()).filter(Value::is_object);
  LiveState { credentials, oauth_account }
}

/// The surgical swap: replace the credentials file, then patch only the
/// `oauthAccount` key inside ~/.claude.json.
pub fn write_live(credentials: &Value, oauth_account: &Value) -> Result<()> {
  util::atomic_write(&credentials_path(), serde_json::to_string(credentials)?.as_bytes(), 0o600).context("writing .credentials.json")?;

  let path = claude_json_path();
  let mut root: Value = match std::fs::read_to_string(&path) {
    Ok(s) => serde_json::from_str(&s).context("~/.claude.json is not valid JSON")?,
    Err(_) => Value::Object(Default::default()),
  };
  root["oauthAccount"] = oauth_account.clone();
  util::atomic_write(&path, serde_json::to_string(&root)?.as_bytes(), 0o600).context("writing ~/.claude.json")?;
  Ok(())
}

/// Best-effort check for a running Claude Code process (exact comm match, so
/// claude-swap itself doesn't count).
pub fn claude_running() -> bool {
  Command::new("pgrep").args(["-x", "claude"]).output().map(|o| o.status.success()).unwrap_or(false)
}
