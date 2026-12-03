//! The account manager: saved profiles, the live session, the latest usage
//! of each account, and every operation the frontends offer.
//!
//! Operations that only touch local files run synchronously. What only the
//! server knows — each account's usage, and its metadata such as the plan it
//! is on — comes over the network, so the manager hands those fetches out as
//! [`UpdateJob`]s for the frontend to run on a worker thread; each job's
//! [`UpdateReport`] comes back through [`Manager::apply_update`].

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;
use std::time::Instant;

use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use serde_json::Value;

use crate::claude;
use crate::oauth;
use crate::oauth::NewAccount;
use crate::store;
use crate::store::Profile;
use crate::store::Store;
use crate::usage;
use crate::usage::UsageInfo;
use crate::util;

/// A job unreported for this long is presumed lost (each makes at most three
/// requests with a 30 s deadline), so its account can be updated again.
const JOB_STALE_AFTER: Duration = Duration::from_secs(120);

/// How old the usage Claude Code caches may be and still stand in for a
/// fetch that failed: as old as Claude Code itself goes on using it.
const CACHED_USAGE_MAX_AGE_MS: i64 = 3_600_000;

/// The session Claude Code is using right now.
#[derive(Debug, Clone, Default)]
pub struct Live {
  pub uuid: Option<String>,
  pub email: Option<String>,
  /// There is a live session and it belongs to no saved profile, because
  /// saving it failed (reported as [`Event::CaptureFailed`]). Swapping is
  /// refused meanwhile, since it would lose the session.
  pub unsaved: bool,
}

/// Something the manager did on its own, for the frontend to tell the user.
#[derive(Debug, Clone)]
pub enum Event {
  /// The live session belonged to no profile, so it was saved as one.
  Captured { email: String },
  /// Saving the live session as a profile failed. Reported once per
  /// distinct error; the next rescan tries again.
  CaptureFailed { email: String, error: String },
  /// An update found the account on another plan than the one shown so far:
  /// it was upgraded or downgraded.
  PlanChanged { email: String, from: String, to: String },
}

impl Event {
  pub fn message(&self) -> String {
    match self {
      Event::Captured { email } => format!("saved the live session {email} as a profile"),
      Event::CaptureFailed { email, error } => format!("could not save the live session {email}: {error}"),
      Event::PlanChanged { email, from, to } => format!("the plan of {email} changed from {from} to {to}"),
    }
  }

  pub fn is_error(&self) -> bool {
    matches!(self, Event::CaptureFailed { .. })
  }
}

/// Outcome of the latest usage fetch of a profile. A profile with no entry
/// has its first update still running.
#[derive(Debug, Clone)]
pub enum Usage {
  Loaded(UsageInfo),
  Failed(String),
}

struct InFlight {
  since: Instant,
  /// The job will spend the profile's refresh token.
  refreshing: bool,
}

pub struct Manager {
  store: Store,
  profiles: Vec<Profile>,
  live: Live,
  usage: HashMap<String, Usage>,
  in_flight: HashMap<String, InFlight>,
  events: Vec<Event>,
  /// The last capture failure reported, so a persisting one isn't repeated
  /// on every rescan.
  capture_error: Option<String>,
}

impl Manager {
  /// Open the profile store and read the live session (saving it as a
  /// profile if it is new).
  pub fn open() -> Result<Self> {
    let mut manager = Self {
      store: Store::open()?,
      profiles: Vec::new(),
      live: Live::default(),
      usage: HashMap::new(),
      in_flight: HashMap::new(),
      events: Vec::new(),
      capture_error: None,
    };
    manager.rescan();
    Ok(manager)
  }

  /// What happened on its own since the last call — check after every
  /// operation and rescan.
  pub fn take_events(&mut self) -> Vec<Event> {
    std::mem::take(&mut self.events)
  }

  /// Saved profiles, sorted by email.
  pub fn profiles(&self) -> &[Profile] {
    &self.profiles
  }

  pub fn profile(&self, uuid: &str) -> Option<&Profile> {
    self.profiles.iter().find(|p| p.account_uuid() == uuid)
  }

  pub fn live(&self) -> &Live {
    &self.live
  }

  /// The profile is the account Claude Code is using.
  pub fn is_active(&self, p: &Profile) -> bool {
    self.live.uuid.as_deref() == Some(p.account_uuid())
  }

  pub fn usage(&self, uuid: &str) -> Option<&Usage> {
    self.usage.get(uuid)
  }

  /// Name of the model the scoped weekly window covers ("Fable"), taken from
  /// the first usage response that has one.
  pub fn scoped_label(&self) -> Option<&str> {
    self.profiles.iter().find_map(|p| match self.usage.get(p.account_uuid()) {
      Some(Usage::Loaded(u)) => u.scoped.first().map(|(label, _)| label.as_str()),
      _ => None,
    })
  }

  /// Where profiles are stored.
  pub fn profiles_dir(&self) -> &Path {
    self.store.profiles_dir()
  }

  /// Re-read the live session and the saved profiles.
  ///
  /// The live session always has a profile: one that belongs to no saved
  /// profile (Claude Code was logged in some other way, e.g. `claude
  /// /login`) is saved as a new one on the spot, and reported as
  /// [`Event::Captured`]. And since Claude Code rotates tokens as it runs,
  /// fresher live tokens are copied back into the profile they belong to —
  /// which keeps its metadata, the live session knowing nothing newer.
  pub fn rescan(&mut self) {
    let live = claude::read_live();
    let uuid = live.account_uuid().map(str::to_owned);
    self.live = Live { uuid: uuid.clone(), email: live.email().map(str::to_owned), unsaved: false };
    self.profiles = self.store.load_all().unwrap_or_default();

    let mut capture_failed = false;
    if let (Some(uuid), Some(creds), Some(oauth_account)) = (uuid, live.credentials, live.oauth_account) {
      match self.profiles.iter_mut().find(|p| p.account_uuid() == uuid) {
        Some(p) => {
          let live_exp = creds["claudeAiOauth"]["expiresAt"].as_i64().unwrap_or(0);
          if live_exp > p.expires_at() {
            p.credentials = creds;
            p.oauth_account = oauth_account;
            let _ = self.store.save(p);
          }
        }
        None => capture_failed = !self.capture(creds, oauth_account),
      }
    }
    if !capture_failed {
      self.capture_error = None;
    }

    let profiles = &self.profiles;
    self.usage.retain(|uuid, _| profiles.iter().any(|p| p.account_uuid() == uuid));
  }

  /// Save the live session as a new profile. Returns whether it worked.
  fn capture(&mut self, credentials: Value, oauth_account: Value) -> bool {
    let now = util::now_iso();
    let profile = Profile { credentials, oauth_account, metadata: None, added_at: now.clone(), last_used: Some(now) };
    let email = profile.email().to_owned();
    match self.store.save(&profile) {
      Ok(()) => {
        self.profiles.push(profile);
        store::sort_profiles(&mut self.profiles);
        self.events.push(Event::Captured { email });
        true
      }
      Err(e) => {
        self.live.unsaved = true;
        let error = format!("{e:#}");
        if self.capture_error.as_ref() != Some(&error) {
          self.capture_error = Some(error.clone());
          self.events.push(Event::CaptureFailed { email, error });
        }
        false
      }
    }
  }

  /// One update per profile — its usage and its metadata — skipping profiles
  /// whose previous one is still running. Expired access tokens are
  /// refreshed first — except the active account's: the running Claude Code
  /// owns that refresh, and spending its refresh token here would log it
  /// out.
  pub fn update_jobs(&mut self) -> Vec<UpdateJob> {
    let now = util::now_ms();
    let started = Instant::now();
    self.in_flight.retain(|_, job| job.since.elapsed() < JOB_STALE_AFTER);
    let mut jobs = Vec::new();
    for p in &self.profiles {
      let uuid = p.account_uuid();
      if uuid.is_empty() || self.in_flight.contains_key(uuid) {
        continue;
      }
      let expired = p.expires_at() < now + 60_000;
      let refresh = expired && !self.is_active(p);
      self.in_flight.insert(uuid.to_owned(), InFlight { since: started, refreshing: refresh });
      jobs.push(UpdateJob {
        uuid: uuid.to_owned(),
        access_token: p.access_token().unwrap_or_default().to_owned(),
        refresh_token: refresh.then(|| p.refresh_token().unwrap_or_default().to_owned()),
        refresh_dead: p.refresh_expires_at() < now,
      });
    }
    jobs
  }

  /// Take in a finished [`UpdateJob`]: store refreshed tokens, the usage and
  /// the metadata. A plan that changed is reported as
  /// [`Event::PlanChanged`]. Returns a message worth showing the user, if
  /// something went wrong.
  pub fn apply_update(&mut self, report: UpdateReport) -> Option<String> {
    let UpdateReport { uuid, refreshed, refresh_error, usage, metadata } = report;
    self.in_flight.remove(&uuid);
    let mut notice = None;
    if let Some(p) = self.profiles.iter_mut().find(|p| p.account_uuid() == uuid) {
      if let Some(tok) = refreshed {
        let saved = oauth::apply_refresh(&mut p.credentials, &tok).and_then(|()| self.store.save(p));
        if let Err(e) = saved {
          notice = Some(format!("saving the refreshed token of {} failed: {e:#}", p.email()));
        }
      }
      if let Some(metadata) = metadata {
        let plan = p.plan();
        if p.update_metadata(metadata) {
          if let Err(e) = self.store.save(p) {
            notice = Some(format!("saving the account details of {} failed: {e:#}", p.email()));
          }
          if p.plan() != plan {
            self.events.push(Event::PlanChanged { email: p.email().to_owned(), from: plan, to: p.plan() });
          }
        }
      }
    }
    if let Some(error) = refresh_error {
      let label = self.profile(&uuid).map(|p| p.email().to_owned()).unwrap_or_else(|| uuid.clone());
      notice = Some(format!("token refresh failed for {label}: {error}"));
    }
    if let Some(p) = self.profile(&uuid) {
      // The endpoint is rate limited per account, and the active one is
      // being asked by Claude Code too — which keeps the answers it gets.
      let usage = match usage {
        Usage::Failed(error) if self.is_active(p) => cached_usage(&uuid).map(Usage::Loaded).unwrap_or(Usage::Failed(error)),
        usage => usage,
      };
      self.usage.insert(uuid, usage);
    }
    notice
  }

  /// Save a freshly logged-in account. Logging in again to an account that
  /// is already saved renews its tokens and keeps its history. Returns its
  /// email.
  pub fn add_account(&mut self, account: NewAccount) -> Result<String> {
    let email = account.email().to_owned();
    let uuid = account.oauth_account["accountUuid"].as_str().unwrap_or_default();
    let existing = self.profile(uuid);
    let profile = Profile {
      added_at: existing.map(|p| p.added_at.clone()).unwrap_or_else(util::now_iso),
      last_used: existing.and_then(|p| p.last_used.clone()),
      credentials: account.credentials,
      oauth_account: account.oauth_account,
      metadata: Some(account.metadata),
    };
    self.store.save(&profile).context("saving profile")?;
    self.rescan();
    Ok(email)
  }

  /// Make the profile Claude Code's live session, written with the plan the
  /// account is on now rather than the one its login recorded. Running
  /// Claude Code processes keep the old account until restarted. Returns its
  /// email.
  pub fn swap(&mut self, uuid: &str) -> Result<String> {
    if self.in_flight.get(uuid).is_some_and(|job| job.refreshing && job.since.elapsed() < JOB_STALE_AFTER) {
      bail!("this account's token is being refreshed — try again in a moment");
    }
    // Save the outgoing session — a new one as a profile, an existing one's
    // latest rotated tokens into its profile — before its live files are
    // overwritten.
    self.rescan();
    if self.live.unsaved {
      let email = self.live.email.as_deref().unwrap_or("?");
      let error = self.capture_error.as_deref().unwrap_or("unknown error");
      bail!("the live session {email} could not be saved, and switching away would lose it: {error}");
    }
    let p = self.profiles.iter_mut().find(|p| p.account_uuid() == uuid).context("that profile no longer exists")?;
    p.apply_metadata();
    claude::write_live(&p.credentials, &p.oauth_account)?;
    p.last_used = Some(util::now_iso());
    let _ = self.store.save(p);
    let email = p.email().to_owned();
    self.rescan();
    Ok(email)
  }

  /// Delete a saved profile. The active account's can't be: the live
  /// session always keeps its profile. Returns its email.
  pub fn delete(&mut self, uuid: &str) -> Result<String> {
    let p = self.profile(uuid).context("that profile no longer exists")?;
    let email = p.email().to_owned();
    if self.is_active(p) {
      bail!("{email} is the active account — switch to another one before removing it");
    }
    self.store.delete(p)?;
    self.rescan();
    Ok(email)
  }
}

/// The usage Claude Code has cached for the live account, unless it is too
/// old to show.
fn cached_usage(uuid: &str) -> Option<UsageInfo> {
  let (usage, fetched_at) = claude::cached_usage(uuid)?;
  (0..=CACHED_USAGE_MAX_AGE_MS).contains(&(util::now_ms() - fetched_at)).then(|| usage::parse(&usage))
}

/// One profile's update — its usage and its metadata, with a token refresh
/// first when needed — detached from the [`Manager`] so it can run on any
/// thread.
pub struct UpdateJob {
  uuid: String,
  access_token: String,
  /// Present when the access token must be refreshed first.
  refresh_token: Option<String>,
  refresh_dead: bool,
}

/// What an [`UpdateJob`] found, for [`Manager::apply_update`].
pub struct UpdateReport {
  uuid: String,
  /// The token-endpoint response, when the job refreshed the access token.
  refreshed: Option<Value>,
  refresh_error: Option<String>,
  usage: Usage,
  /// The profile endpoint's response. `None` when the fetch failed, which
  /// leaves the profile with the metadata it has.
  metadata: Option<Value>,
}

impl UpdateJob {
  pub fn uuid(&self) -> &str {
    &self.uuid
  }

  /// Run the job. Blocks on the network.
  pub fn run(self) -> UpdateReport {
    let mut report = UpdateReport {
      uuid: self.uuid,
      refreshed: None,
      refresh_error: None,
      usage: Usage::Failed(String::new()),
      metadata: None,
    };
    let mut token = self.access_token;
    if let Some(refresh_token) = self.refresh_token {
      if refresh_token.is_empty() || self.refresh_dead {
        report.usage = Usage::Failed("token expired".into());
        return report;
      }
      match oauth::refresh(&refresh_token) {
        Ok(tok) => {
          if let Some(t) = tok["access_token"].as_str() {
            token = t.to_owned();
          }
          report.refreshed = Some(tok);
        }
        Err(e) => {
          report.refresh_error = Some(format!("{e:#}"));
          report.usage = Usage::Failed("refresh failed".into());
          return report;
        }
      }
    }
    report.usage = match oauth::fetch_usage(&token) {
      Ok(v) => Usage::Loaded(usage::parse(&v)),
      Err(e) => Usage::Failed(format!("{e:#}")),
    };
    report.metadata = oauth::fetch_profile(&token).ok();
    report
  }
}

impl UpdateReport {
  pub fn uuid(&self) -> &str {
    &self.uuid
  }
}

/// Runs against a scratch `$HOME` and `$XDG_CONFIG_HOME`, which only Linux
/// takes the directories from.
#[cfg(all(test, target_os = "linux"))]
mod tests {
  use std::path::PathBuf;
  use std::sync::Mutex;
  use std::sync::MutexGuard;
  use std::sync::PoisonError;

  use serde_json::json;

  use super::*;

  /// A scratch `$HOME` and `$XDG_CONFIG_HOME`, removed when dropped. The
  /// environment belongs to the whole process, so the tests that need one
  /// take turns.
  struct Scratch {
    root: PathBuf,
    _turn: MutexGuard<'static, ()>,
  }

  impl Scratch {
    fn new(name: &str) -> Self {
      static TURN: Mutex<()> = Mutex::new(());
      let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
      let root = std::env::temp_dir().join(format!("claude-swap-test-{}-{name}", std::process::id()));
      let _ = std::fs::remove_dir_all(&root);
      // SAFETY: only tests holding their turn read the environment.
      unsafe {
        std::env::set_var("HOME", root.join("home"));
        std::env::set_var("XDG_CONFIG_HOME", root.join("config"));
      }
      Self { root, _turn: turn }
    }
  }

  impl Drop for Scratch {
    fn drop(&mut self) {
      let _ = std::fs::remove_dir_all(&self.root);
    }
  }

  fn session(uuid: &str, email: &str) -> (Value, Value) {
    let expires_at = util::now_ms() + 3_600_000;
    let credentials = json!({"claudeAiOauth": {"accessToken": format!("at-{uuid}"), "refreshToken": format!("rt-{uuid}"), "expiresAt": expires_at, "subscriptionType": "max"}});
    (credentials, json!({"accountUuid": uuid, "emailAddress": email}))
  }

  fn captured(events: Vec<Event>) -> Vec<String> {
    events.into_iter().filter_map(|e| if let Event::Captured { email } = e { Some(email) } else { None }).collect()
  }

  #[test]
  fn the_live_session_always_has_a_profile() {
    let _scratch = Scratch::new("live");

    // Logged in before claude-swap ever ran: saved at startup.
    let (creds, oauth_account) = session("uuid-a", "a@example.com");
    claude::write_live(&creds, &oauth_account).unwrap();
    let mut m = Manager::open().unwrap();
    assert_eq!(captured(m.take_events()), ["a@example.com"]);
    assert_eq!(m.profiles().len(), 1);
    assert!(!m.live().unsaved);

    // The active account's profile can't be removed.
    assert!(m.delete("uuid-a").is_err());
    assert_eq!(m.profiles().len(), 1);

    // A login made elsewhere shows up on the next rescan, once.
    let (creds, oauth_account) = session("uuid-b", "b@example.com");
    claude::write_live(&creds, &oauth_account).unwrap();
    m.rescan();
    m.rescan();
    assert_eq!(captured(m.take_events()), ["b@example.com"]);
    assert_eq!(m.profiles().iter().map(Profile::email).collect::<Vec<_>>(), ["a@example.com", "b@example.com"]);

    // Swapping keeps both; the one swapped away from can then be removed.
    assert_eq!(m.swap("uuid-a").unwrap(), "a@example.com");
    assert_eq!(m.live().uuid.as_deref(), Some("uuid-a"));
    assert!(m.take_events().is_empty());
    m.delete("uuid-b").unwrap();
    assert_eq!(m.profiles().len(), 1);
  }

  #[test]
  fn an_update_brings_the_plan_up_to_date() {
    let _scratch = Scratch::new("plan");
    let report = |metadata: Option<&Value>| UpdateReport {
      uuid: "uuid-a".into(),
      refreshed: None,
      refresh_error: None,
      usage: Usage::Failed(String::new()),
      metadata: metadata.cloned(),
    };
    let plan = |m: &Manager| m.profile("uuid-a").unwrap().plan();

    // Logged in on max 5x, which is what Claude Code goes on saying.
    let (mut creds, oauth_account) = session("uuid-a", "a@example.com");
    creds["claudeAiOauth"]["rateLimitTier"] = json!("default_claude_max_5x");
    claude::write_live(&creds, &oauth_account).unwrap();
    let mut m = Manager::open().unwrap();
    m.take_events();
    assert_eq!(plan(&m), "max 5x");

    // The account was upgraded since: the update says so, once.
    let upgraded = json!({"account": {"uuid": "uuid-a"}, "organization": {"organization_type": "claude_max", "rate_limit_tier": "default_claude_max_20x"}});
    assert!(m.apply_update(report(Some(&upgraded))).is_none());
    assert_eq!(plan(&m), "max 20x");
    assert!(matches!(m.take_events().as_slice(), [Event::PlanChanged { email, from, to }] if email == "a@example.com" && from == "max 5x" && to == "max 20x"));
    m.apply_update(report(Some(&upgraded)));
    assert!(m.take_events().is_empty());

    // A failed fetch, and another account's answer, leave it alone.
    m.apply_update(report(None));
    m.apply_update(report(Some(&json!({"account": {"uuid": "uuid-b"}, "organization": {"organization_type": "claude_pro"}}))));
    assert_eq!(plan(&m), "max 20x");
    assert!(m.take_events().is_empty());

    // It outlasts the tokens Claude Code rotates, which still come with the
    // plan of the login.
    creds["claudeAiOauth"]["accessToken"] = json!("at-rotated");
    creds["claudeAiOauth"]["expiresAt"] = json!(util::now_ms() + 7_200_000);
    claude::write_live(&creds, &oauth_account).unwrap();
    m.rescan();
    assert_eq!(m.profile("uuid-a").unwrap().access_token(), Some("at-rotated"));
    assert_eq!(plan(&m), "max 20x");

    // Swapping hands Claude Code the session with the plan as it is now.
    m.swap("uuid-a").unwrap();
    let live = claude::read_live();
    let live_oauth = &live.credentials.as_ref().unwrap()["claudeAiOauth"];
    assert_eq!(live_oauth["rateLimitTier"], "default_claude_max_20x");
    assert_eq!(live_oauth["accessToken"], "at-rotated");
    assert_eq!(live.oauth_account.unwrap()["organizationRateLimitTier"], "default_claude_max_20x");
    assert!(m.take_events().is_empty());

    // And a downgrade is followed the same way.
    let downgraded = json!({"account": {"uuid": "uuid-a"}, "organization": {"organization_type": "claude_pro", "rate_limit_tier": "default_claude_ai"}});
    m.apply_update(report(Some(&downgraded)));
    assert_eq!(plan(&m), "pro");
    assert!(matches!(m.take_events().as_slice(), [Event::PlanChanged { from, to, .. }] if from == "max 20x" && to == "pro"));
  }

  #[test]
  fn the_active_account_falls_back_on_the_usage_claude_code_cached() {
    let _scratch = Scratch::new("usage");
    let failed = |uuid: &str| UpdateReport {
      uuid: uuid.into(),
      refreshed: None,
      refresh_error: None,
      usage: Usage::Failed("rate limited".into()),
      metadata: None,
    };
    // What Claude Code leaves in ~/.claude.json after asking for usage.
    let cache = |uuid: &str, fetched_at: i64| {
      let path = claude::claude_json_path().unwrap();
      let mut root: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
      root["cachedUsageUtilization"] = json!({"fetchedAtMs": fetched_at, "accountUuid": uuid, "utilization": {"five_hour": {"utilization": 16.0, "resets_at": null}}});
      std::fs::write(&path, root.to_string()).unwrap();
    };
    let session_pct = |m: &Manager, uuid: &str| match m.usage(uuid) {
      Some(Usage::Loaded(u)) => u.session.as_ref().map(|w| w.pct),
      _ => None,
    };

    let (creds, oauth_account) = session("uuid-b", "b@example.com");
    claude::write_live(&creds, &oauth_account).unwrap();
    let mut m = Manager::open().unwrap();
    let (creds, oauth_account) = session("uuid-a", "a@example.com");
    claude::write_live(&creds, &oauth_account).unwrap();
    m.rescan();

    // Nothing cached: the failure stands.
    m.apply_update(failed("uuid-a"));
    assert!(matches!(m.usage("uuid-a"), Some(Usage::Failed(error)) if error == "rate limited"));

    // Cached a minute ago for the active account: shown in its place.
    cache("uuid-a", util::now_ms() - 60_000);
    m.apply_update(failed("uuid-a"));
    assert_eq!(session_pct(&m, "uuid-a"), Some(16));
    // But never for another account.
    m.apply_update(failed("uuid-b"));
    assert!(matches!(m.usage("uuid-b"), Some(Usage::Failed(_))));

    // Too old, or another account's: the failure stands again.
    cache("uuid-a", util::now_ms() - 2 * CACHED_USAGE_MAX_AGE_MS);
    m.apply_update(failed("uuid-a"));
    assert!(matches!(m.usage("uuid-a"), Some(Usage::Failed(_))));
    cache("uuid-b", util::now_ms());
    m.apply_update(failed("uuid-a"));
    assert!(matches!(m.usage("uuid-a"), Some(Usage::Failed(_))));
  }
}
