mod app;
mod system;
mod ui;

use std::time::Duration;

use anyhow::Result;
use ratatui::crossterm::event::Event;
use ratatui::crossterm::event::KeyEventKind;
use ratatui::crossterm::event::{self};

fn main() -> Result<()> {
  let mut app = app::App::new()?;
  let mut terminal = ratatui::init();
  set_bracketed_paste(true);
  let result = run(&mut terminal, &mut app);
  set_bracketed_paste(false);
  ratatui::restore();
  result
}

fn run(terminal: &mut ratatui::DefaultTerminal, app: &mut app::App) -> Result<()> {
  while !app.quit {
    terminal.draw(|f| ui::draw(f, app))?;
    if event::poll(Duration::from_millis(150))? {
      match event::read()? {
        // Windows reports key releases too.
        Event::Key(k) if k.kind == KeyEventKind::Press => app.handle_key(k),
        Event::Paste(s) => app.handle_paste(s),
        _ => {}
      }
    }
    app.tick();
  }
  Ok(())
}

/// Bracketed paste delivers a paste as a single event. crossterm reads the
/// Windows console through its key-event API, which has no paste event, so
/// there it stays off and a paste arrives as ordinary key presses — which the
/// code prompt accepts just the same.
fn set_bracketed_paste(on: bool) {
  #[cfg(not(windows))]
  {
    use ratatui::crossterm::event::DisableBracketedPaste;
    use ratatui::crossterm::event::EnableBracketedPaste;
    use ratatui::crossterm::execute;
    let _ = if on { execute!(std::io::stdout(), EnableBracketedPaste) } else { execute!(std::io::stdout(), DisableBracketedPaste) };
  }
  #[cfg(windows)]
  let _ = on;
}
