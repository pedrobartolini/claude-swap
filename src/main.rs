mod app;
mod claude;
mod oauth;
mod store;
mod ui;
mod usage;
mod util;

use std::time::Duration;

use anyhow::Result;
use ratatui::crossterm::event::DisableBracketedPaste;
use ratatui::crossterm::event::EnableBracketedPaste;
use ratatui::crossterm::event::Event;
use ratatui::crossterm::event::KeyEventKind;
use ratatui::crossterm::event::{self};
use ratatui::crossterm::execute;

fn main() -> Result<()> {
  let mut app = app::App::new()?;
  let mut terminal = ratatui::init();
  let _ = execute!(std::io::stdout(), EnableBracketedPaste);
  let result = run(&mut terminal, &mut app);
  let _ = execute!(std::io::stdout(), DisableBracketedPaste);
  ratatui::restore();
  result
}

fn run(terminal: &mut ratatui::DefaultTerminal, app: &mut app::App) -> Result<()> {
  while !app.quit {
    terminal.draw(|f| ui::draw(f, app))?;
    if event::poll(Duration::from_millis(150))? {
      match event::read()? {
        Event::Key(k) if k.kind == KeyEventKind::Press => app.handle_key(k),
        Event::Paste(s) => app.handle_paste(s),
        _ => {}
      }
    }
    app.drain_msgs();
  }
  Ok(())
}
