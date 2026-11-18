use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use anyhow::Context;
use anyhow::Result;

pub fn now_ms() -> i64 {
  std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("clock before epoch").as_millis() as i64
}

pub fn now_iso() -> String {
  chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Atomically replace `path`: write a temp file in the same directory with the
/// given mode, then rename over the target.
pub fn atomic_write(path: &Path, contents: &[u8], mode: u32) -> Result<()> {
  let dir = path.parent().context("path has no parent directory")?;
  fs::create_dir_all(dir)?;
  let tmp = dir.join(format!(".{}.claude-swap-tmp", path.file_name().unwrap_or_default().to_string_lossy()));
  let _ = fs::remove_file(&tmp); // ensure fresh file so `mode` applies
  {
    let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
    f.write_all(contents)?;
    f.sync_all()?;
  }
  fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
  Ok(())
}

/// How `copy_to_clipboard` delivered the text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Copied {
  /// A local clipboard tool took it.
  Local,
  /// Sent to the terminal emulator as OSC 52. Terminals without OSC 52
  /// support ignore it silently, so delivery can't be confirmed.
  Terminal,
}

/// Copy text to the clipboard of the machine the user is sitting at.
///
/// Over SSH the local tools (wl-copy, xclip, xsel) would fill the *server's*
/// clipboard, so there — and whenever none of them works — the text goes to
/// the terminal emulator as an OSC 52 sequence instead, which travels back
/// over the connection. Windows Terminal, iTerm2, kitty, WezTerm, Alacritty,
/// foot, Ghostty and recent Konsole honor it; tmux needs `set-clipboard on`.
pub fn copy_to_clipboard(text: &str) -> std::result::Result<Copied, String> {
  if !is_ssh() && copy_with_local_tool(text) {
    return Ok(Copied::Local);
  }
  osc52(text).map_err(|e| format!("could not copy: {e}"))?;
  Ok(Copied::Terminal)
}

/// This process runs inside an SSH session, so the user's screen, browser
/// and clipboard are on another machine.
pub fn is_ssh() -> bool {
  ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"].iter().any(|v| std::env::var_os(v).is_some())
}

fn osc52(text: &str) -> std::io::Result<()> {
  use base64::Engine;
  let seq = format!("\x1b]52;c;{}\x07", base64::engine::general_purpose::STANDARD.encode(text));
  let mut out = std::io::stdout().lock();
  out.write_all(seq.as_bytes())?;
  out.flush()
}

/// Copy via whichever tool is installed (Wayland first, then X11).
fn copy_with_local_tool(text: &str) -> bool {
  let candidates: [(&str, &[&str]); 3] = [("wl-copy", &[]), ("xclip", &["-selection", "clipboard"]), ("xsel", &["-ib"])];
  for (cmd, args) in candidates {
    let child = std::process::Command::new(cmd).args(args).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn();
    let Ok(mut child) = child else {
      continue; // tool not installed
    };
    if let Some(mut stdin) = child.stdin.take() {
      if stdin.write_all(text.as_bytes()).is_err() {
        continue;
      }
      // dropping stdin sends EOF so the tool can finish
    }
    match child.wait() {
      Ok(status) if status.success() => return true,
      _ => continue,
    }
  }
  false
}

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
