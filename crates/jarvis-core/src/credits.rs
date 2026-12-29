//! Prepaid DeepSeek credits: the balance, the owner's budget and when to stop.
//! The key from Anton's vault is sent to DeepSeek's own balance call only, and never logged.
//! https://api-docs.deepseek.com/api/get-user-balance

use crate::model::{now_ms, Provider};
use crate::store::Store;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;
use anyhow::Result;

const META: &str = "credits:deepseek";
const LIMIT: &str = "credits_limit:deepseek";
const TOLD: &str = "credits_told:deepseek";
const KEY: &str = "DEEPSEEK_API_KEY";
/// ponytail: a fixed rate, only to compare a balance in yuan with recorded cost in dollars.
const USD_PER_CNY: f64 = 0.14;
/// An empty balance found without a reading is tried again after this long.
const EMPTY_MS: i64 = 24 * 3_600_000;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Balance {
    pub usd: f64,
    /// DeepSeek's own answer to whether calls can be paid.
    pub available: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Record {
    balance: Option<Balance>,
    /// Recorded cost when the balance was read, and the month it belongs to.
    spent: f64,
    month: String,
    empty_until: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    Empty,
    Budget,
    /// The balance or the owner's limit cannot be read, so nothing is spent.
    Unreadable,
}

pub fn parse(v: &Value) -> Option<Balance> {
    let rows = v["balance_infos"].as_array()?;
    let usd = rows.iter().map(|row| {
        let amount: f64 = row["total_balance"].as_str()?.parse().ok()?;
        match row["currency"].as_str()? {
            "USD" => Some(amount),
            "CNY" => Some(amount * USD_PER_CNY),
            _ => None,
        }
    }).collect::<Option<Vec<f64>>>()?.into_iter().sum::<f64>();
    (!rows.is_empty() && usd.is_finite()).then_some(Balance { usd, available: v["is_available"].as_bool()? })
}

fn load(s: &Store) -> Result<Record> {
    Ok(s.read_meta(META)?.map(|raw| serde_json::from_str(&raw)).transpose()?.unwrap_or_default())
}

fn rows(s: &Store) -> Result<Vec<crate::store::Spend>> {
    let mut rows = s.spend(&crate::store::this_month())?;
    rows.retain(|row| row.provider == Provider::OpenCode.as_str() && row.model.starts_with("deepseek/"));
    Ok(rows)
}

/// Dollars that Anton has used this month.
pub fn spent(s: &Store) -> f64 {
    read_spent(s).unwrap_or_default()
}

fn read_spent(s: &Store) -> Result<f64> {
    Ok(rows(s)?.iter().map(|row| row.cost_usd).sum())
}

/// The chats and teams that used credits this month.
pub fn used_for(s: &Store) -> Vec<String> {
    let mut teams: Vec<String> = rows(s).unwrap_or_default().into_iter().map(|row| row.team).collect();
    teams.sort();
    teams.dedup();
    teams
}

/// The owner's own limit for these credits, in dollars per month.
pub fn limit(s: &Store) -> Option<f64> {
    read_limit(s).ok().flatten()
}

fn read_limit(s: &Store) -> Result<Option<f64>> {
    Ok(s.read_meta(LIMIT)?.filter(|text| !text.is_empty()).map(|text| text.parse()).transpose()?)
}

pub fn set_limit(s: &Store, dollars: Option<f64>) -> anyhow::Result<()> {
    anyhow::ensure!(dollars.is_none_or(|d| d.is_finite() && d >= 0.0), "Invalid limit");
    s.set_meta(LIMIT, &dollars.map(|d| d.to_string()).unwrap_or_default())?;
    // A balance that cannot be read would keep the work waiting. It is fetched again.
    if load(s).is_err() {
        change(s, |_| ());
    }
    Ok(())
}

fn change(s: &Store, edit: impl FnOnce(&mut Record)) {
    let saved = s.with_meta(META, |raw| {
        let mut record = raw.and_then(|r| serde_json::from_str(&r).ok()).unwrap_or_default();
        edit(&mut record);
        (serde_json::to_string(&record).ok(), ())
    });
    if let Err(e) = saved {
        eprintln!("Could not store the credit balance: {e:#}");
    }
}

/// Stores a reading. A failed one keeps the last balance and counts Anton's own cost against it.
pub fn note(s: &Store, reading: Option<Balance>) {
    let Some(balance) = reading else { return };
    let spent = spent(s);
    change(s, |r| *r = Record { balance: Some(balance), spent, month: crate::store::this_month(), empty_until: 0 });
}

/// The service refused a turn because the balance is used up.
pub fn note_empty(s: &Store) {
    change(s, |r| r.empty_until = now_ms() + EMPTY_MS);
}

/// Dollars left, when DeepSeek has reported a balance.
pub fn left(s: &Store) -> Option<f64> {
    remaining(&load(s).ok()?, read_spent(s).ok()?)
}

fn remaining(record: &Record, spent: f64) -> Option<f64> {
    let since = if record.month == crate::store::this_month() { spent - record.spent } else { spent };
    record.balance.map(|b| if b.available { b.usd - since.max(0.0) } else { 0.0 })
}

/// None when credits may be used now.
pub fn stop(s: &Store, now: i64) -> Option<Stop> {
    read_stop(s, now).unwrap_or_else(|e| {
        eprintln!("Credits: {e:#}");
        Some(Stop::Unreadable)
    })
}

fn read_stop(s: &Store, now: i64) -> Result<Option<Stop>> {
    let spent = read_spent(s)?;
    if read_limit(s)?.is_some_and(|max| spent >= max) {
        return Ok(Some(Stop::Budget));
    }
    if crate::supervisor::budget_state(s, &crate::prefs::Prefs::read(s)?) == crate::supervisor::Budget::Out {
        return Ok(Some(Stop::Budget));
    }
    let record = load(s)?;
    Ok((record.empty_until > now || remaining(&record, spent).is_some_and(|usd| usd <= 0.0)).then_some(Stop::Empty))
}

/// The owner shares a DeepSeek key with agents, or already has an agent that uses one.
pub fn connected(s: &Store) -> bool {
    s.shared_sealed_secrets().unwrap_or_default().iter().any(|(name, _)| name.eq_ignore_ascii_case(KEY))
        || s.conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM members WHERE provider='opencode' AND lower(trim(model)) LIKE 'deepseek/%')",
            [], |r| r.get(0),
        ).unwrap_or(false)
}

/// Tells the owner once per stop. A new balance or a new month can be told again.
pub(crate) fn tell(s: &Store, team: &str, from: &str, stop: Option<Stop>) {
    let state = match stop {
        Some(Stop::Unreadable) => return,
        None => String::new(),
        Some(stop) => format!("{stop:?}:{}", crate::store::this_month()),
    };
    if s.get_meta(TOLD).unwrap_or_default() == state || s.set_meta(TOLD, &state).is_err() {
        return;
    }
    let text = match stop {
        None | Some(Stop::Unreadable) => return,
        Some(Stop::Empty) => "DeepSeek-saldot är slut. Anton använder det inte förrän du har fyllt på.",
        Some(Stop::Budget) => "Månadsbudgeten är nådd. Anton använder inte DeepSeek mer den här månaden.",
    };
    let (team, from) = match s.workspace(crate::assistant::ID) {
        Ok(Some(chat)) => (chat.id, crate::assistant::NAME.to_owned()),
        _ => (team.to_owned(), from.to_owned()),
    };
    if let Err(e) = s.post_display_message(&team, &from, crate::model::USER, text) {
        eprintln!("Could not report the credit balance: {e:#}");
    }
}

/// Asks DeepSeek for the balance. Runs on a background thread, never from the scheduler.
pub fn refresh(s: &Store) {
    let Some(key) = s.secret_value(KEY).map(|k| k.trim().to_owned()).filter(|k| !k.is_empty() && !k.chars().any(char::is_control)) else { return };
    let answer = ureq::AgentBuilder::new().redirects(0).timeout(Duration::from_secs(8)).build()
        .get("https://api.deepseek.com/user/balance")
        .set("Authorization", &format!("Bearer {key}")).call();
    let reading = answer.ok().filter(|r| r.status() == 200).and_then(|r| r.into_json::<Value>().ok()).and_then(|v| parse(&v));
    note(s, reading);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn store() -> Store {
        Store::open_in_memory().unwrap()
    }

    #[test]
    fn the_documented_balance_is_read_and_anything_else_is_unreadable() {
        let row = |currency: &str, total: &str| json!({"currency":currency,"total_balance":total,"granted_balance":"0","topped_up_balance":total});
        assert_eq!(parse(&json!({"is_available":true,"balance_infos":[row("USD", "12.50")]})), Some(Balance { usd: 12.5, available: true }));
        let yuan = parse(&json!({"is_available":true,"balance_infos":[row("CNY", "110.00")]})).unwrap();
        assert!((yuan.usd - 15.4).abs() < 0.001);
        for bad in [json!({}), json!({"is_available":true,"balance_infos":[]}), json!({"is_available":true,"balance_infos":[row("USD", "much")]}),
            json!({"is_available":true,"balance_infos":[row("EUR", "1")]}), json!({"balance_infos":[row("USD", "1")]})] {
            assert_eq!(parse(&bad), None, "{bad}");
        }
    }

    #[test]
    fn an_empty_balance_stops_until_a_new_one_is_read() {
        let s = store();
        assert_eq!(stop(&s, now_ms()), None, "an unread balance stopped work");
        note(&s, Some(Balance { usd: 0.0, available: false }));
        assert_eq!(stop(&s, now_ms()), Some(Stop::Empty));
        note(&s, Some(Balance { usd: 5.0, available: true }));
        assert_eq!(stop(&s, now_ms()), None);
        note_empty(&s);
        assert_eq!(stop(&s, now_ms()), Some(Stop::Empty));
        assert_eq!(stop(&s, now_ms() + EMPTY_MS + 1), None);
    }

    #[test]
    fn a_limit_that_cannot_be_read_stops_credits() {
        let s = store();
        for (key, good) in [(LIMIT, ""), (META, "{}")] {
            s.set_meta(key, "?").unwrap();
            assert!(stop(&s, now_ms()).is_some(), "{key} was ignored");
            s.set_meta(key, good).unwrap();
            assert_eq!(stop(&s, now_ms()), None);
        }
    }

    #[test]
    fn an_unreadable_balance_counts_antons_own_cost() {
        let s = store();
        s.add_spend("alpha", "opencode", "deepseek/deepseek-flash", "", 3.0, 1).unwrap();
        note(&s, Some(Balance { usd: 2.0, available: true }));
        s.add_spend("alpha", "claude", "opus", "", 50.0, 1).unwrap();
        s.add_spend("alpha", "opencode", "deepseek/deepseek-flash", "", 1.5, 1).unwrap();
        note(&s, None);
        assert_eq!(left(&s), Some(0.5));
        assert_eq!(stop(&s, now_ms()), None);
        s.add_spend("alpha", "opencode", "deepseek/deepseek-flash", "", 0.6, 1).unwrap();
        assert_eq!(stop(&s, now_ms()), Some(Stop::Empty));
    }

    #[test]
    fn the_owners_budget_stops_credits() {
        let s = store();
        note(&s, Some(Balance { usd: 100.0, available: true }));
        let prefs = crate::prefs::Prefs { budget_month_usd: 10.0, ..Default::default() };
        prefs.save(&s).unwrap();
        assert_eq!(stop(&s, now_ms()), None);
        s.add_spend("alpha", "opencode", "deepseek/deepseek-flash", "", 10.0, 1).unwrap();
        assert_eq!(stop(&s, now_ms()), Some(Stop::Budget));
        crate::prefs::Prefs::default().save(&s).unwrap();
        assert_eq!(stop(&s, now_ms()), None);
        // The limit on the Subscriptions page counts these credits only.
        s.add_spend("alpha", "claude", "opus", "", 90.0, 1).unwrap();
        set_limit(&s, Some(12.5)).unwrap();
        assert_eq!((stop(&s, now_ms()), used_for(&s)), (None, vec!["alpha".to_owned()]));
        set_limit(&s, Some(10.0)).unwrap();
        assert_eq!(stop(&s, now_ms()), Some(Stop::Budget));
        set_limit(&s, None).unwrap();
        assert_eq!((stop(&s, now_ms()), limit(&s)), (None, None));
        assert!(set_limit(&s, Some(-1.0)).is_err());
    }
}
