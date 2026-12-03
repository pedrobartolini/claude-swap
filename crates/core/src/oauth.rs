//! Claude Code's OAuth flow (code-paste variant) plus token refresh and the
//! profile/usage endpoints. All of this is undocumented and reverse-engineered
//! from what Claude Code itself does — if login breaks after a Claude Code
//! update, patch it here (examples/login_poc.rs is the test bench).
//!
//! Every function that talks to the network blocks; frontends call them from
//! worker threads.

use std::sync::OnceLock;
use std::time::Duration;

use anyhow::Context;
use anyhow::Result;
use anyhow::anyhow;
use anyhow::bail;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::Value;
use serde_json::json;
use sha2::Digest;
use sha2::Sha256;

use crate::util;

// Values as of Claude Code 2.1.327 (the `CLAUDE_AI_AUTHORIZE_URL`,
// `MANUAL_REDIRECT_URL` and `TOKEN_URL` of its prod OAuth config).
pub const CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
pub const REDIRECT_URI: &str = "https://platform.claude.com/oauth/code/callback";
pub const AUTHORIZE_URL: &str = "https://claude.com/cai/oauth/authorize";
pub const TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
pub const PROFILE_URL: &str = "https://api.anthropic.com/api/oauth/profile";
pub const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
pub const BETA_HEADER: &str = "oauth-2025-04-20";
/// The scopes Claude Code requests at login; the server grants whatever
/// subset it allows.
pub const SCOPES: &str = "org:create_api_key user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload user:plugins user:privacy_consents:write";

/// One HTTP agent for every call, with a deadline so a stalled connection
/// can't hold a worker thread forever.
fn agent() -> &'static ureq::Agent {
  static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
  AGENT.get_or_init(|| ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout(Duration::from_secs(30)).build())
}

/// A login in progress: the PKCE material and the authorize URL the user
/// must visit. Cheap to clone, so a frontend can hand a copy to the worker
/// thread that completes it.
#[derive(Clone)]
pub struct PendingLogin {
  url: String,
  verifier: String,
  state: String,
}

/// An account freshly logged in, ready to be saved with
/// [`Manager::add_account`](crate::Manager::add_account).
pub struct NewAccount {
  pub credentials: Value,
  pub oauth_account: Value,
  /// The profile response the two were built from.
  pub metadata: Value,
}

impl NewAccount {
  pub fn email(&self) -> &str {
    self.oauth_account["emailAddress"].as_str().unwrap_or("account")
  }
}

fn random_token() -> Result<String> {
  let mut bytes = [0u8; 32];
  getrandom::getrandom(&mut bytes).map_err(|e| anyhow!("getrandom: {e}"))?;
  Ok(URL_SAFE_NO_PAD.encode(bytes))
}

impl PendingLogin {
  /// Generate PKCE material and the authorize URL.
  pub fn begin() -> Result<Self> {
    let verifier = random_token()?;
    let state = random_token()?;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let url = format!("{AUTHORIZE_URL}?code=true&client_id={CLIENT_ID}&response_type=code&redirect_uri={}&scope={}&code_challenge={challenge}&code_challenge_method=S256&state={state}", urlencoding::encode(REDIRECT_URI), urlencoding::encode(SCOPES),);
    Ok(Self { url, verifier, state })
  }

  /// The page the user opens to authorize.
  pub fn url(&self) -> &str {
    &self.url
  }

  /// Exchange the `code#state` string the callback page shows for tokens,
  /// then fetch the account's profile. Blocks on the network.
  pub fn complete(&self, pasted: &str) -> Result<NewAccount> {
    let tok = exchange_code(pasted, &self.verifier, &self.state)?;
    let access = tok["access_token"].as_str().context("no access_token in response")?;
    let profile = fetch_profile(access).context("profile fetch")?;
    let credentials = build_credentials(&tok, &profile)?;
    let oauth_account = build_oauth_account(&profile);
    Ok(NewAccount { credentials, oauth_account, metadata: profile })
  }
}

fn post_token(body: &Value) -> Result<Value> {
  match agent().post(TOKEN_URL).set("Content-Type", "application/json").send_string(&body.to_string()) {
    Ok(r) => Ok(serde_json::from_str(&r.into_string()?)?),
    Err(ureq::Error::Status(status, r)) => {
      let detail: String = r.into_string().unwrap_or_default().chars().take(200).collect();
      bail!("token endpoint returned HTTP {status}: {detail}")
    }
    Err(e) => Err(e.into()),
  }
}

/// Exchange a pasted `code#state` string for tokens.
pub fn exchange_code(pasted: &str, verifier: &str, expected_state: &str) -> Result<Value> {
  let pasted = pasted.trim();
  let (code, state) = pasted.split_once('#').unwrap_or((pasted, expected_state));
  if state != expected_state {
    bail!("this code belongs to a different login attempt — authorize with the URL of this one");
  }
  post_token(&json!({
      "grant_type": "authorization_code",
      "code": code,
      "state": state,
      "client_id": CLIENT_ID,
      "redirect_uri": REDIRECT_URI,
      "code_verifier": verifier,
  }))
}

pub fn refresh(refresh_token: &str) -> Result<Value> {
  post_token(&json!({
      "grant_type": "refresh_token",
      "refresh_token": refresh_token,
      "client_id": CLIENT_ID,
  }))
}

fn get_json(url: &str, access_token: &str) -> Result<Value> {
  match agent().get(url).set("Authorization", &format!("Bearer {access_token}")).set("anthropic-beta", BETA_HEADER).call() {
    Ok(r) => Ok(serde_json::from_str(&r.into_string()?)?),
    Err(ureq::Error::Status(429, _)) => bail!("rate limited by the server (HTTP 429)"),
    Err(ureq::Error::Status(status, _)) => bail!("HTTP {status}"),
    Err(e) => Err(e.into()),
  }
}

pub fn fetch_profile(access_token: &str) -> Result<Value> {
  get_json(PROFILE_URL, access_token)
}

pub fn fetch_usage(access_token: &str) -> Result<Value> {
  get_json(USAGE_URL, access_token)
}

/// The subscription a profile response describes, in the word Claude Code
/// stores as `subscriptionType` (its mapping as of 2.1.334). `None` when the
/// account is on none of the subscriptions known here.
pub fn subscription_type(profile: &Value) -> Option<&'static str> {
  match profile["organization"]["organization_type"].as_str() {
    Some("claude_max") => Some("max"),
    Some("claude_pro") => Some("pro"),
    Some("claude_team") => Some("team"),
    Some("claude_enterprise") => Some("enterprise"),
    _ => {
      let has = |flag: &str| profile["account"][flag].as_bool().unwrap_or(false);
      if has("has_claude_max") {
        Some("max")
      } else if has("has_claude_pro") {
        Some("pro")
      } else {
        None
      }
    }
  }
}

/// Write the plan a profile response describes into a `claudeAiOauth` value.
/// What the response doesn't settle keeps its value.
fn set_plan(oauth: &mut serde_json::Map<String, Value>, profile: &Value) {
  if let Some(subscription) = subscription_type(profile) {
    oauth.insert("subscriptionType".into(), json!(subscription));
  }
  if let Some(tier) = profile["organization"]["rate_limit_tier"].as_str() {
    oauth.insert("rateLimitTier".into(), json!(tier));
  }
}

/// The `oauthAccount` fields that mirror the profile response, each with the
/// section of the response it comes from and its name there.
#[rustfmt::skip]
const ACCOUNT_FIELDS: [(&str, &str, &str); 14] = [
  ("hasExtraUsageEnabled", "organization", "has_extra_usage_enabled"),
  ("billingType", "organization", "billing_type"),
  ("accountCreatedAt", "account", "created_at"),
  ("subscriptionCreatedAt", "organization", "subscription_created_at"),
  ("ccOnboardingFlags", "organization", "cc_onboarding_flags"),
  ("claudeCodeTrialEndsAt", "organization", "claude_code_trial_ends_at"),
  ("claudeCodeTrialDurationDays", "organization", "claude_code_trial_duration_days"),
  ("seatTier", "organization", "seat_tier"),
  ("displayName", "account", "display_name"),
  ("fullName", "account", "full_name"),
  ("organizationName", "organization", "name"),
  ("organizationType", "organization", "organization_type"),
  ("organizationRateLimitTier", "organization", "rate_limit_tier"),
  ("planDisplayName", "organization", "plan_display_name"),
];

/// Copy [`ACCOUNT_FIELDS`] from a profile response into an `oauthAccount`
/// value. A field the response lacks keeps its value.
fn set_account_fields(oauth_account: &mut serde_json::Map<String, Value>, profile: &Value) {
  for (field, section, name) in ACCOUNT_FIELDS {
    if let Some(value) = profile[section].get(name) {
      oauth_account.insert(field.into(), value.clone());
    }
  }
}

/// Build a `.credentials.json`-shaped value from a token-endpoint response,
/// using the profile response for subscription/tier fields.
pub fn build_credentials(tok: &Value, profile: &Value) -> Result<Value> {
  let now = util::now_ms();
  let access = tok["access_token"].as_str().context("no access_token")?;
  let refresh = tok["refresh_token"].as_str().context("no refresh_token")?;
  let scopes: Vec<&str> = tok["scope"].as_str().unwrap_or("").split_whitespace().collect();

  let mut oauth = json!({
      "accessToken": access,
      "refreshToken": refresh,
      "expiresAt": now + tok["expires_in"].as_i64().unwrap_or(0) * 1000,
      "scopes": scopes,
      "subscriptionType": "unknown",
  });
  if let Some(s) = tok["refresh_token_expires_in"].as_i64() {
    oauth["refreshTokenExpiresAt"] = json!(now + s * 1000);
  }
  if let Some(oauth) = oauth.as_object_mut() {
    set_plan(oauth, profile);
  }

  let mut out = json!({ "claudeAiOauth": oauth });
  if let Some(uuid) = profile["organization"]["uuid"].as_str() {
    out["organizationUuid"] = json!(uuid);
  }
  Ok(out)
}

/// Build the ~/.claude.json `oauthAccount` blob from the profile response.
/// Claude Code re-fetches the profile periodically, so fields we can't source
/// here (e.g. organizationRole) heal on first launch.
pub fn build_oauth_account(profile: &Value) -> Value {
  let mut oauth_account = json!({
      "accountUuid": profile["account"]["uuid"],
      "emailAddress": profile["account"]["email"],
      "organizationUuid": profile["organization"]["uuid"],
  });
  if let Some(oauth_account) = oauth_account.as_object_mut() {
    set_account_fields(oauth_account, profile);
  }
  oauth_account["profileFetchedAt"] = json!(util::now_iso());
  oauth_account
}

/// Bring a saved session up to date with a newer profile response of the
/// same account: the plan in its credentials, and the fields of its
/// `oauthAccount` that mirror the response. Tokens, and everything the
/// response says nothing about, are left as they are.
pub fn apply_profile(credentials: &mut Value, oauth_account: &mut Value, profile: &Value) {
  if let Some(oauth) = credentials.get_mut("claudeAiOauth").and_then(Value::as_object_mut) {
    set_plan(oauth, profile);
  }
  if let Some(oauth_account) = oauth_account.as_object_mut() {
    set_account_fields(oauth_account, profile);
  }
}

/// Merge a refresh-grant response into an existing credentials value.
pub fn apply_refresh(creds: &mut Value, tok: &Value) -> Result<()> {
  let access = tok["access_token"].as_str().context("refresh response missing access_token")?.to_owned();
  let now = util::now_ms();
  let o = creds.get_mut("claudeAiOauth").context("credentials missing claudeAiOauth")?;
  o["accessToken"] = json!(access);
  if let Some(rt) = tok["refresh_token"].as_str() {
    o["refreshToken"] = json!(rt);
  }
  if let Some(s) = tok["expires_in"].as_i64() {
    o["expiresAt"] = json!(now + s * 1000);
  }
  if let Some(s) = tok["refresh_token_expires_in"].as_i64() {
    o["refreshTokenExpiresAt"] = json!(now + s * 1000);
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn authorize_url_carries_pkce_and_state() {
    let login = PendingLogin::begin().unwrap();
    assert!(login.url().starts_with(AUTHORIZE_URL));
    assert!(login.url().contains("code_challenge_method=S256"));
    assert!(login.url().ends_with(&format!("state={}", login.state)));
    assert!(login.url().is_ascii());
  }

  #[test]
  fn subscription_follows_the_organization_type() {
    let of = |organization_type: Value, has_max: bool, has_pro: bool| subscription_type(&json!({"account": {"has_claude_max": has_max, "has_claude_pro": has_pro}, "organization": {"organization_type": organization_type}}));
    assert_eq!(of(json!("claude_max"), false, false), Some("max"));
    assert_eq!(of(json!("claude_pro"), false, false), Some("pro"));
    assert_eq!(of(json!("claude_team"), true, false), Some("team"));
    assert_eq!(of(json!("claude_enterprise"), false, false), Some("enterprise"));
    // Without a type known here, the account flags decide.
    assert_eq!(of(Value::Null, true, false), Some("max"));
    assert_eq!(of(Value::Null, false, true), Some("pro"));
    assert_eq!(of(json!("something_new"), false, false), None);
  }

  #[test]
  fn a_newer_profile_updates_the_plan_and_nothing_else() {
    let mut credentials = json!({
      "claudeAiOauth": {"accessToken": "at", "refreshToken": "rt", "expiresAt": 1, "subscriptionType": "max", "subscriptionTypeSource": "sign_in", "rateLimitTier": "default_claude_max_5x"},
      "mcpOAuth": {"kept": true},
    });
    let mut oauth_account = json!({"accountUuid": "uuid-a", "emailAddress": "a@example.com", "organizationRole": "admin", "organizationRateLimitTier": "default_claude_max_5x", "seatTier": "kept"});
    let before = credentials.clone();
    let profile = json!({
      "account": {"uuid": "uuid-a", "display_name": "A"},
      "organization": {"organization_type": "claude_max", "rate_limit_tier": "default_claude_max_20x", "plan_display_name": "Max 20x", "billing_type": null},
    });
    apply_profile(&mut credentials, &mut oauth_account, &profile);

    let mut expected = before;
    expected["claudeAiOauth"]["rateLimitTier"] = json!("default_claude_max_20x");
    assert_eq!(credentials, expected);
    assert_eq!(
      oauth_account,
      json!({
        "accountUuid": "uuid-a", "emailAddress": "a@example.com", "organizationRole": "admin", "seatTier": "kept",
        "organizationRateLimitTier": "default_claude_max_20x", "organizationType": "claude_max", "planDisplayName": "Max 20x", "displayName": "A", "billingType": null,
      })
    );

    // A plan the response doesn't settle stays as it was.
    apply_profile(&mut credentials, &mut oauth_account, &json!({"account": {"uuid": "uuid-a"}, "organization": {"organization_type": "something_new"}}));
    assert_eq!(credentials, expected);
  }

  #[test]
  fn a_code_from_another_login_is_refused_before_any_request() {
    let login = PendingLogin::begin().unwrap();
    let err = exchange_code("somecode#not-this-state", &login.verifier, &login.state).unwrap_err();
    assert!(err.to_string().contains("different login attempt"));
  }
}
