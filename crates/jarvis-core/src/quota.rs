//! Per-account usage and remaining quota tracking across providers.
//!
//! Sources (never touches credential or auth token files):
//! - Claude Code: `rate_limit_event` JSON emitted on every turn (persisted per account) + plan from `claude auth status`.
//! - Codex: `account/rateLimits/read` from the Codex app server (see `codex_limits`), else `rate_limits` recorded in `<codex_home>/sessions/**/*.jsonl` (newest session file).
//! - Antigravity: `agy usage` TSV output per account (`USERPROFILE` override for extra accounts).
//! - OpenCode: Go usage endpoint for the standard account. Local spend is separate.

use crate::model::{now_ms, Account, Provider};
use crate::providers::{self, CliCommand};
use crate::readiness::run_capture;
use crate::store::Store;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotaWindow {
    pub label: String,
    #[serde(default)]
    pub remaining_pct: Option<u8>,
    pub resets_at_ms: Option<i64>,
    #[serde(default)]
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountQuota {
    pub provider: Provider,
    pub account_id: Option<String>,
    pub plan: Option<String>,
    pub windows: Vec<QuotaWindow>,
    pub note: Option<String>,
    pub checked_at_ms: i64,
}

/// Unique key for one `(provider, account_id)` pair (`account_id = None` for Standard).
pub fn key(provider: Provider, account_id: Option<&str>) -> String {
    format!("{}:{}", provider.as_str(), account_id.unwrap_or("default"))
}

pub(crate) fn meta_key(provider: Provider, account_id: Option<&str>) -> String {
    format!("quota:{}", key(provider, account_id))
}

pub fn save(store: &Store, q: &AccountQuota) {
    if let Ok(json) = serde_json::to_string(q) {
        let _ = store.set_meta(&meta_key(q.provider, q.account_id.as_deref()), &json);
    }
}

pub fn load(store: &Store, provider: Provider, account_id: Option<&str>) -> Option<AccountQuota> {
    let raw = store.get_meta(&meta_key(provider, account_id))?;
    serde_json::from_str(&raw).ok()
}

pub fn load_all(store: &Store, accounts: &[Account]) -> HashMap<String, AccountQuota> {
    let mut out = HashMap::new();
    for p in Provider::ALL {
        if let Some(q) = load(store, p, None) {
            out.insert(key(p, None), q);
        }
    }
    for a in accounts {
        if let Some(q) = load(store, a.provider, Some(&a.id)) {
            out.insert(key(a.provider, Some(&a.id)), q);
        }
    }
    out
}

/// Merges incoming quota windows into `existing` by label, keeping unrelated windows intact.
fn merge_windows(existing: &[QuotaWindow], incoming: Vec<QuotaWindow>) -> Vec<QuotaWindow> {
    let mut out = existing.to_vec();
    for w in incoming {
        if let Some(slot) = out.iter_mut().find(|e| e.label == w.label) {
            *slot = w;
        } else {
            out.push(w);
        }
    }
    out.sort_by_key(|w| if w.label.contains("5-timmars") { 0 } else { 1 });
    out
}

/// Updates the persisted quota windows for a provider/account (called live from Claude turns).
/// Merges by label so a single-window event (e.g. five_hour) never wipes another stored window.
pub fn update_windows(
    store: &Store,
    provider: Provider,
    account_id: Option<&str>,
    windows: Vec<QuotaWindow>,
) {
    if windows.is_empty() {
        return;
    }
    let key = meta_key(provider, account_id);
    let _ = store.with_meta(&key, |raw| {
        let mut q = raw
            .and_then(|r| serde_json::from_str::<AccountQuota>(&r).ok())
            .unwrap_or(AccountQuota {
                provider,
                account_id: account_id.map(str::to_string),
                plan: None,
                windows: Vec::new(),
                note: None,
                checked_at_ms: now_ms(),
            });
        q.windows = merge_windows(&q.windows, windows.clone());
        q.note = None;
        q.checked_at_ms = now_ms();
        (serde_json::to_string(&q).ok(), ())
    });
}

fn parse_go(value: &Value) -> Option<Vec<QuotaWindow>> {
    [("rolling", "5-timmarsgräns"), ("weekly", "Veckogräns"), ("monthly", "Månadsgräns")]
        .into_iter().map(|(key, label)| {
            let meter = &value["usage"][key];
            let used = u8::try_from(meter["percent"].as_u64()?).ok()?;
            let status = meter["status"].as_str()?;
            if !matches!(status, "ok" | "rate-limited") { return None; }
            let reset = chrono::DateTime::parse_from_rfc3339(meter["resetsAt"].as_str()?).ok()?;
            Some(QuotaWindow {
                label: label.into(), remaining_pct: Some(100u8.checked_sub(used)?),
                resets_at_ms: Some(reset.timestamp_millis()), status: status.into(),
            })
        }).collect()
}

/// The plan is used up and Claude goes on with extra usage that is billed afterwards.
pub const EXTRA: &str = "extra_usage";
/// Percent left that can still be a limit already reached.
const NEARLY_FULL: u8 = 5;
/// Extra usage while the plan has room, or without a stated reset: the model itself costs extra.
/// The stored label names the model, and holds only that one back.
pub const EXTRA_MODEL: &str = "Extra usage";

pub fn extra_label(model: &str) -> String {
    format!("{EXTRA_MODEL} ({model})")
}

/// Limits that a turn on `model` reported while it ran.
pub fn note_event(store: &Store, provider: Provider, account_id: Option<&str>, model: &str, mut windows: Vec<QuotaWindow>) {
    let own = extra_label(model);
    for w in windows.iter_mut().filter(|w| w.label == EXTRA_MODEL) {
        w.label.clone_from(&own);
    }
    // The model runs within the plan again.
    if !windows.iter().any(|w| w.label == own) && load(store, provider, account_id).is_some_and(|q| q.windows.iter().any(|w| w.label == own && w.status == EXTRA)) {
        windows.push(QuotaWindow { label: own, remaining_pct: None, resets_at_ms: None, status: "allowed".into() });
    }
    update_windows(store, provider, account_id, windows);
}

pub fn exhausted(quota: &AccountQuota, now: i64) -> bool {
    exhausted_until(quota, now).is_some()
}

/// Windows that limit the whole account, not only one model.
pub fn general_windows(quota: &AccountQuota) -> impl Iterator<Item = &QuotaWindow> {
    quota.windows.iter().filter(|w| match quota.provider {
        Provider::Antigravity => w.label.starts_with("Gemini · "),
        _ => matches!(w.label.as_str(), "5-timmarsgräns" | "Veckogräns" | "Månadsgräns"),
    })
}

/// When an exhausted account can be used again: every used-up window must have reset.
pub fn exhausted_until(quota: &AccountQuota, now: i64) -> Option<i64> {
    general_windows(quota)
        .filter(|w| match quota.provider {
            Provider::Antigravity => w.remaining_pct == Some(0),
            _ => matches!(w.status.as_str(), "rate-limited" | "rejected" | EXTRA)
                || (matches!(quota.provider, Provider::OpenCode | Provider::Codex) && w.remaining_pct == Some(0)),
        })
        .filter_map(|w| w.resets_at_ms.filter(|reset| *reset > now))
        .max()
}

/// Percent left in the tightest current window. None when nothing current is known.
pub fn room(quota: &AccountQuota, now: i64) -> Option<u8> {
    general_windows(quota)
        .filter(|w| w.resets_at_ms.is_none_or(|reset| reset > now))
        .filter_map(|w| w.remaining_pct.or_else(|| {
            matches!(w.status.as_str(), "allowed_warning" | "warning" | "approaching").then_some(15)
        }))
        .min()
}

/// Never inspect the CLI's credential files. Only the dedicated standard Go key
/// is sent to OpenCode, with redirects disabled. Never log the body or key.
pub fn probe_go(key: Option<&str>) -> AccountQuota {
    let mut result = AccountQuota {
        provider: Provider::OpenCode, account_id: None, plan: None,
        windows: vec![], note: None, checked_at_ms: now_ms(),
    };
    let Some(key) = key.map(str::trim).filter(|v| !v.is_empty() && !v.chars().any(char::is_control)) else {
        result.note = Some("Lägg till OPENCODE_API_KEY i Antons nyckelvalv för att visa Go-kvoter.".into());
        return result;
    };
    let request = ureq::AgentBuilder::new().redirects(0).timeout(Duration::from_secs(8)).build()
        .get("https://opencode.ai/inference/go/v1/usage")
        .set("Authorization", &format!("Bearer {key}")).call();
    let error = match request {
        Ok(response) if response.status() == 200 => {
            let parsed = response.into_json::<Value>().ok().and_then(|v| parse_go(&v));
            if let Some(windows) = parsed {
                result.windows = windows;
                result.plan = Some("OpenCode Go".into());
                return result;
            }
            "Kunde inte tolka Go-kvoterna."
        }
        Err(ureq::Error::Status(401, _)) => "OpenCode avvisade API-nyckeln.",
        Err(ureq::Error::Status(403, _)) => "Nyckeln saknar tillgång till OpenCode Go.",
        _ => "Kunde inte hämta Go-kvoter. Försök igen.",
    };
    result.note = Some(error.into());
    result
}

fn merge_probe(current: Option<AccountQuota>, mut incoming: AccountQuota) -> AccountQuota {
    if let Some(current) = current {
        if current.checked_at_ms > incoming.checked_at_ms {
            // A live event updated this account after the probe started: keep newer windows/timestamp
            // and only fill in missing fields (like a freshly discovered plan or missing labels).
            let mut merged = current;
            if merged.plan.is_none() {
                merged.plan = incoming.plan;
            }
            for w in incoming.windows {
                if !merged.windows.iter().any(|e| e.label == w.label) {
                    merged.windows.push(w);
                }
            }
            merged.windows.sort_by_key(|w| if w.label.contains("5-timmars") { 0 } else { 1 });
            if !merged.windows.is_empty() {
                merged.note = None;
            }
            return merged;
        }
        if incoming.provider == Provider::OpenCode {
            return incoming;
        }
        if incoming.plan.is_none() {
            incoming.plan = current.plan;
        }
        if incoming.windows.is_empty() {
            // Kept windows keep their own time, so an old reading never looks fresh.
            if !current.windows.is_empty() {
                incoming.checked_at_ms = current.checked_at_ms;
            }
            incoming.windows = current.windows;
        } else if incoming.provider != Provider::Codex {
            // A plain reading does not know about extra usage, and it can be a little behind. What is
            // known stays until the limit resets or the reading shows real room.
            for w in incoming.windows.iter_mut().filter(|w| w.status == "rejected" || w.remaining_pct.is_some_and(|left| left <= NEARLY_FULL)) {
                if current.windows.iter().any(|old| old.label == w.label && old.status == EXTRA && old.resets_at_ms.is_none_or(|t| t > incoming.checked_at_ms)) {
                    w.status = EXTRA.into();
                }
            }
            // A Codex reading lists every window the plan has, so it replaces the old list.
            incoming.windows = merge_windows(&current.windows, incoming.windows);
        }
        if !incoming.windows.is_empty() && incoming.note.as_deref().is_some_and(|n| n.starts_with("Visas automatiskt")) {
            incoming.note = None;
        }
    }
    incoming
}

/// Saves a background probe result atomically, merging against the latest persisted record
/// so newer live quota windows that arrived during the probe are never overwritten.
/// Returns the persisted merged record.
pub fn save_probe(store: &Store, incoming: AccountQuota) -> AccountQuota {
    let provider = incoming.provider;
    let account_id = incoming.account_id.clone();
    let key = meta_key(provider, account_id.as_deref());
    let fallback = incoming.clone();
    store
        .with_meta(&key, |raw| {
            let current = raw.and_then(|r| serde_json::from_str::<AccountQuota>(&r).ok());
            let merged = merge_probe(current, incoming);
            (serde_json::to_string(&merged).ok(), merged)
        })
        .unwrap_or(fallback)
}

/// Plain Swedish label for a provider rate-limit status when no percentage is reported.
pub fn status_label_sv(status: &str) -> Option<&'static str> {
    match status.trim().to_ascii_lowercase().as_str() {
        "allowed" | "ok" => Some("Inom gränsen"),
        "allowed_warning" | "warning" | "approaching" => Some("Nära gränsen"),
        "rejected" | "blocked" | "exceeded" | "rate_limited" | EXTRA => Some("Gränsen nådd"),
        _ => None,
    }
}

pub(crate) fn epoch_to_ms(v: i64) -> i64 {
    if v < 10_000_000_000 { v * 1000 } else { v }
}

/// Parses `agy usage` tab-separated output into Swedish-labelled quota windows.
pub fn parse_agy_usage(text: &str) -> Vec<QuotaWindow> {
    let mut out = Vec::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split('\t').map(str::trim).collect();
        if cols.len() < 3 {
            continue;
        }
        let Some(pct) = cols[2].strip_suffix('%').and_then(|s| s.trim().parse::<f64>().ok()) else {
            continue;
        };
        let group = match cols[0].to_ascii_lowercase().as_str() {
            s if s.contains("gemini") => "Gemini",
            s if s.contains("claude") || s.contains("gpt") => "Claude & GPT",
            _ => cols[0],
        };
        let kind = match cols[1].to_ascii_lowercase().as_str() {
            s if s.contains("weekly") => "Veckogräns",
            s if s.contains("five hour") || s.contains("5 hour") => "5-timmarsgräns",
            _ => cols[1],
        };
        let resets_at_ms = cols
            .get(3)
            .filter(|s| !s.is_empty())
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.timestamp_millis());
        out.push(QuotaWindow {
            label: format!("{group} · {kind}"),
            remaining_pct: Some(pct.clamp(0.0, 100.0).round() as u8),
            resets_at_ms,
            status: String::new(),
        });
    }
    out
}

/// Parses a Claude Code `rate_limit_event` JSON object into quota windows.
pub fn parse_claude_rate_limit(v: &Value) -> Option<Vec<QuotaWindow>> {
    if v["type"].as_str() != Some("rate_limit_event") {
        return None;
    }
    let info = v.get("rate_limit_info")?;
    let mut out = Vec::new();
    if let Some(windows) = info.get("unifiedWindows").and_then(|w| w.as_object()) {
        for (k, w) in windows {
            let remaining_pct = w
                .get("utilization")
                .and_then(|x| x.as_f64())
                .map(|util| ((1.0 - util) * 100.0).clamp(0.0, 100.0).round() as u8);
            let resets_at_ms = w.get("resetsAt").and_then(|x| x.as_i64()).map(epoch_to_ms);
            let status = w.get("status").and_then(|x| x.as_str()).unwrap_or("").to_string();
            if remaining_pct.is_none() && status.is_empty() {
                continue;
            }
            out.push(QuotaWindow {
                label: claude_window_label(k),
                remaining_pct,
                resets_at_ms,
                status,
            });
        }
    }
    if out.is_empty() {
        let remaining_pct = info
            .get("utilization")
            .and_then(|x| x.as_f64())
            .map(|util| ((1.0 - util) * 100.0).clamp(0.0, 100.0).round() as u8);
        let status = info.get("status").and_then(|x| x.as_str()).unwrap_or("").to_string();
        if remaining_pct.is_some() || !status.is_empty() {
            let kind = info.get("rateLimitType").and_then(|x| x.as_str()).unwrap_or("seven_day");
            let resets_at_ms = info.get("resetsAt").and_then(|x| x.as_i64()).map(epoch_to_ms);
            out.push(QuotaWindow {
                label: claude_window_label(kind),
                remaining_pct,
                resets_at_ms,
                status,
            });
        }
    }
    if pays_extra(info) {
        let named = info["rateLimitType"].as_str().map(claude_window_label);
        let named = |w: &QuotaWindow| named.as_ref() == Some(&w.label);
        // The limit that Claude names can be a little behind. One with room left is not used up.
        let full = |w: &QuotaWindow| w.resets_at_ms.is_some()
            && (w.remaining_pct == Some(0) || w.status == "rejected" || named(w) && w.remaining_pct.is_none_or(|left| left <= NEARLY_FULL));
        let known = |w: &QuotaWindow| w.label != claude_window_label("overage");
        if !out.iter().any(|w| known(w) && full(w)) {
            let reset = out.iter().find(|w| named(w)).and_then(|w| w.resets_at_ms);
            out.push(QuotaWindow { label: EXTRA_MODEL.into(), remaining_pct: None, resets_at_ms: reset, status: EXTRA.into() });
        }
        for w in out.iter_mut().filter(|w| known(w) && full(w)) {
            w.status = EXTRA.into();
        }
    }
    // Sort 5-hour before weekly for consistent display order.
    out.sort_by_key(|w| if w.label.contains("5-timmars") { 0 } else { 1 });
    (!out.is_empty()).then_some(out)
}

/// `isUsingOverage` repeats Claude's own "overage in use". `overageStatus: allowed` alone only says
/// that extra usage is available. A refused plan with allowed extra usage also goes on and costs.
fn pays_extra(info: &Value) -> bool {
    let allowed = matches!(info["overageStatus"].as_str(), Some("allowed" | "allowed_warning"));
    if info["status"] == "rejected" {
        return allowed;
    }
    info["isUsingOverage"] == true || info["rateLimitType"] == "overage"
}

fn claude_window_label(key: &str) -> String {
    match key {
        "five_hour" => "5-timmarsgräns".into(),
        "seven_day" => "Veckogräns".into(),
        "seven_day_sonnet" => "Veckogräns (Sonnet)".into(),
        "seven_day_opus" => "Veckogräns (Opus)".into(),
        "seven_day_overage_included" => "Veckogräns med extra användning".into(),
        other => other.replace('_', " "),
    }
}

/// Reads the answer to `/usage` in a Claude Code print session: the documented `usage_report`.
/// The second value is true if the command cost anything, which it must never do.
pub fn parse_claude_usage(output: &str) -> (Option<Vec<QuotaWindow>>, bool) {
    let (mut windows, mut billed) = (None, false);
    for line in output.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        billed |= v["type"] == "result" && v["total_cost_usd"].as_f64().is_some_and(|cost| cost > 0.0);
        let Some(rows) = v["usage_report"]["rate_limits"]["limits"].as_array() else { continue };
        let found: Vec<QuotaWindow> = rows.iter().filter_map(|row| {
            let label = match row["kind"].as_str()? {
                "session" => "5-timmarsgräns".to_owned(),
                "weekly_all" => "Veckogräns".to_owned(),
                "weekly_scoped" => {
                    let scope = &row["scope"];
                    let name = scope["model"]["display_name"].as_str().or(scope["surface"]["display_name"].as_str())?;
                    format!("Veckogräns ({name})")
                }
                other => other.replace('_', " "),
            };
            let used = row["percent"].as_f64()?;
            Some(QuotaWindow {
                label,
                remaining_pct: Some((100.0 - used).clamp(0.0, 100.0).floor() as u8),
                resets_at_ms: row["resets_at"].as_str()
                    .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map(|t| t.timestamp_millis()),
                status: if used >= 100.0 { "rejected" } else { "allowed" }.into(),
            })
        }).collect();
        windows = Some(found).filter(|w| !w.is_empty());
    }
    (windows, billed)
}

/// Parses Claude plan tier from `claude auth status` JSON.
pub fn parse_claude_plan(text: &str) -> Option<String> {
    let v: Value = serde_json::from_str(text.trim()).ok()?;
    let tier = v.get("planTier").and_then(|x| x.as_str()).filter(|s| !s.is_empty());
    let sub = v.get("subscriptionType").and_then(|x| x.as_str()).filter(|s| !s.is_empty());
    match tier.or(sub)? {
        "max_20x" => Some("Claude Max 20x".into()),
        "max_5x" => Some("Claude Max 5x".into()),
        "max" => Some("Claude Max".into()),
        "pro" => Some("Claude Pro".into()),
        "team" => Some("Claude Team".into()),
        // Claude's own word for a plan it does not name.
        "other" => None,
        other => Some(other.replace('_', " ")),
    }
}

pub(crate) fn codex_window_label(minutes: i64) -> String {
    if minutes <= 360 {
        "5-timmarsgräns".into()
    } else if minutes >= 40_000 {
        "Månadsgräns".into()
    } else if minutes >= 9_000 {
        "Veckogräns".into()
    } else if minutes >= 1_440 {
        format!("{}-dagarsgräns", (minutes + 719) / 1_440)
    } else {
        format!("{}-timmarsgräns", (minutes + 29) / 60)
    }
}

fn parse_codex_window(w: &Value) -> Option<QuotaWindow> {
    let used = w.get("used_percent").and_then(|x| x.as_f64())?;
    let remaining_pct = (100.0 - used).clamp(0.0, 100.0).round() as u8;
    let mins = w.get("window_minutes").and_then(|x| x.as_i64()).unwrap_or(10_080);
    let resets_at_ms = w.get("resets_at").and_then(|x| x.as_i64()).map(epoch_to_ms);
    Some(QuotaWindow {
        label: codex_window_label(mins),
        remaining_pct: Some(remaining_pct),
        resets_at_ms,
        status: String::new(),
    })
}

/// Scans a Codex session `.jsonl` string from the end for the newest `rate_limits` entry.
pub fn parse_codex_session_jsonl(text: &str) -> Option<(Option<String>, Vec<QuotaWindow>)> {
    for line in text.lines().rev() {
        if !line.contains("rate_limits") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let rl = v
            .get("payload")
            .and_then(|p| p.get("rate_limits"))
            .or_else(|| v.get("rate_limits"));
        let Some(rl) = rl.filter(|r| r.is_object()) else {
            continue;
        };
        let mut windows = Vec::new();
        if let Some(w) = rl.get("primary").and_then(parse_codex_window) {
            windows.push(w);
        }
        if let Some(w) = rl.get("secondary").and_then(parse_codex_window) {
            windows.push(w);
        }
        if windows.is_empty() {
            continue;
        }
        windows.sort_by_key(|w| if w.label.starts_with('5') { 0 } else { 1 });
        let plan = rl
            .get("plan_type")
            .and_then(|x| x.as_str())
            .filter(|s| !s.is_empty())
            .map(|p| match p.to_ascii_lowercase().as_str() {
                "pro" => "ChatGPT Pro".into(),
                "plus" => "ChatGPT Plus".into(),
                "team" => "ChatGPT Team".into(),
                "enterprise" => "ChatGPT Enterprise".into(),
                other => other.to_string(),
            });
        return Some((plan, windows));
    }
    None
}

type CodexReading = (Option<String>, Vec<QuotaWindow>);

/// Descends `dir` in reverse lexicographical order (`YYYY/MM/DD` newest first), scanning only
/// the newest date directories instead of stat-ing the entire session history.
fn scan_newest_codex_dir(dir: &Path, depth: u8, checked: &mut usize) -> Option<(SystemTime, CodexReading)> {
    if *checked >= 6 || depth > 4 {
        return None;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return None };
    let mut subdirs: Vec<(String, PathBuf)> = Vec::new();
    let mut jsonl: Vec<(SystemTime, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let name = entry.file_name().to_string_lossy().to_string();
            subdirs.push((name, path));
        } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("jsonl")) {
            let mtime = entry.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
            jsonl.push((mtime, path));
        }
    }
    // Check newest date subdirs first (e.g. 2026 -> 12 -> 16).
    subdirs.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, sub) in subdirs {
        if let Some(found) = scan_newest_codex_dir(&sub, depth + 1, checked) {
            return Some(found);
        }
        if *checked >= 6 {
            return None;
        }
    }
    jsonl.sort_by(|a, b| b.0.cmp(&a.0));
    for (written, path) in jsonl {
        if *checked >= 6 {
            break;
        }
        *checked += 1;
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Some(found) = parse_codex_session_jsonl(&raw) {
                return Some((written, found));
            }
        }
    }
    None
}

/// Resolves the standard Codex home directory: `CODEX_HOME` first, then `~/.codex`.
pub fn default_codex_dir(codex_home_env: Option<OsString>, home: Option<PathBuf>) -> Option<PathBuf> {
    codex_home_env
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.map(|h| h.join(".codex")))
}

/// Reads the newest Codex session file under `<codex_dir>/sessions/` for its latest rate limit.
pub fn read_codex_quota_from_dir(codex_dir: &Path) -> Option<(Option<String>, Vec<QuotaWindow>)> {
    codex_session_reading(codex_dir).map(|(_, reading)| reading)
}

fn codex_session_reading(codex_dir: &Path) -> Option<(SystemTime, CodexReading)> {
    let sessions = codex_dir.join("sessions");
    if !sessions.is_dir() {
        return None;
    }
    let mut checked = 0;
    scan_newest_codex_dir(&sessions, 0, &mut checked)
}

pub fn reset_label(ts: i64, now: i64) -> String {
    let relative = format_reset(ts,now);
    if let Some(time) = chrono::DateTime::from_timestamp_millis(ts) {
        format!("{} · {relative}",time.with_timezone(&chrono::Local).format("%d/%m kl. %H.%M"))
    } else { relative }
}

/// Formats a reset timestamp as a plain Swedish countdown ("återställs om 3 d 6 h").
pub fn format_reset(resets_at_ms: i64, now: i64) -> String {
    let secs = (resets_at_ms - now) / 1000;
    if secs <= 0 {
        return "återställd".into();
    }
    let mins = (secs + 59) / 60;
    let days = mins / (60 * 24);
    let hours = (mins % (60 * 24)) / 60;
    let rem_mins = mins % 60;
    if days > 0 {
        if hours > 0 {
            format!("återställs om {days} d {hours} h")
        } else {
            format!("återställs om {days} d")
        }
    } else if hours > 0 {
        if rem_mins > 0 {
            format!("återställs om {hours} h {rem_mins} min")
        } else {
            format!("återställs om {hours} h")
        }
    } else {
        format!("återställs om {rem_mins} min")
    }
}

/// Probes live usage/quota for one `(provider, account)` on a background thread.
pub fn probe(
    provider: Provider,
    account: Option<&Account>,
    cli: Option<CliCommand>,
    existing: Option<AccountQuota>,
) -> AccountQuota {
    let now = now_ms();
    let account_id = account.map(|a| a.id.clone());
    let env: Vec<(String, String)> = account
        .map(|a| vec![(providers::account_env_var(provider).to_string(), a.config_dir.clone())])
        .unwrap_or_default();

    match provider {
        Provider::Antigravity => {
            let Some(cli) = cli else {
                return AccountQuota {
                    provider,
                    account_id,
                    plan: None,
                    windows: vec![],
                    note: Some("Antigravity är inte installerat.".into()),
                    checked_at_ms: now,
                };
            };
            match run_capture(&cli, &["usage"], &env, Duration::from_secs(15)) {
                Some((_, text)) => {
                    let windows = parse_agy_usage(&text);
                    let note = if windows.is_empty() {
                        Some("Kunde inte läsa kvoten. Kontrollera att kontot är inloggat.".into())
                    } else {
                        None
                    };
                    AccountQuota {
                        provider,
                        account_id,
                        plan: Some("Google Antigravity".into()),
                        windows,
                        note,
                        checked_at_ms: now,
                    }
                }
                None => AccountQuota {
                    provider,
                    account_id,
                    plan: existing.as_ref().and_then(|e| e.plan.clone()),
                    windows: vec![],
                    note: Some("Antigravity svarade inte i tid.".into()),
                    checked_at_ms: now,
                },
            }
        }
        Provider::Codex => {
            let dir = account
                .map(|a| PathBuf::from(&a.config_dir))
                .or_else(|| default_codex_dir(std::env::var_os("CODEX_HOME"), dirs::home_dir()));
            match dir.as_deref().and_then(codex_session_reading) {
                Some((written, (plan, windows))) => AccountQuota {
                    provider,
                    account_id,
                    plan,
                    windows,
                    note: None,
                    // The file can be days old. Never present it as read just now.
                    checked_at_ms: written.duration_since(SystemTime::UNIX_EPOCH)
                        .map_or(now, |d| (d.as_millis() as i64).min(now)),
                },
                None => AccountQuota {
                    provider,
                    account_id,
                    plan: existing.as_ref().and_then(|e| e.plan.clone()),
                    windows: vec![],
                    note: Some("Visas automatiskt efter första turen med det här kontot.".into()),
                    checked_at_ms: now,
                },
            }
        }
        Provider::Claude => {
            // Plan-only probe: never echo cached windows stamped with this probe's timestamp.
            // save_probe/merge_probe merges the freshly persisted windows atomically at save time.
            let plan = cli
                .as_ref()
                .and_then(|c| run_capture(c, &["auth", "status"], &env, Duration::from_secs(15)))
                .and_then(|(_, text)| parse_claude_plan(&text))
                .or_else(|| existing.as_ref().and_then(|e| e.plan.clone()));
            AccountQuota {
                provider,
                account_id,
                plan,
                windows: vec![],
                note: Some("Visas automatiskt efter nästa tur med det här kontot.".into()),
                checked_at_ms: now,
            }
        }
        Provider::OpenCode => AccountQuota {
            provider,
            account_id,
            plan: None,
            windows: vec![],
            note: Some("Go-kvoter hämtas för standardkontot. Övriga konton visar lokal förbrukning.".into()),
            checked_at_ms: now,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_probe_never_mistakes_outdated_limits_for_a_live_plan() {
        let value = serde_json::json!({"usage":{
            "rolling":{"status":"ok","percent":30,"resetsAt":"2026-11-21T15:00:00Z"},
            "weekly":{"status":"rate-limited","percent":100,"resetsAt":"2026-11-23T00:00:00Z"},
            "monthly":{"status":"ok","percent":50,"resetsAt":"2026-12-01T00:00:00Z"}
        }});
        let windows = parse_go(&value).unwrap();
        assert_eq!(windows.iter().map(|w| w.remaining_pct).collect::<Vec<_>>(), [Some(70), Some(0), Some(50)]);
        let reset = windows[1].resets_at_ms.unwrap();
        let old = AccountQuota { provider: Provider::OpenCode, account_id: None, plan: Some("OpenCode Go".into()),
            windows, checked_at_ms: reset - 100, note: None };
        assert!(exhausted(&old, reset - 1));
        assert!(!exhausted(&old, reset));
        let failed = AccountQuota { windows: vec![], checked_at_ms: reset, note: Some("Fel".into()), ..old.clone() };
        assert!(merge_probe(Some(old), failed).windows.is_empty());
        let mut bad = value;
        bad["usage"]["monthly"]["percent"] = serde_json::json!(101);
        assert!(parse_go(&bad).is_none());
    }

    #[test]
    fn clone_before_live_update_before_probe_keeps_the_live_percentage() {
        let store = Store::open_in_memory().unwrap();
        let mut current = AccountQuota {
            provider: Provider::Claude, account_id: None, plan: None, note: None,
            windows: vec![QuotaWindow {
                label: "Veckogräns".into(), remaining_pct: Some(40),
                resets_at_ms: None, status: "allowed".into(),
            }],
            checked_at_ms: 1000,
        };
        let cached = current.clone();
        current.windows[0].remaining_pct = Some(85);
        current.checked_at_ms = 2000;
        save(&store, &current);
        let plan = probe(Provider::Claude, None, None, Some(cached));
        assert!(plan.checked_at_ms > current.checked_at_ms);
        save_probe(&store, plan);
        let persisted = load(&store, Provider::Claude, None).unwrap();
        assert_eq!(persisted.windows[0].remaining_pct, Some(85));
    }

    #[test]
    fn parses_agy_usage_output() {
        let raw = "\
Gemini Models\tWeekly Limit Remaining\t19%\t2026-12-19T21:55:17Z\n\
Gemini Models\tFive Hour Limit Remaining\t93%\t2026-12-16T18:31:05Z\n\
Claude and GPT models\tWeekly Limit Remaining\t50%\t2026-12-20T16:58:09Z\n\
Claude and GPT models\tFive Hour Limit Remaining\t100%\t\n";
        let w = parse_agy_usage(raw);
        assert_eq!(w.len(), 4);
        assert_eq!(w[0].label, "Gemini · Veckogräns");
        assert_eq!(w[0].remaining_pct, Some(19));
        assert!(w[0].resets_at_ms.is_some());
        assert_eq!(w[1].label, "Gemini · 5-timmarsgräns");
        assert_eq!(w[1].remaining_pct, Some(93));
        assert_eq!(w[2].label, "Claude & GPT · Veckogräns");
        assert_eq!(w[2].remaining_pct, Some(50));
        assert_eq!(w[3].label, "Claude & GPT · 5-timmarsgräns");
        assert_eq!(w[3].remaining_pct, Some(100));
        assert!(w[3].resets_at_ms.is_none());
    }

    #[test]
    fn parses_claude_rate_limit_event_and_plan() {
        // Real stream-json line captured from Claude Code (`claude -p ... --output-format stream-json --verbose`).
        let ev: Value = serde_json::from_str(
            r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","resetsAt":1797973200,"rateLimitType":"seven_day","overageStatus":"rejected","overageDisabledReason":"org_level_disabled","isUsingOverage":false,"unifiedWindows":{"seven_day":{"utilization":0.24,"resetsAt":1797973200,"status":"allowed"}}},"uuid":"00000000-0000-4000-8000-000000000001","session_id":"00000000-0000-4000-8000-000000000002","written_at":"2026-12-16T15:13:52.883Z"}"#,
        )
        .unwrap();
        let w = parse_claude_rate_limit(&ev).unwrap();
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].label, "Veckogräns");
        assert_eq!(w[0].remaining_pct, Some(76));
        assert_eq!(w[0].resets_at_ms, Some(1_797_973_200_000));
        assert_eq!(status_label_sv(&w[0].status), Some("Inom gränsen"));

        // Extra usage that is only available costs nothing. Extra usage that is in use does.
        let extra = |status: &str, overage: &str, using: bool, used: f64| {
            let ev = serde_json::json!({"type":"rate_limit_event","rate_limit_info":{"status":status,"resetsAt":1797973200,"rateLimitType":"five_hour",
                "overageStatus":overage,"isUsingOverage":using,"unifiedWindows":{"five_hour":{"utilization":used,"resetsAt":1797973200,"status":"allowed"}}}});
            let q = AccountQuota { provider: Provider::Claude, account_id: None, plan: None, note: None, checked_at_ms: 1, windows: parse_claude_rate_limit(&ev).unwrap() };
            exhausted(&q, 1_797_973_000_000)
        };
        assert!(!extra("allowed", "allowed", false, 0.4));
        assert!(!extra("allowed_warning", "allowed", false, 0.99));
        assert!(extra("allowed", "allowed", true, 1.0));
        assert!(extra("allowed", "allowed_warning", true, 0.99));
        assert!(extra("rejected", "allowed", false, 1.0));
        let only: Value = serde_json::from_str(r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","rateLimitType":"overage"}}"#).unwrap();
        let q = AccountQuota { provider: Provider::Claude, account_id: None, plan: None, note: None, checked_at_ms: 1_000, windows: parse_claude_rate_limit(&only).unwrap() };
        // Nothing says that the plan is used up, so this is about the model.
        assert!(!exhausted(&q, 2_000) && q.windows.iter().any(|w| w.status == EXTRA && w.resets_at_ms.is_none()), "{:?}", q.windows);

        // Status-only Claude event (no utilization field): keeps the Swedish status rather than returning None.
        let status_only: Value = serde_json::from_str(
            r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed_warning","resetsAt":1797973200,"rateLimitType":"five_hour"}}"#,
        )
        .unwrap();
        let sw = parse_claude_rate_limit(&status_only).unwrap();
        assert_eq!(sw.len(), 1);
        assert_eq!(sw[0].label, "5-timmarsgräns");
        assert_eq!(sw[0].remaining_pct, None);
        assert_eq!(status_label_sv(&sw[0].status), Some("Nära gränsen"));

        assert_eq!(
            parse_claude_plan(r#"{"loggedIn":true,"planTier":"max_20x","subscriptionType":"max"}"#).as_deref(),
            Some("Claude Max 20x")
        );
        assert_eq!(parse_claude_plan(r#"{"loggedIn":true,"subscriptionType":"other"}"#), None);
        assert_eq!(claude_window_label("seven_day_overage_included"), "Veckogräns med extra användning");
    }

    #[test]
    fn update_windows_merges_by_label_keeping_other_windows() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("jarvis.db")).unwrap();

        update_windows(
            &store,
            Provider::Claude,
            None,
            vec![QuotaWindow {
                label: "Veckogräns".into(),
                remaining_pct: Some(76),
                resets_at_ms: Some(1_797_973_200_000),
                status: "allowed".into(),
            }],
        );
        update_windows(
            &store,
            Provider::Claude,
            None,
            vec![QuotaWindow {
                label: "5-timmarsgräns".into(),
                remaining_pct: Some(92),
                resets_at_ms: Some(1_797_440_000_000),
                status: "allowed".into(),
            }],
        );
        let q = load(&store, Provider::Claude, None).unwrap();
        assert_eq!(q.windows.len(), 2, "five_hour event must not wipe stored weekly window");
        assert_eq!(q.windows[0].label, "5-timmarsgräns");
        assert_eq!(q.windows[0].remaining_pct, Some(92));
        assert_eq!(q.windows[1].label, "Veckogräns");
        assert_eq!(q.windows[1].remaining_pct, Some(76));
    }

    #[test]
    fn stale_probe_preserves_newer_live_window() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("jarvis.db")).unwrap();

        // Live Claude event arrives at t = 2000 while a background probe started at t = 1000.
        save(
            &store,
            &AccountQuota {
                provider: Provider::Claude,
                account_id: None,
                plan: None,
                windows: vec![QuotaWindow {
                    label: "Veckogräns".into(),
                    remaining_pct: Some(85),
                    resets_at_ms: Some(1_797_973_200_000),
                    status: "allowed".into(),
                }],
                note: None,
                checked_at_ms: 2000,
            },
        );
        let stale = AccountQuota {
            provider: Provider::Claude,
            account_id: None,
            plan: Some("Claude Max 20x".into()),
            windows: vec![QuotaWindow {
                label: "Veckogräns".into(),
                remaining_pct: Some(40),
                resets_at_ms: Some(1_797_973_200_000),
                status: "allowed".into(),
            }],
            note: Some("Visas automatiskt efter nästa tur med det här kontot.".into()),
            checked_at_ms: 1000,
        };
        let saved = save_probe(&store, stale);
        assert_eq!(saved.windows[0].remaining_pct, Some(85), "newer live window must survive stale probe");
        assert_eq!(saved.plan.as_deref(), Some("Claude Max 20x"), "newly discovered plan is still kept");
        assert_eq!(saved.note, None);
    }

    #[test]
    fn plan_only_probe_never_overwrites_live_windows_that_arrive_after_the_clone() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("jarvis.db")).unwrap();
        let old = AccountQuota {
            provider: Provider::Claude,
            account_id: None,
            plan: Some("Claude Max 20x".into()),
            windows: vec![QuotaWindow {
                label: "Veckogräns".into(),
                remaining_pct: Some(40),
                resets_at_ms: Some(1_797_973_200_000),
                status: "allowed".into(),
            }],
            note: None,
            checked_at_ms: 1000,
        };
        // check_quotas cloned `old` before the worker/probe started; probe now stamps now_ms().
        let stale = probe(Provider::Claude, None, None, Some(old.clone()));
        assert!(stale.windows.is_empty(), "plan-only Claude probe must return no cached windows");
        assert!(stale.checked_at_ms > old.checked_at_ms);

        // A live rate_limit_event arrived after the clone and before save_probe; it is newer
        // than the probe's timestamp.
        save(
            &store,
            &AccountQuota {
                provider: Provider::Claude,
                account_id: None,
                plan: None,
                windows: vec![QuotaWindow {
                    label: "Veckogräns".into(),
                    remaining_pct: Some(85),
                    resets_at_ms: Some(1_797_973_200_000),
                    status: "allowed".into(),
                }],
                note: None,
                checked_at_ms: stale.checked_at_ms + 1000,
            },
        );
        let saved = save_probe(&store, stale);
        assert_eq!(saved.windows.len(), 1);
        assert_eq!(saved.windows[0].remaining_pct, Some(85), "live window must survive the older plan-only probe");
        assert_eq!(saved.plan.as_deref(), Some("Claude Max 20x"), "probe still fills in missing plan");
    }

    #[test]
    fn concurrent_live_updates_merge_windows_atomically() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("jarvis.db");
        let _ = Store::open(&db).unwrap();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let mut handles = Vec::new();
        for (label, pct) in [("5-timmarsgräns", 90u8), ("Veckogräns", 80u8)] {
            let db = db.clone();
            let b = barrier.clone();
            handles.push(std::thread::spawn(move || {
                let store = Store::open(&db).unwrap();
                b.wait();
                for _ in 0..20 {
                    update_windows(
                        &store,
                        Provider::Claude,
                        None,
                        vec![QuotaWindow {
                            label: label.into(),
                            remaining_pct: Some(pct),
                            resets_at_ms: Some(1_797_973_200_000),
                            status: "allowed".into(),
                        }],
                    );
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        let store = Store::open(&db).unwrap();
        let q = load(&store, Provider::Claude, None).unwrap();
        assert_eq!(q.windows.len(), 2, "both concurrent writers' labels must survive: {:?}", q.windows);
        assert!(q.windows.iter().any(|w| w.label == "5-timmarsgräns" && w.remaining_pct == Some(90)));
        assert!(q.windows.iter().any(|w| w.label == "Veckogräns" && w.remaining_pct == Some(80)));
    }

    #[test]
    fn codex_dir_prefers_codex_home_and_walks_newest_date_folder_first() {
        let tmp = tempfile::tempdir().unwrap();
        let custom = tmp.path().join("custom-codex");
        assert_eq!(
            default_codex_dir(Some(custom.as_os_str().to_os_string()), Some(tmp.path().to_path_buf())),
            Some(custom.clone())
        );
        assert_eq!(
            default_codex_dir(None, Some(tmp.path().to_path_buf())),
            Some(tmp.path().join(".codex"))
        );

        let old_day = custom.join("sessions").join("2025").join("11").join("01");
        let new_day = custom.join("sessions").join("2026").join("12").join("16");
        std::fs::create_dir_all(&old_day).unwrap();
        std::fs::create_dir_all(&new_day).unwrap();
        std::fs::write(
            old_day.join("old.jsonl"),
            r#"{"type":"event_msg","payload":{"type":"token_count","rate_limits":{"primary":{"used_percent":90.0,"window_minutes":10080,"resets_at":1797902155},"plan_type":"plus"}}}"#,
        )
        .unwrap();
        std::fs::write(
            new_day.join("new.jsonl"),
            r#"{"type":"event_msg","payload":{"type":"token_count","rate_limits":{"primary":{"used_percent":25.0,"window_minutes":10080,"resets_at":1797902155},"plan_type":"pro"}}}"#,
        )
        .unwrap();
        let (plan, w) = read_codex_quota_from_dir(&custom).unwrap();
        assert_eq!(plan.as_deref(), Some("ChatGPT Pro"));
        assert_eq!(w[0].remaining_pct, Some(75));
    }

    #[test]
    fn parses_codex_session_rate_limits_from_newest_entry() {
        let jsonl = "\
{\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\",\"rate_limits\":{\"primary\":{\"used_percent\":12.0,\"window_minutes\":10080,\"resets_at\":1797902155},\"plan_type\":\"plus\"}}}\n\
{\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\",\"rate_limits\":{\"primary\":{\"used_percent\":39.0,\"window_minutes\":10080,\"resets_at\":1797902155},\"secondary\":{\"used_percent\":10.0,\"window_minutes\":300,\"resets_at\":1797440000},\"plan_type\":\"pro\"}}}\n";
        let (plan, w) = parse_codex_session_jsonl(jsonl).unwrap();
        assert_eq!(plan.as_deref(), Some("ChatGPT Pro"));
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].label, "5-timmarsgräns");
        assert_eq!(w[0].remaining_pct, Some(90));
        assert_eq!(w[1].label, "Veckogräns");
        assert_eq!(w[1].remaining_pct, Some(61));
    }

    #[test]
    fn formats_reset_countdown_in_swedish() {
        let now = 1_000_000_000_000i64;
        assert_eq!(format_reset(now - 1000, now), "återställd");
        assert_eq!(format_reset(now + 12 * 60 * 1000, now), "återställs om 12 min");
        assert_eq!(format_reset(now + (4 * 60 + 15) * 60 * 1000, now), "återställs om 4 h 15 min");
        assert_eq!(format_reset(now + (3 * 24 + 6) * 3600 * 1000, now), "återställs om 3 d 6 h");
    }

    #[test]
    fn claude_limits_are_read_from_the_documented_usage_report() {
        let output = concat!(
            r#"{"type":"system","subtype":"init"}"#, "\n",
            r#"{"type":"assistant","message":{"content":[]},"usage_report":{"session":{"total_cost_usd":0},"rate_limits":{"limits":[{"kind":"session","group":"session","percent":100,"resets_at":"2026-12-22T15:00:00Z","severity":"critical","is_active":true},{"kind":"weekly_all","group":"weekly","percent":49.5,"resets_at":"2026-12-23T09:00:00+00:00","severity":"normal","is_active":false},{"kind":"weekly_scoped","group":"weekly","percent":10,"resets_at":null,"scope":{"model":{"display_name":"Fable"}},"severity":"normal","is_active":false}]}}}"#, "\n",
            r#"{"type":"result","subtype":"success","total_cost_usd":0}"#, "\n",
        );
        let (windows, billed) = parse_claude_usage(output);
        let windows = windows.unwrap();
        assert!(!billed);
        assert_eq!(windows.iter().map(|w| (w.label.as_str(), w.remaining_pct)).collect::<Vec<_>>(),
            [("5-timmarsgräns", Some(0)), ("Veckogräns", Some(50)), ("Veckogräns (Fable)", Some(90))]);
        let reset = windows[0].resets_at_ms.unwrap();
        let q = AccountQuota { provider: Provider::Claude, account_id: None, plan: None, windows, note: None, checked_at_ms: 1 };
        assert_eq!(exhausted_until(&q, reset - 1), Some(reset));
        // An older version would answer with a model turn. That must be noticed.
        let (none, billed) = parse_claude_usage(r#"{"type":"result","subtype":"success","total_cost_usd":0.02}"#);
        assert!(none.is_none() && billed);
    }

    #[test]
    fn a_reading_keeps_its_own_age_and_codex_drops_windows_the_plan_no_longer_has() {
        let w = |label: &str, left| QuotaWindow { label: label.into(), remaining_pct: Some(left), resets_at_ms: None, status: String::new() };
        let q = |provider, checked_at_ms, windows| AccountQuota { provider, account_id: None, plan: None, windows, note: None, checked_at_ms };
        // A plan check finds no limits. It must not make the old percentage look new.
        let kept = merge_probe(Some(q(Provider::Claude, 1000, vec![w("Veckogräns", 40)])), q(Provider::Claude, 9000, vec![]));
        assert_eq!((kept.checked_at_ms, kept.windows.len()), (1000, 1));
        let codex = merge_probe(
            Some(q(Provider::Codex, 1000, vec![w("5-timmarsgräns", 0), w("Veckogräns", 40)])),
            q(Provider::Codex, 9000, vec![w("Veckogräns", 90)]),
        );
        assert_eq!((codex.checked_at_ms, codex.windows), (9000, vec![w("Veckogräns", 90)]));
        assert_eq!(codex_window_label(43_200), "Månadsgräns");
        assert_eq!(codex_window_label(10_080), "Veckogräns");
    }

    #[test]
    fn quota_round_trips_in_store() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("jarvis.db")).unwrap();
        let q = AccountQuota {
            provider: Provider::Claude,
            account_id: Some("acc-1".into()),
            plan: Some("Claude Max 20x".into()),
            windows: vec![QuotaWindow {
                label: "Veckogräns".into(),
                remaining_pct: Some(78),
                resets_at_ms: Some(1_797_973_200_000),
                status: "allowed".into(),
            }],
            note: None,
            checked_at_ms: 12345,
        };
        save(&store, &q);
        let loaded = load(&store, Provider::Claude, Some("acc-1")).unwrap();
        assert_eq!(loaded, q);
    }
}
