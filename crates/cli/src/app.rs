use std::sync::mpsc::Receiver;
use std::sync::mpsc::Sender;
use std::sync::mpsc::channel;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use anyhow::Result;
use claude_swap_core::Event;
use claude_swap_core::Manager;
use claude_swap_core::NewAccount;
use claude_swap_core::PendingLogin;
use claude_swap_core::UpdateReport;
use claude_swap_core::Usage;
use claude_swap_core::claude;
use ratatui::crossterm::event::KeyCode;
use ratatui::crossterm::event::KeyEvent;
use ratatui::crossterm::event::KeyModifiers;
use ratatui::widgets::TableState;

use crate::system;

/// How often the live session is re-read, so a login made elsewhere (e.g.
/// `claude /login`) is saved as a profile while the UI is open.
const LIVE_RESCAN_EVERY: Duration = Duration::from_secs(5);

pub enum Mode {
  Normal,
  /// Confirm swapping to the profile with this account uuid.
  ConfirmSwap(String),
  /// Confirm deleting the profile with this account uuid.
  ConfirmDelete(String),
  /// OAuth add wizard: show URL, collect pasted code. On success the profile
  /// is saved immediately, keyed by the account's email.
  AddEnterCode {
    login: PendingLogin,
    input: String,
    busy: bool,
    error: Option<String>,
    /// How the URL was last copied, if it was.
    copied: Option<system::Copied>,
  },
}

/// Results arriving from worker threads.
enum Msg {
  Updated(Box<UpdateReport>),
  Exchanged(Box<Result<NewAccount, String>>),
}

pub struct App {
  pub manager: Manager,
  pub table: TableState,
  pub mode: Mode,
  /// (message, is_error)
  pub status: Option<(String, bool)>,
  pub claude_running: bool,
  pub quit: bool,
  last_rescan: Instant,
  tx: Sender<Msg>,
  rx: Receiver<Msg>,
}

impl App {
  pub fn new() -> Result<Self> {
    let (tx, rx) = channel();
    let mut app = App {
      manager: Manager::open()?,
      table: TableState::default(),
      mode: Mode::Normal,
      status: None,
      claude_running: false,
      quit: false,
      last_rescan: Instant::now(),
      tx,
      rx,
    };
    app.rescan(true);
    app.tick();
    Ok(app)
  }

  /// Re-read live state and profiles, and optionally update the accounts
  /// from the server.
  fn rescan(&mut self, update: bool) {
    self.claude_running = claude::is_running();
    self.manager.rescan();
    self.last_rescan = Instant::now();
    if update {
      self.spawn_updates();
    }
  }

  /// Fetch every account's usage and metadata, one worker per profile;
  /// results come back through `tick`.
  fn spawn_updates(&mut self) {
    for job in self.manager.update_jobs() {
      let tx = self.tx.clone();
      thread::spawn(move || {
        let _ = tx.send(Msg::Updated(Box::new(job.run())));
      });
    }
  }

  /// Show `text` on the status line, after whatever the manager did on its
  /// own since the last report (a live session it saved, say).
  fn set_status(&mut self, text: impl Into<String>, error: bool) {
    let mut parts = Vec::new();
    let mut error = error;
    let mut captured = false;
    for event in self.manager.take_events() {
      error |= event.is_error();
      captured |= matches!(event, Event::Captured { .. });
      parts.push(event.message());
    }
    let text = text.into();
    if !text.is_empty() {
      parts.push(text);
    }
    if captured {
      self.spawn_updates();
    }
    if !parts.is_empty() {
      self.status = Some((parts.join(" · "), error));
    }
  }

  /// Take in worker results, re-read the live session now and then, and
  /// keep the selection on a profile.
  pub fn tick(&mut self) {
    while let Ok(msg) = self.rx.try_recv() {
      self.handle_msg(msg);
    }
    // Only the files: the process check would stall input on Windows.
    if self.last_rescan.elapsed() >= LIVE_RESCAN_EVERY {
      self.manager.rescan();
      self.last_rescan = Instant::now();
    }
    self.set_status("", false);
    let len = self.manager.profiles().len();
    match self.table.selected() {
      None if len > 0 => self.table.select(Some(0)),
      Some(i) if i >= len => self.table.select(len.checked_sub(1)),
      _ => {}
    }
  }

  fn handle_msg(&mut self, msg: Msg) {
    match msg {
      Msg::Updated(report) => {
        let uuid = report.uuid().to_owned();
        if let Some(notice) = self.manager.apply_update(*report) {
          self.set_status(notice, true);
        } else if let (Some(Usage::Failed(error)), Some(p)) = (self.manager.usage(&uuid), self.manager.profile(&uuid)) {
          // The table has no room for why a row shows no usage.
          let why = format!("no usage for {}: {error}", p.email());
          self.set_status(why, true);
        }
      }
      Msg::Exchanged(result) => match *result {
        Ok(account) => match self.manager.add_account(account) {
          Ok(email) => {
            self.mode = Mode::Normal;
            self.set_status(format!("added {email} — select it and press Enter to swap"), false);
            self.spawn_updates();
          }
          Err(e) => {
            if let Mode::AddEnterCode { busy, error, .. } = &mut self.mode {
              *busy = false;
              *error = Some(format!("{e:#}"));
            } else {
              self.set_status(format!("{e:#}"), true);
            }
          }
        },
        Err(e) => {
          if let Mode::AddEnterCode { busy, error, input, .. } = &mut self.mode {
            *busy = false;
            *error = Some(e);
            input.clear();
          } else {
            self.set_status(e, true);
          }
        }
      },
    }
  }

  pub fn handle_key(&mut self, k: KeyEvent) {
    if k.modifiers.contains(KeyModifiers::CONTROL) && k.code == KeyCode::Char('c') {
      self.quit = true;
      return;
    }
    match &self.mode {
      Mode::Normal => self.key_normal(k),
      Mode::ConfirmSwap(uuid) => {
        let uuid = uuid.clone();
        self.key_confirm(k, |app| app.do_swap(&uuid));
      }
      Mode::ConfirmDelete(uuid) => {
        let uuid = uuid.clone();
        self.key_confirm(k, |app| app.do_delete(&uuid));
      }
      Mode::AddEnterCode { .. } => self.key_add_code(k),
    }
  }

  pub fn handle_paste(&mut self, s: String) {
    if let Mode::AddEnterCode { input, busy, .. } = &mut self.mode {
      if !*busy {
        input.push_str(s.trim());
      }
    }
  }

  fn selected_uuid(&self) -> Option<String> {
    let i = self.table.selected()?;
    self.manager.profiles().get(i).map(|p| p.account_uuid().to_owned())
  }

  fn move_selection(&mut self, delta: i64) {
    let len = self.manager.profiles().len() as i64;
    if len == 0 {
      return;
    }
    let cur = self.table.selected().unwrap_or(0) as i64;
    self.table.select(Some(((cur + delta).rem_euclid(len)) as usize));
  }

  fn key_normal(&mut self, k: KeyEvent) {
    match k.code {
      KeyCode::Char('a') if k.modifiers.contains(KeyModifiers::CONTROL) => self.begin_add(),
      KeyCode::Char('q') | KeyCode::Esc => self.quit = true,
      KeyCode::Up | KeyCode::Char('k') => self.move_selection(-1),
      KeyCode::Down | KeyCode::Char('j') => self.move_selection(1),
      KeyCode::Enter => {
        if let Some(uuid) = self.selected_uuid() {
          self.mode = Mode::ConfirmSwap(uuid);
        }
      }
      KeyCode::Delete | KeyCode::Char('d') => {
        if let Some(uuid) = self.selected_uuid() {
          if self.manager.profile(&uuid).is_some_and(|p| self.manager.is_active(p)) {
            self.set_status("the active account can't be removed — switch to another one first", true);
          } else {
            self.mode = Mode::ConfirmDelete(uuid);
          }
        }
      }
      KeyCode::Char('r') => {
        self.rescan(true);
        self.set_status("rescanned", false);
      }
      _ => {}
    }
  }

  fn key_confirm(&mut self, k: KeyEvent, confirm: impl FnOnce(&mut Self)) {
    match k.code {
      KeyCode::Char('y') | KeyCode::Enter => {
        self.mode = Mode::Normal;
        confirm(self);
      }
      KeyCode::Char('n') | KeyCode::Esc => self.mode = Mode::Normal,
      _ => {}
    }
  }

  fn key_add_code(&mut self, k: KeyEvent) {
    let Mode::AddEnterCode { login, input, busy, error, copied } = &mut self.mode else {
      return;
    };
    if k.modifiers.contains(KeyModifiers::CONTROL) {
      match k.code {
        KeyCode::Char('o') => match system::open_in_browser(login.url()) {
          Ok(()) => *error = None,
          Err(e) => *error = Some(e),
        },
        KeyCode::Char('y') => match system::copy_to_clipboard(login.url()) {
          Ok(how) => {
            *copied = Some(how);
            *error = None;
          }
          Err(e) => *error = Some(e),
        },
        KeyCode::Char('u') => input.clear(),
        _ => {}
      }
      return;
    }
    match k.code {
      KeyCode::Esc => self.mode = Mode::Normal,
      KeyCode::Backspace => {
        input.pop();
      }
      // Pastes arrive as key presses where bracketed paste is unavailable.
      KeyCode::Char(c) if !*busy && !c.is_whitespace() => input.push(c),
      KeyCode::Enter if !*busy && !input.trim().is_empty() => {
        *busy = true;
        *error = None;
        let pasted = input.clone();
        let login = login.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
          let result = login.complete(&pasted).map_err(|e| format!("{e:#}"));
          let _ = tx.send(Msg::Exchanged(Box::new(result)));
        });
      }
      _ => {}
    }
  }

  fn begin_add(&mut self) {
    match PendingLogin::begin() {
      Ok(login) => self.mode = Mode::AddEnterCode { login, input: String::new(), busy: false, error: None, copied: None },
      Err(e) => self.set_status(format!("{e:#}"), true),
    }
  }

  fn do_swap(&mut self, uuid: &str) {
    self.claude_running = claude::is_running();
    match self.manager.swap(uuid) {
      Ok(email) => {
        let hint = if self.claude_running { " — restart running claude sessions" } else { "" };
        self.set_status(format!("switched to {email}{hint}"), false);
      }
      Err(e) => self.set_status(format!("swap failed: {e:#}"), true),
    }
  }

  fn do_delete(&mut self, uuid: &str) {
    match self.manager.delete(uuid) {
      Ok(email) => self.set_status(format!("deleted {email}"), false),
      Err(e) => self.set_status(format!("{e:#}"), true),
    }
  }
}
