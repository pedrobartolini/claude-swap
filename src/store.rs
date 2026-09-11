//! Profile persistence: one JSON file per account under
//! `~/.config/claude-swap/profiles/<accountUuid>.json`.
//!
//! `credentials` and `oauth_account` are kept as raw `serde_json::Value`
//! passthroughs so unknown fields Anthropic adds survive a round-trip; only
//! the handful of fields we display get typed accessors.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use anyhow::Context;
use anyhow::Result;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;

use crate::util;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
  /// Contents of ~/.claude/.credentials.json for this account.
  pub credentials: Value,
  /// The `oauthAccount` blob from ~/.claude.json for this account.
  pub oauth_account: Value,
  pub added_at: String,
  #[serde(default)]
  pub last_used: Option<String>,
}

impl Profile {
  pub fn account_uuid(&self) -> &str {
    self.oauth_account["accountUuid"].as_str().unwrap_or("")
  }
  pub fn email(&self) -> &str {
    self.oauth_account["emailAddress"].as_str().unwrap_or("?")
  }
  pub fn subscription(&self) -> &str {
    self.credentials["claudeAiOauth"]["subscriptionType"].as_str().unwrap_or("?")
  }
  /// Plan with the rate-limit multiplier when present: "max 20x", "max 5x",
  /// or just the subscription type ("pro") when the tier has none.
  pub fn plan(&self) -> String {
    let sub = self.subscription();
    let tier = self.credentials["claudeAiOauth"]["rateLimitTier"].as_str().unwrap_or("");
    // e.g. "default_claude_max_20x" → "20x"
    if sub == "max" {
      if let Some(idx) = tier.find("max_") {
        let mult = &tier[idx + 4..];
        if !mult.is_empty() {
          return format!("max {mult}");
        }
      }
    }
    sub.to_owned()
  }
  pub fn access_token(&self) -> Option<&str> {
    self.credentials["claudeAiOauth"]["accessToken"].as_str()
  }
  pub fn refresh_token(&self) -> Option<&str> {
    self.credentials["claudeAiOauth"]["refreshToken"].as_str()
  }
  /// Access-token expiry, ms epoch.
  pub fn expires_at(&self) -> i64 {
    self.credentials["claudeAiOauth"]["expiresAt"].as_i64().unwrap_or(0)
  }
  /// Refresh-token expiry, ms epoch. Missing field = assume alive.
  pub fn refresh_expires_at(&self) -> i64 {
    self.credentials["claudeAiOauth"]["refreshTokenExpiresAt"].as_i64().unwrap_or(i64::MAX)
  }
}

pub struct Store {
  profiles_dir: PathBuf,
}

impl Store {
  pub fn open() -> Result<Self> {
    let base = dirs::config_dir().context("could not determine config directory")?.join("claude-swap");
    let profiles_dir = base.join("profiles");
    fs::create_dir_all(&profiles_dir)?;
    // Profiles hold OAuth tokens — keep the tree owner-only.
    let _ = fs::set_permissions(&base, fs::Permissions::from_mode(0o700));
    let _ = fs::set_permissions(&profiles_dir, fs::Permissions::from_mode(0o700));
    Ok(Self { profiles_dir })
  }

  fn path_for(&self, p: &Profile) -> PathBuf {
    self.profiles_dir.join(format!("{}.json", p.account_uuid()))
  }

  pub fn load_all(&self) -> Result<Vec<Profile>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(&self.profiles_dir)? {
      let path = entry?.path();
      if path.extension().is_none_or(|e| e != "json") {
        continue;
      }
      let Ok(data) = fs::read_to_string(&path) else {
        continue;
      };
      if let Ok(p) = serde_json::from_str::<Profile>(&data) {
        out.push(p);
      }
    }
    out.sort_by(|a, b| a.email().to_lowercase().cmp(&b.email().to_lowercase()));
    Ok(out)
  }

  pub fn save(&self, p: &Profile) -> Result<()> {
    let data = serde_json::to_string_pretty(p)?;
    util::atomic_write(&self.path_for(p), data.as_bytes(), 0o600)
  }

  pub fn delete(&self, p: &Profile) -> Result<()> {
    fs::remove_file(self.path_for(p)).with_context(|| format!("deleting profile {}", p.email()))
  }
}
