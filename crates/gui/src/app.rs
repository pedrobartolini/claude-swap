//! The main window: the live session, every saved account with its usage,
//! and the dialogs to switch, remove and add accounts.

use std::time::Duration;

use claude_swap_core::AuthState;
use claude_swap_core::Event;
use claude_swap_core::Manager;
use claude_swap_core::NewAccount;
use claude_swap_core::PendingLogin;
use claude_swap_core::Profile;
use claude_swap_core::Usage;
use claude_swap_core::claude;
use claude_swap_core::format;
use claude_swap_core::util;
use gpui::AnyElement;
use gpui::App;
use gpui::ClipboardItem;
use gpui::Context;
use gpui::Decorations;
use gpui::Div;
use gpui::Entity;
use gpui::FocusHandle;
use gpui::Focusable;
use gpui::FontWeight;
use gpui::KeyBinding;
use gpui::MouseButton;
use gpui::SharedString;
use gpui::Subscription;
use gpui::Task;
use gpui::Window;
use gpui::actions;
use gpui::div;
use gpui::prelude::*;
use gpui::px;

use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::ui::ButtonKind;
use crate::ui::badge;
use crate::ui::button;
use crate::ui::dot;
use crate::ui::meter;
use crate::ui::modal_card;
use crate::ui::note;
use crate::ui::step;

actions!(claude_swap, [Confirm, Cancel, Refresh, AddAccount, Quit]);

/// How often the live session and the Claude Code process are re-checked.
const POLL_EVERY: Duration = Duration::from_secs(5);
/// Accounts are updated from the server — usage and metadata — every this
/// many polls (5 minutes).
const UPDATE_EVERY_POLLS: u32 = 60;

pub fn bind_keys(cx: &mut App) {
  cx.bind_keys([KeyBinding::new("enter", Confirm, None), KeyBinding::new("escape", Cancel, None), KeyBinding::new("secondary-r", Refresh, None), KeyBinding::new("f5", Refresh, None), KeyBinding::new("secondary-n", AddAccount, None), KeyBinding::new("secondary-q", Quit, None)]);
}

enum Modal {
  /// Confirm switching to the profile with this account uuid.
  Swap(String),
  /// Confirm removing the profile with this account uuid.
  Delete(String),
  Add(AddState),
}

struct AddState {
  login: PendingLogin,
  /// The code is being exchanged.
  busy: bool,
  error: Option<String>,
  copied: bool,
}

struct Status {
  text: SharedString,
  error: bool,
}

pub struct SwapApp {
  manager: Manager,
  claude_running: bool,
  modal: Option<Modal>,
  status: Option<Status>,
  /// Account updates still running.
  pending_updates: usize,
  focus: FocusHandle,
  code_input: Entity<TextInput>,
  _poll: Task<()>,
  _appearance: Subscription,
}

impl SwapApp {
  pub fn new(manager: Manager, window: &mut Window, cx: &mut Context<Self>) -> Self {
    let code_input = cx.new(|cx| TextInput::new("Paste the code here", cx));
    let focus = cx.focus_handle();
    window.focus(&focus);

    let poll = cx.spawn(async move |this, cx| {
      let mut polls = 0u32;
      loop {
        cx.background_executor().timer(POLL_EVERY).await;
        polls = polls.wrapping_add(1);
        let alive = this.update(cx, |this, cx| {
          this.manager.rescan();
          this.report("", false, cx);
          this.check_claude_running(cx);
          if polls % UPDATE_EVERY_POLLS == 0 {
            this.update_accounts(cx);
          }
          cx.notify();
        });
        if alive.is_err() {
          break;
        }
      }
    });
    let appearance = cx.observe_window_appearance(window, |_, _, cx| cx.notify());

    let mut this = Self {
      manager,
      claude_running: false,
      modal: None,
      status: None,
      pending_updates: 0,
      focus,
      code_input,
      _poll: poll,
      _appearance: appearance,
    };
    this.check_claude_running(cx);
    this.report("", false, cx);
    this.update_accounts(cx);
    this
  }

  /// Show `text` in the status bar, after whatever the manager did on its
  /// own since the last report (a live session it saved, say). Call after
  /// every manager operation; an empty `text` reports only that.
  fn report(&mut self, text: impl Into<String>, error: bool, cx: &mut Context<Self>) {
    let mut parts = Vec::new();
    let mut error = error;
    let mut captured = false;
    for event in self.manager.take_events() {
      error |= event.is_error();
      captured |= matches!(event, Event::Captured { .. });
      parts.push(sentence(&event.message()));
    }
    let text = text.into();
    if !text.is_empty() {
      parts.push(text);
    }
    if captured {
      self.update_accounts(cx);
    }
    if !parts.is_empty() {
      self.status = Some(Status { text: parts.join(" ").into(), error });
      cx.notify();
    }
  }

  /// Fetch every account's usage and metadata, each on a background thread.
  fn update_accounts(&mut self, cx: &mut Context<Self>) {
    for job in self.manager.update_jobs() {
      self.pending_updates += 1;
      cx.spawn(async move |this, cx| {
        let report = cx.background_executor().spawn(async move { job.run() }).await;
        this
          .update(cx, |this, cx| {
            this.pending_updates = this.pending_updates.saturating_sub(1);
            // Also reports a plan the update found changed.
            match this.manager.apply_update(report) {
              Some(notice) => this.report(sentence(&notice), true, cx),
              None => this.report("", false, cx),
            }
            cx.notify();
          })
          .ok();
      })
      .detach();
    }
    cx.notify();
  }

  /// The process check spawns a process lister, so it runs off the UI thread.
  fn check_claude_running(&mut self, cx: &mut Context<Self>) {
    cx.spawn(async move |this, cx| {
      let running = cx.background_executor().spawn(async { claude::is_running() }).await;
      this
        .update(cx, |this, cx| {
          if this.claude_running != running {
            this.claude_running = running;
            cx.notify();
          }
        })
        .ok();
    })
    .detach();
  }

  fn refresh(&mut self, cx: &mut Context<Self>) {
    self.manager.rescan();
    self.report("", false, cx);
    self.check_claude_running(cx);
    self.update_accounts(cx);
  }

  fn open_modal(&mut self, modal: Modal, window: &mut Window, cx: &mut Context<Self>) {
    self.modal = Some(modal);
    window.focus(&self.focus);
    cx.notify();
  }

  fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    self.modal = None;
    window.focus(&self.focus);
    cx.notify();
  }

  /// Enter: the default button of the open dialog.
  fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    match &self.modal {
      Some(Modal::Swap(uuid)) => {
        let uuid = uuid.clone();
        self.swap(&uuid, window, cx);
      }
      Some(Modal::Delete(uuid)) => {
        let uuid = uuid.clone();
        self.delete(&uuid, window, cx);
      }
      Some(Modal::Add(_)) => self.submit_code(window, cx),
      None => {}
    }
  }

  fn swap(&mut self, uuid: &str, window: &mut Window, cx: &mut Context<Self>) {
    self.close_modal(window, cx);
    match self.manager.swap(uuid) {
      Ok(email) => {
        let hint = if self.claude_running { " Restart running Claude Code sessions to pick it up." } else { "" };
        self.report(format!("Switched to {email}.{hint}"), false, cx);
      }
      Err(e) => self.report(format!("Switch failed: {e:#}."), true, cx),
    }
  }

  fn delete(&mut self, uuid: &str, window: &mut Window, cx: &mut Context<Self>) {
    self.close_modal(window, cx);
    match self.manager.delete(uuid) {
      Ok(email) => self.report(format!("Removed {email}."), false, cx),
      Err(e) => self.report(sentence(&format!("{e:#}")), true, cx),
    }
  }

  fn begin_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    match PendingLogin::begin() {
      Ok(login) => {
        self.code_input.update(cx, |input, cx| input.clear(cx));
        self.modal = Some(Modal::Add(AddState { login, busy: false, error: None, copied: false }));
        window.focus(&self.code_input.focus_handle(cx));
      }
      Err(e) => self.report(sentence(&format!("{e:#}")), true, cx),
    }
    cx.notify();
  }

  fn open_login_page(&mut self, cx: &mut Context<Self>) {
    if let Some(Modal::Add(add)) = &self.modal {
      cx.open_url(add.login.url());
    }
  }

  fn copy_login_link(&mut self, cx: &mut Context<Self>) {
    if let Some(Modal::Add(add)) = &mut self.modal {
      cx.write_to_clipboard(ClipboardItem::new_string(add.login.url().to_owned()));
      add.copied = true;
      cx.notify();
    }
  }

  fn paste_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
      self.code_input.update(cx, |input, cx| input.set_text(&text, cx));
    }
    window.focus(&self.code_input.focus_handle(cx));
  }

  /// Exchange the pasted code on a background thread.
  fn submit_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let code = self.code_input.read(cx).text().to_owned();
    let Some(Modal::Add(add)) = &mut self.modal else {
      return;
    };
    if add.busy {
      return;
    }
    if code.is_empty() {
      add.error = Some("Paste the code the page shows after you authorize.".into());
      cx.notify();
      return;
    }
    add.busy = true;
    add.error = None;
    let login = add.login.clone();
    cx.spawn_in(window, async move |this, cx| {
      let url = login.url().to_owned();
      let result = cx.background_executor().spawn(async move { login.complete(&code) }).await;
      this.update_in(cx, |this, window, cx| this.finish_add(&url, result, window, cx)).ok();
    })
    .detach();
    cx.notify();
  }

  fn finish_add(&mut self, url: &str, result: anyhow::Result<NewAccount>, window: &mut Window, cx: &mut Context<Self>) {
    // The dialog may have been closed, or reopened for another login.
    let same_dialog = matches!(&self.modal, Some(Modal::Add(add)) if add.login.url() == url);
    match result.and_then(|account| self.manager.add_account(account)) {
      Ok(email) => {
        if same_dialog {
          self.close_modal(window, cx);
        }
        self.report(format!("Added {email}."), false, cx);
        self.update_accounts(cx);
      }
      Err(e) => {
        let message = format!("{e:#}");
        match &mut self.modal {
          Some(Modal::Add(add)) if same_dialog => {
            add.busy = false;
            add.error = Some(message);
            self.code_input.update(cx, |input, cx| input.clear(cx));
          }
          _ => self.report(format!("Adding the account failed: {message}."), true, cx),
        }
      }
    }
    cx.notify();
  }

  fn render_header(&self, client_decorated: bool, t: &Theme, cx: &Context<Self>) -> impl IntoElement {
    let live = self.manager.live();
    let live_line = match (&live.email, live.unsaved) {
      (Some(email), false) => div().flex().items_center().gap_1().child(dot(t.ok)).child(email.clone()),
      (Some(email), true) => div().flex().items_center().gap_1().child(dot(t.danger)).child(email.clone()).child(badge("NOT SAVED", t.danger)),
      (None, _) => div().flex().items_center().gap_1().child(dot(t.muted)).child("none"),
    };
    let title = div()
      .flex()
      .flex_col()
      .flex_1()
      .min_w_0()
      .gap_1()
      .child(div().text_lg().font_weight(FontWeight::BOLD).child("claude-swap"))
      .child(
        div()
          .flex()
          .items_center()
          .gap_2()
          .text_xs()
          .text_color(t.muted)
          .child("Live session")
          .child(live_line.text_color(t.text))
          .when(self.claude_running, |d| d.child(badge("CLAUDE CODE RUNNING", t.accent))),
      )
      // Without a system title bar, this is what moves the window.
      .when(client_decorated, |d| d.on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move()));

    div()
      .flex()
      .flex_none()
      .items_center()
      .gap_4()
      .px_5()
      .py_4()
      .border_b_1()
      .border_color(t.border)
      .bg(t.surface)
      .child(title)
      .child(
        div()
          .flex()
          .items_center()
          .gap_2()
          .child(button("refresh", "Refresh", ButtonKind::Secondary, true, t).on_click(cx.listener(|this, _, _, cx| this.refresh(cx))))
          .child(button("add", "Add account", ButtonKind::Primary, true, t).on_click(cx.listener(|this, _, window, cx| this.begin_add(window, cx)))),
      )
      .when(client_decorated, |d| d.child(window_controls(t)))
  }

  /// The live session is saved on sight; this shows only when that failed.
  fn render_unsaved_banner(&self, t: &Theme, cx: &Context<Self>) -> Option<impl IntoElement> {
    let live = self.manager.live();
    if !live.unsaved {
      return None;
    }
    let email = live.email.clone().unwrap_or_default();
    Some(
      div()
        .flex()
        .flex_none()
        .items_center()
        .gap_4()
        .mx_5()
        .mt_4()
        .px_4()
        .py_3()
        .rounded_lg()
        .border_1()
        .border_color(t.danger.opacity(0.5))
        .bg(t.danger.opacity(0.08))
        .child(
          div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(format!("The live session {email} couldn't be saved")))
            .child(note("claude-swap keeps the session Claude Code is using as a profile, but saving this one failed — the status bar says why. Switching accounts is blocked until it is saved, so it can't be lost.", t.muted)),
        )
        .child(button("retry-capture", "Try again", ButtonKind::Primary, true, t).on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))),
    )
  }

  fn render_accounts(&self, t: &Theme, cx: &Context<Self>) -> impl IntoElement {
    let profiles = self.manager.profiles();
    let body = if profiles.is_empty() {
      div()
        .flex()
        .flex_col()
        .items_center()
        .gap_3()
        .py_16()
        .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("No accounts yet"))
        .child(
          div()
            .max_w(px(440.))
            .text_center()
            .text_color(t.muted)
            .child("Add each Claude account you use — or log in to Claude Code, and its session shows up here on its own. claude-swap keeps the sessions side by side and switches Claude Code between them instantly."),
        )
        .child(button("empty-add", "Add account", ButtonKind::Primary, true, t).on_click(cx.listener(|this, _, window, cx| this.begin_add(window, cx))))
    } else {
      let now = util::now_ms();
      let scoped_label = self.manager.scoped_label().unwrap_or("Model").to_owned();
      div().flex().flex_col().gap_2().children(profiles.iter().enumerate().map(|(ix, p)| self.render_account(ix, p, now, &scoped_label, t, cx)))
    };
    div().id("accounts").flex_1().min_h(px(0.)).overflow_y_scroll().px_5().py_4().child(body)
  }

  fn render_account(&self, ix: usize, p: &Profile, now: i64, scoped_label: &str, t: &Theme, cx: &Context<Self>) -> impl IntoElement {
    let uuid = p.account_uuid().to_owned();
    let active = self.manager.is_active(p);
    let auth = p.auth_state(now);
    let (auth_label, auth_color) = match auth {
      AuthState::Ok => ("TOKEN OK", t.ok),
      AuthState::Idle => ("TOKEN IDLE", t.warn),
      AuthState::Dead => ("LOGIN EXPIRED", t.danger),
    };

    let usage: AnyElement = match self.manager.usage(&uuid) {
      Some(Usage::Loaded(u)) => {
        let mut row = div().flex().flex_1().min_w_0().gap_4().child(meter("Session", u.session.as_ref(), false, t)).child(meter("Week", u.week.as_ref(), false, t));
        if u.scoped.is_empty() {
          row = row.child(meter(scoped_label.to_owned(), None, false, t));
        }
        for (label, w) in &u.scoped {
          row = row.child(meter(label.clone(), Some(w), false, t));
        }
        row.into_any_element()
      }
      Some(Usage::Failed(error)) => div().flex_1().min_w_0().line_clamp(2).text_xs().text_color(t.muted).child(format!("Usage unavailable — {error}")).into_any_element(),
      None => div().flex().flex_1().min_w_0().gap_4().child(meter("Session", None, true, t)).child(meter("Week", None, true, t)).child(meter(scoped_label.to_owned(), None, true, t)).into_any_element(),
    };

    let primary: AnyElement = if active {
      badge("ACTIVE", t.ok).into_any_element()
    } else if auth == AuthState::Dead {
      // Logging in again to the same account renews its saved tokens.
      button(("relogin", ix), "Log in again", ButtonKind::Secondary, true, t).on_click(cx.listener(|this, _, window, cx| this.begin_add(window, cx))).into_any_element()
    } else {
      let uuid = uuid.clone();
      button(("switch", ix), "Switch", ButtonKind::Primary, true, t).on_click(cx.listener(move |this, _, window, cx| this.open_modal(Modal::Swap(uuid.clone()), window, cx))).into_any_element()
    };

    let hover_bg = t.surface_hover;
    div()
      .id(("account", ix))
      .flex()
      .items_center()
      .gap_5()
      .px_4()
      .py_3()
      .rounded_lg()
      .border_1()
      .border_color(if active { t.ok.opacity(0.55) } else { t.border })
      .bg(t.surface)
      .hover(move |s| s.bg(hover_bg))
      .child(
        div()
          .flex()
          .flex_col()
          .flex_none()
          .w(px(250.))
          .gap_1()
          .child(div().flex().items_center().gap_2().child(dot(if active { t.ok } else { t.border })).child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(p.email().to_owned())))
          .child(
            div()
              .flex()
              .items_center()
              .gap_1()
              .text_xs()
              .text_color(t.muted)
              .child(badge(p.plan().to_uppercase(), t.accent))
              .child(badge(auth_label, auth_color))
              .child(div().truncate().child(format!("used {}", format::last_used(p, active)))),
          ),
      )
      .child(usage)
      .child(
        div()
          .flex()
          .flex_none()
          .items_center()
          .justify_end()
          .gap_2()
          .w(px(190.))
          .child(primary)
          // The live session always keeps its profile.
          .when(!active, |d| d.child(button(("remove", ix), "Remove", ButtonKind::Ghost, true, t).on_click(cx.listener(move |this, _, window, cx| this.open_modal(Modal::Delete(uuid.clone()), window, cx))))),
      )
  }

  fn render_footer(&self, t: &Theme) -> impl IntoElement {
    let (text, color) = match &self.status {
      Some(s) => (s.text.clone(), if s.error { t.danger } else { t.muted }),
      None => (SharedString::default(), t.muted),
    };
    let right: SharedString = if self.pending_updates > 0 { "Updating accounts…".into() } else { format!("Profiles in {}", self.manager.profiles_dir().display()).into() };
    div()
      .flex()
      .flex_none()
      .items_center()
      .gap_4()
      .px_5()
      .py_2()
      .border_t_1()
      .border_color(t.border)
      .bg(t.surface)
      .text_xs()
      .child(div().flex_1().min_w_0().line_clamp(2).text_color(color).child(text))
      .child(div().flex_none().max_w(px(380.)).truncate().text_color(t.muted).child(right))
  }

  fn render_modal(&self, t: &Theme, cx: &Context<Self>) -> Option<impl IntoElement> {
    let card = match self.modal.as_ref()? {
      Modal::Swap(uuid) => self.render_swap_modal(uuid, t, cx)?,
      Modal::Delete(uuid) => self.render_delete_modal(uuid, t, cx)?,
      Modal::Add(add) => self.render_add_modal(add, t, cx),
    };
    Some(div().absolute().top_0().left_0().size_full().flex().items_center().justify_center().bg(t.scrim).occlude().child(card))
  }

  fn render_swap_modal(&self, uuid: &str, t: &Theme, cx: &Context<Self>) -> Option<Div> {
    let p = self.manager.profile(uuid)?;
    let live = self.manager.live();
    let unsaved = live.email.clone().unwrap_or_default();
    let uuid = uuid.to_owned();
    Some(
      modal_card("Switch account", px(460.), t)
        .child(div().child(format!("Switch Claude Code to {}?", p.email())))
        .when(self.manager.is_active(p), |d| d.child(note("This account is already active; its files will be rewritten.", t.muted)))
        .when(self.claude_running, |d| d.child(note("Claude Code is running — open sessions keep the old account until you restart them.", t.warn)))
        .when(live.unsaved, |d| d.child(note(format!("The live session {unsaved} couldn't be saved, so the switch will be refused until it is."), t.danger)))
        .child(modal_buttons("Switch", ButtonKind::Primary, true, t, cx, move |this, window, cx| this.swap(&uuid, window, cx))),
    )
  }

  fn render_delete_modal(&self, uuid: &str, t: &Theme, cx: &Context<Self>) -> Option<Div> {
    let p = self.manager.profile(uuid)?;
    let uuid = uuid.to_owned();
    Some(
      modal_card("Remove account", px(460.), t)
        .child(div().child(format!("Remove the saved profile of {}?", p.email())))
        .child(note("Its saved tokens are deleted; adding it back takes a new login.", t.muted))
        .child(modal_buttons("Remove", ButtonKind::Danger, true, t, cx, move |this, window, cx| this.delete(&uuid, window, cx))),
    )
  }

  fn render_add_modal(&self, add: &AddState, t: &Theme, cx: &Context<Self>) -> Div {
    let feedback = if add.busy { Some(note("Checking the code…", t.muted)) } else { add.error.clone().map(|e| note(e, t.danger)) };
    modal_card("Add account", px(580.), t)
      .child(
        step(1, "Authorize in your browser", t)
          .child(note("Log in on claude.ai with the account to add. The session Claude Code is using now is not touched.", t.muted))
          .child(
            div()
              .flex()
              .items_center()
              .gap_2()
              .child(button("open-login", "Open login page", ButtonKind::Primary, true, t).on_click(cx.listener(|this, _, _, cx| this.open_login_page(cx))))
              .child(button("copy-login", if add.copied { "Link copied" } else { "Copy link" }, ButtonKind::Secondary, true, t).on_click(cx.listener(|this, _, _, cx| this.copy_login_link(cx)))),
          )
          .child(div().text_xs().text_color(t.muted).truncate().child(add.login.url().to_owned())),
      )
      .child(
        step(2, "Paste the code shown after authorizing", t)
          .child(
            div()
              .flex()
              .items_center()
              .gap_2()
              .child(div().flex_1().min_w_0().child(self.code_input.clone()))
              .child(button("paste-code", "Paste", ButtonKind::Secondary, !add.busy, t).when(!add.busy, |b| b.on_click(cx.listener(|this, _, window, cx| this.paste_code(window, cx))))),
          )
          .children(feedback),
      )
      .child(modal_buttons("Add account", ButtonKind::Primary, !add.busy, t, cx, |this, window, cx| this.submit_code(window, cx)))
  }
}

/// The backend's lowercase messages as status-bar sentences.
fn sentence(message: &str) -> String {
  let mut chars = message.chars();
  let mut out: String = chars.next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
  out.push_str(chars.as_str());
  if !out.ends_with(['.', '!', '?']) {
    out.push('.');
  }
  out
}

/// Cancel plus the dialog's main button.
fn modal_buttons(label: &'static str, kind: ButtonKind, enabled: bool, t: &Theme, cx: &Context<SwapApp>, on_confirm: impl Fn(&mut SwapApp, &mut Window, &mut Context<SwapApp>) + 'static) -> Div {
  div()
    .flex()
    .justify_end()
    .gap_2()
    .pt_2()
    .child(button("modal-cancel", "Cancel", ButtonKind::Secondary, true, t).on_click(cx.listener(|this, _, window, cx| this.close_modal(window, cx))))
    .child(button("modal-confirm", label, kind, enabled, t).when(enabled, |b| b.on_click(cx.listener(move |this, _, window, cx| on_confirm(this, window, cx)))))
}

/// Minimize, maximize and close, for when the window has no system title bar.
fn window_controls(t: &Theme) -> Div {
  div()
    .flex()
    .items_center()
    .gap_1()
    .child(button("window-minimize", "–", ButtonKind::Ghost, true, t).on_click(|_, window, _| window.minimize_window()))
    .child(button("window-maximize", "□", ButtonKind::Ghost, true, t).on_click(|_, window, _| window.zoom_window()))
    .child(button("window-close", "×", ButtonKind::Ghost, true, t).on_click(|_, window, _| window.remove_window()))
}

impl Render for SwapApp {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let t = Theme::of(window);
    let client_decorated = matches!(window.window_decorations(), Decorations::Client { .. });
    div()
      .key_context("ClaudeSwap")
      .track_focus(&self.focus)
      .on_action(cx.listener(|this, _: &Confirm, window, cx| this.confirm(window, cx)))
      .on_action(cx.listener(|this, _: &Cancel, window, cx| {
        if this.modal.is_some() {
          this.close_modal(window, cx);
        }
      }))
      .on_action(cx.listener(|this, _: &Refresh, _, cx| this.refresh(cx)))
      .on_action(cx.listener(|this, _: &AddAccount, window, cx| {
        if this.modal.is_none() {
          this.begin_add(window, cx);
        }
      }))
      .size_full()
      .flex()
      .flex_col()
      .bg(t.bg)
      .text_color(t.text)
      .text_sm()
      .child(self.render_header(client_decorated, &t, cx))
      .children(self.render_unsaved_banner(&t, cx))
      .child(self.render_accounts(&t, cx))
      .child(self.render_footer(&t))
      .children(self.render_modal(&t, cx))
  }
}

/// Shown instead of the main window when the profile store can't be opened.
pub struct StartupError {
  message: SharedString,
}

impl StartupError {
  pub fn new(message: impl Into<SharedString>) -> Self {
    Self { message: message.into() }
  }
}

impl Render for StartupError {
  fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    let t = Theme::of(window);
    div()
      .size_full()
      .flex()
      .flex_col()
      .items_center()
      .justify_center()
      .gap_2()
      .p_8()
      .bg(t.bg)
      .text_color(t.text)
      .child(div().text_lg().font_weight(FontWeight::BOLD).child("claude-swap can't start"))
      .child(div().text_sm().text_color(t.danger).text_center().child(self.message.clone()))
  }
}
