//! Provider readiness: is the CLI installed, which version, is the account signed in.

use crate::model::{Account, Provider};
use crate::providers::{self, CliCommand};
use std::time::Duration;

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
    c.args(args);
    // A key in the environment must not make a signed-out account look ready.
    for p in Provider::ALL {
        providers::apply_shared_env(&mut c, p, !env.is_empty(), []);
    }
    for (k, v) in env {
        c.env(k, v);
    }
    let out = crate::launch::run(&mut c, b"", timeout).ok()?;
    let ok = out.ok();
    Some((ok, String::from_utf8_lossy(&[out.out, out.err].concat()).into_owned()))
}

/// Claude answers with JSON, sometimes with a warning before or after it.
fn claude_login(text: &str) -> Option<Login> {
    let json = text.get(text.find('{')?..=text.rfind('}')?)?;
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    Some(if v["loggedIn"].as_bool()? {
        Login::SignedIn(v["email"].as_str().or(v["account"]["email"].as_str()).unwrap_or("inloggad").to_owned())
    } else {
        Login::SignedOut("Inte inloggad".into())
    })
}

/// Interprets `auth status` output. Pure, so it is tested.
pub fn interpret_login(p: Provider, success: bool, text: &str) -> Login {
    if p == Provider::Claude {
        if let Some(login) = claude_login(text) {
            return login;
        }
    }
    let lower = text.to_ascii_lowercase();
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
    let negative = ["not logged in", "not signed in", "logged out", "no credentials", "0 credentials", "\"loggedin\": false", "\"loggedin\":false", "please run", "login required"];
    if negative.iter().any(|n| lower.contains(n)) {
        // Claude answers with JSON, and its first line is only a bracket.
        return Login::SignedOut(if first.starts_with('{') { "Inte inloggad".into() } else { first });
    }
    match p {
        Provider::OpenCode => {
            if lower.contains("credentials") && !lower.contains("0 credentials") {
                return Login::SignedIn(first);
            }
        }
        Provider::Claude | Provider::Codex | Provider::Antigravity => {}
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
    use std::time::Instant;

    #[test]
    fn login_interpretation() {
        assert!(matches!(
            interpret_login(Provider::Claude, true, r#"{"loggedIn": true, "email": "a@b.c"}"#),
            Login::SignedIn(e) if e == "a@b.c"
        ));
        assert!(matches!(interpret_login(Provider::Claude, false, r#"{"loggedIn": false}"#), Login::SignedOut(_)));
        // Claude writes the answer on several lines. The first is only a brace.
        for text in ["{\n  \"loggedIn\": false,\n  \"authMethod\": \"none\"\n}\n", "Warning: old settings\n{\n  \"loggedIn\": false\n}"] {
            assert_eq!(interpret_login(Provider::Claude, false, text), Login::SignedOut("Inte inloggad".into()));
        }
        assert!(matches!(interpret_login(Provider::Codex, true, "Logged in using ChatGPT"), Login::SignedIn(_)));
        assert!(matches!(interpret_login(Provider::Codex, false, "Not logged in"), Login::SignedOut(_)));
        assert!(matches!(interpret_login(Provider::OpenCode, true, "2 credentials"), Login::SignedIn(_)));
        assert!(matches!(interpret_login(Provider::OpenCode, true, "0 credentials"), Login::SignedOut(_)));
    }

    /// The command ends at once, but the program it started keeps the pipes open for 15 seconds.
    #[test]
    fn output_is_returned_while_a_descendant_still_holds_the_pipe() {
        let (shell, args) = if cfg!(windows) {
            ("cmd", ["/C", "echo ready& start /B ping -n 16 127.0.0.1"])
        } else {
            ("sh", ["-c", "echo ready; sleep 15 &"])
        };
        let start = Instant::now();
        let (ok, text) = run_capture(&CliCommand::plain(shell), &args, &[], Duration::from_secs(20)).unwrap();
        assert!(ok && text.contains("ready"), "{text}");
        assert!(start.elapsed() < Duration::from_secs(12), "waited {:?}", start.elapsed());
    }

    #[test]
    fn missing_cli_is_not_ready() {
        let r = check(Provider::Codex, None, None);
        assert!(!r.installed);
        assert!(!r.ready());
    }
}
