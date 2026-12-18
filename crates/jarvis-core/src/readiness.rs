//! Provider readiness: is the CLI installed, which version, is the account signed in.

use crate::model::{Account, Provider};
use crate::providers::{self, CliCommand};
use std::io::Read;
use std::process::Stdio;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq)]
pub enum Login {
    SignedIn(String),
    SignedOut(String),
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Readiness {
    pub provider: Provider,
    pub account: Option<String>,
    pub installed: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    pub login: Login,
}

impl Readiness {
    pub fn ready(&self) -> bool {
        self.installed && matches!(self.login, Login::SignedIn(_) | Login::Unknown(_))
    }
}

pub fn install_hint(p: Provider) -> &'static str {
    match p {
        Provider::Claude => "Installera: irm https://claude.ai/install.ps1 | iex",
        Provider::Codex => "Installera: npm install -g @openai/codex",
        Provider::OpenCode => "Installera: npm install -g opencode-ai",
        Provider::Antigravity => "Installera Google Antigravity och kör agy install, logga sedan in genom att starta agy en gång",
    }
}

/// Runs a command, gives up after `timeout`. Returns (success, stdout+stderr).
pub fn run_capture(cli: &CliCommand, args: &[&str], env: &[(String, String)], timeout: Duration) -> Option<(bool, String)> {
    let mut c = cli.command();
    c.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for (k, v) in env {
        c.env(k, v);
    }
    let mut child = c.spawn().ok()?;
    let mut out = child.stdout.take()?;
    let mut err = child.stderr.take()?;
    let t_out = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        s
    });
    let t_err = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if start.elapsed() > timeout => {
                crate::supervisor::kill_tree(child.id());
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => break None,
        }
    };
    let text = format!("{}{}", t_out.join().unwrap_or_default(), t_err.join().unwrap_or_default());
    Some((status.map(|s| s.success()).unwrap_or(false), text))
}

/// Interprets `auth status` output. Pure, so it is tested.
pub fn interpret_login(p: Provider, success: bool, text: &str) -> Login {
    let lower = text.to_ascii_lowercase();
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
    let negative = ["not logged in", "not signed in", "logged out", "no credentials", "0 credentials", "\"loggedin\": false", "\"loggedin\":false", "please run", "login required"];
    if negative.iter().any(|n| lower.contains(n)) {
        return Login::SignedOut(first);
    }
    match p {
        Provider::Claude => {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(text.trim()) {
                if v["loggedIn"].as_bool() == Some(true) {
                    let who = v["email"].as_str().or(v["account"]["email"].as_str()).unwrap_or("inloggad");
                    return Login::SignedIn(who.to_string());
                }
                if v["loggedIn"].as_bool() == Some(false) {
                    return Login::SignedOut("Inte inloggad".into());
                }
            }
        }
        Provider::OpenCode => {
            if lower.contains("credentials") && !lower.contains("0 credentials") {
                return Login::SignedIn(first);
            }
        }
        Provider::Codex | Provider::Antigravity => {}
    }
    if success {
        Login::SignedIn(first)
    } else if text.trim().is_empty() {
        Login::Unknown("Kunde inte läsa inloggningen".into())
    } else {
        Login::SignedOut(first)
    }
}

pub fn check(p: Provider, account: Option<&Account>, cli: Option<CliCommand>) -> Readiness {
    let Some(cli) = cli else {
        return Readiness {
            provider: p,
            account: account.map(|a| a.name.clone()),
            installed: false,
            path: None,
            version: None,
            login: Login::Unknown(install_hint(p).into()),
        };
    };
    let env: Vec<(String, String)> = account
        .map(|a| vec![(providers::account_env_var(p).to_string(), a.config_dir.clone())])
        .unwrap_or_default();
    let version = run_capture(&cli, &["--version"], &env, Duration::from_secs(20))
        .map(|(_, t)| t.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string())
        .filter(|s| !s.is_empty());
    let login = match run_capture(&cli, &providers::auth_status_args(p), &env, Duration::from_secs(20)) {
        Some((ok, text)) => interpret_login(p, ok, &text),
        None => Login::Unknown("Svarade inte i tid".into()),
    };
    Readiness {
        provider: p,
        account: account.map(|a| a.name.clone()),
        installed: true,
        path: Some(cli.program.to_string_lossy().to_string()),
        version,
        login,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_interpretation() {
        assert!(matches!(
            interpret_login(Provider::Claude, true, r#"{"loggedIn": true, "email": "a@b.c"}"#),
            Login::SignedIn(e) if e == "a@b.c"
        ));
        assert!(matches!(interpret_login(Provider::Claude, false, r#"{"loggedIn": false}"#), Login::SignedOut(_)));
        assert!(matches!(interpret_login(Provider::Codex, true, "Logged in using ChatGPT"), Login::SignedIn(_)));
        assert!(matches!(interpret_login(Provider::Codex, false, "Not logged in"), Login::SignedOut(_)));
        assert!(matches!(interpret_login(Provider::OpenCode, true, "2 credentials"), Login::SignedIn(_)));
        assert!(matches!(interpret_login(Provider::OpenCode, true, "0 credentials"), Login::SignedOut(_)));
    }

    #[test]
    fn missing_cli_is_not_ready() {
        let r = check(Provider::Codex, None, None);
        assert!(!r.installed);
        assert!(!r.ready());
    }
}
