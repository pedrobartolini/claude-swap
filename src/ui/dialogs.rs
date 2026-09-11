use ratatui::prelude::*;
use ratatui::widgets::Block;
use ratatui::widgets::Clear;
use ratatui::widgets::Paragraph;
use ratatui::widgets::Wrap;

use crate::app::App;
use crate::app::Mode;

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

fn add_enter_code(f: &mut Frame, url: &str, input: &str, busy: bool, error: Option<&str>, copied: bool) {
  let mut lines = vec![
    Line::raw(""),
    Line::raw("1. Open this URL (ctrl-o) or copy it (ctrl-y), then authorize:"),
    Line::styled(url.to_owned(), Style::new().blue().underlined()),
    Line::raw(""),
    Line::raw("2. Paste the code shown after authorizing:"),
    Line::from(vec![Span::raw("   > "), Span::styled(format!("{input}█"), Style::new().bold())]),
    Line::raw(""),
  ];
  if busy {
    lines.push(Line::styled("exchanging code…", Style::new().yellow()));
  } else if let Some(e) = error {
    lines.push(Line::styled(format!("✗ {e}"), Style::new().red()));
  } else if copied {
    lines.push(Line::styled("✓ URL copied to clipboard", Style::new().green()));
  }
  dialog(f, " add account — claude.ai login ", lines, 90, Style::new().cyan());
}

fn dialog(f: &mut Frame, title: &str, lines: Vec<Line>, width: u16, border_style: Style) {
  let area = f.area();
  let width = width.min(area.width.saturating_sub(4)).max(20);
  // Estimate wrapped height for long lines (the URL) so nothing is cut off.
  let inner_w = width.saturating_sub(4).max(1) as usize;
  let height: u16 = lines.iter().map(|l| (l.width().max(1)).div_ceil(inner_w) as u16).sum::<u16>() + 2;
  let height = height.min(area.height.saturating_sub(2));
  let rect = Rect {
    x: area.x + (area.width.saturating_sub(width)) / 2,
    y: area.y + (area.height.saturating_sub(height)) / 2,
    width,
    height,
  };
  f.render_widget(Clear, rect);
  let block = Block::bordered().title(title).border_style(border_style).padding(ratatui::widgets::Padding::horizontal(1));
  f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }).block(block), rect);
}
