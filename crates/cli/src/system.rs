//! The bits of the user's desktop a terminal app reaches: the clipboard and
//! the browser — which, over SSH, are on another machine.

use std::io::Write;
use std::process::Command;
use std::process::Stdio;

/// How `copy_to_clipboard` delivered the text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Copied {
  /// A local clipboard tool took it.
  Local,
  /// Sent to the terminal emulator as OSC 52. Terminals without OSC 52
  /// support ignore it silently, so delivery can't be confirmed.
  Terminal,
}

/// Clipboard tools tried in order, with their arguments.
#[cfg(windows)]
const CLIPBOARD_TOOLS: &[(&str, &[&str])] = &[("clip", &[])];
#[cfg(target_os = "macos")]
const CLIPBOARD_TOOLS: &[(&str, &[&str])] = &[("pbcopy", &[])];
/// Wayland first, then X11.
#[cfg(not(any(windows, target_os = "macos")))]
const CLIPBOARD_TOOLS: &[(&str, &[&str])] = &[("wl-copy", &[]), ("xclip", &["-selection", "clipboard"]), ("xsel", &["-ib"])];

/// Copy text to the clipboard of the machine the user is sitting at.
///
/// Over SSH the local tools (wl-copy, xclip, xsel, clip) would fill the
/// *server's* clipboard, so there — and whenever none of them works — the
/// text goes to the terminal emulator as an OSC 52 sequence instead, which
/// travels back over the connection. Windows Terminal, iTerm2, kitty,
/// WezTerm, Alacritty, foot, Ghostty and recent Konsole honor it; tmux needs
/// `set-clipboard on`.
pub fn copy_to_clipboard(text: &str) -> Result<Copied, String> {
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

/// Open `url` in the user's browser.
pub fn open_in_browser(url: &str) -> Result<(), String> {
  if is_ssh() {
    return Err("can't open your browser from an SSH session — copy the URL with ctrl-y".into());
  }
  open::that_detached(url).map_err(|e| format!("could not open a browser: {e} — copy the URL with ctrl-y"))
}

fn osc52(text: &str) -> std::io::Result<()> {
  use base64::Engine;
  let seq = format!("\x1b]52;c;{}\x07", base64::engine::general_purpose::STANDARD.encode(text));
  let mut out = std::io::stdout().lock();
  out.write_all(seq.as_bytes())?;
  out.flush()
}

/// Copy via whichever clipboard tool is installed.
fn copy_with_local_tool(text: &str) -> bool {
  for (cmd, args) in CLIPBOARD_TOOLS {
    let child = Command::new(cmd).args(*args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    let Ok(mut child) = child else {
      continue; // tool not installed
    };
    if let Some(mut stdin) = child.stdin.take() {
      if stdin.write_all(text.as_bytes()).is_err() {
        let _ = child.wait();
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
