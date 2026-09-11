use ratatui::prelude::*;
use ratatui::widgets::Block;
use ratatui::widgets::Cell;
use ratatui::widgets::Paragraph;
use ratatui::widgets::Row;
use ratatui::widgets::Table;
use ratatui::widgets::Wrap;

use crate::app::App;
use crate::store::Profile;
use crate::usage::Window;
use crate::util;

pub fn draw(f: &mut Frame, area: Rect, app: &mut App) {
  let block = Block::bordered().title(" accounts ");
  if app.profiles.is_empty() {
    let msg = "\nno accounts yet\n\npress ctrl-a to log one in, or c to capture the current live session";
    f.render_widget(Paragraph::new(msg).centered().wrap(Wrap { trim: true }).block(block), area);
    return;
  }

  // Header for the model-scoped weekly column comes from the API ("Fable").
  let scoped_header =
    app.usage.values().find_map(|u| u.scoped.first().map(|(label, _)| label.clone())).unwrap_or_else(|| "Model".to_owned());

  let now = util::now_ms();
  let active_uuid = app.active_uuid.clone();
  let rows: Vec<Row> = app
    .profiles
    .iter()
    .map(|p| {
      let active = active_uuid.as_deref() == Some(p.account_uuid());
      let usage = app.usage.get(p.account_uuid());
      let (session, week, scoped) = match usage {
        Some(u) => (
          window_cell(u.session.as_ref()),
          window_cell(u.week.as_ref()),
          if u.scoped.is_empty() {
            "—".to_owned()
          } else {
            u.scoped.iter().map(|(_, w)| window_cell(Some(w))).collect::<Vec<_>>().join(" ")
          },
        ),
        None => ("…".into(), "…".into(), "…".into()),
      };
      let last_used = if active { "now".into() } else { p.last_used.as_deref().map(util::humanize_ago).unwrap_or_else(|| "—".into()) };
      let (auth, auth_style) = auth_state(p, now);
      let marker = if active { "✓" } else { "" };
      let row_style = if active { Style::new().green() } else { Style::new() };
      Row::new(vec![
        Cell::from(marker),
        Cell::from(p.email().to_owned()),
        Cell::from(p.plan()),
        Cell::from(session),
        Cell::from(week),
        Cell::from(scoped),
        Cell::from(last_used),
        Cell::from(Span::styled(auth, auth_style)),
      ])
      .style(row_style)
    })
    .collect();

  let widths = [
    Constraint::Length(1),
    Constraint::Min(24),
    Constraint::Length(9),
    Constraint::Length(12),
    Constraint::Length(12),
    Constraint::Length(12),
    Constraint::Length(11),
    Constraint::Length(6),
  ];
  let table = Table::new(rows, widths)
    .column_spacing(2)
    .header(
      Row::new(vec![String::new(), "Email".into(), "Plan".into(), "Session".into(), "Week".into(), scoped_header, "Last".into(), "Auth".into()])
        .style(Style::new().bold().dim()),
    )
    .block(block)
    .row_highlight_style(Style::new().reversed())
    .highlight_symbol("▸ ");
  f.render_stateful_widget(table, area, &mut app.table);
}

/// "7% 03:29" / "61% Aug 1" — percent used plus when the window resets.
fn window_cell(w: Option<&Window>) -> String {
  match w {
    Some(w) => match w.resets_at.as_deref() {
      Some(iso) => format!("{}% {}", w.pct, util::format_reset(iso)),
      None => format!("{}%", w.pct),
    },
    None => "—".into(),
  }
}

/// "ok" = usable now; "idle" = access token expired but refreshable on
/// demand; "dead" = refresh token expired, needs a fresh login.
fn auth_state(p: &Profile, now: i64) -> (&'static str, Style) {
  if p.refresh_expires_at() < now {
    ("dead", Style::new().red().bold())
  } else if p.expires_at() < now {
    ("idle", Style::new().yellow())
  } else {
    ("ok", Style::new().green())
  }
}
