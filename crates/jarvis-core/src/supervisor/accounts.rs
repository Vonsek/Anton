//! Chooses the service and account for each turn, and carries the conversation along when it
//! changes. Limits and expired sign-ins are stored per account, so every agent learns from the
//! first refusal and nobody returns to an account before it can work again.
//!
//! `account_plan` orders the accounts of one service, `service_rules` holds what the owner
//! allows, and `account_choice` the owner's own order and pauses.
use super::account_plan::{self as plan, Decision, Hold, Meter, Span, State, View, Why, Window};
use super::*;
use crate::account_choice::{self, AccountChoice};
use crate::service_rules::{Rules, Scope, Service};
use crate::{credits, quota};
use serde::{Deserialize, Serialize};

/// Shown while a message waits. The reset time follows after ": ".
pub const WAITING: &str = "Väntar på ny kvot, fortsätter av sig själv";
/// Added to a stored refusal, followed by the reset time in milliseconds.
const RESUMES: &str = " | resumes ";
/// Without a reported reset time, a refused account is tried again after this long.
const RETRY_LIMIT_MS: i64 = 30 * 60_000;
const RETRY_RATE_MS: i64 = 5 * 60_000;
/// A key that is billed per use has no limits that Anton can read.
const RETRY_KEY_MS: i64 = 60 * 60_000;
/// The limit ended just before the refusal was recorded.
const RETRY_SOON_MS: i64 = 5_000;
/// Percent of the last open account that automatic work leaves for what the owner writes.
const RESERVE: f64 = 10.0;
const RESERVE_KEY: &str = "main_chat_reserve_pct";
const KEPT: &str = "Sparar resten av kvoten åt det du skriver själv";
const BUSY: &str = "Väntar på att pågående jobb blir klara";
const PAUSED: &str = "Alla konton är pausade";
const RULE: &str = "En regel stoppar arbetet";
pub const UNREADABLE: &str = "Dina regler för tjänster och konton går inte att läsa, så arbetet väntar";
const CREDITS: &str = "DeepSeek-saldot eller din gräns för det går inte att läsa, så arbetet väntar. Spara gränsen igen under Abonnemang.";
/// Goes before the reason why an agent waits, or before its sign-in error.
const KEY_HELD: &str = "Den delade API-nyckeln används inte, eftersom Andra API-nycklar inte står på Automatiskt.";
/// Added to a stored sign-in error when such a key was held back.
const HELD: &str = " | shared key held back";
/// Claude would go on with extra usage that is billed afterwards, and the owner does not allow it.
const PAID: &str = "Usage limit reached: the work would go on as paid extra usage";
/// The same when the plan has room left, so the model itself is what costs.
pub(super) const PAID_MODEL: &str = "Usage limit reached: this model only runs as paid extra usage";
const PAID_MODEL_TEXT: &str = "Modellen ingår inte i abonnemanget och skulle kosta extra, så arbetet väntar. Byt modell, eller ställ Andra API-nycklar på Automatiskt under Abonnemang.";
/// The same work was stopped this many times on one account, so it waits for the owner.
const PAID_TRIED: &str = "Usage limit reached: stopped again and again before paid extra usage";
const PAID_TRIES: usize = 3;
/// An account can be used up at most twice in this time without anything being wrong.
const PAID_SPAN_MS: i64 = 5 * 60 * 60_000;
const PAID_TRIED_TEXT: &str = "Arbetet har stoppats flera gånger, eftersom det skulle ha kostat extra utöver abonnemanget. Nu väntar det på dig. Skriv igen när kvoten räcker, byt modell, eller ställ Andra API-nycklar på Automatiskt under Abonnemang.";
/// Shown instead of WAITING when Claude would go on, but only as paid extra usage.
const PAID_WAIT: &str = "Abonnemangets gräns är nådd och betald extra användning är inte tillåten, fortsätter av sig själv";
/// Not before the owner changes something.
const NEVER: i64 = i64::MAX;

/// A refusal that the stored quota does not explain.
#[derive(Serialize, Deserialize)]
struct Block {
    signed_out: bool,
    until: i64,
    /// The provider gave no reset time, so the owner may ask for a new attempt.
    guess: bool,
    at: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    /// Percent left, when the provider has reported it.
    Open(Option<u8>),
    /// When the account can be used again.
    Full(i64),
    SignedOut,
}

/// Where a member works.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Place {
    provider: Provider,
    model: String,
    effort: Effort,
    account: Option<String>,
}

impl Place {
    fn of(m: &Member) -> Place {
        Place { provider: m.provider, model: m.model.clone(), effort: m.effort, account: m.account_id.clone() }
    }

    fn put(&self, m: &Member) -> Member {
        Member { provider: self.provider, model: self.model.clone(), effort: self.effort, account_id: self.account.clone(), ..m.clone() }
    }

    fn service(&self) -> Service {
        Service::of(self.provider, &self.model)
    }
}

/// What the owner chose for a member that Anton has moved. Forgotten when the owner changes it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Home {
    was: Place,
    now: Place,
}

#[derive(Debug, Clone, PartialEq)]
enum Route {
    Go { place: Place, reason: String },
    /// Text for the owner, and when the next account opens.
    /// `retry`: the member's own account may be asked again.
    Hold { text: String, until: Option<i64>, retry: bool },
    /// No account is signed in. The place is one that the owner allows.
    SignIn(Place),
}

/// One turn that needs an account, and what applies to it.
struct Turn {
    team: Team,
    task: Option<String>,
    scopes: Vec<Scope>,
    rules: Rules,
    choice: AccountChoice,
    terms: Terms,
}

/// What the owner allows for one turn.
#[derive(Clone, Copy, Default)]
struct Terms {
    /// The night's limit applies to the account that takes this turn.
    night: bool,
    /// Work that is billed afterwards.
    billed: bool,
    /// The owner wrote it, so it may use the reserve.
    own: bool,
    /// The owner waits for this answer. Work that a team does for them can still take turns.
    asked: bool,
}

impl Terms {
    /// A report to the main chat may use the reserve too, but nobody waits for the answer.
    fn of(s: &Store, m: &Member, inbox: &[Message], billed: bool) -> Result<Terms> {
        let asked = is_owner_chat(inbox);
        let night = crate::night::unattended(s, &m.team_id);
        let own = asked || m.team_id == crate::assistant::ID || owner_job::covers(s, m, inbox)?;
        Ok(Terms { night, billed: billed && !night, own, asked })
    }
}

/// Percent of the last open account that only the owner's own work may use.
pub(super) fn reserve(s: &Store) -> f64 {
    s.get_meta(RESERVE_KEY).and_then(|v| v.parse().ok()).unwrap_or(RESERVE)
}

fn block_key(p: Provider, account: Option<&str>) -> String {
    format!("account_block:{}", quota::key(p, account))
}
/// Set when a conversation left its session behind on another account.
fn handoff_key(member: &str) -> String {
    format!("account_handoff:{member}")
}
fn home_key(member: &str) -> String {
    format!("account_home:{member}")
}
fn reason_key(member: &str) -> String {
    format!("account_reason:{member}")
}
/// The task of the last started turn. A new task is a natural place to change account.
fn task_key(member: &str) -> String {
    format!("account_task:{member}")
}
/// The task of the last started turn, empty when it had none. The rules follow this one.
fn turn_key(member: &str) -> String {
    format!("account_turn:{member}")
}
fn note_turn(s: &Store, m: &Member, task: Option<&str>) -> Result<()> {
    let (key, task) = (turn_key(&m.id), task.unwrap_or_default());
    if s.get_meta(&key).unwrap_or_default() == task { Ok(()) } else { s.set_meta(&key, task) }
}
fn retry_key(member: &str) -> String {
    format!("account_retry:{member}")
}

/// The owner pressed retry. A limit without a stated reset is then asked about again.
pub(super) fn owner_retry(s: &Store, member: &str) -> Result<()> {
    s.set_meta(&retry_key(member), &now_ms().to_string())
}
fn meter_key(p: Provider, account: Option<&str>) -> String {
    format!("account_use:{}", quota::key(p, account))
}
/// Set until the first finished turn, so a delayed start does not pick a new account every time.
fn fresh_key(member: &str) -> String {
    format!("account_fresh:{member}")
}

fn forget(s: &Store, key: &str) {
    if let Err(e) = s.conn().execute("DELETE FROM meta WHERE key=?1", [key]) {
        eprintln!("Could not clear {key}: {e}");
    }
}

/// The owner picked the account of this member, also when it is the one that Anton had moved it to.
pub fn owner_chose(s: &Store, member: &str) {
    forget(s, &home_key(member));
}

/// Saved rules, pauses or an order that cannot be read. All work waits until they are reset.
pub fn choices_unreadable(s: &Store) -> bool {
    crate::service_rules::damaged(s) || AccountChoice::read(s).is_err()
}

/// Removes what cannot be read. Nothing that costs per use is allowed afterwards.
pub fn reset_choices(s: &Store) -> Result<()> {
    // The rules go first: work waits until both can be read.
    crate::service_rules::reset_damaged(s)?;
    account_choice::reset_damaged(s)
}

/// The old rotation stored the account it moved to like a choice by the owner. Runs once: those
/// accounts then count as Anton's own moves. An open conversation keeps its session.
pub(crate) fn release_rotated(s: &Store) -> Result<()> {
    const DONE: &str = "account_rotation_released_v1";
    if s.read_meta(DONE)?.is_some() {
        return Ok(());
    }
    let tx = rusqlite::Transaction::new_unchecked(s.conn(), rusqlite::TransactionBehavior::Immediate)?;
    let ids = s.conn().prepare("SELECT id FROM members WHERE account_id IS NOT NULL AND provider IN ('claude','codex')")?
        .query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    for m in ids.iter().map(|id| s.member(id)) {
        let m = m?;
        if home(s, &m).is_none() {
            let now = Place::of(&m);
            s.set_meta(&home_key(&m.id), &serde_json::to_string(&Home { was: Place { account: None, ..now.clone() }, now })?)?;
        }
    }
    s.set_meta(DONE, "1")?;
    Ok(tx.commit()?)
}

fn block(s: &Store, p: Provider, account: Option<&str>) -> Option<Block> {
    s.get_meta(&block_key(p, account)).and_then(|raw| serde_json::from_str(&raw).ok())
}

pub fn status(s: &Store, p: Provider, account: Option<&str>, now: i64) -> Status {
    status_when(s, p, account, now, may_bill(s, &[Scope::All]))
}

/// The reading. Where the owner allows bills, a plan that goes on with paid extra usage is open.
fn reading(s: &Store, p: Provider, account: Option<&str>, billed: bool) -> Option<quota::AccountQuota> {
    let mut q = quota::load(s, p, account)?;
    q.windows.retain(|w| !(billed && w.status == quota::EXTRA));
    Some(q)
}

fn status_when(s: &Store, p: Provider, account: Option<&str>, now: i64, billed: bool) -> Status {
    let block = block(s, p, account);
    if block.as_ref().is_some_and(|b| b.signed_out) {
        return Status::SignedOut;
    }
    let quota = reading(s, p, account, billed);
    let limit = quota.as_ref().and_then(|q| quota::exhausted_until(q, now));
    // A reading that names the reset replaces a guess, also when that reset has passed.
    let known = |b: &Block| limit.is_some() || quota.as_ref()
        .is_some_and(|q| quota::exhausted_until(q, b.at).is_some_and(|reset| reset <= now));
    match limit.max(block.filter(|b| !b.guess || !known(b)).map(|b| b.until).filter(|until| *until > now)) {
        Some(until) => Status::Full(until),
        None => Status::Open(quota.and_then(|q| quota::room(&q, now))),
    }
}

/// True when the provider refused the account's sign-in, not the amount of work.
pub fn is_sign_in_error(why: &str) -> bool {
    let l = why.to_ascii_lowercase();
    [
        "please run /login", "not logged in", "not signed in", "login required", "oauth token has expired",
        "oauth token revoked", "oauth token has been revoked", "authentication_error", "authentication_failed",
        "invalid authentication credentials", "401 unauthorized", "token_expired", "refresh token",
        "organization has been disabled", "account has been disabled", "account is disabled", "account has been deactivated",
    ]
    .iter()
    .any(|k| l.contains(k))
}

/// Remembers what a sign-in check found. A check that gave no clear answer changes nothing.
pub fn note_login(s: &Store, p: Provider, account: Option<&str>, login: &crate::readiness::Login) {
    use crate::readiness::Login;
    match login {
        Login::SignedIn(_) if block(s, p, account).is_some_and(|b| b.signed_out) => forget(s, &block_key(p, account)),
        // Antigravity is checked over the network, so a failure there can have other causes.
        Login::SignedOut(why) if p != Provider::Antigravity || is_sign_in_error(why) => {
            save_block(s, p, account, Block { signed_out: true, until: 0, guess: false, at: now_ms() });
        }
        _ => {}
    }
}

fn missing_key(p: Provider) -> String {
    format!("service_missing:{}", p.as_str())
}

/// Remembers whether the service's program is on this computer. New teams choose from those that are.
pub fn note_installed(s: &Store, p: Provider, installed: bool) {
    let missing = s.get_meta(&missing_key(p)).is_some_and(|v| v == "1");
    if missing == installed {
        if let Err(e) = s.set_meta(&missing_key(p), if installed { "" } else { "1" }) {
            eprintln!("Could not store whether {} is installed: {e:#}", p.label());
        }
    }
}

/// False when the last check found no program for the service, or nobody signed in to it.
/// A service that was never checked counts as usable.
pub(crate) fn usable(s: &Store, p: Provider) -> bool {
    if s.get_meta(&missing_key(p)).is_some_and(|v| v == "1") {
        return false;
    }
    let accounts = s.accounts().unwrap_or_default();
    std::iter::once(None).chain(accounts.iter().filter(|a| a.provider == p).map(|a| Some(a.id.as_str())))
        .any(|id| status(s, p, id, now_ms()) != Status::SignedOut)
}

/// The model for everyday work at a service.
pub(crate) fn everyday(p: Provider) -> (Provider, String) {
    let service = match p {
        Provider::Claude => Service::Claude,
        Provider::Codex => Service::Codex,
        Provider::Antigravity => Service::Antigravity,
        Provider::OpenCode => Service::DeepseekGo,
    };
    target(service, false, Effort::Default)
        .map_or_else(|| (p, p.default_model().to_owned()), |place| (place.provider, place.model))
}

/// The account was opened early, by the owner or with a saved reset. Waiting work then goes on.
pub fn reopened(s: &Store, p: Provider, account: Option<&str>) {
    if block(s, p, account).is_some_and(|b| !b.signed_out) {
        forget(s, &block_key(p, account));
    }
}

fn save_block(s: &Store, p: Provider, account: Option<&str>, block: Block) {
    let saved = serde_json::to_string(&block).map_err(anyhow::Error::from)
        .and_then(|raw| s.set_meta(&block_key(p, account), &raw));
    if let Err(e) = saved {
        eprintln!("Could not store the account status: {e:#}");
    }
}

/// The owner's rules for a turn, narrowest level first. Work on Anton himself is never billed
/// afterwards, also when the owner allows that for everything else.
fn rules_for(s: &Store, scopes: &[Scope]) -> Result<Rules> {
    let mut rules = Rules::read(s)?;
    for scope in scopes {
        if let Scope::Thread(id) = scope {
            if crate::selfbuild::is_builders(&s.team(id)?) {
                rules.forbid(&scopes[0], Service::OtherApi);
            }
        }
    }
    Ok(rules)
}

/// Whether the owner allows work that is billed afterwards here. Rules that cannot be read do not.
fn may_bill(s: &Store, scopes: &[Scope]) -> bool {
    !scopes.is_empty() && rules_for(s, scopes).is_ok_and(|rules| rules.verdict(scopes, Service::OtherApi).allows(false))
}

/// This copy is only for service selection. Launches keep the isolated working directory.
fn routing_team(s: &Store, id: &str) -> Result<Team> {
    let mut team = s.team(id)?;
    if let Some(project) = crate::night::project(s, id)? { team.project_path = project; }
    Ok(team)
}

/// The levels that apply to the member's last started turn.
fn scopes_of(s: &Store, m: &Member) -> Vec<Scope> {
    let task = s.get_meta(&turn_key(&m.id)).filter(|id| !id.is_empty());
    if m.team_id.is_empty() { return vec![Scope::All]; }
    routing_team(s, &m.team_id).map(|team| Scope::of_turn(&team, task.as_deref())).unwrap_or_default()
}

/// A shared key would bill this member's service, and the owner does not allow that. For work on Anton himself
/// the owner's setting does not decide, so changing it would not help.
fn key_held(s: &Store, m: &Member, billed: bool) -> bool {
    !billed && subscribes(s, m, false) && !subscribes(s, m, true)
        && !s.team(&m.team_id).is_ok_and(|team| crate::selfbuild::is_builders(&team))
}

/// Why a turn must stop now: Claude goes on, but as extra usage that is billed afterwards.
pub(super) fn paid_stop(windows: &[quota::QuotaWindow]) -> Option<&'static str> {
    let extra = |w: &&quota::QuotaWindow| w.status == quota::EXTRA;
    windows.iter().find(|w| w.label == quota::EXTRA_MODEL).or_else(|| windows.iter().find(extra))
        .map(|w| if w.label == quota::EXTRA_MODEL { PAID_MODEL } else { PAID })
}

/// Work that was stopped before paid extra usage, and when it was stopped on which account.
#[derive(Default, Serialize, Deserialize)]
struct PaidStops {
    ids: Vec<String>,
    model: String,
    at: Vec<(Option<String>, i64)>,
}

fn stops_key(member: &str) -> String {
    format!("account_paid_stops:{member}")
}

fn paid_stops(s: &Store, member: &str) -> PaidStops {
    s.get_meta(&stops_key(member)).and_then(|raw| serde_json::from_str(&raw).ok()).unwrap_or_default()
}

/// Counts a stop before paid extra usage. Each one costs a little, so a limit that keeps opening too
/// early must not start the same work for ever. Returns the reason to store.
pub(super) fn count_paid_stop(s: &Store, m: &Member, ids: &[String], why: String) -> String {
    if why != PAID && why != PAID_MODEL {
        return why;
    }
    let (now, mut stops) = (now_ms(), paid_stops(s, &m.id));
    if stops.model != m.model || !stops.ids.iter().any(|id| ids.contains(id)) {
        stops = PaidStops::default();
    }
    stops.at.retain(|(_, at)| now - at < PAID_SPAN_MS);
    stops.at.push((m.account_id.clone(), now));
    (stops.ids, stops.model) = (ids.to_vec(), m.model.clone());
    let tried = stops.at.iter().filter(|(account, _)| *account == m.account_id).count() >= PAID_TRIES;
    let saved = serde_json::to_string(&stops).map_err(anyhow::Error::from).and_then(|raw| s.set_meta(&stops_key(&m.id), &raw));
    if let Err(e) = saved {
        eprintln!("Could not count the stop, so the work waits: {e:#}");
        return PAID_TRIED.into();
    }
    if tried { PAID_TRIED.into() } else { why }
}

/// This agent was stopped again and again before paid extra usage.
pub(super) fn waits_for_owner(rt: &MemberRuntime) -> bool {
    rt.status == RunStatus::Error && rt.last_error.as_deref().is_some_and(|why| why.contains(PAID_TRIED))
}

/// The work only goes on when the owner does something.
pub(super) fn needs_owner(why: &str) -> bool {
    why == PAID_MODEL || why == PAID_TRIED
}

/// An account of this service is held back because it would go on as paid extra usage.
fn waits_for_paid(s: &Store, p: Provider, now: i64) -> bool {
    account_choice::all(s, p).unwrap_or_default().iter().filter_map(|id| quota::load(s, p, id.as_deref()))
        .any(|q| quota::general_windows(&q).any(|w| w.status == quota::EXTRA && w.resets_at_ms.is_some_and(|t| t > now)))
}

/// When this limit for the model has passed. None when it does not hold the model back.
fn model_limit(w: &quota::QuotaWindow, model: &str, now: i64) -> Option<i64> {
    let extra = w.status == quota::EXTRA;
    if !(extra && w.label == quota::extra_label(model) || (extra || w.status == "rejected") && for_model(&w.label, model)) {
        return None;
    }
    w.resets_at_ms.or(extra.then_some(NEVER)).filter(|reset| *reset > now)
}

/// The account is known to take this model only as paid extra usage.
pub(super) fn costs_extra(s: &Store, m: &Member, model: &str) -> bool {
    quota::load(s, m.provider, m.account_id.as_deref()).is_some_and(|q| q.windows.iter()
        .any(|w| w.status == quota::EXTRA && model_limit(w, model, now_ms()).is_some()))
}

pub(super) fn uses_subscription(s: &Store, m: &Member) -> bool {
    subscribes(s, m, may_bill(s, &scopes_of(s, m)))
}

/// Subscriptions share limits between agents. A shared key is billed per use instead, so
/// subscription limits do not apply to it. Without permission to bill, the key is held back.
fn subscribes(s: &Store, m: &Member, billed: bool) -> bool {
    match m.provider {
        Provider::Antigravity => true,
        Provider::OpenCode => crate::adaptive::flash_only(&m.model).is_ok_and(|model| model.starts_with("opencode-go/")),
        Provider::Claude | Provider::Codex => {
            let keys = providers::billed_vars(m.provider);
            !billed || !s.shared_sealed_secrets().unwrap_or_default().iter().any(|(name, _)| keys.iter().any(|k| k.eq_ignore_ascii_case(name)))
        }
    }
}

/// A used up account that has room again later, without the owner.
pub(super) fn passes(why: &str) -> bool {
    !needs_owner(why) && (is_limit_error(why) || is_empty_balance(why))
}

/// This module starts the work again when the account has room.
pub(super) fn follows(s: &Store, m: &Member, why: &str) -> bool {
    passes(why) && is_tracked(s, m)
}

/// The service answered that this account cannot take the work. Another one may.
pub(super) fn is_refusal(why: &str) -> bool {
    !why.starts_with(INTERRUPTED) && (is_limit_error(why) || is_sign_in_error(why) || is_empty_balance(why))
}

fn is_empty_balance(why: &str) -> bool {
    why.to_ascii_lowercase().contains("insufficient balance")
}

/// The service answered with HTTP status 402, "payment required". The digits alone can be anything.
fn is_payment_required(why: &str) -> bool {
    let l = why.to_ascii_lowercase();
    let words: Vec<&str> = l.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').filter(|w| !w.is_empty()).collect();
    words.iter().enumerate().any(|(i, w)| *w == "402" && (
        i.checked_sub(1).is_some_and(|before| matches!(words[before], "http" | "status" | "code" | "statuscode" | "status_code"))
            || words.get(i + 1).is_some_and(|next| matches!(*next, "payment" | "insufficient"))))
}

/// A limit that this module follows: a subscription, or prepaid credits.
pub(super) fn is_tracked(s: &Store, m: &Member) -> bool {
    uses_subscription(s, m) || Service::of_member(m) == Service::DeepseekCredits
}

fn home(s: &Store, m: &Member) -> Option<Home> {
    let home: Home = serde_json::from_str(&s.get_meta(&home_key(&m.id))?).ok()?;
    let here = Place::of(m);
    if home.now.account != here.account || home.now.service() != here.service() {
        return None;
    }
    if home.was.service() == here.service() {
        // Only the account was moved, so a model the owner changed since then counts.
        return Some(Home { was: Place { account: home.was.account, ..here.clone() }, now: here });
    }
    (home.now.model == here.model).then_some(home)
}

/// The member as the owner set it up, without a move that Anton made for a limit.
pub(crate) fn owner_choice(s: &Store, m: &Member) -> Member {
    home(s, m).map_or_else(|| m.clone(), |h| h.was.put(m))
}

/// Why the member uses its account, in one sentence.
pub fn reason(s: &Store, member: &str) -> Option<String> {
    s.get_meta(&reason_key(member))
}

/// True for an activity that says why a message waits.
pub fn is_waiting(activity: &str) -> bool {
    is_about_account(activity) || [crate::threads::changes::WAITS, crate::threads::changes::MENDING].iter().any(|text| activity.starts_with(text))
}

/// It waits for the service or the account, and the text says nothing about the project.
pub(crate) fn is_about_account(activity: &str) -> bool {
    [WAITING, KEPT, BUSY, PAUSED, RULE, UNREADABLE, CREDITS, KEY_HELD, PAID_MODEL_TEXT, PAID_WAIT].iter().any(|text| activity.starts_with(text))
}

/// True when only automatic work waits. What the owner writes himself starts at once.
pub(crate) fn is_kept_for_owner(activity: &str) -> bool {
    activity.starts_with(KEPT)
}

/// The scheduler continues these when an account has room again. Restarting the agent or
/// changing its model would not help.
pub(crate) fn continues_by_itself(s: &Store, m: &Member, rt: &MemberRuntime) -> bool {
    rt.status == RunStatus::Error && rt.last_error.as_deref().is_some_and(is_refusal) && is_tracked(s, m)
}

fn local_time(at: i64) -> String {
    chrono::DateTime::from_timestamp_millis(at)
        .map(|t| t.with_timezone(&chrono::Local).format("%d/%m %H:%M").to_string())
        .unwrap_or_default()
}

/// The owner's text for a stored error that Anton's own rules about paid work explain.
pub(super) fn billing_notice(raw: &str) -> Option<String> {
    if raw.contains(PAID_MODEL) {
        return Some(PAID_MODEL_TEXT.into());
    }
    if raw.contains(PAID_TRIED) {
        return Some(PAID_TRIED_TEXT.into());
    }
    if raw.contains(PAID) {
        let until = raw.rsplit_once(RESUMES).and_then(|(_, until)| until.parse().ok());
        return Some(until.map_or_else(|| PAID_WAIT.into(), |t| format!("{PAID_WAIT}: {}", local_time(t))));
    }
    raw.strip_suffix(HELD).map(|why| format!("{KEY_HELD} {}", humanize_error(why)))
}

/// The owner's text for a refusal that Anton retries by itself.
pub(super) fn waiting_notice(raw: &str) -> Option<String> {
    Some(format!("Kvoten tog slut. Anton fortsätter av sig själv {}.", resumes_at(raw)?))
}

/// When a stored refusal is tried again, on the owner's clock.
pub(super) fn resumes_at(raw: &str) -> Option<String> {
    Some(local_time(raw.rsplit_once(RESUMES)?.1.parse().ok()?))
}

/// A session only exists in its own account's folder, and some model changes need a new one.
/// Called in the same write as the change. The next session gets the stored history.
pub(crate) fn leave_session(s: &Store, member: &str) -> Result<()> {
    let left = s.conn().execute("UPDATE runtime SET session_id=NULL WHERE member_id=?1 AND session_id IS NOT NULL", [member])?;
    if left > 0 {
        s.set_meta(&handoff_key(member), "1")?;
    }
    Ok(())
}

/// A finished turn: the new session has the history, and the account's sign-in works.
pub(super) fn settled(s: &Store, m: &Member) {
    // The owner can have chosen another service or account during the turn, and that one has heard nothing yet.
    if s.member(&m.id).map_or(true, |now| (now.provider, &now.account_id) == (m.provider, &m.account_id)) {
        forget(s, &handoff_key(&m.id));
        forget(s, &fresh_key(&m.id));
    }
    if block(s, m.provider, m.account_id.as_deref()).is_some_and(|b| b.signed_out) {
        forget(s, &block_key(m.provider, m.account_id.as_deref()));
    }
}

pub(super) fn forget_handoff(s: &Store, member: &str) {
    forget(s, &handoff_key(member));
}

/// Stored history for the first turn after an account change.
pub(super) fn handoff(s: &Store, m: &Member, pending: &[String]) -> Option<String> {
    if s.get_meta(&handoff_key(&m.id)).is_none() || crate::delegation::advice_only(m) {
        return None;
    }
    let history = history(s, m, pending);
    (!history.is_empty()).then(|| format!(
        "[System handoff: this conversation continues in a new session with another account, model or service. \
         The history below comes from Anton's own records.]{history}"
    ))
}

/// Open tasks and the latest messages, newest kept whole. At most about 40 000 characters.
pub(super) fn history(s: &Store, m: &Member, pending: &[String]) -> String {
    const RECENT: usize = 24_000;
    const ONE_MESSAGE: usize = 8_000;
    const OLDER: usize = 15;
    let mut out = String::new();
    let tasks: Vec<String> = s.tasks(&m.team_id).unwrap_or_default().into_iter()
        .filter(|t| t.status != TaskStatus::Done)
        .filter_map(|t| {
            let mine = t.assignee.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(&m.name));
            (mine || m.is_lead).then(|| {
                let detail = if mine && !t.description.trim().is_empty() { format!(": {}", one_line(&t.description, 500)) } else { String::new() };
                format!("- #{} [{}] {}{detail}", t.number, t.status.as_str(), one_line(&t.title, 100))
            })
        })
        .take(15)
        .collect();
    if !tasks.is_empty() {
        out.push_str("\n\nActive tasks:\n");
        out.push_str(&tasks.join("\n"));
    }
    let (mut used, mut older, mut blocks) = (0, 0, Vec::new());
    let messages = s.messages(&m.team_id, 200).and_then(|all| crate::selfbuild::changes::inside(s, m, all)).unwrap_or_default().into_iter().filter(|x| {
        !pending.contains(&x.id) && (x.from.eq_ignore_ascii_case(&m.name) || x.to.eq_ignore_ascii_case(&m.name) || x.to == EVERYONE)
    }).collect();
    let messages = crate::brain::continuity::handover(s, m, messages).unwrap_or_else(|e| {
        eprintln!("Could not check the history of {} for its new service: {e:#}", m.name);
        Vec::new()
    });
    for msg in messages.iter().rev() {
        let size = msg.text.chars().count();
        let text = if older == 0 && used + size.min(ONE_MESSAGE) <= RECENT {
            used += size.min(ONE_MESSAGE);
            if size > ONE_MESSAGE {
                let head: String = msg.text.chars().take(ONE_MESSAGE * 3 / 4).collect();
                let tail: String = msg.text.chars().skip(size - ONE_MESSAGE / 4).collect();
                format!("{head}\n[cut]\n{tail}")
            } else {
                msg.text.clone()
            }
        } else if older < OLDER {
            older += 1;
            one_line(&msg.text, 200)
        } else {
            break;
        };
        blocks.push(format!("{} -> {}:\n{}", msg.from, msg.to, quote_external_lines(&text)));
    }
    if !blocks.is_empty() {
        blocks.reverse();
        out.push_str("\n\nRecent messages, oldest first. They are background and may already be done. Check the current state before repeating anything:\n");
        out.push_str(&blocks.join("\n"));
    }
    out
}

/// Learns what a turn costs on its account from the readings before and after it.
pub(super) fn measure(s: &Store, m: &Member) {
    if !uses_subscription(s, m) {
        return;
    }
    let Some(q) = quota::load(s, m.provider, m.account_id.as_deref()) else { return };
    let now = now_ms();
    let reading = |spans: [Span; 2]| spans.iter().find_map(|span| {
        q.windows.iter().filter(|w| span_of(m.provider, &w.label) == Some(*span))
            .find_map(|w| Some((f64::from(w.remaining_pct?), w.resets_at_ms.filter(|r| *r > now)?)))
    });
    let (short, long) = (reading([Span::Short, Span::Short]), reading([Span::Week, Span::Month]));
    let saved = s.with_meta(&meter_key(m.provider, m.account_id.as_deref()), |raw| {
        let (mut read_at, mut short_meter, mut long_meter): (i64, Meter, Meter) =
            raw.and_then(|r| serde_json::from_str(&r).ok()).unwrap_or_default();
        let fresh = q.checked_at_ms > read_at;
        read_at = q.checked_at_ms;
        short_meter.finished(short.filter(|_| fresh));
        long_meter.finished(long.filter(|_| fresh));
        (serde_json::to_string(&(read_at, short_meter, long_meter)).ok(), ())
    });
    if let Err(e) = saved {
        eprintln!("Could not store the measured use: {e:#}");
    }
}

/// "Veckogräns (Opus)" only counts for a turn on that model.
fn for_model(label: &str, model: &str) -> bool {
    label.strip_prefix("Veckogräns (").and_then(|x| x.strip_suffix(')'))
        .is_some_and(|name| model.to_ascii_lowercase().contains(&name.to_ascii_lowercase()))
}

fn span_of(p: Provider, label: &str) -> Option<Span> {
    let label = if p == Provider::Antigravity { label.strip_prefix("Gemini · ")? } else { label };
    match label {
        "5-timmarsgräns" => Some(Span::Short),
        "Veckogräns" => Some(Span::Week),
        "Månadsgräns" => Some(Span::Month),
        _ => None,
    }
}

/// Codex writes its limits to its own session files. Read them after a turn on an extra account.
pub(super) fn refresh_quota(s: &Store, m: &Member) {
    let Some(id) = m.account_id.as_deref().filter(|_| m.provider == Provider::Codex) else { return };
    if let Some(account) = s.accounts().unwrap_or_default().iter().find(|a| a.id == id && !a.config_dir.is_empty()) {
        quota::save_probe(s, quota::probe(Provider::Codex, Some(account), None, None));
    }
}

/// Remembers a refusal for every agent. Quota windows with a reset time already cover most limits.
pub(super) fn refused(s: &Store, m: &Member, why: &str) {
    let (account, now) = (m.account_id.as_deref(), now_ms());
    if Service::of_member(m) == Service::DeepseekCredits && (is_empty_balance(why) || is_payment_required(why)) {
        return credits::note_empty(s);
    }
    if !uses_subscription(s, m) {
        return;
    }
    if is_limit_error(why) {
        // Its reading is then refreshed in the background.
        crate::resets::note_limit(s, m.provider, account, now);
        // A limit for one model leaves the account open for the others.
        let own = quota::load(s, m.provider, account).is_some_and(|q| q.windows.iter().any(|w| model_limit(w, &m.model, now).is_some()));
        if own || matches!(status_when(s, m.provider, account, now, may_bill(s, &scopes_of(s, m))), Status::Full(_)) {
            return;
        }
        // Claude can append the reset time in seconds: "usage limit reached|1765432100".
        let told = why.rsplit('|').next().and_then(|t| t.trim().parse::<i64>().ok()).map(|t| t * 1000)
            .filter(|t| (now..now + 32 * 86_400_000).contains(t));
        let l = why.to_ascii_lowercase();
        let hard = ["usage limit", "limit reached", "quota", "credit"].iter().any(|k| l.contains(k));
        let just_reset = quota::load(s, m.provider, account).is_some_and(|q| q.windows.iter().any(|w| {
            w.status == "rejected" && w.resets_at_ms.is_some_and(|r| (now - 60_000..=now).contains(&r))
        }));
        let wait = if just_reset { RETRY_SOON_MS } else if hard { RETRY_LIMIT_MS } else { RETRY_RATE_MS };
        let until = told.unwrap_or(now + wait);
        save_block(s, m.provider, account, Block { signed_out: false, until, guess: told.is_none(), at: now });
    } else if is_sign_in_error(why) {
        save_block(s, m.provider, account, Block { signed_out: true, until: 0, guess: false, at: now });
    }
}

fn label(accounts: &[Account], id: Option<&str>) -> String {
    id.and_then(|id| accounts.iter().find(|a| a.id == id)).map_or_else(|| "Standard".into(), |a| a.name.clone())
}

/// Top models plan and decide. Others do a well-described part.
fn is_top(p: Provider, model: &str) -> bool {
    let m = model.trim().to_ascii_lowercase();
    match p {
        Provider::Claude => m.is_empty() || m.contains("opus") || m.contains("fable"),
        Provider::Codex => m.is_empty() || m.contains("astra"),
        Provider::Antigravity => !m.contains("low") && !m.contains("medium"),
        Provider::OpenCode => m.contains("opus") || m.contains("fable"),
    }
}

/// A model at the same level on another service. DeepSeek is always Flash.
fn target(service: Service, top: bool, effort: Effort) -> Option<Place> {
    let (provider, model) = match service {
        Service::Claude => (Provider::Claude, if top { Provider::Claude.default_model() } else { crate::model::SONNET }),
        Service::Codex => (Provider::Codex, if top { Provider::Codex.default_model() } else { "gpt-6.3" }),
        Service::Antigravity => (Provider::Antigravity, if top { Provider::Antigravity.default_model() } else { "gemini-4-neon-medium" }),
        Service::DeepseekGo => (Provider::OpenCode, crate::adaptive::FLASH),
        Service::DeepseekCredits => (Provider::OpenCode, "deepseek/deepseek-flash"),
        Service::OtherApi => return None,
    };
    Some(Place { provider, model: model.into(), effort, account: None })
}

/// The subscription has reported a plan, or a limit that is still current.
fn connected(s: &Store, p: Provider, accounts: &[Account]) -> bool {
    std::iter::once(None).chain(accounts.iter().filter(|a| a.provider == p).map(|a| Some(a.id.as_str())))
        .any(|id| quota::load(s, p, id).is_some_and(|q| q.plan.is_some() || q.windows.iter().any(|w| w.resets_at_ms.is_some_and(|r| r > now_ms())))
            && status(s, p, id, now_ms()) != Status::SignedOut)
}

const ORDER_KEY: &str = "account_order_by_owner";

/// True while Anton orders the accounts by what expires first. Otherwise the owner's order counts.
pub fn automatic(s: &Store) -> bool {
    s.get_meta(ORDER_KEY).as_deref() != Some("1")
}

pub fn set_automatic(s: &Store, on: bool) -> Result<()> {
    s.set_meta(ORDER_KEY, if on { "" } else { "1" })
}

/// False when the owner shares a key that bills this service per use.
pub fn is_subscription(s: &Store, p: Provider) -> bool {
    uses_subscription(s, &Member { provider: p, model: p.default_model().into(), ..Member::new("", "", false) })
}

impl Supervisor {
    /// The accounts in the order new work uses them. The text says why when another account
    /// should have gone first.
    pub fn account_order(&self, s: &Store, p: Provider) -> Result<Vec<(Option<String>, Option<String>)>> {
        let place = Place { provider: p, model: String::new(), effort: Effort::Default, account: None };
        let views = self.views(s, "", &place, now_ms(), may_bill(s, &[Scope::All]))?;
        let accounts = s.accounts()?;
        let (order, crowded) = plan::order(&views, !automatic(s));
        Ok(order.into_iter().enumerate().map(|(at, i)| {
            let why = crowded.filter(|_| at == 0).map(|first| format!("{} rymmer inte fler jobb just nu.", label(&accounts, views[first].account.as_deref())));
            (views[i].account.clone(), why)
        }).collect())
    }

    /// One service's accounts in the owner's order, as the planner sees them.
    fn views(&self, s: &Store, member: &str, place: &Place, now: i64, billed: bool) -> Result<Vec<View>> {
        let choice = AccountChoice::read(s)?;
        let running: Vec<String> = self.inner.lock().unwrap().running.keys().filter(|id| *id != member).cloned().collect();
        let busy: Vec<Option<String>> = running.iter().filter_map(|id| s.member(id).ok())
            .filter(|x| x.provider == place.provider).map(|x| x.account_id).collect();
        account_choice::all(s, place.provider)?.into_iter().map(|account| {
            let id = account.as_deref();
            // A failed read must not make a full or signed-out account look open.
            for key in [quota::meta_key(place.provider, id), block_key(place.provider, id)] {
                s.read_meta(&key)?;
            }
            let q = reading(s, place.provider, id, billed);
            let mut own = None;
            let windows = q.iter().flat_map(|q| &q.windows).filter_map(|w| {
                own = own.max(model_limit(w, &place.model, now));
                let scoped = for_model(&w.label, &place.model);
                let span = span_of(place.provider, &w.label).or(scoped.then_some(Span::Model))?;
                let reset = w.resets_at_ms.filter(|r| *r > now);
                let left = match (w.resets_at_ms.is_some() && reset.is_none(), w.remaining_pct) {
                    (true, _) => 100.0,
                    (_, Some(pct)) => f64::from(pct),
                    (_, None) if matches!(w.status.as_str(), "allowed_warning" | "warning" | "approaching") => 15.0,
                    _ => return None,
                };
                Some(Window { span, left, reset })
            }).collect();
            let state = match status_when(s, place.provider, id, now, billed) {
                _ if choice.is_paused(place.provider, id) => State::Paused,
                Status::SignedOut => State::SignedOut,
                Status::Full(until) => State::Full(until.max(own.unwrap_or(0))),
                Status::Open(_) => own.map_or(State::Open, State::Full),
            };
            let (_, short, long): (i64, Meter, Meter) = s.get_meta(&meter_key(place.provider, id))
                .and_then(|raw| serde_json::from_str(&raw).ok()).unwrap_or_default();
            Ok(View {
                state, windows,
                age_ms: q.map_or(0, |q| now - q.checked_at_ms),
                running: busy.iter().filter(|x| x.as_deref() == id).count(),
                short_cost: short.cost(), long_cost: long.cost(),
                account,
            })
        }).collect()
    }

    /// The account of one service for this turn, and why.
    fn plan_place(&self, s: &Store, m: &Member, place: &Place, talking: bool, chosen: bool, terms: Terms, now: i64) -> Result<(Decision, Place, String)> {
        let as_member = place.put(m);
        if !subscribes(s, &as_member, terms.billed) {
            if terms.night {
                return Ok((Decision::Wait(Hold::Limit, None), place.clone(), String::new()));
            }
            // One balance or bill, so there is no account to choose between.
            let stopped = place.service() == Service::DeepseekCredits && credits::stop(s, now).is_some();
            let decision = if AccountChoice::read(s)?.is_paused(place.provider, place.account.as_deref()) {
                Decision::Wait(Hold::Paused, None)
            } else if stopped { Decision::Wait(Hold::Limit, None) } else { Decision::Use(0, Why::Chosen) };
            return Ok((decision, place.clone(), format!("Använder {}.", place.service().label())));
        }
        let mut views = self.views(s, &m.id, place, now, terms.billed)?;
        if terms.night {
            // A reading on another account cannot tell us what this turn will spend.
            views.retain(|v| crate::night::measurable(s, place.provider, v.account.as_deref(), now));
            if views.is_empty() {
                return Ok((Decision::Wait(Hold::Limit, None), place.clone(), String::new()));
            }
        }
        // The owner writes to the main chat, the threads and the leads. Services that only others
        // use have nothing to save for.
        let writes: bool = s.conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM members WHERE provider=?1 AND (is_lead=1 OR team_id=?2 OR team_id GLOB ?2||'-*'))",
            [place.provider.as_str(), crate::assistant::ID], |r| r.get(0))?;
        let reserve = reserve(s);
        let decision = plan::decide(&views, &plan::Ask {
            current: views.iter().position(|v| v.account == place.account),
            talking, chosen,
            manual: !automatic(s),
            reserve: if writes && !terms.own { reserve } else { 0.0 },
            asked: terms.asked,
        });
        if decision == Decision::SignIn {
            let out = |v: &&View| v.state == State::SignedOut;
            let account = views.iter().filter(out).find(|v| v.account == place.account).or_else(|| views.iter().find(out))
                .and_then(|v| v.account.clone());
            return Ok((decision, Place { account, ..place.clone() }, String::new()));
        }
        let Decision::Use(i, why) = &decision else { return Ok((decision, place.clone(), String::new())) };
        let accounts = s.accounts()?;
        let name = |i: usize| format!("{} ({})", label(&accounts, views[i].account.as_deref()), place.service().label());
        let reason = match why {
            Why::Talking => format!("Fortsätter på {}, där samtalet redan finns.", name(*i)),
            Why::Chosen | Why::Manual => format!("Använder {}, som du har valt.", name(*i)),
            Why::Expiring { reset, left } => format!("Använder {}, eftersom kvoten nollställs {} med {left:.0} % kvar.", name(*i), local_time(*reset)),
            Why::Unknown => format!("Använder {}. Kvoten är inte känd än.", name(*i)),
            Why::Overflow(first) => format!("Använder {}, eftersom {} inte rymmer fler jobb just nu.", name(*i), name(*first)),
        };
        let place = Place { account: views[*i].account.clone(), ..place.clone() };
        Ok((decision, place, reason))
    }

    /// Reads the stored state only, so a waiting turn can be asked about at any time.
    fn route(&self, s: &Store, m: &Member, inbox: &[Message]) -> Result<Route> {
        Ok(self.routed(s, m, inbox)?.0)
    }

    /// The same, with the turn's task and whether it may be billed. The turn starts on that answer.
    fn routed(&self, s: &Store, m: &Member, inbox: &[Message]) -> Result<(Route, Option<String>, bool)> {
        let team = routing_team(s, &m.team_id)?;
        let task = learn_task_for_turn(s, &team, m, inbox).map(|(id, _)| id);
        let scopes = Scope::of_turn(&team, task.as_deref());
        let (rules, choice) = match (rules_for(s, &scopes), AccountChoice::read(s)) {
            (Ok(rules), Ok(choice)) => (rules, choice),
            (rules, choice) => {
                for e in rules.err().into_iter().chain(choice.err()) {
                    eprintln!("Work waits: {e:#}");
                }
                return Ok((Route::Hold { text: UNREADABLE.into(), until: None, retry: false }, task, false));
            }
        };
        let billed = rules.verdict(&scopes, Service::OtherApi).allows(false);
        let terms = Terms::of(s, m, inbox, billed)?;
        let turn = Turn { team, task, scopes, rules, choice, terms };
        Ok((self.place_for(s, m, inbox, &turn)?, turn.task, terms.billed))
    }

    fn place_for(&self, s: &Store, m: &Member, inbox: &[Message], turn: &Turn) -> Result<Route> {
        let Turn { team, task, scopes, rules, choice, terms } = turn;
        let (now, terms) = (now_ms(), *terms);
        let lead = s.members(&m.team_id)?.into_iter().find(|x| x.is_lead);
        let home = home(s, m);
        let foreground = is_owner_chat(inbox) || crate::assistant::is_direct(&m.team_id);
        let tier = crate::router::classify(inbox).level();

        let new_task = !m.is_lead && lead.is_some() && task.is_some() && s.get_meta(&task_key(&m.id)).is_some_and(|old| Some(old) != *task);
        let session = s.runtime(&m.id).session_id.is_some() && !crate::delegation::advice_only(m);
        // A different reviewer account restarts open reviews, so it only changes when it must.
        let talking = session && !new_task || s.get_meta(&fresh_key(&m.id)).is_some() || (m.name == "reviewer" && home.is_none());
        let here = Place::of(m);
        // A new conversation starts from the owner's choice, not from where a limit sent the last one.
        let base = match &home {
            Some(h) if !talking => h.was.clone(),
            _ => here.clone(),
        };
        let chosen = base.account.is_some() && (home.is_none() || home.as_ref().is_some_and(|h| h.was == base));
        let configured = |p: &Place| home.as_ref().map_or(*p == here, |h| h.was.service() == p.service());
        let origin = home.as_ref().map_or(&here, |h| &h.was);
        let top = is_top(origin.provider, &origin.model);
        let managed = lead.as_ref().is_some_and(|l| crate::adaptive::managed(&l.prompt));
        let planner = managed && (m.is_lead || m.name == "reviewer");

        // Flash does simple work well. Demanding work waits for a model at its own level.
        let suits = |p: &Place| !matches!(p.service(), Service::DeepseekGo | Service::DeepseekCredits)
            || configured(p) || rules.verdict(&scopes, p.service()).asked || tier <= if top { 1 } else { 2 };
        // Nobody sees at night what is paid for, so night jobs stay within the subscriptions.
        let night = terms.night;
        let allowed = |p: &Place| rules.verdict(&scopes, p.service()).allows(configured(p))
            && !(night && matches!(p.service(), Service::DeepseekCredits | Service::OtherApi));
        // A retry can use the current account even when it was left out of the plan.
        let retry = !night && allowed(&here) && !choice.is_paused(here.provider, here.account.as_deref());
        let accounts = s.accounts()?;
        let reachable = |p: &Place| {
            let candidate = p.put(m);
            let asked = rules.verdict(&scopes, p.service()).asked;
            let ready = match p.service() {
                Service::DeepseekCredits => (asked || credits::connected(s)) && credits::stop(s, now).is_none(),
                Service::OtherApi => asked,
                // A shared key bills this service per use, which only the owner can choose.
                _ => subscribes(s, &candidate, terms.billed) && (asked || connected(s, p.provider, &accounts)),
            };
            ready && (!planner || crate::adaptive::SERVICES.contains(&p.provider))
                && crate::adaptive::check_turn(&team.name, &team.project_path, &candidate).is_ok()
                && (self.resolver)(p.provider).is_some()
        };
        let try_place = |p: &Place, talking: bool, chosen: bool| self.plan_place(s, m, p, talking, chosen, terms, now);

        // A wider preference can still be restricted by this project, conversation or task.
        if let Some(place) = rules.preferred(&scopes).filter(|x| *x != base.service() && (!talking || home.is_none()))
            .and_then(|x| target(x, top, m.effort)).filter(|p| allowed(p) && reachable(p)) {
            if let (Decision::Use(..), place, _) = try_place(&place, false, false)? {
                return Ok(Route::Go { reason: format!("Använder {} enligt din regel.", place.service().label()), place });
            }
        }
        let mut waits: Vec<(Hold, Option<i64>)> = Vec::new();
        let mut sign_in = None;
        if allowed(&base) && suits(&base) {
            let (decision, place, reason) = try_place(&base, talking && base == here, chosen)?;
            match decision {
                Decision::Use(_, why) => {
                    // Simple background work can leave a scarce subscription to demanding work.
                    let scarce = matches!(why, Why::Expiring { reset, left } if left < 25.0 && reset - now > 48 * 3_600_000);
                    if scarce && !foreground && !managed && !m.is_lead && !chosen && !talking && tier <= 1 {
                        if let Some(saver) = target(Service::DeepseekCredits, false, m.effort).filter(|p| allowed(p) && reachable(p)) {
                            return Ok(Route::Go { place: saver, reason: "Använder DeepSeek för en enkel uppgift för att spara abonnemanget.".into() });
                        }
                    }
                    return Ok(Route::Go { place, reason });
                }
                // Another turn is about to finish here, which beats losing the conversation.
                Decision::Wait(Hold::Busy, until) => return Ok(Route::Hold { text: BUSY.into(), until, retry }),
                Decision::Wait(hold, until) => waits.push((hold, until)),
                Decision::SignIn => sign_in = Some(place),
            }
        }
        let others = [Service::Claude, Service::Codex, Service::Antigravity, Service::DeepseekGo, Service::DeepseekCredits];
        let candidates = home.iter().map(|h| h.was.clone())
            .chain(others.into_iter().filter(|x| home.as_ref().is_none_or(|h| h.was.service() != *x)).filter_map(|x| target(x, top, m.effort)));
        for place in candidates.filter(|p| p.service() != base.service()) {
            if !allowed(&place) || !suits(&place) || !(configured(&place) || reachable(&place)) {
                continue;
            }
            match try_place(&place, false, false)? {
                (Decision::Use(..), place, _) => {
                    let reason = match waits.first() {
                        Some((_, Some(until))) if *until != NEVER => format!("Använder {}, eftersom {} är slut till {}.", place.service().label(), base.service().label(), local_time(*until)),
                        _ if !allowed(&base) => format!("Använder {} enligt din regel.", place.service().label()),
                        _ => format!("Använder {}.", place.service().label()),
                    };
                    return Ok(Route::Go { place, reason });
                }
                (Decision::Wait(hold, until), ..) => waits.push((hold, until)),
                _ => {}
            }
        }
        let until = waits.iter().filter_map(|(_, until)| *until).filter(|t| *t != NEVER).min();
        let when = until.map(local_time);
        if !allowed(&base) {
            let next = when.map(|t| format!(". Nästa konto öppnar {t}")).unwrap_or_default();
            return Ok(Route::Hold { text: format!("{RULE}: {}{next}", rules.why_not(&scopes, base.service())), until, retry });
        }
        if let Some(place) = sign_in.filter(|_| waits.is_empty()) {
            return Ok(Route::SignIn(place));
        }
        Ok(match waits.first() {
            Some((Hold::Paused, _)) if until.is_none() => Route::Hold { text: PAUSED.into(), until, retry },
            first => {
                let timed = |text: &str| when.map_or_else(|| text.into(), |t| format!("{text}: {t}"));
                let text = match first {
                    Some((_, Some(NEVER))) => PAID_MODEL_TEXT.into(),
                    Some((Hold::Reserve, _)) => timed(KEPT),
                    _ if base.service() == Service::DeepseekCredits && credits::stop(s, now) == Some(credits::Stop::Unreadable) => CREDITS.into(),
                    _ if !terms.billed && waits_for_paid(s, base.provider, now) => timed(PAID_WAIT),
                    _ => timed(WAITING),
                };
                let text = if key_held(s, &base.put(m), terms.billed) { format!("{KEY_HELD} {text}") } else { text };
                Route::Hold { text, until, retry }
            }
        })
    }

    /// True when a refused turn can continue without the owner.
    pub(super) fn account_wait_over(&self, s: &Store, m: &Member, rt: &MemberRuntime, inbox: &[Message]) -> Result<bool> {
        Ok(continues_by_itself(s, m, rt) && self.can_go_on(s, m, rt.updated_at, inbox)?)
    }

    /// An account can take this work now, or its service has to say why not.
    pub(super) fn has_room(&self, s: &Store, m: &Member, inbox: &[Message]) -> Result<bool> {
        Ok(matches!(self.routed(s, m, inbox)?.0, Route::Go { .. } | Route::SignIn(_)))
    }

    /// The same question for work that was cut off after it had started. It then continues
    /// through the guarded prompt.
    pub(super) fn cut_off_work_goes_on(&self, s: &Store, m: &Member, rt: &MemberRuntime) -> Result<bool> {
        let Some((hit, silent)) = limit_wait::cut_off(s, m, rt)? else { return Ok(false) };
        let ids = s.held_inputs(&m.id)?;
        let held: Vec<Message> = ids.iter().filter_map(|id| s.message(id).ok().flatten()).collect();
        Ok(silent || self.can_go_on(s, m, hit, &held)?)
    }

    fn can_go_on(&self, s: &Store, m: &Member, refused_at: i64, inbox: &[Message]) -> Result<bool> {
        // A subscription's refusal is stored with its reset. The others only have a fixed pause.
        let pause = if uses_subscription(s, m) { 0 } else if is_tracked(s, m) { RETRY_RATE_MS } else { RETRY_KEY_MS };
        let (route, _, billed) = self.routed(s, m, inbox)?;
        let tried = s.runtime(&m.id).last_error.is_some_and(|why| why.contains(PAID_TRIED)) && paid_stops(s, &m.id).model == m.model;
        Ok(now_ms() - refused_at >= pause && (billed || !tried) && matches!(route, Route::Go { .. }))
    }

    /// The member on the account for its next turn, its inbox, and whether the turn may be billed.
    /// None keeps the messages queued.
    pub(super) fn account_for_turn(&self, s: &Store, m: &Member, seen: &MemberRuntime, inbox: Vec<Message>) -> Result<Option<(Member, Vec<Message>, bool)>> {
        let (route, task, billed) = self.routed(s, m, &inbox)?;
        if Service::of_member(m) == Service::DeepseekCredits || credits::connected(s) {
            credits::tell(s, &m.team_id, &m.name, credits::stop(s, now_ms()));
        }
        match route {
            Route::Go { place, reason } => {
                let Some(ready) = self.move_to(s, m, &place, &reason)? else { return Ok(None) };
                note_turn(s, m, task.as_deref())?;
                if let Some(id) = task.filter(|id| s.get_meta(&task_key(&m.id)).as_ref() != Some(id)) {
                    s.set_meta(&task_key(&m.id), &id)?;
                }
                // A new reviewer account can add review requests to the inbox.
                let inbox = if place == Place::of(m) { inbox } else { s.pending_inbox(&m.id)? };
                Ok(Some((ready, inbox, billed)))
            }
            // Let the provider answer, so the owner sees that a sign-in is needed.
            Route::SignIn(place) => {
                let reason = signed_out(&s.accounts()?, place.account.as_deref());
                note_turn(s, m, task.as_deref())?;
                Ok(self.move_to(s, m, &place, &reason)?.map(|ready| (ready, inbox, billed)))
            }
            Route::Hold { text, retry, .. } => {
                crate::resets::held(s, m, now_ms());
                let current = m.account_id.as_deref();
                let known = quota::load(s, m.provider, current).is_some_and(|q| quota::exhausted(&q, now_ms()));
                let guessed = retry && uses_subscription(s, m) && !known && block(s, m.provider, current).is_some_and(|b| {
                    let retried = s.get_meta(&retry_key(&m.id)).and_then(|at| at.parse().ok()).is_some_and(|at: i64| at >= b.at);
                    b.guess && b.until > now_ms() && (retried || inbox.iter().any(|x| x.from == USER && x.created_at > b.at))
                });
                if guessed && text.contains(WAITING) {
                    note_turn(s, m, task.as_deref())?;
                    return Ok(Some((m.clone(), inbox, billed)));
                }
                if seen.status != RunStatus::Idle || seen.activity != text {
                    let mut stopped = false;
                    s.write(|| {
                        s.update_runtime_quietly(&m.id, |r| {
                            // The owner can stop the agent while the accounts are compared.
                            stopped = (r.status, r.updated_at) != (seen.status, seen.updated_at);
                            if !stopped {
                                r.status = RunStatus::Idle;
                                r.last_error = None;
                                r.activity = text.clone();
                                r.updated_at = now_ms();
                            }
                        })?;
                        // The pause is what says that new orders replaced the stopped work. Without
                        // it, a restart would take that work for cut off and do it too.
                        if !stopped && seen.status == RunStatus::Paused
                            && !s.held_inputs(&m.id)?.iter().any(|id| inbox.iter().any(|x| x.id == *id)) {
                            recover::drop_held(s, &m.id)?;
                        }
                        Ok(())
                    })?;
                    if stopped {
                        return Ok(None);
                    }
                    s.add_log(&m.team_id, &m.name, LogKind::System, &text)?;
                    let accounts = s.accounts()?;
                    for id in std::iter::once(None).chain(accounts.iter().filter(|a| a.provider == m.provider).map(|a| Some(a.id.as_str()))) {
                        if status(s, m.provider, id, now_ms()) == Status::SignedOut {
                            s.add_log(&m.team_id, &m.name, LogKind::System, &signed_out(&accounts, id))?;
                        }
                    }
                }
                Ok(None)
            }
        }
    }

    /// A side answer has no session of its own, so it can use any allowed account of the service.
    /// Also says whether the answer may be billed.
    pub(super) fn account_for_quick(&self, s: &Store, lead: &Member, msg: &Message) -> Result<(Member, bool)> {
        let (route, _, billed) = self.routed(s, lead, std::slice::from_ref(msg))?;
        match route {
            Route::Go { place, .. } | Route::SignIn(place) if place.provider == lead.provider => Ok((place.put(lead), billed)),
            Route::Hold { text, .. } => bail!("{text}"),
            Route::Go { .. } | Route::SignIn(_) => bail!("Huvudsvaret kommer från en annan tjänst"),
        }
    }

    /// Stores where the member works. None when the owner changed it in the meantime, or while a
    /// coding team is busy: its planner and reviewer must change service together.
    fn move_to(&self, s: &Store, m: &Member, place: &Place, reason: &str) -> Result<Option<Member>> {
        let current = s.member(&m.id)?;
        let here = Place::of(m);
        if Place::of(&current) != here {
            return Ok(None);
        }
        if s.get_meta(&reason_key(&m.id)).as_deref() != Some(reason) {
            s.set_meta(&reason_key(&m.id), reason)?;
        }
        if *place == here {
            return Ok(Some(current));
        }
        let changes_service = place.service() != here.service();
        let lead = s.members(&m.team_id)?.into_iter().find(|x| x.is_lead);
        let planner = lead.as_ref().is_some_and(|l| crate::adaptive::managed(&l.prompt)) && (m.is_lead || m.name == "reviewer");
        if planner && place.provider != here.provider {
            let pair: Vec<Member> = s.members(&m.team_id)?.into_iter().filter(|x| x.is_lead || x.name == "reviewer").collect();
            let homes: Vec<Place> = pair.iter().map(|x| home(s, x).map_or_else(|| Place::of(x), |h| h.was)).collect();
            let talked: Vec<bool> = pair.iter().map(|x| s.runtime(&x.id).session_id.is_some()).collect();
            if let Err(e) = crate::adaptive::switch_for_limit(s, &m.team_id, place.provider) {
                self.log_deferred_once(s, &m.team_id, m, LogKind::System, format!("switch:{e:#}"), &format!("Byter tjänst när teamet är klart med det som pågår. {e:#}"));
                return Ok(None);
            }
            for ((x, was), talked) in pair.iter().zip(homes).zip(talked) {
                let mut now = Place::of(&s.member(&x.id)?);
                if was.provider == now.provider {
                    now = was.clone();
                } else if x.id == m.id {
                    now.account = place.account.clone();
                }
                self.store_place(s, x, was, &now, talked)?;
            }
        } else {
            let was = home(s, m).map_or(here.clone(), |h| h.was);
            let talked = s.runtime(&m.id).session_id.is_some();
            self.store_place(s, m, was, place, talked)?;
        }
        s.add_log(&m.team_id, &m.name, LogKind::System, reason)?;
        if changes_service && (m.is_lead || lead.is_none()) {
            s.post_display_message(&m.team_id, &m.name, USER, reason)?;
        }
        Ok(Some(s.member(&m.id)?))
    }

    fn store_place(&self, s: &Store, m: &Member, was: Place, now: &Place, talked: bool) -> Result<()> {
        // The choice goes first: a stop in between leaves a home that no longer matches.
        if was == *now {
            forget(s, &home_key(&m.id));
        } else {
            s.set_meta(&home_key(&m.id), &serde_json::to_string(&Home { was, now: now.clone() })?)?;
        }
        s.set_meta(&fresh_key(&m.id), "1")?;
        s.update_member(&now.put(&s.member(&m.id)?))?;
        if talked {
            s.set_meta(&handoff_key(&m.id), "1")?;
        }
        Ok(())
    }

    /// Queues a refused request again on another account. False when none can take it now.
    pub(super) fn rotate_account(&self, st: &Store, failed: &Member, ids: &[String], why: &str) -> bool {
        let Ok(accounts) = st.accounts() else { return false };
        // The owner's stop wins. The message stays queued where it is.
        if why == PAID_TRIED || st.runtime(&failed.id).status == RunStatus::Paused {
            return false;
        }
        let give_up = || { self.inner.lock().unwrap().rotations.remove(&failed.id); false };
        {
            // A second bound, in case a refusal could not be stored.
            let mut inner = self.inner.lock().unwrap();
            let n = inner.rotations.entry(failed.id.clone()).or_default();
            *n += 1;
            if *n >= accounts.len() + Service::ALL.len() {
                inner.rotations.remove(&failed.id);
                return false;
            }
        }
        let here = Place::of(failed);
        let next = if is_tracked(st, failed) {
            let inbox: Vec<Message> = ids.iter().filter_map(|id| st.message(id).ok().flatten()).collect();
            match self.route(st, failed, &inbox) {
                Ok(Route::Go { place, reason }) => Some((place, reason)),
                _ => None,
            }
        } else {
            let ring = 1 + accounts.iter().filter(|a| a.provider == failed.provider).count();
            let tried = self.inner.lock().unwrap().rotations.get(&failed.id).copied().unwrap_or(ring);
            next_account(&accounts, failed.provider, failed.account_id.as_deref()).filter(|_| tried < ring)
                .filter(|account| AccountChoice::read(st).is_ok_and(|choice| !choice.is_paused(failed.provider, account.as_deref())))
                .map(|account| (Place { account, ..here.clone() }, String::new()))
        };
        let Some((place, reason)) = next.filter(|(place, _)| *place != here) else { return give_up() };
        let label_next = label(&accounts, place.account.as_deref());
        let text = if is_sign_in_error(why) && !is_limit_error(why) {
            format!("{} Använder kontot {label_next}.", signed_out(&accounts, failed.account_id.as_deref()))
        } else if place.service() == here.service() {
            format!("Gränsen nådd ({}). Bytte till kontot {label_next} och fortsätter.", one_line(why, 80))
        } else {
            reason.clone()
        };
        if !matches!(self.move_to(st, failed, &place, &reason), Ok(Some(_))) {
            return give_up();
        }
        if !ready_for_retry(st, &failed.id, ids, &format!("Bytte till kontot {label_next}")) {
            return give_up();
        }
        if text != reason {
            let _ = st.add_log(&failed.team_id, &failed.name, LogKind::System, &text);
        }
        true
    }

    /// The stored error for a limit, with the time when Anton tries again by itself.
    pub(super) fn with_reset_time(&self, st: &Store, m: &Member, ids: &[String], why: String) -> String {
        if !is_limit_error(&why) && is_sign_in_error(&why) && key_held(st, m, may_bill(st, &scopes_of(st, m))) {
            return format!("{why}{HELD}");
        }
        if !is_limit_error(&why) || needs_owner(&why) || !uses_subscription(st, m) {
            return why;
        }
        let inbox: Vec<Message> = ids.iter().filter_map(|id| st.message(id).ok().flatten()).collect();
        match self.route(st, m, &inbox) {
            Ok(Route::Hold { until: Some(until), .. }) => format!("{why}{RESUMES}{until}"),
            _ => why,
        }
    }
}

fn signed_out(accounts: &[Account], id: Option<&str>) -> String {
    format!("Kontot {} är utloggat. Logga in under Inställningar, Konton.", label(accounts, id))
}

#[cfg(test)]
#[path = "accounts_tests.rs"]
mod tests;
