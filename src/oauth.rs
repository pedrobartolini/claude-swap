//! Claude Code's OAuth flow (code-paste variant) plus token refresh and the
//! profile/usage endpoints. All of this is undocumented and reverse-engineered
//! from what Claude Code itself does — if login breaks after a Claude Code
//! update, patch it here (examples/login_poc.rs is the test bench).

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

pub struct PendingLogin {
  pub url: String,
  pub verifier: String,
  pub state: String,
}

fn random_token() -> Result<String> {
  let mut bytes = [0u8; 32];
  getrandom::getrandom(&mut bytes).map_err(|e| anyhow!("getrandom: {e}"))?;
  Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// Generate PKCE material and the authorize URL the user must visit.
pub fn begin_login() -> Result<PendingLogin> {
  let verifier = random_token()?;
  let state = random_token()?;
  let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
  let url = format!("{AUTHORIZE_URL}?code=true&client_id={CLIENT_ID}&response_type=code&redirect_uri={}&scope={}&code_challenge={challenge}&code_challenge_method=S256&state={state}", urlencoding::encode(REDIRECT_URI), urlencoding::encode(SCOPES),);
  Ok(PendingLogin { url, verifier, state })
}

fn post_token(body: &Value) -> Result<Value> {
  match ureq::post(TOKEN_URL).set("Content-Type", "application/json").send_string(&body.to_string()) {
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
    bail!("this code belongs to a different login attempt — use the URL shown here (esc, then ctrl-a for a fresh one)");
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
  match ureq::get(url).set("Authorization", &format!("Bearer {access_token}")).set("anthropic-beta", BETA_HEADER).call() {
    Ok(r) => Ok(serde_json::from_str(&r.into_string()?)?),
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

/// Build a `.credentials.json`-shaped value from a token-endpoint response,
/// using the profile response for subscription/tier fields.
pub fn build_credentials(tok: &Value, profile: &Value) -> Result<Value> {
  let now = util::now_ms();
  let access = tok["access_token"].as_str().context("no access_token")?;
  let refresh = tok["refresh_token"].as_str().context("no refresh_token")?;
  let scopes: Vec<&str> = tok["scope"].as_str().unwrap_or("").split_whitespace().collect();

  let account = &profile["account"];
  let subscription = if account["has_claude_max"].as_bool().unwrap_or(false) {
    "max"
  } else if account["has_claude_pro"].as_bool().unwrap_or(false) {
    "pro"
  } else {
    "unknown"
  };

  let mut oauth = json!({
      "accessToken": access,
      "refreshToken": refresh,
      "expiresAt": now + tok["expires_in"].as_i64().unwrap_or(0) * 1000,
      "scopes": scopes,
      "subscriptionType": subscription,
  });
  if let Some(s) = tok["refresh_token_expires_in"].as_i64() {
    oauth["refreshTokenExpiresAt"] = json!(now + s * 1000);
  }
  if let Some(tier) = profile["organization"]["rate_limit_tier"].as_str() {
    oauth["rateLimitTier"] = json!(tier);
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
  let a = &profile["account"];
  let o = &profile["organization"];
  json!({
      "accountUuid": a["uuid"],
      "emailAddress": a["email"],
      "organizationUuid": o["uuid"],
      "hasExtraUsageEnabled": o["has_extra_usage_enabled"],
      "billingType": o["billing_type"],
      "accountCreatedAt": a["created_at"],
      "subscriptionCreatedAt": o["subscription_created_at"],
      "ccOnboardingFlags": o["cc_onboarding_flags"],
      "claudeCodeTrialEndsAt": o["claude_code_trial_ends_at"],
      "claudeCodeTrialDurationDays": o["claude_code_trial_duration_days"],
      "seatTier": o["seat_tier"],
      "displayName": a["display_name"],
      "profileFetchedAt": util::now_iso(),
      "organizationName": o["name"],
      "organizationType": o["organization_type"],
      "organizationRateLimitTier": o["rate_limit_tier"],
  })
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
