//! Profile persistence: one JSON file per account under
//! `<config dir>/claude-swap/profiles/<accountUuid>.json` — `~/.config` on
//! Linux, `%APPDATA%` on Windows.
//!
//! `credentials` and `oauth_account` are kept as raw `serde_json::Value`
//! passthroughs so unknown fields Anthropic adds survive a round-trip; only
//! the handful of fields we display get typed accessors.

use std::fs;
use std::path::Path;
use std::path::PathBuf;

use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;

use crate::oauth;
use crate::util;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
  /// Contents of ~/.claude/.credentials.json for this account.
  pub credentials: Value,
  /// The `oauthAccount` blob from ~/.claude.json for this account.
  pub oauth_account: Value,
  /// The account as the server last described it: the response of the OAuth
  /// profile endpoint, fetched again along with usage. Claude Code keeps the
  /// plan a login was made on for as long as the login lasts, so after an
  /// upgrade or downgrade this is newer than what `credentials` and
  /// `oauth_account` say.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub metadata: Option<Value>,
  pub added_at: String,
  #[serde(default)]
  pub last_used: Option<String>,
}

/// Whether a profile's tokens can be used right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthState {
  /// The access token is valid.
  Ok,
  /// The access token expired, but the refresh token can renew it.
  Idle,
  /// The refresh token expired too: the account needs a fresh login.
  Dead,
}

impl AuthState {
  pub fn label(self) -> &'static str {
    match self {
      AuthState::Ok => "ok",
      AuthState::Idle => "idle",
      AuthState::Dead => "dead",
    }
  }

  pub fn description(self) -> &'static str {
    match self {
      AuthState::Ok => "token valid",
      AuthState::Idle => "token expired, refreshed on demand",
      AuthState::Dead => "refresh token expired, log in again",
    }
  }
}

impl Profile {
  pub fn account_uuid(&self) -> &str {
    self.oauth_account["accountUuid"].as_str().unwrap_or("")
  }
  pub fn email(&self) -> &str {
    self.oauth_account["emailAddress"].as_str().unwrap_or("?")
  }
  /// The metadata, as long as it describes the session held here: the same
  /// account, in the same organization.
  fn current_metadata(&self) -> Option<&Value> {
    let metadata = self.metadata.as_ref()?;
    let organization = &self.oauth_account["organizationUuid"];
    let same_account = metadata["account"]["uuid"].as_str() == Some(self.account_uuid());
    let same_organization = organization.is_null() || *organization == metadata["organization"]["uuid"];
    (same_account && same_organization).then_some(metadata)
  }
  /// Take in a newer profile response. Returns whether it is this account's
  /// and differs from the one held.
  pub(crate) fn update_metadata(&mut self, profile: Value) -> bool {
    if profile["account"]["uuid"].as_str() != Some(self.account_uuid()) || self.metadata.as_ref() == Some(&profile) {
      return false;
    }
    self.metadata = Some(profile);
    true
  }
  /// Write what the metadata says into `credentials` and `oauth_account`,
  /// which Claude Code reads the plan from.
  pub(crate) fn apply_metadata(&mut self) {
    if let Some(metadata) = self.current_metadata().cloned() {
      oauth::apply_profile(&mut self.credentials, &mut self.oauth_account, &metadata);
    }
  }
  /// The subscription the account is on ("max", "pro", "team", …): what the
  /// metadata says, or else what its login recorded.
  pub fn subscription(&self) -> &str {
    let fresh = self.current_metadata().and_then(|m| {
      // A type unknown here is still a better answer than the login's.
      oauth::subscription_type(m).or_else(|| m["organization"]["organization_type"].as_str().map(|t| t.trim_start_matches("claude_")))
    });
    fresh.or_else(|| self.credentials["claudeAiOauth"]["subscriptionType"].as_str()).unwrap_or("?")
  }
  fn rate_limit_tier(&self) -> &str {
    let fresh = self.current_metadata().and_then(|m| m["organization"]["rate_limit_tier"].as_str());
    fresh.or_else(|| self.credentials["claudeAiOauth"]["rateLimitTier"].as_str()).unwrap_or("")
  }
  /// Plan with the rate-limit multiplier when present: "max 20x", "max 5x",
  /// or just the subscription type ("pro") when the tier has none.
  pub fn plan(&self) -> String {
    let sub = self.subscription();
    let tier = self.rate_limit_tier();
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
  /// Token health at `now` (ms epoch).
  pub fn auth_state(&self, now: i64) -> AuthState {
    if self.refresh_expires_at() < now {
      AuthState::Dead
    } else if self.expires_at() < now {
      AuthState::Idle
    } else {
      AuthState::Ok
    }
  }
}

pub struct Store {
  profiles_dir: PathBuf,
}

impl Store {
  pub fn open() -> Result<Self> {
    let base = dirs::config_dir().context("could not determine config directory")?.join("claude-swap");
    let profiles_dir = base.join("profiles");
    fs::create_dir_all(&profiles_dir).with_context(|| format!("creating {}", profiles_dir.display()))?;
    // Profiles hold OAuth tokens — keep the tree owner-only.
    util::restrict_dir(&base);
    util::restrict_dir(&profiles_dir);
    Ok(Self { profiles_dir })
  }

  pub fn profiles_dir(&self) -> &Path {
    &self.profiles_dir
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
    sort_profiles(&mut out);
    Ok(out)
  }

  pub fn save(&self, p: &Profile) -> Result<()> {
    if p.account_uuid().is_empty() {
      bail!("profile {} has no account uuid", p.email());
    }
    let data = serde_json::to_string_pretty(p)?;
    util::atomic_write(&self.path_for(p), data.as_bytes())
  }

  pub fn delete(&self, p: &Profile) -> Result<()> {
    fs::remove_file(self.path_for(p)).with_context(|| format!("deleting profile {}", p.email()))
  }
}

/// The order profiles are listed in: by email, ignoring case.
pub(crate) fn sort_profiles(profiles: &mut [Profile]) {
  profiles.sort_by_key(|p| p.email().to_lowercase());
}

#[cfg(test)]
mod tests {
  use serde_json::json;

  use super::*;

  /// A max 5x login, as Claude Code stores it.
  fn profile() -> Profile {
    Profile {
      credentials: json!({"claudeAiOauth": {"accessToken": "at", "subscriptionType": "max", "rateLimitTier": "default_claude_max_5x"}}),
      oauth_account: json!({"accountUuid": "uuid-a", "emailAddress": "a@example.com", "organizationUuid": "org-a"}),
      metadata: None,
      added_at: String::new(),
      last_used: None,
    }
  }

  fn response(account: &str, organization: &str, organization_type: &str, tier: &str) -> Value {
    json!({"account": {"uuid": account}, "organization": {"uuid": organization, "organization_type": organization_type, "rate_limit_tier": tier}})
  }

  #[test]
  fn the_plan_follows_the_metadata() {
    let mut p = profile();
    assert_eq!(p.plan(), "max 5x");

    assert!(p.update_metadata(response("uuid-a", "org-a", "claude_max", "default_claude_max_20x")));
    assert_eq!(p.plan(), "max 20x");
    // The same response again is nothing new.
    assert!(!p.update_metadata(response("uuid-a", "org-a", "claude_max", "default_claude_max_20x")));

    assert!(p.update_metadata(response("uuid-a", "org-a", "claude_pro", "default_claude_ai")));
    assert_eq!(p.plan(), "pro");
    // A type unknown here shows under its own name.
    assert!(p.update_metadata(response("uuid-a", "org-a", "claude_something_new", "default_claude_ai")));
    assert_eq!(p.plan(), "something_new");

    // The session files say so too, once the metadata is applied.
    assert!(p.update_metadata(response("uuid-a", "org-a", "claude_max", "default_claude_max_20x")));
    assert_eq!(p.credentials["claudeAiOauth"]["rateLimitTier"], "default_claude_max_5x");
    p.apply_metadata();
    assert_eq!(p.credentials["claudeAiOauth"]["rateLimitTier"], "default_claude_max_20x");
    assert_eq!(p.oauth_account["organizationRateLimitTier"], "default_claude_max_20x");
    assert_eq!(p.credentials["claudeAiOauth"]["accessToken"], "at");
  }

  #[test]
  fn metadata_of_another_session_is_ignored() {
    // Another account's response is never taken in.
    let mut p = profile();
    assert!(!p.update_metadata(response("uuid-b", "org-a", "claude_pro", "default_claude_ai")));
    assert!(p.metadata.is_none());

    // And once the session moves to another organization, the metadata of
    // the old one no longer speaks for it.
    assert!(p.update_metadata(response("uuid-a", "org-a", "claude_max", "default_claude_max_20x")));
    p.oauth_account["organizationUuid"] = json!("org-b");
    assert_eq!(p.plan(), "max 5x");
    p.apply_metadata();
    assert_eq!(p.credentials["claudeAiOauth"]["rateLimitTier"], "default_claude_max_5x");
  }
}
