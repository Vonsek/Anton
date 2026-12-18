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
    ("git push --force origin main", "Tvingad push skriver över main. Pusha en ny commit i stället."),
    ("git push -f origin main", "Tvingad push skriver över main. Pusha en ny commit i stället."),
    ("git push --force origin master", "Tvingad push skriver över master. Pusha en ny commit i stället."),
    ("git push -f origin master", "Tvingad push skriver över master. Pusha en ny commit i stället."),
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
        // Compare both with Windows and with Unix separators so `rm -rf /` is still caught.
        let raw = command.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
        let win = norm(command);
        for (frag, why) in DENY_COMMANDS {
            let f = frag.to_lowercase();
            let hit = if f.ends_with('/') || f.ends_with("/*") || f.ends_with('~') {
                // Whole-disk deletes only: `rm -rf /tmp/x` is fine.
                raw.split(&['&', ';', '|'][..]).any(|part| part.trim().ends_with(&f) || part.contains(&format!("{f} ")))
            } else {
                raw.contains(&f) || win.contains(&f.replace('/', "\\"))
            };
            if hit {
                return Verdict::Deny(format!("Anton stoppade kommandot: {why} Gör uppgiften på ett annat sätt, eller skriv till leaden varför det behövs."));
            }
        }
        for s in SECRET_FILES {
            if raw.contains(s) && (raw.contains("cat ") || raw.contains("type ") || raw.contains("get-content") || raw.contains("sqlite3")) {
                return Verdict::Deny("Anton stoppade kommandot: filen innehåller nycklar. Nycklarna finns redan i din miljö när du behöver dem.".into());
            }
        }
    }
    let path = ["file_path", "path", "notebook_path"].iter().find_map(|k| input.get(*k).and_then(|v| v.as_str())).unwrap_or("");
    if !path.is_empty() {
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
        for c in ["cargo test --workspace", "git push origin main", "rm -rf target", "rm -rf /tmp/build", "Remove-Item -Recurse -Force .\\dist", "npm install"] {
            assert_eq!(bash(c), Verdict::Allow, "{c}");
        }
        assert_eq!(judge("Edit", &json!({"file_path": "K:\\Jarvis\\src\\main.rs"})), Verdict::Allow);
    }

    #[test]
    fn destructive_and_secret_things_are_refused() {
        for c in ["rm -rf /", "sudo rm -rf / --no-preserve-root", "format C: /q", "git push --force origin main", "cmdkey /list", "shutdown /r /t 0", "Remove-Item -Recurse -Force C:\\"] {
            assert!(matches!(bash(c), Verdict::Deny(_)), "{c}");
        }
        assert!(matches!(judge("Write", &json!({"file_path": "C:/Windows/System32/x.dll"})), Verdict::Deny(_)));
        assert!(matches!(judge("Read", &json!({"file_path": "C:\\Users\\x\\AppData\\Roaming\\Jarvis\\jarvis.db"})), Verdict::Deny(_)));
    }
}
