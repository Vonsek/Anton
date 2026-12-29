//! Codex limits and saved resets through the documented app server (`codex app-server`).
//! Methods: `account/rateLimits/read` and `account/rateLimitResetCredit/consume`, see
//! https://learn.chatgpt.com/docs/app-server (sections 6 and 8). Reading sends no prompt and
//! uses no quota. Codex signs in by itself: this module never sees a credential.

use crate::providers::CliCommand;
use crate::quota::{codex_window_label, epoch_to_ms, QuotaWindow};
use anyhow::{anyhow, bail, ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::Stdio;
use std::time::Duration;

pub const READ: &str = "account/rateLimits/read";
pub const CONSUME: &str = "account/rateLimitResetCredit/consume";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedReset {
    pub id: String,
    pub expires_at_ms: Option<i64>,
}

/// Resets the account can still use. `count` is authoritative; `resets` may list fewer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedResets {
    pub count: i64,
    pub resets: Vec<SavedReset>,
}

impl SavedResets {
    /// How many are left at `now`, without the ones that have expired since the reading.
    pub fn left(&self, now: i64) -> i64 {
        let expired = self.resets.iter().filter(|r| r.expires_at_ms.is_some_and(|t| t <= now)).count();
        (self.count - expired as i64).max(0)
    }

    /// The reset that would expire first.
    pub fn next(&self, now: i64) -> Option<&SavedReset> {
        self.resets.iter().filter(|r| r.expires_at_ms.is_none_or(|t| t > now))
            .min_by_key(|r| r.expires_at_ms.unwrap_or(i64::MAX))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    pub plan: Option<String>,
    pub windows: Vec<QuotaWindow>,
    /// `None` when the service does not say.
    pub saved: Option<SavedResets>,
}

fn windows_of(limit: &Value, group: Option<&str>) -> Vec<QuotaWindow> {
    ["primary", "secondary"].iter().filter_map(|key| {
        let w = &limit[*key];
        let used = w["usedPercent"].as_f64()?;
        let label = codex_window_label(w["windowDurationMins"].as_i64().unwrap_or(10_080));
        Some(QuotaWindow {
            label: group.map_or_else(|| label.clone(), |g| format!("{g} · {label}")),
            remaining_pct: Some((100.0 - used).clamp(0.0, 100.0).round() as u8),
            resets_at_ms: w["resetsAt"].as_i64().map(epoch_to_ms),
            status: String::new(),
        })
    }).collect()
}

pub fn parse_reading(result: &Value) -> Option<Reading> {
    let main = result.get("rateLimits").filter(|v| v.is_object())?;
    let mut windows = windows_of(main, None);
    windows.sort_by_key(|w| !w.label.starts_with('5'));
    if let Some(others) = result["rateLimitsByLimitId"].as_object() {
        for (id, limit) in others {
            if Some(id.as_str()) != main["limitId"].as_str() && id != "codex" {
                windows.extend(windows_of(limit, Some(limit["limitName"].as_str().unwrap_or(id))));
            }
        }
    }
    let saved = result["rateLimitResetCredits"]["availableCount"].as_i64().map(|count| SavedResets {
        count,
        resets: result["rateLimitResetCredits"]["credits"].as_array().into_iter().flatten()
            .filter(|c| c["status"] == "available" && c["resetType"] == "codexRateLimits")
            .filter_map(|c| Some(SavedReset {
                id: c["id"].as_str().filter(|id| !id.is_empty())?.to_owned(),
                expires_at_ms: c["expiresAt"].as_i64().map(epoch_to_ms),
            })).collect(),
    });
    let plan = main["planType"].as_str().filter(|p| *p != "unknown").map(|p| match p {
        "go" => "ChatGPT Go".into(),
        "plus" => "ChatGPT Plus".into(),
        "pro" | "prolite" | "promax" => "ChatGPT Pro".into(),
        "team" | "business" => "ChatGPT Business".into(),
        "enterprise" => "ChatGPT Enterprise".into(),
        other => other.to_owned(),
    });
    (!windows.is_empty() || saved.is_some()).then_some(Reading { plan, windows, saved })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Reset,
    AlreadyUsed,
    NothingToReset,
    NoneLeft,
}

pub fn parse_outcome(result: &Value) -> Result<Outcome> {
    Ok(match result["outcome"].as_str() {
        Some("reset") => Outcome::Reset,
        Some("alreadyRedeemed") => Outcome::AlreadyUsed,
        Some("nothingToReset") => Outcome::NothingToReset,
        Some("noCredit") => Outcome::NoneLeft,
        _ => bail!("Codex gave an unknown answer about the reset"),
    })
}

/// One JSON-RPC conversation, one message per line.
pub struct Session<R, W> {
    reader: R,
    writer: W,
    next_id: i64,
}

impl<R: BufRead, W: Write> Session<R, W> {
    pub fn open(reader: R, writer: W) -> Result<Self> {
        let mut session = Session { reader, writer, next_id: 0 };
        session.call("initialize", json!({"clientInfo": {
            "name": "anton", "title": "Anton", "version": env!("CARGO_PKG_VERSION"),
        }}))?;
        session.send(&json!({"method": "initialized"}))?;
        Ok(session)
    }

    fn send(&mut self, message: &Value) -> Result<()> {
        writeln!(self.writer, "{message}")?;
        Ok(self.writer.flush()?)
    }

    pub fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({"id": id, "method": method, "params": params}))?;
        let mut line = String::new();
        loop {
            line.clear();
            ensure!(self.reader.read_line(&mut line)? > 0, "Codex closed the connection");
            // Notifications and requests from the server share the stream.
            let Ok(mut answer) = serde_json::from_str::<Value>(&line) else { continue };
            if answer["id"].as_i64() != Some(id) || answer.get("method").is_some() {
                continue;
            }
            if let Some(error) = answer.get("error") {
                bail!("Codex: {}", crate::supervisor::one_line(error["message"].as_str().unwrap_or("error"), 160));
            }
            return Ok(answer["result"].take());
        }
    }
}

pub type Call<'a> = &'a mut dyn FnMut(&str, Value) -> Result<Value>;

/// Starts an app server for one account, runs `job` against it and always ends the process.
pub fn with_server<T: Send + 'static>(
    cli: &CliCommand,
    env: &[(String, String)],
    timeout: Duration,
    job: impl FnOnce(Call) -> Result<T> + Send + 'static,
) -> Result<T> {
    let mut command = cli.command();
    command.arg("app-server").envs(env.iter().cloned())
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = command.spawn()?;
    let result = match (child.stdin.take(), child.stdout.take()) {
        (Some(stdin), Some(stdout)) => crate::background::result(move || {
            let mut session = Session::open(BufReader::new(stdout), stdin)?;
            job(&mut |method, params| session.call(method, params))
        }).map_err(anyhow::Error::from)
            .and_then(|answer| answer.recv_timeout(timeout).map_err(|_| anyhow!("Codex did not answer in time"))?),
        _ => Err(anyhow!("Codex could not be reached")),
    };
    crate::supervisor::kill_tree(child.id());
    let _ = child.wait();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    // The example from the official app server documentation, read 2026-12-22.
    const DOCUMENTED: &str = r#"{"rateLimits":{"limitId":"codex","limitName":null,"primary":{"usedPercent":25,"windowDurationMins":15,"resetsAt":1730947200},"secondary":null,"rateLimitReachedType":null},"rateLimitsByLimitId":{"codex":{"limitId":"codex","limitName":null,"primary":{"usedPercent":25,"windowDurationMins":15,"resetsAt":1730947200},"secondary":null},"codex_other":{"limitId":"codex_other","limitName":"codex_other","primary":{"usedPercent":42,"windowDurationMins":10080,"resetsAt":1730950800},"secondary":null}},"rateLimitResetCredits":{"availableCount":2,"credits":[{"id":"RateLimitResetCredit_1","resetType":"codexRateLimits","status":"available","grantedAt":1781654400,"expiresAt":1784246400,"title":"Rate-limit reset","description":"Reset an eligible Codex rate-limit window."}]}}"#;

    #[test]
    fn reads_the_documented_limits_and_saved_resets() {
        let reading = parse_reading(&serde_json::from_str(DOCUMENTED).unwrap()).unwrap();
        assert_eq!(reading.windows.len(), 2);
        assert_eq!(reading.windows[0].label, "5-timmarsgräns");
        assert_eq!(reading.windows[0].remaining_pct, Some(75));
        assert_eq!(reading.windows[0].resets_at_ms, Some(1_730_947_200_000));
        assert_eq!(reading.windows[1].label, "codex_other · Veckogräns");
        let saved = reading.saved.unwrap();
        assert_eq!(saved.next(0).unwrap().expires_at_ms, Some(1_784_246_400_000));
        assert_eq!((saved.left(0), saved.left(1_784_246_400_000)), (2, 1));
    }

    #[test]
    fn missing_resets_stay_unknown_instead_of_zero() {
        let mut v: Value = serde_json::from_str(DOCUMENTED).unwrap();
        v["rateLimitResetCredits"] = Value::Null;
        assert_eq!(parse_reading(&v).unwrap().saved, None);
        assert!(parse_reading(&json!({"rateLimits": {"primary": null}})).is_none());
        assert!(parse_outcome(&json!({"outcome": "somethingNew"})).is_err());
    }

    #[test]
    fn a_conversation_skips_notifications_and_reports_errors() {
        let input = concat!(
            "{\"id\":1,\"result\":{\"userAgent\":\"x\"}}\n",
            "{\"method\":\"account/rateLimits/updated\",\"params\":{}}\n",
            "{\"id\":2,\"method\":\"item/tool/call\",\"params\":{}}\n",
            "not json\n",
            "{\"id\":2,\"result\":{\"outcome\":\"reset\"}}\n",
            "{\"id\":3,\"error\":{\"code\":-1,\"message\":\"authentication required\"}}\n",
        );
        let mut output = Vec::new();
        let mut session = Session::open(input.as_bytes(), &mut output).unwrap();
        let answer = session.call(CONSUME, json!({"idempotencyKey": "k"})).unwrap();
        assert_eq!(parse_outcome(&answer).unwrap(), Outcome::Reset);
        assert!(session.call(READ, json!({})).unwrap_err().to_string().contains("authentication required"));
        assert!(session.call(READ, json!({})).unwrap_err().to_string().contains("closed"));
        let sent: Vec<Value> = String::from_utf8(output).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(sent[0]["method"], "initialize");
        assert_eq!(sent[1], json!({"method": "initialized"}));
        assert_eq!(sent[2]["params"]["idempotencyKey"], "k");
    }
}
