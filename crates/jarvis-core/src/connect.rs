//! Anton' links to the world outside the teams: the phone (ntfy push and replies),
//! Discord, SSH hosts, mail, the calendar, screenshots and the shared game lock.
//! Every function is plain and blocking: call it from a worker thread or the MCP server.

use crate::prefs::Prefs;
use crate::store::Store;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

const NTFY: &str = "https://ntfy.sh";

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(Duration::from_secs(20)).build()
}

// ---------- phone (ntfy) ----------

/// A button on a phone notification: tapping it posts `reply` back to Anton.
pub struct PhoneAction {
    pub label: String,
    pub reply: String,
}

static PHONE_CLICK: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// Where a tap on a phone notification leads (the phone app), or empty.
pub fn set_phone_click(url: &str) {
    if let Ok(mut c) = PHONE_CLICK.lock() {
        *c = url.to_string();
    }
}

/// Sends a push to the owner's phone. Buttons answer on `<topic>-svar`.
pub fn phone_push(topic: &str, title: &str, text: &str, actions: &[PhoneAction]) -> Result<()> {
    if topic.trim().is_empty() {
        bail!("Ingen telefon kopplad");
    }
    let acts: Vec<Value> = actions
        .iter()
        .map(|a| json!({"action":"http","label":a.label,"url":format!("{NTFY}/{topic}-svar"),"method":"POST","body":a.reply,"clear":true}))
        .collect();
    let mut body = json!({"topic": topic, "title": title, "message": text, "tags": ["robot"], "actions": acts});
    // Tapping the notification opens the Anton phone app when it is set up.
    let click = PHONE_CLICK.lock().map(|c| c.clone()).unwrap_or_default();
    if !click.is_empty() {
        body["click"] = json!(click);
    }
    agent().post(NTFY).send_json(body).map_err(|e| anyhow!("ntfy: {e}"))?;
    Ok(())
}

mod replies;
pub use replies::{parse_reply, phone_replies, PhonePoll, PhoneReply, PhoneReplyCursor, PhoneRetry, PhoneSince};
#[cfg(test)]
use replies::parse_ntfy;

// ---------- Discord ----------

pub fn discord_post(webhook: &str, text: &str) -> Result<()> {
    if !webhook.starts_with("https://discord.com/api/webhooks/") && !webhook.starts_with("https://discordapp.com/api/webhooks/") {
        bail!("Ingen Discord-webhook inställd (Inställningar › Kopplingar)");
    }
    let content: String = text.chars().take(1900).collect();
    agent().post(webhook).send_json(json!({"content": content, "username": "Anton"})).map_err(|e| anyhow!("Discord: {e}"))?;
    Ok(())
}

// ---------- SSH ----------

/// How long a command on a server may take before the connection is closed.
const SSH_LIMIT: Duration = Duration::from_secs(10 * 60);

/// Runs one command on an allowed host with the system's ssh (keys from ~/.ssh).
pub fn ssh_run(allowed: &str, host: &str, command: &str) -> Result<String> {
    let host = host.trim();
    if !ssh_allowed(allowed, host) {
        bail!("{host} finns inte bland tillåtna SSH-värdar (Inställningar › Kopplingar)");
    }
    let mut c = std::process::Command::new("ssh");
    // The two alive options notice a connection that died without a word.
    c.args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=15", "-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=4", host, command]);
    let out = crate::launch::run(&mut c, b"", SSH_LIMIT).context("ssh saknas")?;
    Ok(ssh_text(&out, SSH_LIMIT))
}

/// Whether the owner has allowed this SSH host. `allowed` is the comma separated setting.
pub fn ssh_allowed(allowed: &str, host: &str) -> bool {
    allowed.split(',').map(str::trim).any(|h| !h.is_empty() && h.eq_ignore_ascii_case(host))
}

fn ssh_text(out: &crate::launch::Output, limit: Duration) -> String {
    let mut text = out.text();
    let err = out.error();
    if !err.is_empty() {
        text.push_str("\n[stderr]\n");
        text.push_str(&err);
    }
    match out.status {
        Some(status) => text.push_str(&format!("\n[exit {}]", status.code().unwrap_or(-1))),
        None => text.push_str(&format!(
            "\n[stopped after {} minutes. The command can still be running on the server. Start long work there in the background and check on it.]",
            limit.as_secs() / 60)),
    }
    text.chars().rev().take(20_000).collect::<Vec<_>>().into_iter().rev().collect()
}

mod calendar;
pub use calendar::{calendar, Event};

// ---------- mail ----------

/// Sends a mail through the owner's SMTP server. The password is the vault key SMTP_PASSWORD.
pub fn send_email(store: &Store, prefs: &Prefs, to: &str, subject: &str, body: &str) -> Result<()> {
    if prefs.smtp_host.trim().is_empty() || prefs.smtp_user.trim().is_empty() {
        bail!("Ingen e-post inställd (Inställningar › Kopplingar)");
    }
    let allowed: Vec<String> = std::iter::once(prefs.smtp_user.clone())
        .chain(prefs.mail_to_owner.split(',').map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty())
        .map(|s| s.to_lowercase())
        .collect();
    if !allowed.contains(&to.trim().to_lowercase()) {
        bail!("Anton skickar bara mejl till adresser du har godkänt i Inställningar › Kopplingar");
    }
    let pass = store.secret_value("SMTP_PASSWORD").ok_or_else(|| anyhow!("Lägg till nyckeln SMTP_PASSWORD under API-nycklar"))?;
    let (host, port) = match prefs.smtp_host.split_once(':') {
        Some((h, p)) => (h.to_string(), p.parse::<u16>().unwrap_or(587)),
        None => (prefs.smtp_host.clone(), 587),
    };
    let mail = json!({"host": host, "port": port, "ssl": true, "user": prefs.smtp_user, "pass": pass,
        "to": to.trim(), "subject": subject, "body": body});
    crate::launch::powershell(MAIL, &mail, Duration::from_secs(120)).map(|_| ())
        .map_err(|e| anyhow!("Mejlet gick inte iväg: {}", crate::supervisor::one_line(&e.to_string(), 160)))
}

const MAIL: &str = "$p = ConvertTo-SecureString $d.pass -AsPlainText -Force; \
    $c = New-Object System.Management.Automation.PSCredential($d.user, $p); \
    Send-MailMessage -SmtpServer $d.host -Port $d.port -UseSsl:$d.ssl -Credential $c -From $d.user -To $d.to \
    -Subject $d.subject -Body $d.body -Encoding UTF8 -WarningAction SilentlyContinue";

// ---------- screen ----------

/// Saves a screenshot of every screen as PNG under `dir` and returns its path.
pub fn screenshot(dir: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let file = dir.join(format!("skarm-{}.png", chrono::Local::now().format("%Y%m%d-%H%M%S")));
    crate::launch::powershell(SCREEN, &json!({"file": file}), Duration::from_secs(60))?;
    Ok(file)
}

const SCREEN: &str = "Add-Type -AssemblyName System.Windows.Forms,System.Drawing; \
    $b = [System.Windows.Forms.SystemInformation]::VirtualScreen; \
    $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height; \
    $g = [System.Drawing.Graphics]::FromImage($bmp); $g.CopyFromScreen($b.Left, $b.Top, 0, 0, $bmp.Size); \
    $bmp.Save($d.file, [System.Drawing.Imaging.ImageFormat]::Png); $g.Dispose(); $bmp.Dispose()";

// ---------- game lock (same file format as the owner's gamelock.py; 10 min stale grace) ----------

pub const GAME_LOCK_STALE_GRACE_MIN: i64 = 10;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ExpiredGameLock {
    pub holder: String,
    pub purpose: String,
    pub started_at: String,
    pub expired_at: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<String>,
}

/// Parses a lock holder string (`jarvis/<team>/<member>` or `anton/<team>/<member>`) into `(team, member)`.
pub fn parse_game_lock_holder(holder: &str) -> Option<(&str, &str)> {
    let rest = holder
        .strip_prefix("jarvis/")
        .or_else(|| holder.strip_prefix("anton/"))?;
    let (team, member) = rest.split_once('/')?;
    if team.trim().is_empty() || member.trim().is_empty() {
        return None;
    }
    Some((team, member))
}

fn lock_load(path: &Path) -> Value {
    std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(json!({"holder": null}))
}

fn lock_save(path: &Path, v: &Value) -> Result<()> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(v)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn slot_stale_at(slot: &Value, now: chrono::DateTime<chrono::Utc>) -> bool {
    let Some(start) = slot["started_at"].as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(&s.replace('Z', "+00:00")).ok()) else { return true };
    let expected_secs = (slot["expected_minutes"].as_f64().unwrap_or(0.0).max(0.0) * 60.0).round() as i64;
    let grace_secs = GAME_LOCK_STALE_GRACE_MIN * 60;
    now > start.with_timezone(&chrono::Utc) + chrono::Duration::seconds(expected_secs + grace_secs)
}

fn slot_stale(slot: &Value) -> bool {
    slot_stale_at(slot, chrono::Utc::now())
}

/// Expires the automated game lock slot if `expected_minutes + GAME_LOCK_STALE_GRACE_MIN` has
/// elapsed or `is_holder_running` reports the holder is no longer running. Writes the cleared
/// lock file atomically and returns details of the expired claim once.
pub fn game_lock_expire_if_stale(
    path: &Path,
    now: chrono::DateTime<chrono::Utc>,
    is_holder_running: impl Fn(&Value) -> bool,
) -> Result<Option<ExpiredGameLock>> {
    let mut d = lock_load(path);
    let Some(auto) = d.get("auto").cloned() else { return Ok(None) };
    let Some(holder) = auto["holder"].as_str().filter(|h| !h.trim().is_empty()) else {
        return Ok(None);
    };
    let reason = if slot_stale_at(&auto, now) {
        "timeout"
    } else if !is_holder_running(&auto) {
        "holder_stopped"
    } else {
        return Ok(None);
    };
    let expired = ExpiredGameLock {
        holder: holder.to_string(),
        purpose: auto["purpose"].as_str().unwrap_or_default().to_string(),
        started_at: auto["started_at"].as_str().unwrap_or_default().to_string(),
        expired_at: now.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        reason: reason.to_string(),
        team_id: auto["team_id"].as_str().filter(|s| !s.trim().is_empty()).map(str::to_string),
        member: auto["member"].as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .or_else(|| parse_game_lock_holder(holder).map(|(_, m)| m.to_string())),
    };
    d["auto"] = json!({"holder": null});
    d["last_expired"] = serde_json::to_value(&expired)?;
    lock_save(path, &d)?;
    Ok(Some(expired))
}

pub fn game_lock_status_at(path: &Path, now: chrono::DateTime<chrono::Utc>) -> String {
    let _ = game_lock_expire_if_stale(path, now, |_| true);
    serde_json::to_string_pretty(&lock_load(path)).unwrap_or_default()
}

pub fn game_lock_status(path: &Path) -> String {
    game_lock_status_at(path, chrono::Utc::now())
}

/// Returns true when any non-stale slot (automated or owner) holds the game lock.
pub fn game_lock_is_active(path: &Path) -> bool {
    let d = lock_load(path);
    for key in ["auto", "owner", "manual"] {
        if let Some(slot) = d.get(key) {
            if slot["holder"].as_str().is_some_and(|h| !h.trim().is_empty()) && !slot_stale(slot) {
                return true;
            }
        }
    }
    if d["holder"].as_str().is_some_and(|h| !h.trim().is_empty()) && !slot_stale(&d) {
        return true;
    }
    false
}

/// Claims the one automated game slot at `now`, expiring any stale/stopped holder first.
pub fn game_lock_claim_at(
    path: &Path,
    holder: &str,
    minutes: f64,
    purpose: &str,
    extra: Option<serde_json::Map<String, Value>>,
    now: chrono::DateTime<chrono::Utc>,
    is_holder_running: impl Fn(&Value) -> bool,
) -> Result<Option<ExpiredGameLock>> {
    let expired = game_lock_expire_if_stale(path, now, is_holder_running)?;
    let mut d = lock_load(path);
    let auto = d.get("auto").cloned().unwrap_or(json!({"holder": null}));
    let other = auto["holder"].as_str().filter(|h| !h.trim().is_empty() && *h != holder);
    if other.is_some() && !slot_stale_at(&auto, now) {
        bail!("Spelplatsen är upptagen: {}", auto);
    }
    d["mode"] = json!("two-slot");
    let mut slot = serde_json::Map::new();
    slot.insert("holder".into(), json!(holder));
    slot.insert("purpose".into(), json!(purpose));
    slot.insert("started_at".into(), json!(now.format("%Y-%m-%dT%H:%M:%SZ").to_string()));
    slot.insert("expected_minutes".into(), json!(minutes));
    if let Some(extra) = extra {
        for (k, v) in extra {
            slot.entry(k).or_insert(v);
        }
    }
    d["auto"] = Value::Object(slot);
    lock_save(path, &d)?;
    if lock_load(path)["auto"]["holder"].as_str() != Some(holder) {
        bail!("Någon annan hann före");
    }
    Ok(expired)
}

/// Claims the one automated game slot. Fails while someone else holds it (and it is not stale).
pub fn game_lock_claim(path: &Path, holder: &str, minutes: f64, purpose: &str) -> Result<()> {
    game_lock_claim_at(path, holder, minutes, purpose, None, chrono::Utc::now(), |_| true).map(|_| ())
}

/// Releases the automated game slot when `requester` is the current holder or `can_release`
/// authorizes the override (for example, the holder's team lead). Returns the released holder.
pub fn game_lock_release_by(
    path: &Path,
    requester: &str,
    can_release: impl Fn(&str, &Value) -> bool,
) -> Result<String> {
    let mut d = lock_load(path);
    let auto = d.get("auto").cloned().unwrap_or(json!({"holder": null}));
    let Some(current) = auto["holder"].as_str().filter(|h| !h.trim().is_empty()) else {
        bail!("Du håller inte spelplatsen");
    };
    if current != requester && !can_release(current, &auto) {
        bail!("Du håller inte spelplatsen");
    }
    let released = current.to_string();
    d["auto"] = json!({"holder": null});
    lock_save(path, &d)?;
    Ok(released)
}

pub fn game_lock_release(path: &Path, holder: &str) -> Result<()> {
    game_lock_release_by(path, holder, |_, _| false).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_replies_keep_distinct_ids_for_same_second_and_text() {
        let rows = parse_ntfy(
            r#"{"event":"message","id":"a","time":10,"message":"again"}
{"event":"message","id":"b","time":10,"message":"again"}
{"event":"message","id":"a","time":10,"message":"again"}"#,
        );
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].1, "again");
        assert_ne!(rows[0], rows[1], "the poll discarded the only way to distinguish two taps");
        assert_eq!(rows[0], rows[2], "the same event needs a stable identity across retries");
    }

    #[test]
    fn phone_replies_reject_old_or_invalid_retry_buttons() {
        for text in [
            "retry:worker", "retry:", "retry:working:123:worker", "retry:error:123:",
            "retry:error:-1:worker", "retry:paused:unknown:worker", "retry::123:worker",
        ] {
            assert!(
                !matches!(parse_reply(text), PhoneReply::Retry(_) | PhoneReply::Say(_)),
                "an invalid button must not run a turn or become an owner message: {text}"
            );
        }
    }

    #[test]
    fn phone_replies_parse() {
        let t = "{\"event\":\"open\"}\n{\"event\":\"message\",\"time\":5,\"message\":\"allow:abc\"}\n{\"event\":\"message\",\"time\":6,\"message\":\"Bygg en ny knapp\"}\n";
        let r = parse_ntfy(t);
        assert_eq!(r.len(), 2);
        assert_eq!(parse_reply(&r[0].1), PhoneReply::Allow("abc".into()));
        assert_eq!(parse_reply(&r[1].1), PhoneReply::Say("Bygg en ny knapp".into()));
    }

    /// A mail server on this computer. It takes one mail and returns what it was given.
    #[cfg(windows)]
    fn mail_server() -> (u16, std::thread::JoinHandle<String>) {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
            let mut answer = stream.try_clone().unwrap();
            let mut say = |line: &str| { let _ = answer.write_all(format!("{line}\r\n").as_bytes()); };
            say("220 test");
            let (mut all, mut data) = (String::new(), false);
            for line in BufReader::new(stream).lines() {
                // The client may hang up without a goodbye once its mail is taken.
                let Ok(line) = line else { break };
                all.push_str(&line);
                all.push('\n');
                let word = line.split(' ').next().unwrap_or("").to_ascii_uppercase();
                match word.as_str() {
                    "." if data => { data = false; say("250 ok") }
                    _ if data => {}
                    "EHLO" => say("250-test\r\n250 AUTH LOGIN"),
                    // The client sends the name with AUTH and the password after this.
                    "AUTH" => say("334 UGFzc3dvcmQ6"),
                    "DATA" => { data = true; say("354 go") }
                    "QUIT" => { say("221 bye"); break }
                    "MAIL" | "RCPT" => say("250 ok"),
                    _ => say("235 ok"),
                }
            }
            all
        });
        (port, seen)
    }

    #[cfg(windows)]
    #[test]
    fn a_mail_with_every_kind_of_quote_arrives_unchanged() {
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD;
        let (port, seen) = mail_server();
        let text = "It’s ‘fine’ ‚here‛ 'now'; $env:PATH `n åäö 🎉";
        let pass = "p’; exit 1; ‘w'ord";
        let mail = json!({"host":"127.0.0.1","port":port,"ssl":false,"user":"me@example.com","pass":pass,
            "to":"you@example.com","subject":text,"body":text});
        crate::launch::powershell(MAIL, &mail, Duration::from_secs(60)).unwrap();
        let seen = seen.join().unwrap();
        assert!(seen.lines().any(|l| l == b64.encode(pass)), "the password changed: {seen}");
        let (head, body) = seen.split_once("\n\n").unwrap();
        let body: String = body.lines().take_while(|l| *l != ".").collect();
        assert_eq!(String::from_utf8(b64.decode(body.trim()).unwrap()).unwrap().trim_end(), text);
        assert!(head.contains("Subject: =?utf-8?B?"), "{head}");
    }

    #[test]
    fn a_server_command_that_never_ends_says_so() {
        let out = crate::launch::Output { status: None, out: b"started\n".to_vec(), err: vec![] };
        let text = ssh_text(&out, SSH_LIMIT);
        assert!(text.starts_with("started") && text.contains("stopped after 10 minutes"), "{text}");
    }

    #[test]
    fn game_lock_has_one_auto_slot() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("GAME_LOCK.json");
        game_lock_claim(&f, "jarvis/tester", 30.0, "test").unwrap();
        assert!(game_lock_claim(&f, "someone-else", 30.0, "x").is_err());
        assert!(game_lock_release(&f, "someone-else").is_err());
        game_lock_release(&f, "jarvis/tester").unwrap();
        game_lock_claim(&f, "someone-else", 30.0, "x").unwrap();
        assert!(game_lock_status(&f).contains("someone-else"));
    }

    #[test]
    fn game_lock_expires_after_expected_minutes_plus_grace() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("GAME_LOCK.json");
        let t0 = chrono::DateTime::parse_from_rfc3339("2026-12-16T22:58:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        game_lock_claim_at(&f, "jarvis/alpha/dev", 1.0, "smoke", None, t0, |_| true).unwrap();

        // Still within 1 min + 10 min grace.
        let within = t0 + chrono::Duration::minutes(1 + GAME_LOCK_STALE_GRACE_MIN);
        assert!(game_lock_claim_at(&f, "jarvis/alpha/qa", 5.0, "next", None, within, |_| true).is_err());

        // Past grace: status clears the lock and a second claimant succeeds.
        let past = within + chrono::Duration::seconds(1);
        let status: Value = serde_json::from_str(&game_lock_status_at(&f, past)).unwrap();
        assert!(status["auto"]["holder"].is_null(), "expired lock must become free: {status}");
        assert_eq!(status["last_expired"]["holder"], "jarvis/alpha/dev");
        assert_eq!(status["last_expired"]["reason"], "timeout");
        game_lock_claim_at(&f, "jarvis/alpha/qa", 5.0, "next", None, past, |_| true).unwrap();
        assert!(game_lock_status_at(&f, past).contains("jarvis/alpha/qa"));
    }

    #[test]
    fn ssh_only_to_allowed_hosts() {
        assert!(ssh_run("vps1, vps2", "evil", "ls").is_err());
        assert!(discord_post("https://example.com", "x").is_err());
    }
}
