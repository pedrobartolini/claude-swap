use claude_swap_core::AuthState;
use claude_swap_core::Usage;
use claude_swap_core::Window;
use claude_swap_core::format;
use claude_swap_core::util;
use ratatui::prelude::*;
use ratatui::widgets::Block;
use ratatui::widgets::Cell;
use ratatui::widgets::Paragraph;
use ratatui::widgets::Row;
use ratatui::widgets::Table;
use ratatui::widgets::Wrap;

use crate::app::App;

pub fn draw(f: &mut Frame, area: Rect, app: &mut App) {
  let block = Block::bordered().title(" accounts ");
  let manager = &app.manager;
  if manager.profiles().is_empty() {
    // The live session is saved on sight, so this means Claude Code is
    // logged out.
    let msg = "\nno accounts yet\n\npress ctrl-a to log one in — or log in to Claude Code, and its session shows up here";
    f.render_widget(Paragraph::new(msg).centered().wrap(Wrap { trim: true }).block(block), area);
    return;
  }

  // Header for the model-scoped weekly column comes from the API ("Fable").
  let scoped_header = manager.scoped_label().unwrap_or("Model").to_owned();

  let now = util::now_ms();
  let rows: Vec<Row> = manager
    .profiles()
    .iter()
    .map(|p| {
      let active = manager.is_active(p);
      let (session, week, scoped) = match manager.usage(p.account_uuid()) {
        Some(Usage::Loaded(u)) => (window_cell(u.session.as_ref()), window_cell(u.week.as_ref()), if u.scoped.is_empty() { "—".to_owned() } else { u.scoped.iter().map(|(_, w)| window_cell(Some(w))).collect::<Vec<_>>().join(" ") }),
        Some(Usage::Failed(_)) => ("—".into(), "—".into(), "—".into()),
        None => ("…".into(), "…".into(), "…".into()),
      };
      let auth = p.auth_state(now);
      let marker = if active { "✓" } else { "" };
      let row_style = if active { Style::new().green() } else { Style::new() };
      Row::new(vec![Cell::from(marker), Cell::from(p.email().to_owned()), Cell::from(p.plan()), Cell::from(session), Cell::from(week), Cell::from(scoped), Cell::from(format::last_used(p, active)), Cell::from(Span::styled(auth.label(), auth_style(auth)))]).style(row_style)
    })
    .collect();

  let widths = [Constraint::Length(1), Constraint::Min(24), Constraint::Length(9), Constraint::Length(12), Constraint::Length(12), Constraint::Length(12), Constraint::Length(11), Constraint::Length(6)];
  let table = Table::new(rows, widths)
    .column_spacing(2)
    .header(Row::new(vec![String::new(), "Email".into(), "Plan".into(), "Session".into(), "Week".into(), scoped_header, "Last".into(), "Auth".into()]).style(Style::new().bold().dim()))
    .block(block)
    .row_highlight_style(Style::new().reversed())
    .highlight_symbol("▸ ");
  f.render_stateful_widget(table, area, &mut app.table);
}

fn window_cell(w: Option<&Window>) -> String {
  w.map(format::window).unwrap_or_else(|| "—".into())
}

fn auth_style(auth: AuthState) -> Style {
  match auth {
    AuthState::Ok => Style::new().green(),
    AuthState::Idle => Style::new().yellow(),
    AuthState::Dead => Style::new().red().bold(),
  }
}
