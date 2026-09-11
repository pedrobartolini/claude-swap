//! Defensive parsing of the OAuth usage endpoint. Primary source is the
//! `limits` array (kind: session / weekly_all / weekly_scoped, where scoped
//! entries carry a model label like "Fable"); the older `five_hour` /
//! `seven_day` objects are the fallback. Both appear either at the top level
//! or under `"utilization"` (the shape Claude Code caches in ~/.claude.json).

use serde_json::Value;

#[derive(Debug, Clone)]
pub struct Window {
  /// Percent used.
  pub pct: u16,
  /// RFC 3339 timestamp of when the window resets.
  pub resets_at: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct UsageInfo {
  /// Five-hour session window.
  pub session: Option<Window>,
  /// Seven-day all-models window.
  pub week: Option<Window>,
  /// Model-scoped weekly windows, e.g. ("Fable", 54%).
  pub scoped: Vec<(String, Window)>,
}

pub fn parse(v: &Value) -> UsageInfo {
  let root = if v.get("limits").is_some() || v.get("five_hour").is_some() { v } else { v.get("utilization").unwrap_or(v) };
  let mut info = UsageInfo::default();

  if let Some(limits) = root.get("limits").and_then(Value::as_array) {
    for l in limits {
      let Some(pct) = l.get("percent").and_then(Value::as_f64) else {
        continue;
      };
      let w = Window {
        pct: pct.round().clamp(0.0, 999.0) as u16,
        resets_at: l.get("resets_at").and_then(Value::as_str).map(str::to_owned),
      };
      match l.get("kind").and_then(Value::as_str) {
        Some("session") => info.session = Some(w),
        Some("weekly_all") => info.week = Some(w),
        Some(k) if k.starts_with("weekly") => {
          let label = l.pointer("/scope/model/display_name").and_then(Value::as_str).unwrap_or("model").to_owned();
          info.scoped.push((label, w));
        }
        _ => {}
      }
    }
  }

  if info.session.is_none() {
    info.session = window_from(root.get("five_hour"));
  }
  if info.week.is_none() {
    info.week = window_from(root.get("seven_day"));
  }
  info
}

fn window_from(v: Option<&Value>) -> Option<Window> {
  let v = v?;
  let pct = v.get("utilization")?.as_f64()?;
  Some(Window {
    pct: pct.round().clamp(0.0, 999.0) as u16,
    resets_at: v.get("resets_at").and_then(Value::as_str).map(str::to_owned),
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn parses_limits_array() {
    let v: Value = serde_json::json!({
      "five_hour": {"utilization": 7.0, "resets_at": "2026-07-28T03:29:59+00:00"},
      "seven_day": {"utilization": 61.0, "resets_at": "2026-08-01T08:59:59+00:00"},
      "limits": [
        {"kind": "session", "group": "session", "percent": 7, "resets_at": "2026-07-28T03:29:59+00:00", "scope": null},
        {"kind": "weekly_all", "group": "weekly", "percent": 61, "resets_at": "2026-08-01T08:59:59+00:00", "scope": null},
        {"kind": "weekly_scoped", "group": "weekly", "percent": 54, "resets_at": "2026-08-01T08:59:59+00:00",
         "scope": {"model": {"id": null, "display_name": "Fable"}, "surface": null}}
      ]
    });
    let u = parse(&v);
    assert_eq!(u.session.as_ref().unwrap().pct, 7);
    assert_eq!(u.week.as_ref().unwrap().pct, 61);
    assert_eq!(u.scoped.len(), 1);
    assert_eq!(u.scoped[0].0, "Fable");
    assert_eq!(u.scoped[0].1.pct, 54);
    assert_eq!(u.scoped[0].1.resets_at.as_deref(), Some("2026-08-01T08:59:59+00:00"));
  }

  #[test]
  fn falls_back_to_window_objects() {
    let v: Value = serde_json::json!({
      "utilization": {
        "five_hour": {"utilization": 18.4, "resets_at": "2026-07-27T22:30:00+00:00"},
        "seven_day": {"utilization": 59.0, "resets_at": "2026-08-01T09:00:00+00:00"}
      }
    });
    let u = parse(&v);
    assert_eq!(u.session.as_ref().unwrap().pct, 18);
    assert_eq!(u.week.as_ref().unwrap().pct, 59);
    assert!(u.scoped.is_empty());
  }
}
