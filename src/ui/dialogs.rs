use ratatui::prelude::*;
use ratatui::widgets::Block;
use ratatui::widgets::Borders;
use ratatui::widgets::Clear;
use ratatui::widgets::Paragraph;
use ratatui::widgets::Wrap;

use crate::app::App;
use crate::app::Mode;
use crate::util;
use crate::util::Copied;

pub fn draw(f: &mut Frame, app: &App) {
  match &app.mode {
    Mode::Normal => {}
    Mode::ConfirmSwap(i) => confirm_swap(f, app, *i),
    Mode::ConfirmDelete(i) => confirm_delete(f, app, *i),
    Mode::AddEnterCode { url, input, busy, error, copied, .. } => add_enter_code(f, url, input, *busy, error.as_deref(), *copied),
  }
}

fn confirm_swap(f: &mut Frame, app: &App, i: usize) {
  let Some(p) = app.profiles.get(i) else {
    return;
  };
  let active = app.active_uuid.as_deref() == Some(p.account_uuid());
  let mut lines = vec![Line::raw(""), Line::from(vec![Span::raw("Switch active account to "), Span::styled(p.email().to_owned(), Style::new().bold()), Span::raw("?")])];
  if active {
    lines.push(Line::styled("This account is already active; files will be rewritten.", Style::new().dim()));
  }
  if app.claude_running {
    lines.push(Line::styled("⚠ claude is running — running sessions keep the old account until restarted.", Style::new().yellow()));
  }
  if app.live_unsaved {
    lines.push(Line::styled("⚠ the current live session is UNSAVED and will be lost. Esc, then c to capture it first.", Style::new().red()));
  }
  lines.push(Line::raw(""));
  lines.push(Line::styled("[y] swap    [n] cancel", Style::new().bold()));
  dialog(f, " swap account ", lines, 60, Style::new().cyan());
}

fn confirm_delete(f: &mut Frame, app: &App, i: usize) {
  let Some(p) = app.profiles.get(i) else {
    return;
  };
  let active = app.active_uuid.as_deref() == Some(p.account_uuid());
  let mut lines = vec![Line::raw(""), Line::from(vec![Span::raw("Delete profile "), Span::styled(p.email().to_owned(), Style::new().bold()), Span::raw("?")]), Line::styled("The saved tokens are removed; to re-add you must log in again.", Style::new().dim())];
  if active {
    lines.push(Line::styled("This is the active account — your live session is NOT touched.", Style::new().yellow()));
  }
  lines.push(Line::raw(""));
  lines.push(Line::styled("[y] delete    [n] cancel", Style::new().bold()));
  dialog(f, " delete account ", lines, 60, Style::new().red());
}

fn add_enter_code(f: &mut Frame, url: &str, input: &str, busy: bool, error: Option<&str>, copied: Option<Copied>) {
  // The URL is far longer than a terminal row. Inside a boxed dialog its
  // wrapped rows sit between border characters, so selecting it with the mouse
  // (or a terminal's link detection) yields a broken or truncated URL. Instead
  // the dialog spans the full width with no side borders, and the URL runs
  // edge to edge: selecting its rows copies only the URL, and browsers drop
  // the line breaks when it is pasted.
  let width = f.area().width;
  let step1 = if util::is_ssh() { " 1. Copy this URL (ctrl-y, or select all of its rows), open it in your browser and authorize:" } else { " 1. Open this URL (ctrl-o), or copy it (ctrl-y, or select all of its rows), then authorize:" };
  let mut lines = vec![Line::raw(""), Line::raw(step1)];
  // The URL is ASCII, so byte chunks are whole characters.
  lines.extend(url.as_bytes().chunks(width.max(1) as usize).map(|row| Line::styled(String::from_utf8_lossy(row).into_owned(), Style::new().blue())));
  lines.extend([Line::raw(""), Line::raw(" 2. Paste the code shown after authorizing:"), Line::from(vec![Span::raw("    > "), Span::styled(format!("{input}█"), Style::new().bold())]), Line::raw("")]);
  if busy {
    lines.push(Line::styled(" exchanging code…", Style::new().yellow()));
  } else if let Some(e) = error {
    lines.push(Line::styled(format!(" ✗ {e}"), Style::new().red()));
  } else if copied == Some(Copied::Local) {
    lines.push(Line::styled(" ✓ URL copied to clipboard", Style::new().green()));
  } else if copied == Some(Copied::Terminal) {
    lines.push(Line::styled(" ✓ URL sent to your terminal's clipboard — if pasting gives nothing, your terminal lacks OSC 52: select the URL rows instead", Style::new().green()));
  }
  let block = Block::new().borders(Borders::TOP | Borders::BOTTOM).title(" add account — claude.ai login ").border_style(Style::new().cyan());
  show(f, block, lines, width);
}

fn dialog(f: &mut Frame, title: &str, lines: Vec<Line>, width: u16, border_style: Style) {
  let width = width.min(f.area().width.saturating_sub(4)).max(20);
  let block = Block::bordered().title(title).border_style(border_style).padding(ratatui::widgets::Padding::horizontal(1));
  show(f, block, lines, width);
}

/// Draw `lines` in `block`, `width` columns wide, centered on screen.
fn show(f: &mut Frame, block: Block, lines: Vec<Line>, width: u16) {
  let area = f.area();
  // Estimate wrapped height for long lines so nothing is cut off.
  let probe = Rect::new(0, 0, width, 10);
  let inner = block.inner(probe);
  let inner_w = inner.width.max(1) as usize;
  let chrome = probe.height - inner.height;
  let height: u16 = lines.iter().map(|l| (l.width().max(1)).div_ceil(inner_w) as u16).sum::<u16>() + chrome;
  let height = height.min(area.height.saturating_sub(2));
  let rect = Rect {
    x: area.x + (area.width.saturating_sub(width)) / 2,
    y: area.y + (area.height.saturating_sub(height)) / 2,
    width,
    height,
  };
  f.render_widget(Clear, rect);
  f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }).block(block), rect);
}

#[cfg(test)]
mod tests {
  use ratatui::Terminal;
  use ratatui::backend::TestBackend;

  use super::*;

  /// Rows of the rendered screen, as a mouse selection would copy them.
  fn screen_rows(width: u16, height: u16, url: &str) -> Vec<String> {
    let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
    term.draw(|f| add_enter_code(f, url, "", false, None, None)).unwrap();
    let buf = term.backend().buffer();
    (0..height).map(|y| (0..width).map(|x| buf[(x, y)].symbol()).collect::<String>().trim_end().to_owned()).collect()
  }

  #[test]
  fn selecting_the_url_rows_yields_the_whole_url() {
    let url = crate::oauth::begin_login().unwrap().url;
    for width in [60, 94, 120, 200] {
      let rows = screen_rows(width, 40, &url);
      let first = rows.iter().position(|r| r.starts_with("https://")).expect("URL row");
      let n = url.len().div_ceil(width as usize);
      assert_eq!(rows[first..first + n].concat(), url, "width {width}");
    }
  }
}
