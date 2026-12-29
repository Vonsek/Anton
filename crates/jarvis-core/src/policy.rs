//! Anton decides tool calls itself in the "Anton bestämmer" mode: normal work is allowed
//! without asking, a short list of things that cannot be undone or that leak secrets is
//! refused with a reason the agent can act on. The owner is never asked.

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    Deny(String),
}

/// Commands that are refused, as lower-case fragments, with the reason given to the agent.
const DENY_COMMANDS: &[(&str, &str)] = &[
    ("rm -rf /", "Raderar hela disken."),
    ("rm -rf ~", "Raderar hela hemmappen."),
    ("rm -rf /*", "Raderar hela disken."),
    ("format c:", "Formaterar en disk."),
    ("format k:", "Formaterar en disk."),
    ("format-volume", "Formaterar en disk."),
    ("clear-disk", "Tömmer en hel disk."),
    ("diskpart", "Ändrar diskpartitioner."),
    ("bcdedit", "Ändrar hur Windows startar."),
    ("cipher /w", "Skriver över ledigt diskutrymme."),
    ("reg delete hklm", "Raderar systemregistret."),
    ("remove-item -recurse -force c:\\", "Raderar en hel disk."),
    ("remove-item c:\\ -recurse", "Raderar en hel disk."),
    ("rd /s /q c:\\", "Raderar en hel disk."),
    ("del /s /q c:\\", "Raderar en hel disk."),
    ("shutdown ", "Stänger av eller startar om datorn."),
    ("stop-computer", "Stänger av datorn."),
    ("restart-computer", "Startar om datorn."),
    ("cmdkey /list", "Läser sparade inloggningar."),
    ("get-storedcredential", "Läser sparade inloggningar."),
    ("vaultcmd", "Läser sparade inloggningar."),
    ("mimikatz", "Läser lösenord."),
];

/// Folders no agent writes to.
const PROTECTED_DIRS: &[&str] = &["c:\\windows", "c:\\program files", "c:\\program files (x86)", "c:\\programdata\\microsoft"];

/// Files that hold Anton's own secrets.
const SECRET_FILES: &[&str] = &["jarvis.db", "secrets.bin", "credentials.json"];

fn norm(s: &str) -> String {
    s.to_lowercase().replace('/', "\\").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Decides one tool call. `tool` is the CLI's tool name, `input` its JSON arguments.
pub fn judge(tool: &str, input: &Value) -> Verdict {
    let command = input.get("command").and_then(|v| v.as_str()).unwrap_or("");
    if !command.is_empty() {
        let raw = command.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
        // Only what the command starts counts, not text in a commit message or a search.
        for cmd in crate::gate::command::readings(command).into_iter().flatten() {
            let line = cmd.line() + " ";
            // Compare both with Windows and with Unix separators so `rm -rf /` is still caught.
            let win = line.replace('/', "\\");
            let mut why = DENY_COMMANDS.iter().find(|(frag, _)| {
                if frag.ends_with('/') || frag.ends_with("/*") || frag.ends_with('~') {
                    // Whole-disk deletes only: `rm -rf /tmp/x` is fine.
                    line.starts_with(&format!("{frag} "))
                } else {
                    line.starts_with(frag) || win.starts_with(&frag.replace('/', "\\"))
                }
            }).map(|(_, why)| *why);
            if crate::gate::command::recursive_delete(&cmd).is_some_and(|t| t.iter().any(|t| matches!(*t, "/" | "/*" | "~" | "~/" | "~/*"))) {
                why = Some("Raderar hela disken eller hemmappen.");
            }
            if crate::gate::command::overwrites_main(&cmd) {
                why = Some("Tvingad push skriver över huvudgrenen. Pusha en ny commit i stället.");
            }
            if let Some(why) = why {
                return Verdict::Deny(format!("Anton stoppade kommandot: {why} Gör uppgiften på ett annat sätt, eller skriv till leaden varför det behövs."));
            }
        }
        for s in SECRET_FILES {
            if raw.contains(s) && (raw.contains("cat ") || raw.contains("type ") || raw.contains("get-content") || raw.contains("sqlite3")) {
                return Verdict::Deny("Anton stoppade kommandot: filen innehåller nycklar. Nycklarna finns redan i din miljö när du behöver dem.".into());
            }
        }
    }
    let one = ["file_path", "path", "notebook_path"].iter().find_map(|k| input.get(*k).and_then(|v| v.as_str()));
    let many = input.get("files").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
    for path in one.into_iter().chain(many).filter(|path| !path.is_empty()) {
        let p = norm(path);
        let writes = matches!(tool, "Write" | "Edit" | "MultiEdit" | "NotebookEdit" | "write" | "edit" | "patch");
        if writes && PROTECTED_DIRS.iter().any(|d| p.starts_with(d)) {
            return Verdict::Deny("Anton stoppade ändringen: det är en systemmapp i Windows.".into());
        }
        if SECRET_FILES.iter().any(|s| p.ends_with(s)) {
            return Verdict::Deny("Anton stoppade det: filen innehåller nycklar.".into());
        }
    }
    Verdict::Allow
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn bash(c: &str) -> Verdict {
        judge("Bash", &json!({ "command": c }))
    }

    #[test]
    fn normal_work_is_allowed() {
        for c in ["cargo test --workspace", "git push origin main", "rm -rf target", "rm -rf /tmp/build", "Remove-Item -Recurse -Force .\\dist", "npm install",
            "git commit -m \"Handle shutdown /r and rm -rf / safely\"", "rg 'shutdown ' src", "git push origin feature --force"] {
            assert_eq!(bash(c), Verdict::Allow, "{c}");
        }
        assert_eq!(judge("Edit", &json!({"file_path": "R:\\Jarvis\\src\\main.rs"})), Verdict::Allow);
    }

    #[test]
    fn destructive_and_secret_things_are_refused() {
        for c in ["rm -rf /", "sudo rm -rf / --no-preserve-root", "format C: /q", "git push --force origin main", "cmdkey /list",
            "git push origin main --force", "git push origin +HEAD:main", "git push origin -f master", "git push origin --delete main",
            "cargo test && shutdown /r /t 0", "bash -c 'shutdown /r'", "powershell -Command \"Stop-Computer\"", "rm -fr ~", "$x = Get-StoredCredential", "shutdown /r /t 0", "Remove-Item -Recurse -Force C:\\"] {
            assert!(matches!(bash(c), Verdict::Deny(_)), "{c}");
        }
        assert!(matches!(judge("Write", &json!({"file_path": "C:/Windows/System32/x.dll"})), Verdict::Deny(_)));
        assert!(matches!(judge("Read", &json!({"file_path": "C:\\Users\\x\\AppData\\Roaming\\Jarvis\\jarvis.db"})), Verdict::Deny(_)));
    }
}
