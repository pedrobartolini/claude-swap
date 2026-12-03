// A release build on Windows is a GUI app: no console window behind it.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod text_input;
mod theme;
mod ui;

use gpui::App;
use gpui::Application;
use gpui::Bounds;
use gpui::TitlebarOptions;
use gpui::WindowBounds;
use gpui::WindowOptions;
use gpui::prelude::*;
use gpui::px;
use gpui::size;

fn main() {
  Application::new().run(|cx: &mut App| {
    app::bind_keys(cx);
    text_input::bind_keys(cx);
    cx.on_action(|_: &app::Quit, cx| cx.quit());
    cx.on_window_closed(|cx| {
      if cx.windows().is_empty() {
        cx.quit();
      }
    })
    .detach();

    let bounds = Bounds::centered(None, size(px(1000.), px(640.)), cx);
    let options = WindowOptions {
      window_bounds: Some(WindowBounds::Windowed(bounds)),
      titlebar: Some(TitlebarOptions { title: Some("claude-swap".into()), ..Default::default() }),
      window_min_size: Some(size(px(800.), px(460.))),
      app_id: Some("claude-swap".into()),
      ..Default::default()
    };
    let opened = match claude_swap_core::Manager::open() {
      Ok(manager) => cx.open_window(options, |window, cx| cx.new(|cx| app::SwapApp::new(manager, window, cx))).map(drop),
      Err(e) => {
        let message = format!("{e:#}");
        cx.open_window(options, |_, cx| cx.new(|_| app::StartupError::new(message))).map(drop)
      }
    };
    if let Err(e) = opened {
      eprintln!("claude-swap-gui: could not open a window: {e:#}");
      cx.quit();
      return;
    }
    cx.activate(true);
  });
}
