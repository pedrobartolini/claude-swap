//! Short human-readable renderings shared by both frontends.

use crate::store::Profile;
use crate::usage::Window;

/// Compact local-time rendering of a usage-window reset: time of day when
/// it's near ("03:29"), otherwise the date ("Aug 1").
pub fn format_reset(iso: &str) -> String {
  let Ok(t) = chrono::DateTime::parse_from_rfc3339(iso) else {
    return "?".into();
  };
  let local = t.with_timezone(&chrono::Local);
  let secs = (local - chrono::Local::now()).num_seconds();
  if secs <= 0 {
    "now".into()
  } else if secs < 20 * 3600 {
    local.format("%H:%M").to_string()
  } else {
    local.format("%b %-d").to_string()
  }
}

pub fn humanize_ago(iso: &str) -> String {
  let Ok(t) = chrono::DateTime::parse_from_rfc3339(iso) else {
    return "?".into();
  };
  let secs = (chrono::Utc::now() - t.with_timezone(&chrono::Utc)).num_seconds();
  if secs < 60 {
    "now".into()
  } else if secs < 3600 {
    format!("{}m ago", secs / 60)
  } else if secs < 86400 {
    format!("{}h ago", secs / 3600)
  } else {
    format!("{}d ago", secs / 86400)
  }
}

/// "7% 03:29" / "61% Aug 1" — percent used plus when the window resets.
pub fn window(w: &Window) -> String {
  match w.resets_at.as_deref() {
    Some(iso) => format!("{}% {}", w.pct, format_reset(iso)),
    None => format!("{}%", w.pct),
  }
}

/// When the profile was last swapped in: "now" for the active account,
/// "39m ago", or "—" if never.
pub fn last_used(p: &Profile, active: bool) -> String {
  if active {
    return "now".into();
  }
  p.last_used.as_deref().map(humanize_ago).unwrap_or_else(|| "—".into())
}
