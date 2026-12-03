//! IO against Claude Code's live state: `~/.claude/.credentials.json` and the
//! `oauthAccount` key of `~/.claude.json` (`~` being `%USERPROFILE%` on
//! Windows). Everything else in those files is left untouched.

use std::path::PathBuf;
use std::process::Command;

use anyhow::Context;
use anyhow::Result;
use serde_json::Value;

use crate::util;

fn home() -> Result<PathBuf> {
  dirs::home_dir().context("could not determine your home directory")
}

pub fn credentials_path() -> Result<PathBuf> {
  Ok(home()?.join(".claude").join(".credentials.json"))
}

pub fn claude_json_path() -> Result<PathBuf> {
  Ok(home()?.join(".claude.json"))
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
  let read_json = |path: Result<PathBuf>| -> Option<Value> { serde_json::from_str(&std::fs::read_to_string(path.ok()?).ok()?).ok() };
  let credentials = read_json(credentials_path());
  let oauth_account = read_json(claude_json_path()).and_then(|v| v.get("oauthAccount").cloned()).filter(Value::is_object);
  LiveState { credentials, oauth_account }
}

/// The usage of the live account as Claude Code last fetched it, which it
/// caches in ~/.claude.json: the usage endpoint's response, and when it was
/// fetched (ms epoch). `None` unless the cache is of `account_uuid`.
pub fn cached_usage(account_uuid: &str) -> Option<(Value, i64)> {
  let root: Value = serde_json::from_str(&std::fs::read_to_string(claude_json_path().ok()?).ok()?).ok()?;
  let cache = root.get("cachedUsageUtilization")?;
  if cache.get("accountUuid")?.as_str()? != account_uuid {
    return None;
  }
  Some((cache.get("utilization")?.clone(), cache.get("fetchedAtMs")?.as_f64()? as i64))
}

/// The surgical swap: replace the credentials file, then patch only the
/// `oauthAccount` key inside ~/.claude.json.
pub fn write_live(credentials: &Value, oauth_account: &Value) -> Result<()> {
  util::atomic_write(&credentials_path()?, serde_json::to_string(credentials)?.as_bytes()).context("writing .credentials.json")?;

  let path = claude_json_path()?;
  let mut root: Value = match std::fs::read_to_string(&path) {
    Ok(s) => serde_json::from_str(&s).context("~/.claude.json is not valid JSON")?,
    Err(_) => Value::Object(Default::default()),
  };
  root["oauthAccount"] = oauth_account.clone();
  util::atomic_write(&path, serde_json::to_string(&root)?.as_bytes()).context("writing ~/.claude.json")?;
  Ok(())
}

/// Best-effort check for a running Claude Code process. It spawns a process
/// lister, which takes a moment on Windows, so a GUI should call it off its
/// UI thread.
///
/// Matches the exact process name, so claude-swap itself doesn't count.
/// Claude Code installed through npm on Windows runs as `node.exe` and isn't
/// detected there; on Linux it renames its process to `claude`.
pub fn is_running() -> bool {
  #[cfg(windows)]
  {
    use std::os::windows::process::CommandExt;
    /// Keeps a GUI parent from flashing a console window.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    Command::new("tasklist")
      .args(["/NH", "/FO", "CSV", "/FI", "IMAGENAME eq claude.exe"])
      .creation_flags(CREATE_NO_WINDOW)
      .output()
      // The "no tasks" notice is localized; a hit is the quoted image name.
      .map(|o| String::from_utf8_lossy(&o.stdout).to_ascii_lowercase().contains("\"claude.exe\""))
      .unwrap_or(false)
  }
  #[cfg(not(windows))]
  {
    Command::new("pgrep").args(["-x", "claude"]).output().map(|o| o.status.success()).unwrap_or(false)
  }
}
