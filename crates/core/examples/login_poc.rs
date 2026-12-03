//! Proof of concept for the native OAuth login flow (code-paste variant).
//!
//! Run with `cargo run -p claude-swap-core --example login_poc`. Does NOT
//! touch ~/.claude — it only prints (redacted) what a profile built from this
//! flow would contain.

use std::error::Error;
use std::io::Write;
use std::io::{self};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::Digest;
use sha2::Sha256;

// Claude Code's public OAuth client — undocumented, may change.
const CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
const REDIRECT_URI: &str = "https://platform.claude.com/oauth/code/callback";
const AUTHORIZE_URL: &str = "https://claude.com/cai/oauth/authorize";
const TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
const PROFILE_URL: &str = "https://api.anthropic.com/api/oauth/profile";
const SCOPES: &str = "org:create_api_key user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload user:plugins user:privacy_consents:write";

fn main() -> Result<(), Box<dyn Error>> {
  let mut bytes = [0u8; 32];
  getrandom::getrandom(&mut bytes).map_err(|e| format!("getrandom: {e}"))?;
  let verifier = URL_SAFE_NO_PAD.encode(bytes);
  let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));

  let url = format!("{AUTHORIZE_URL}?code=true&client_id={CLIENT_ID}&response_type=code&redirect_uri={}&scope={}&code_challenge={challenge}&code_challenge_method=S256&state={verifier}", urlencoding::encode(REDIRECT_URI), urlencoding::encode(SCOPES),);

  println!("Open this URL in a browser, authorize, then paste the code back here:\n");
  println!("{url}\n");
  print!("Code: ");
  io::stdout().flush()?;

  let mut input = String::new();
  io::stdin().read_line(&mut input)?;
  let input = input.trim();
  let (code, state) = input.split_once('#').unwrap_or((input, verifier.as_str()));

  let body = serde_json::json!({
      "grant_type": "authorization_code",
      "code": code,
      "state": state,
      "client_id": CLIENT_ID,
      "redirect_uri": REDIRECT_URI,
      "code_verifier": verifier,
  });

  println!("\nExchanging code at {TOKEN_URL} ...");
  let resp = match ureq::post(TOKEN_URL).set("Content-Type", "application/json").send_string(&body.to_string()) {
    Ok(r) => r.into_string()?,
    Err(ureq::Error::Status(status, r)) => {
      eprintln!("Token exchange failed: HTTP {status}");
      eprintln!("{}", r.into_string().unwrap_or_default());
      return Err("token exchange failed".into());
    }
    Err(e) => return Err(e.into()),
  };

  let tokens: serde_json::Value = serde_json::from_str(&resp)?;
  println!("\nToken response fields:");
  print_redacted(&tokens, 1);

  let Some(access_token) = tokens["access_token"].as_str() else {
    return Err("no access_token in response".into());
  };

  println!("\nFetching profile at {PROFILE_URL} ...");
  match ureq::get(PROFILE_URL).set("Authorization", &format!("Bearer {access_token}")).set("anthropic-beta", "oauth-2025-04-20").call() {
    Ok(r) => {
      let profile: serde_json::Value = serde_json::from_str(&r.into_string()?)?;
      println!("\nProfile response:");
      print_redacted(&profile, 1);
    }
    Err(ureq::Error::Status(status, r)) => {
      eprintln!("Profile fetch failed: HTTP {status}");
      eprintln!("{}", r.into_string().unwrap_or_default());
    }
    Err(e) => return Err(e.into()),
  }

  println!("\nPoC complete — nothing was written to ~/.claude.");
  Ok(())
}

/// Print a JSON value with long strings (tokens) truncated.
fn print_redacted(v: &serde_json::Value, indent: usize) {
  let pad = "  ".repeat(indent);
  match v {
    serde_json::Value::Object(map) => {
      for (k, val) in map {
        match val {
          serde_json::Value::String(s) if s.len() > 24 => {
            println!("{pad}{k}: {}… ({} chars)", &s[..12], s.len());
          }
          serde_json::Value::Object(_) | serde_json::Value::Array(_) => {
            println!("{pad}{k}:");
            print_redacted(val, indent + 1);
          }
          other => println!("{pad}{k}: {other}"),
        }
      }
    }
    serde_json::Value::Array(items) => {
      for item in items {
        print_redacted(item, indent);
      }
    }
    other => println!("{pad}{other}"),
  }
}
