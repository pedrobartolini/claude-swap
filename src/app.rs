use std::collections::HashMap;
use std::sync::mpsc::Receiver;
use std::sync::mpsc::Sender;
use std::sync::mpsc::channel;
use std::thread;

use anyhow::Result;
use ratatui::crossterm::event::KeyCode;
use ratatui::crossterm::event::KeyEvent;
use ratatui::crossterm::event::KeyModifiers;
use ratatui::widgets::TableState;
use serde_json::Value;

use crate::claude;
use crate::oauth;
use crate::store::Profile;
use crate::store::Store;
use crate::usage::UsageInfo;
use crate::usage::{self};
use crate::util;

pub enum Mode {
  Normal,
  ConfirmSwap(usize),
  ConfirmDelete(usize),
  /// OAuth add wizard: show URL, collect pasted code. On success the profile
  /// is saved immediately, keyed by the account's email.
  AddEnterCode {
    url: String,
    verifier: String,
    state: String,
    input: String,
    busy: bool,
    error: Option<String>,
    /// How the URL was last copied, if it was.
    copied: Option<util::Copied>,
  },
}

/// Results arriving from worker threads.
pub enum Msg {
  Usage { uuid: String, result: Result<UsageInfo, String> },
  Refreshed { uuid: String, token_response: Value },
  RefreshFailed { uuid: String, error: String },
  Exchanged(Box<Result<(Value, Value), String>>),
}

pub struct App {
  store: Store,
  pub profiles: Vec<Profile>,
  pub table: TableState,
  pub mode: Mode,
  /// (message, is_error)
  pub status: Option<(String, bool)>,
  pub active_uuid: Option<String>,
  pub live_email: Option<String>,
  /// The live session belongs to no saved profile.
  pub live_unsaved: bool,
  pub usage: HashMap<String, UsageInfo>,
  pub claude_running: bool,
  pub quit: bool,
  tx: Sender<Msg>,
  rx: Receiver<Msg>,
}

impl App {
  pub fn new() -> Result<Self> {
    let (tx, rx) = channel();
    let mut app = App {
      store: Store::open()?,
      profiles: Vec::new(),
      table: TableState::default(),
      mode: Mode::Normal,
      status: None,
      active_uuid: None,
      live_email: None,
      live_unsaved: false,
      usage: HashMap::new(),
      claude_running: false,
      quit: false,
      tx,
      rx,
    };
    app.rescan(true);
    if app.live_unsaved {
      let email = app.live_email.clone().unwrap_or_default();
      app.status = Some((format!("live session {email} is not saved — press c to capture it"), false));
    }
    Ok(app)
  }

  /// Re-read live state and profiles, sync rotated tokens back into the
  /// store, and optionally kick off usage fetches.
  pub fn rescan(&mut self, fetch_usage: bool) {
    self.claude_running = claude::claude_running();
    let live = claude::read_live();
    self.active_uuid = live.account_uuid().map(str::to_owned);
    self.live_email = live.email().map(str::to_owned);
    self.profiles = self.store.load_all().unwrap_or_default();
    self.live_unsaved = false;

    if let (Some(uuid), Some(creds), Some(oa)) = (self.active_uuid.clone(), live.credentials, live.oauth_account) {
      if let Some(p) = self.profiles.iter_mut().find(|p| p.account_uuid() == uuid) {
        // Claude Code rotates tokens as it runs; keep the freshest copy.
        let live_exp = creds["claudeAiOauth"]["expiresAt"].as_i64().unwrap_or(0);
        if live_exp > p.expires_at() {
          p.credentials = creds;
          p.oauth_account = oa;
          let _ = self.store.save(p);
        }
      } else {
        self.live_unsaved = true;
      }
    }

    match self.table.selected() {
      None if !self.profiles.is_empty() => self.table.select(Some(0)),
      Some(i) if i >= self.profiles.len() => self.table.select(self.profiles.len().checked_sub(1)),
      _ => {}
    }

    if fetch_usage {
      self.spawn_usage_fetches();
    }
  }

  /// One worker per profile: refresh the token if expired (never for the
  /// active account — live Claude Code owns that refresh), then fetch usage.
  fn spawn_usage_fetches(&mut self) {
    let now = util::now_ms();
    for p in &self.profiles {
      let uuid = p.account_uuid().to_owned();
      if uuid.is_empty() {
        continue;
      }
      let is_active = self.active_uuid.as_deref() == Some(&uuid);
      let access = p.access_token().unwrap_or_default().to_owned();
      let refresh = p.refresh_token().unwrap_or_default().to_owned();
      let expired = p.expires_at() < now + 60_000;
      let refresh_dead = p.refresh_expires_at() < now;
      let tx = self.tx.clone();
      thread::spawn(move || {
        let mut token = access;
        if expired && !is_active {
          if refresh.is_empty() || refresh_dead {
            let _ = tx.send(Msg::Usage { uuid, result: Err("token expired".into()) });
            return;
          }
          match oauth::refresh(&refresh) {
            Ok(tok) => {
              if let Some(t) = tok["access_token"].as_str() {
                token = t.to_owned();
              }
              let _ = tx.send(Msg::Refreshed { uuid: uuid.clone(), token_response: tok });
            }
            Err(e) => {
              let _ = tx.send(Msg::RefreshFailed { uuid: uuid.clone(), error: e.to_string() });
              let _ = tx.send(Msg::Usage { uuid, result: Err("refresh failed".into()) });
              return;
            }
          }
        }
        let result = oauth::fetch_usage(&token).map(|v| usage::parse(&v)).map_err(|e| e.to_string());
        let _ = tx.send(Msg::Usage { uuid, result });
      });
    }
  }

  pub fn drain_msgs(&mut self) {
    loop {
      let msg = match self.rx.try_recv() {
        Ok(m) => m,
        Err(_) => break,
      };
      self.handle_msg(msg);
    }
  }

  fn handle_msg(&mut self, msg: Msg) {
    match msg {
      Msg::Usage { uuid, result } => {
        // Errors leave a default (all-None) entry, rendered as "—".
        self.usage.insert(uuid, result.unwrap_or_default());
      }
      Msg::Refreshed { uuid, token_response } => {
        if let Some(p) = self.profiles.iter_mut().find(|p| p.account_uuid() == uuid) {
          if oauth::apply_refresh(&mut p.credentials, &token_response).is_ok() {
            let _ = self.store.save(p);
          }
        }
      }
      Msg::RefreshFailed { uuid, error } => {
        let label = self.profiles.iter().find(|p| p.account_uuid() == uuid).map(|p| p.email().to_owned()).unwrap_or(uuid);
        self.status = Some((format!("token refresh failed for {label}: {error}"), true));
      }
      Msg::Exchanged(result) => match *result {
        Ok((credentials, oauth_account)) => {
          let email = oauth_account["emailAddress"].as_str().unwrap_or("account").to_owned();
          let profile = Profile { credentials, oauth_account, added_at: util::now_iso(), last_used: None };
          match self.store.save(&profile) {
            Ok(()) => {
              self.mode = Mode::Normal;
              self.status = Some((format!("added {email} — select it and press Enter to swap"), false));
              self.rescan(true);
            }
            Err(e) => {
              if let Mode::AddEnterCode { busy, error, .. } = &mut self.mode {
                *busy = false;
                *error = Some(format!("saving profile: {e:#}"));
              }
            }
          }
        }
        Err(e) => {
          if let Mode::AddEnterCode { busy, error, input, .. } = &mut self.mode {
            *busy = false;
            *error = Some(e);
            input.clear();
          } else {
            self.status = Some((e, true));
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
    // Extract a Copy tag first so mode fields can be borrowed per-handler.
    enum Tag {
      Normal,
      Swap(usize),
      Delete(usize),
      Code,
    }
    let tag = match &self.mode {
      Mode::Normal => Tag::Normal,
      Mode::ConfirmSwap(i) => Tag::Swap(*i),
      Mode::ConfirmDelete(i) => Tag::Delete(*i),
      Mode::AddEnterCode { .. } => Tag::Code,
    };
    match tag {
      Tag::Normal => self.key_normal(k),
      Tag::Swap(i) => self.key_confirm_swap(i, k),
      Tag::Delete(i) => self.key_confirm_delete(i, k),
      Tag::Code => self.key_add_code(k),
    }
  }

  pub fn handle_paste(&mut self, s: String) {
    if let Mode::AddEnterCode { input, busy, .. } = &mut self.mode {
      if !*busy {
        input.push_str(s.trim());
      }
    }
  }

  fn selected(&self) -> Option<usize> {
    self.table.selected().filter(|&i| i < self.profiles.len())
  }

  fn move_selection(&mut self, delta: i64) {
    let len = self.profiles.len() as i64;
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
        if let Some(i) = self.selected() {
          self.mode = Mode::ConfirmSwap(i);
        }
      }
      KeyCode::Delete | KeyCode::Char('d') => {
        if let Some(i) = self.selected() {
          self.mode = Mode::ConfirmDelete(i);
        }
      }
      KeyCode::Char('c') => self.capture_live(),
      KeyCode::Char('r') => {
        self.rescan(true);
        self.status = Some(("rescanned".into(), false));
      }
      _ => {}
    }
  }

  fn key_confirm_swap(&mut self, i: usize, k: KeyEvent) {
    match k.code {
      KeyCode::Char('y') | KeyCode::Enter => self.do_swap(i),
      KeyCode::Char('n') | KeyCode::Esc => self.mode = Mode::Normal,
      _ => {}
    }
  }

  fn key_confirm_delete(&mut self, i: usize, k: KeyEvent) {
    match k.code {
      KeyCode::Char('y') | KeyCode::Enter => self.do_delete(i),
      KeyCode::Char('n') | KeyCode::Esc => self.mode = Mode::Normal,
      _ => {}
    }
  }

  fn key_add_code(&mut self, k: KeyEvent) {
    let Mode::AddEnterCode { url, verifier, state, input, busy, error, copied } = &mut self.mode else {
      return;
    };
    if k.modifiers.contains(KeyModifiers::CONTROL) {
      match k.code {
        KeyCode::Char('o') => match open_in_browser(url) {
          Ok(()) => *error = None,
          Err(e) => *error = Some(e),
        },
        KeyCode::Char('y') => match util::copy_to_clipboard(url) {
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
      KeyCode::Char(c) if !*busy => input.push(c),
      KeyCode::Enter if !*busy && !input.trim().is_empty() => {
        *busy = true;
        *error = None;
        let pasted = input.clone();
        let verifier = verifier.clone();
        let state = state.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
          let result = (|| -> Result<(Value, Value), String> {
            let tok = oauth::exchange_code(&pasted, &verifier, &state).map_err(|e| e.to_string())?;
            let access = tok["access_token"].as_str().ok_or("no access_token in response")?;
            let profile = oauth::fetch_profile(access).map_err(|e| format!("profile fetch: {e}"))?;
            let creds = oauth::build_credentials(&tok, &profile).map_err(|e| e.to_string())?;
            let oa = oauth::build_oauth_account(&profile);
            Ok((creds, oa))
          })();
          let _ = tx.send(Msg::Exchanged(Box::new(result)));
        });
      }
      _ => {}
    }
  }

  fn begin_add(&mut self) {
    match oauth::begin_login() {
      Ok(login) => {
        self.mode = Mode::AddEnterCode {
          url: login.url,
          verifier: login.verifier,
          state: login.state,
          input: String::new(),
          busy: false,
          error: None,
          copied: None,
        }
      }
      Err(e) => self.status = Some((format!("{e:#}"), true)),
    }
  }

  /// Save the current live session as a profile (no dialog — the email is
  /// the identity).
  fn capture_live(&mut self) {
    if !self.live_unsaved {
      self.status = Some(("live session is already saved (or there is none)".into(), false));
      return;
    }
    let live = claude::read_live();
    let (Some(credentials), Some(oauth_account)) = (live.credentials, live.oauth_account) else {
      self.status = Some(("no live session to capture".into(), true));
      return;
    };
    let email = oauth_account["emailAddress"].as_str().unwrap_or("account").to_owned();
    let profile = Profile { credentials, oauth_account, added_at: util::now_iso(), last_used: Some(util::now_iso()) };
    match self.store.save(&profile) {
      Ok(()) => {
        self.status = Some((format!("captured live session as {email}"), false));
        self.rescan(true);
      }
      Err(e) => self.status = Some((format!("saving profile: {e:#}"), true)),
    }
  }

  fn do_swap(&mut self, i: usize) {
    self.mode = Mode::Normal;
    let Some(p) = self.profiles.get_mut(i) else {
      return;
    };
    match claude::write_live(&p.credentials, &p.oauth_account) {
      Ok(()) => {
        p.last_used = Some(util::now_iso());
        let _ = self.store.save(p);
        let email = p.email().to_owned();
        let running = self.claude_running;
        self.rescan(false);
        let hint = if running { " — restart running claude sessions" } else { "" };
        self.status = Some((format!("switched to {email}{hint}"), false));
      }
      Err(e) => self.status = Some((format!("swap failed: {e:#}"), true)),
    }
  }

  fn do_delete(&mut self, i: usize) {
    self.mode = Mode::Normal;
    let Some(p) = self.profiles.get(i) else {
      return;
    };
    let email = p.email().to_owned();
    match self.store.delete(p) {
      Ok(()) => {
        self.status = Some((format!("deleted {email}"), false));
        self.rescan(false);
      }
      Err(e) => self.status = Some((format!("{e:#}"), true)),
    }
  }
}

fn open_in_browser(url: &str) -> Result<(), String> {
  if util::is_ssh() {
    return Err("can't open your browser from an SSH session — copy the URL with ctrl-y".into());
  }
  std::process::Command::new("xdg-open")
    .arg(url)
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null())
    .spawn()
    .map(drop)
    .map_err(|e| format!("xdg-open: {e} — copy the URL with ctrl-y"))
}
