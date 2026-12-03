mod dialogs;
mod table;

use ratatui::prelude::*;

use crate::app::App;
use crate::app::Mode;

pub fn draw(f: &mut Frame, app: &mut App) {
  let [header, main, status, footer] = Layout::vertical([Constraint::Length(1), Constraint::Min(3), Constraint::Length(1), Constraint::Length(1)]).areas(f.area());

  draw_header(f, header, app);
  table::draw(f, main, app);
  draw_status(f, status, app);
  draw_footer(f, footer, app);
  dialogs::draw(f, app);
}

fn draw_header(f: &mut Frame, area: Rect, app: &App) {
  let live = app.manager.live();
  let mut spans = vec![Span::styled(" claude-swap ", Style::new().bold()), Span::raw("· live: ")];
  match (&live.email, live.unsaved) {
    (Some(email), false) => spans.push(Span::styled(email.clone(), Style::new().green())),
    (Some(email), true) => {
      spans.push(Span::styled(email.clone(), Style::new().yellow()));
      spans.push(Span::styled(" (could not be saved)", Style::new().red().bold()));
    }
    (None, _) => spans.push(Span::styled("none", Style::new().red())),
  }
  if app.claude_running {
    spans.push(Span::raw(" · "));
    spans.push(Span::styled("claude is running", Style::new().magenta()));
  }
  f.render_widget(Line::from(spans), area);
}

fn draw_status(f: &mut Frame, area: Rect, app: &App) {
  let Some((msg, is_err)) = &app.status else {
    return;
  };
  let style = if *is_err { Style::new().red() } else { Style::new().dim() };
  f.render_widget(Line::from(Span::styled(format!(" {msg}"), style)), area);
}

fn draw_footer(f: &mut Frame, area: Rect, app: &App) {
  let keys = match app.mode {
    Mode::Normal => " ↑↓ move · enter swap · del delete · ctrl-a add · r refresh · q quit",
    Mode::ConfirmSwap(_) | Mode::ConfirmDelete(_) => " y confirm · n/esc cancel",
    Mode::AddEnterCode { .. } => " paste code · enter submit · ctrl-o open url · ctrl-y copy url · ctrl-u clear · esc cancel",
  };
  f.render_widget(Line::from(Span::styled(keys, Style::new().dim())), area);
}
