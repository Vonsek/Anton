//! When limits open again: which accounts are usable, when waiting work starts, when a reading
//! is worth refreshing, and saved Codex resets. Every decision takes the time as an argument.

use crate::account_choice::AccountChoice;
use crate::codex_limits::{self, Call, Outcome, Reading, SavedResets, CONSUME, READ};
use crate::model::{now_ms, Account, Member, Provider, RunStatus};
use crate::providers;
use crate::quota::{self, exhausted_until, AccountQuota};
use crate::store::Store;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
/// Between two starts after a reset, across all accounts.
pub const WAKE_GAP_MS: i64 = 5_000;
/// How long after a reset starts on that account are still spread out.
const WAKE_SPREAD_MS: i64 = 10 * MINUTE;
/// Providers can be a little late. Read again this long after the announced time.
const RESET_GRACE_MS: i64 = 15_000;
/// The oldest a reading gets while a team is running.
const STALE_MS: i64 = 2 * HOUR;
/// The night shift stops at a limit, so it needs to know what it has used.
const NIGHT_STALE_MS: i64 = 5 * MINUTE;

// Availability

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// The reading shows room left.
    Open,
    /// Every window has reset since the reading, so there is room again.
    Reopened,
    /// Used up until this time.
    Closed(i64),
    Unknown,
}

pub fn state(quota: Option<&AccountQuota>, now: i64) -> State {
    let Some(q) = quota.filter(|q| !q.windows.is_empty()) else { return State::Unknown };
    if let Some(until) = exhausted_until(q, now) {
        return State::Closed(until);
    }
    if q.windows.iter().all(|w| w.resets_at_ms.is_some_and(|t| t <= now)) {
        return State::Reopened;
    }
    let known = |w: &quota::QuotaWindow| w.remaining_pct.is_some() || quota::status_label_sv(&w.status).is_some();
    if q.windows.iter().any(known) { State::Open } else { State::Unknown }
}

/// Percent left before the first ordinary limit is reached. `None` when that is not known.
pub fn room(quota: Option<&AccountQuota>, now: i64) -> Option<u8> {
    let q = quota?;
    match state(Some(q), now) {
        State::Closed(_) => Some(0),
        State::Reopened => Some(100),
        State::Unknown => None,
        State::Open => quota::room(q, now),
    }
}

/// The provider's usual sign-in first, then each added account.
fn accounts_of(all: &[Account], provider: Provider) -> Vec<Option<&Account>> {
    std::iter::once(None).chain(all.iter().filter(|a| a.provider == provider).map(Some)).collect()
}

fn id_of(account: Option<&Account>) -> Option<&str> {
    account.map(|a| a.id.as_str())
}

fn time(s: &Store, key: &str) -> Option<i64> {
    s.get_meta(key)?.parse().ok()
}

// Waiting work

fn hit_key(provider: Provider, account: Option<&str>) -> String {
    format!("limit_hit:{}", quota::key(provider, account))
}

fn opened_key(provider: Provider) -> String {
    format!("limit_opened:{}", provider.as_str())
}

/// A provider refused this account. Its reading is then worth refreshing.
pub fn note_limit(s: &Store, provider: Provider, account: Option<&str>, now: i64) {
    if let Err(e) = s.set_meta(&hit_key(provider, account), &now.to_string()) {
        eprintln!("Could not record the reached limit: {e:#}");
    }
}

fn held_key(m: &Member) -> String {
    format!("limit_held:{}", quota::key(m.provider, m.account_id.as_deref()))
}

/// Whether the member's account is used up. `supervisor::accounts` decides what its work does.
pub fn held(s: &Store, m: &Member, now: i64) -> bool {
    let until = quota::load(s, m.provider, m.account_id.as_deref()).and_then(|q| exhausted_until(&q, now));
    let Some(until) = until else { return false };
    // Remembered so the starts are still spread out after a fresh reading replaces this one.
    if time(s, &held_key(m)) != Some(until) {
        if let Err(e) = s.set_meta(&held_key(m), &until.to_string()) {
            eprintln!("Could not record the waiting account: {e:#}");
        }
    }
    true
}

/// Whether this start follows a reset and must therefore take its turn.
pub fn follows_reset(s: &Store, m: &Member, now: i64) -> bool {
    let recent = |at: i64| (0..WAKE_SPREAD_MS).contains(&(now - at));
    time(s, &held_key(m)).is_some_and(|until| {
        recent(until) || (until > now && time(s, &opened_key(m.provider)).is_some_and(recent))
    })
}

const SLOT: &str = "limit_wake_slot";

pub fn slot_free(s: &Store, now: i64) -> bool {
    // A clock that was set back must not hold everything.
    time(s, SLOT).is_none_or(|last| now - last >= WAKE_GAP_MS || last > now)
}

/// Taken only when a turn begins to start, so deferred work never holds the others back.
pub fn take_slot(s: &Store, now: i64) {
    if let Err(e) = s.set_meta(SLOT, &now.to_string()) {
        eprintln!("Could not space out the starts: {e:#}");
    }
}

// Fresh readings

/// Read an account again only when something may have changed: once when nothing is known, once
/// after a limit error, around each reset, and hourly while it is used up, because providers and
/// owners can open an account early. `tried` is the last attempt in this session.
pub fn refresh_due(q: Option<&AccountQuota>, hit: Option<i64>, tried: Option<i64>, now: i64) -> bool {
    let Some(q) = q else { return tried.is_none() };
    let last = tried.unwrap_or(0);
    if hit.is_some_and(|hit| hit > q.checked_at_ms && last < hit) {
        return true;
    }
    if exhausted_until(q, now).is_some() && now - last.max(q.checked_at_ms) >= HOUR {
        return true;
    }
    let reset = q.windows.iter().filter_map(|w| w.resets_at_ms)
        .filter(|t| *t >= q.checked_at_ms && t + RESET_GRACE_MS <= now).max();
    reset.is_some_and(|t| last < t + RESET_GRACE_MS || (now - last >= 30 * MINUTE && now - t < 6 * HOUR))
}

/// The Go service reports limits only for the default account.
fn can_refresh(provider: Provider, account: Option<&Account>) -> bool {
    provider != Provider::OpenCode || account.is_none()
}

/// The first Claude Code whose `/usage` answer in print mode has the documented report. Older
/// versions could treat it as a prompt, so they are never asked.
const CLAUDE_REPORT: (u32, u32, u32) = (2, 1, 273);
const CLAUDE_BILLED: &str = "claude_usage_read_off";

fn version(text: &str) -> Option<(u32, u32, u32)> {
    let mut parts = text.split_whitespace().next()?.split('.').map(|n| n.parse().ok());
    Some((parts.next()??, parts.next()??, parts.next()??))
}

/// Claude answers `/usage` itself, without a model turn. If a reading ever costs something,
/// it is switched off for good.
fn read_claude(s: &Store, cli: &providers::CliCommand, env: &[(String, String)]) -> Option<Vec<quota::QuotaWindow>> {
    use crate::readiness::run_capture;
    if s.get_meta(CLAUDE_BILLED).is_some() {
        return None;
    }
    let (_, text) = run_capture(cli, &["--version"], env, Duration::from_secs(10))?;
    if version(&text)? < CLAUDE_REPORT {
        return None;
    }
    let args = ["-p", "/usage", "--output-format", "stream-json", "--verbose", "--no-session-persistence",
        "--restricted", "--strict-mcp-config", "--tools", ""];
    let (_, text) = run_capture(cli, &args, env, Duration::from_secs(30))?;
    let (windows, billed) = quota::parse_claude_usage(&text);
    if billed {
        eprintln!("Reading the Claude limits used quota, so it is now switched off.");
        if let Err(e) = s.set_meta(CLAUDE_BILLED, "1") {
            eprintln!("Could not switch it off: {e:#}");
        }
    }
    windows
}

fn account_env(provider: Provider, account: Option<&Account>) -> Vec<(String, String)> {
    account.map(|a| vec![(providers::account_env_var(provider).to_owned(), a.config_dir.clone())])
        .unwrap_or_default()
}

/// Reads one account without using quota. The caller saves the result with `quota::save_probe`.
pub fn probe(s: &Store, provider: Provider, account: Option<&Account>, existing: Option<AccountQuota>) -> AccountQuota {
    if provider == Provider::OpenCode && account.is_none() {
        return quota::probe_go(s.secret_value("OPENCODE_API_KEY").as_deref());
    }
    let cli = providers::resolve_cli(providers::binary_name(provider));
    if provider == Provider::Codex {
        if let Some(cli) = &cli {
            let read = codex_limits::with_server(cli, &account_env(provider, account), Duration::from_secs(25),
                |call| read_codex(call));
            match read {
                Ok(reading) => return keep_reading(s, id_of(account), reading, now_ms()),
                Err(e) => eprintln!("Codex limits: {e:#}"),
            }
        }
    }
    let claude = cli.as_ref().filter(|_| provider == Provider::Claude)
        .and_then(|cli| read_claude(s, cli, &account_env(provider, account)));
    let mut read = quota::probe(provider, account, cli, existing);
    if let Some(windows) = claude {
        read.windows = windows;
        read.note = None;
    }
    read
}

fn read_codex(call: Call) -> Result<Reading> {
    codex_limits::parse_reading(&call(READ, json!({}))?).context("Codex gave no limits")
}

/// Stores the saved resets at once and returns the windows for `save_probe`.
fn keep_reading(s: &Store, account: Option<&str>, reading: Reading, now: i64) -> AccountQuota {
    let saved = reading.saved.as_ref().and_then(|r| serde_json::to_string(r).ok()).unwrap_or_default();
    if let Err(e) = s.set_meta(&saved_key(account), &saved) {
        eprintln!("Could not store the saved resets: {e:#}");
    }
    AccountQuota {
        provider: Provider::Codex, account_id: account.map(str::to_owned), plan: reading.plan,
        windows: reading.windows, note: None, checked_at_ms: now,
    }
}

/// The owner opened the account early on the provider's own page, which Anton cannot see.
/// The old limits are forgotten, so the next turn finds out.
pub fn mark_open(s: &Store, provider: Provider, account: Option<&str>, now: i64) -> Result<()> {
    if let Some(mut q) = quota::load(s, provider, account) {
        q.windows.clear();
        quota::save(s, &q);
    }
    note_limit(s, provider, account, now);
    crate::supervisor::accounts::reopened(s, provider, account);
    s.set_meta(&opened_key(provider), &now.to_string())
}

// Saved resets (Codex only: no other provider lets a program use one)

fn saved_key(account: Option<&str>) -> String {
    format!("saved_resets:{}", quota::key(Provider::Codex, account))
}

fn attempt_key(account: Option<&str>) -> String {
    format!("saved_reset_attempt:{}", quota::key(Provider::Codex, account))
}

fn used_key(account: Option<&str>) -> String {
    format!("saved_reset_used:{}", quota::key(Provider::Codex, account))
}

pub fn saved(s: &Store, account: Option<&str>) -> Option<SavedResets> {
    serde_json::from_str(&s.get_meta(&saved_key(account))?).ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Used {
    pub at: i64,
    /// Whether the account had room afterwards.
    pub opened: bool,
}

pub fn last_used(s: &Store, account: Option<&str>) -> Option<Used> {
    serde_json::from_str(&s.get_meta(&used_key(account))?).ok()
}

/// One use of a reset. It is stored before anything is sent and repeated with the same key until
/// Codex gives a definite answer, so a lost answer or a crash can never use two.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Attempt {
    key: String,
    reset: Option<String>,
    /// Zero when no request is running.
    started: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Redeemed {
    Reset,
    AlreadyUsed,
    NothingToReset,
    NoneLeft,
    /// Automatic use only: the fresh reading showed room after all.
    NotNeeded,
}

/// Uses one saved reset for an account, after reading its limits again.
pub fn redeem(s: &Store, account: Option<&str>, automatic: bool, now: i64, call: Call) -> Result<Redeemed> {
    let reading = read_codex(&mut *call)?;
    let resets = reading.saved.clone().unwrap_or_default();
    let current = quota::save_probe(s, keep_reading(s, account, reading, now));
    if automatic && exhausted_until(&current, now).is_none() {
        return Ok(Redeemed::NotNeeded);
    }
    let attempt = s.with_meta(&attempt_key(account), |raw| {
        let old = raw.and_then(|r| serde_json::from_str::<Attempt>(&r).ok());
        if old.as_ref().is_some_and(|a| a.started > 0 && (0..2 * MINUTE).contains(&(now - a.started))) {
            return (None, Err("A reset is already being used for this account"));
        }
        if old.is_none() && resets.left(now) == 0 {
            return (None, Ok(None));
        }
        let next = Attempt { started: now, ..old.unwrap_or_else(|| Attempt {
            key: uuid::Uuid::new_v4().to_string(),
            reset: resets.next(now).map(|r| r.id.clone()),
            started: now,
        }) };
        (serde_json::to_string(&next).ok(), Ok(Some(next)))
    })?.map_err(anyhow::Error::msg)?;
    let Some(attempt) = attempt else { return Ok(Redeemed::NoneLeft) };

    let mut params = json!({"idempotencyKey": attempt.key});
    if let Some(id) = &attempt.reset {
        params["creditId"] = json!(id);
    }
    let outcome = match call(CONSUME, params).and_then(|r| codex_limits::parse_outcome(&r)) {
        Ok(outcome) => outcome,
        Err(e) => {
            // Unknown result. Keep the key for the next attempt.
            s.set_meta(&attempt_key(account), &serde_json::to_string(&Attempt { started: 0, ..attempt })?)?;
            return Err(e);
        }
    };
    s.set_meta(&attempt_key(account), "")?;
    let result = match outcome {
        Outcome::NothingToReset => return Ok(Redeemed::NothingToReset),
        Outcome::NoneLeft => return Ok(Redeemed::NoneLeft),
        Outcome::Reset => Redeemed::Reset,
        Outcome::AlreadyUsed => Redeemed::AlreadyUsed,
    };
    let after = read_codex(call).map(|reading| quota::save_probe(s, keep_reading(s, account, reading, now)));
    let opened = after.as_ref().is_ok_and(|q| exhausted_until(q, now).is_none());
    // Also when it was used by an earlier attempt whose answer was lost. Otherwise the automatic
    // use would spend the next one on the same limit.
    s.set_meta(&used_key(account), &serde_json::to_string(&Used { at: now, opened })?)?;
    if opened {
        crate::supervisor::accounts::reopened(s, Provider::Codex, account);
        s.set_meta(&opened_key(Provider::Codex), &now_ms().max(now).to_string())?;
    }
    Ok(result)
}

/// The owner's button, and the automatic use when it is switched on.
pub fn redeem_account(db: PathBuf, account: Option<Account>, automatic: bool) -> Result<Redeemed> {
    let cli = providers::resolve_cli(providers::binary_name(Provider::Codex)).context("Codex is not installed")?;
    let env = account_env(Provider::Codex, account.as_ref());
    codex_limits::with_server(&cli, &env, Duration::from_secs(60), move |call| {
        redeem(&Store::open(&db)?, id_of(account.as_ref()), automatic, now_ms(), call)
    })
}

/// The Codex account whose saved reset should be used now, if the owner allows it: every account
/// is known to be used up, work in a running team waits, and no account opens soon by itself.
fn automatic_reset(s: &Store, accounts: &[Account], launched: &[String], now: i64) -> Result<Option<Option<Account>>> {
    if !crate::prefs::Prefs::load(s).auto_saved_reset {
        return Ok(None);
    }
    let mut best: Option<(i64, Option<&Account>)> = None;
    let mut closed = 0;
    let choice = AccountChoice::read(s)?;
    for account in accounts_of(accounts, Provider::Codex) {
        if choice.is_paused(Provider::Codex, id_of(account)) { continue; }
        let Some(q) = quota::load(s, Provider::Codex, id_of(account)) else { return Ok(None) };
        // An account that cannot be read, such as one that is not signed in, offers no room.
        if q.windows.is_empty() { continue; }
        let State::Closed(until) = state(Some(&q), now) else { return Ok(None) };
        if until - now <= 30 * MINUTE { return Ok(None); }
        closed += 1;
        let resets = saved(s, id_of(account)).unwrap_or_default();
        // After a reset that did not help, only the owner may spend another one.
        let allowed = last_used(s, id_of(account))
            .is_none_or(|u| now - u.at >= if u.opened { HOUR } else { 7 * 24 * HOUR });
        if resets.left(now) > 0 && allowed {
            let expires = resets.next(now).and_then(|r| r.expires_at_ms).unwrap_or(i64::MAX);
            if best.is_none_or(|(first, _)| expires < first) {
                best = Some((expires, account));
            }
        }
    }
    let Some((_, account)) = best.filter(|_| closed > 0) else { return Ok(None) };
    for team in launched {
        if !crate::delegation::can_auto_start(s, team)? { continue; }
        for m in s.members(team)?.iter().filter(|m| m.provider == Provider::Codex) {
            if crate::control::state(s, &m.id)? == "active" && !s.pending_inbox(&m.id)?.is_empty()
                && s.runtime(&m.id).status != RunStatus::Paused {
                return Ok(Some(account.cloned()));
            }
        }
    }
    Ok(None)
}

// Background

#[derive(Debug, Clone, PartialEq)]
enum Job {
    Refresh(Provider, Option<Account>),
    UseReset(Option<Account>),
}

/// Runs beside the scheduler: at most one reading or reset at a time, a few seconds apart.
pub struct Watcher {
    db: PathBuf,
    busy: Arc<AtomicBool>,
    next: i64,
    tried: HashMap<String, i64>,
    reset_tried: i64,
}

impl Watcher {
    pub fn new(db: PathBuf) -> Self {
        Watcher { db, busy: Default::default(), next: 0, tried: HashMap::new(), reset_tried: 0 }
    }

    pub fn poll(&mut self, launched: &[String]) -> Result<()> {
        let now = now_ms();
        if (now < self.next && self.next - now <= WAKE_GAP_MS) || self.busy.load(Ordering::SeqCst) {
            return Ok(());
        }
        self.next = now + WAKE_GAP_MS;
        let Some(job) = self.next_job(&Store::open(&self.db)?, launched, now)? else { return Ok(()) };
        struct Done(Arc<AtomicBool>);
        impl Drop for Done {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        self.busy.store(true, Ordering::SeqCst);
        let (done, db) = (Done(self.busy.clone()), self.db.clone());
        crate::background::run(move || {
            let _done = done;
            if let Err(e) = run(db, job) {
                eprintln!("Limits: {e:#}");
            }
        })?;
        Ok(())
    }

    fn next_job(&mut self, s: &Store, launched: &[String], now: i64) -> Result<Option<Job>> {
        let accounts = s.accounts()?;
        for provider in Provider::ALL {
            for account in accounts_of(&accounts, provider) {
                if !can_refresh(provider, account) { continue; }
                let key = quota::key(provider, id_of(account));
                let q = quota::load(s, provider, id_of(account));
                let hit = time(s, &hit_key(provider, id_of(account)));
                if refresh_due(q.as_ref(), hit, self.tried.get(&key).copied(), now) {
                    self.tried.insert(key, now);
                    return Ok(Some(Job::Refresh(provider, account.cloned())));
                }
            }
        }
        let stale = if crate::night::is_running(s) { NIGHT_STALE_MS } else { STALE_MS };
        // While agents work, a reading also ages because the owner uses the same account elsewhere.
        for provider in Provider::ALL.into_iter().filter(|_| !launched.is_empty()) {
            for account in accounts_of(&accounts, provider) {
                let key = quota::key(provider, id_of(account));
                let read = quota::load(s, provider, id_of(account)).map_or(0, |q| q.checked_at_ms);
                let last = self.tried.get(&key).copied().unwrap_or(0).max(read);
                if can_refresh(provider, account) && now - last >= stale {
                    self.tried.insert(key, now);
                    return Ok(Some(Job::Refresh(provider, account.cloned())));
                }
            }
        }
        // A failed attempt keeps its key. Give the connection time before trying again.
        if now - self.reset_tried >= 10 * MINUTE {
            if let Some(account) = automatic_reset(s, &accounts, launched, now)? {
                self.reset_tried = now;
                return Ok(Some(Job::UseReset(account)));
            }
        }
        Ok(None)
    }
}

fn run(db: PathBuf, job: Job) -> Result<()> {
    match job {
        Job::Refresh(provider, account) => {
            let s = Store::open(&db)?;
            let old = quota::load(&s, provider, id_of(account.as_ref()));
            let read = probe(&s, provider, account.as_ref(), old.clone());
            // A failed background reading must not erase what is known about the limits.
            if !read.windows.is_empty() || old.is_none_or(|q| q.windows.is_empty()) {
                quota::save_probe(&s, read);
            }
        }
        Job::UseReset(account) => {
            let name = account.as_ref().map_or_else(|| "Standard".to_owned(), |a| a.name.clone());
            let id = account.as_ref().map(|a| a.id.clone());
            let used = redeem_account(db.clone(), account, true)?;
            if used == Redeemed::Reset {
                let s = Store::open(&db)?;
                let left = saved(&s, id.as_deref()).map_or(0, |r| r.left(now_ms()));
                s.post_display_message(crate::assistant::ID, crate::assistant::NAME, crate::model::USER,
                    &format!("Alla Codex-konton var slut. Jag använde en sparad återställning för kontot {name}. {left} finns kvar."))?;
            }
            ensure!(!matches!(used, Redeemed::NoneLeft | Redeemed::NothingToReset), "the saved reset for {name} could not be used");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
