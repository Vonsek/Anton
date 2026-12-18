//! Move over from Agent Teams AI: teams, API keys and sign-ins.
//!
//! - Sign-ins of the Claude, Codex and OpenCode CLIs live in the CLIs' own folders.
//!   Jarvis's "Standard" account uses those same folders, so they carry over as-is.
//! - API keys from `~/.claude/api-keys.json` are decrypted (Electron safeStorage,
//!   aes-local or base64) and re-sealed with DPAPI in the Jarvis vault.
//! - Teams come from `~/.claude/teams/<name>/{team.meta.json, members.meta.json}`.

use crate::portable::PortableMember;
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use serde_json::Value;
use std::path::{Path, PathBuf};

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

pub fn claude_dir() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".claude"))
}

pub fn agent_teams_app_dir() -> PathBuf {
    dirs::config_dir().unwrap_or_default().join("agent-teams-ai")
}

// ---------------- sign-ins ----------------

#[derive(Debug, Clone, PartialEq)]
pub struct FoundLogin {
    pub provider: crate::model::Provider,
    pub place: String,
    pub found: bool,
}

/// Which CLI sign-ins exist on this machine (no secrets are read).
pub fn detect_logins() -> Vec<FoundLogin> {
    use crate::model::Provider;
    let home = dirs::home_dir().unwrap_or_default();
    let codex_home = std::env::var_os("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".codex"));
    let oc = dirs::data_dir()
        .map(|d| d.join("opencode").join("auth.json"))
        .filter(|p| p.exists())
        .unwrap_or_else(|| home.join(".local").join("share").join("opencode").join("auth.json"));
    let claude = claude_dir();
    vec![
        FoundLogin {
            provider: Provider::Claude,
            found: claude.join(".credentials.json").exists() || home.join(".claude.json").exists(),
            place: claude.display().to_string(),
        },
        FoundLogin {
            provider: Provider::Codex,
            found: codex_home.join("auth.json").exists(),
            place: codex_home.display().to_string(),
        },
        FoundLogin { provider: Provider::OpenCode, found: oc.exists(), place: oc.display().to_string() },
    ]
}

// ---------------- API keys ----------------

#[derive(Debug, Clone, PartialEq)]
pub struct ImportedKey {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Default)]
pub struct KeyImport {
    pub keys: Vec<ImportedKey>,
    pub failed: Vec<String>,
}

/// Reads Chromium/Electron's `Local State` and returns the AES key behind safeStorage.
pub fn safe_storage_key(local_state: &Path) -> Result<Vec<u8>> {
    let text = std::fs::read_to_string(local_state).context("Hittar inte Agent Teams AI:s Local State")?;
    let v: Value = serde_json::from_str(&text)?;
    let enc = v["os_crypt"]["encrypted_key"].as_str().ok_or_else(|| anyhow!("Ingen krypteringsnyckel i Local State"))?;
    let raw = B64.decode(enc)?;
    let blob = raw.strip_prefix(b"DPAPI").ok_or_else(|| anyhow!("Okänt nyckelformat"))?;
    crate::secrets::unprotect(blob)
}

/// Decrypts an Electron safeStorage value (`v10` + 12-byte nonce + AES-GCM ciphertext).
pub fn decrypt_safe_storage(key: &[u8], data: &[u8]) -> Result<String> {
    let body = data.strip_prefix(b"v10").or_else(|| data.strip_prefix(b"v11")).ok_or_else(|| anyhow!("Okänt format"))?;
    if body.len() < 12 + 16 {
        bail!("För kort värde");
    }
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| anyhow!("Fel nyckellängd"))?;
    let (nonce, ct) = body.split_at(12);
    let plain = cipher.decrypt(Nonce::from_slice(nonce), ct).map_err(|_| anyhow!("Fel nyckel"))?;
    Ok(String::from_utf8(plain)?)
}

/// Key used by Agent Teams AI's "aes-local" fallback.
pub fn aes_local_key(hostname: &str, username: &str, machine_id: &str) -> [u8; 32] {
    let material = format!("{hostname}:{username}:{machine_id}");
    let mut key = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<sha2::Sha512>(material.as_bytes(), b"claude-apikey-storage-v1", 100_000, &mut key);
    key
}

pub fn decrypt_aes_local(key: &[u8; 32], stored: &str) -> Result<String> {
    let parts: Vec<&str> = stored.split(':').collect();
    if parts.len() != 3 {
        bail!("Okänt aes-local-format");
    }
    let iv = B64.decode(parts[0])?;
    let tag = B64.decode(parts[1])?;
    let mut data = B64.decode(parts[2])?;
    if iv.len() != 12 || tag.len() != 16 {
        bail!("Okänt aes-local-format");
    }
    data.extend_from_slice(&tag);
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| anyhow!("Fel nyckellängd"))?;
    let plain = cipher.decrypt(Nonce::from_slice(&iv), data.as_ref()).map_err(|_| anyhow!("Fel nyckel"))?;
    Ok(String::from_utf8(plain)?)
}

/// Node's `os.cpus()[0].model` on Windows (used by the aes-local key).
fn windows_cpu_model() -> Option<String> {
    #[cfg(windows)]
    {
        let mut c = std::process::Command::new("reg");
        c.args(["query", r"HKLM\HARDWARE\DESCRIPTION\System\CentralProcessor\0", "/v", "ProcessorNameString"]);
        crate::providers::hide_window(&mut c);
        let out = c.output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let line = text.lines().find(|l| l.contains("ProcessorNameString"))?;
        return line.split("REG_SZ").nth(1).map(|s| s.trim().to_string());
    }
    #[allow(unreachable_code)]
    None
}

/// Context for decrypting; injectable so tests use fake values.
pub struct KeySources {
    pub safe_storage_key: Option<Vec<u8>>,
    pub aes_local_key: Option<[u8; 32]>,
}

impl KeySources {
    pub fn from_machine() -> KeySources {
        let ss = safe_storage_key(&agent_teams_app_dir().join("Local State")).ok();
        let host = std::env::var("COMPUTERNAME").unwrap_or_default();
        let user = std::env::var("USERNAME").unwrap_or_default();
        let aes = windows_cpu_model().map(|cpu| {
            let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
            aes_local_key(&host, &user, &format!("win32-{arch}-{cpu}"))
        });
        KeySources { safe_storage_key: ss, aes_local_key: aes }
    }
}

/// Reads `api-keys.json` from Agent Teams AI.
pub fn read_agent_teams_keys(file: &Path, src: &KeySources) -> Result<KeyImport> {
    let text = std::fs::read_to_string(file).with_context(|| format!("Hittar ingen nyckelfil i {}", file.display()))?;
    let v: Value = serde_json::from_str(&text).context("Nyckelfilen är inte giltig JSON")?;
    let list = v.as_array().cloned().or_else(|| v["keys"].as_array().cloned()).unwrap_or_default();
    let mut out = KeyImport::default();
    for k in list {
        let name = k["envVarName"].as_str().unwrap_or("").to_string();
        let enc = k["encryptedValue"].as_str().unwrap_or("");
        let method = k["encryptionMethod"].as_str().map(str::to_string).unwrap_or_else(|| {
            if k["encrypted"].as_bool().unwrap_or(false) { "safeStorage".into() } else { "base64".into() }
        });
        if crate::secrets::validate_env_name(&name).is_err() || enc.is_empty() {
            continue;
        }
        let value: Result<String> = match method.as_str() {
            "base64" => B64.decode(enc).map_err(Into::into).and_then(|b| String::from_utf8(b).map_err(Into::into)),
            "safeStorage" => match &src.safe_storage_key {
                Some(key) => B64.decode(enc).map_err(Into::into).and_then(|b| decrypt_safe_storage(key, &b)),
                None => Err(anyhow!("Agent Teams AI:s krypteringsnyckel saknas")),
            },
            "aes-local" => match &src.aes_local_key {
                Some(key) => decrypt_aes_local(key, enc),
                None => Err(anyhow!("Kan inte räkna fram aes-local-nyckeln")),
            },
            other => Err(anyhow!("Okänd kryptering {other}")),
        };
        match value {
            Ok(v) if !v.is_empty() => out.keys.push(ImportedKey { name, value: v }),
            Ok(_) => out.failed.push(format!("{name}: tomt värde")),
            Err(e) => out.failed.push(format!("{name}: {e}")),
        }
    }
    Ok(out)
}

// ---------------- teams ----------------

#[derive(Debug, Clone, PartialEq)]
pub struct FoundTeam {
    pub name: String,
    pub project_path: String,
    pub lead: PortableMember,
    pub members: Vec<PortableMember>,
}

/// Lists teams created in Agent Teams AI (`~/.claude/teams`).
pub fn find_agent_teams_teams(claude: &Path) -> Vec<FoundTeam> {
    let mut out = vec![];
    let Ok(rd) = std::fs::read_dir(claude.join("teams")) else { return out };
    for e in rd.filter_map(|e| e.ok()) {
        let dir = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        // Skip internal and per-project execution copies.
        if name.starts_with('.') || name.starts_with("ptc-") || !dir.is_dir() {
            continue;
        }
        let meta: Value = std::fs::read_to_string(dir.join("team.meta.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        let members_v: Value = std::fs::read_to_string(dir.join("members.meta.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        if meta.is_null() && members_v.is_null() {
            continue;
        }
        let members: Vec<PortableMember> = members_v["members"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| !m["removedAt"].is_number() && !m["removed"].as_bool().unwrap_or(false))
            .filter_map(|m| serde_json::from_value::<PortableMember>(m.clone()).ok())
            .filter(|m| crate::portable::validate_member_name(&m.name).is_ok() && !m.is_lead())
            .collect();
        let lead = PortableMember {
            name: "lead".into(),
            role: "lead".into(),
            workflow: String::new(),
            model: meta["model"].as_str().map(str::to_string),
            effort: meta["effort"].as_str().map(str::to_string),
            provider_id: meta["providerId"].as_str().map(str::to_string),
            account: None,
            worktree: false,
        };
        out.push(FoundTeam {
            name,
            project_path: meta["cwd"].as_str().unwrap_or("").to_string(),
            lead,
            members,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decrypts_electron_safe_storage_format() {
        let key = [7u8; 32];
        let cipher = Aes256Gcm::new_from_slice(&key).unwrap();
        let nonce = [3u8; 12];
        let ct = cipher.encrypt(Nonce::from_slice(&nonce), b"fake-key-value".as_ref()).unwrap();
        let mut blob = b"v10".to_vec();
        blob.extend_from_slice(&nonce);
        blob.extend_from_slice(&ct);
        assert_eq!(decrypt_safe_storage(&key, &blob).unwrap(), "fake-key-value");
        assert!(decrypt_safe_storage(&[8u8; 32], &blob).is_err());
    }

    #[test]
    fn decrypts_aes_local_format() {
        let key = aes_local_key("HOST", "user", "win32-x64-Fake CPU");
        let cipher = Aes256Gcm::new_from_slice(&key).unwrap();
        let iv = [4u8; 12];
        let mut ct = cipher.encrypt(Nonce::from_slice(&iv), b"fake-deepseek".as_ref()).unwrap();
        let tag = ct.split_off(ct.len() - 16);
        let stored = format!("{}:{}:{}", B64.encode(iv), B64.encode(tag), B64.encode(ct));
        assert_eq!(decrypt_aes_local(&key, &stored).unwrap(), "fake-deepseek");
    }

    #[test]
    fn reads_key_file_with_mixed_methods() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("api-keys.json");
        let key = [9u8; 32];
        let cipher = Aes256Gcm::new_from_slice(&key).unwrap();
        let nonce = [1u8; 12];
        let ct = cipher.encrypt(Nonce::from_slice(&nonce), b"fake-or-key".as_ref()).unwrap();
        let mut blob = b"v10".to_vec();
        blob.extend_from_slice(&nonce);
        blob.extend_from_slice(&ct);
        let json = serde_json::json!([
            {"envVarName":"DEEPSEEK_API_KEY","encryptedValue":B64.encode("fake-ds"),"encryptionMethod":"base64","scope":"user"},
            {"envVarName":"OPENROUTER_API_KEY","encryptedValue":B64.encode(&blob),"encryptionMethod":"safeStorage","scope":"user"},
            {"envVarName":"BROKEN_KEY","encryptedValue":"xx","encryptionMethod":"aes-local","scope":"user"},
            {"envVarName":"bad name","encryptedValue":"eA==","scope":"user"}
        ]);
        std::fs::write(&file, json.to_string()).unwrap();
        let r = read_agent_teams_keys(&file, &KeySources { safe_storage_key: Some(key.to_vec()), aes_local_key: None }).unwrap();
        assert_eq!(r.keys.len(), 2);
        assert_eq!(r.keys[0].value, "fake-ds");
        assert_eq!(r.keys[1].value, "fake-or-key");
        assert_eq!(r.failed.len(), 1);
        assert!(read_agent_teams_keys(&dir.path().join("none.json"), &KeySources { safe_storage_key: None, aes_local_key: None }).is_err());
    }

    #[test]
    fn finds_agent_teams_teams() {
        let dir = tempfile::tempdir().unwrap();
        let t = dir.path().join("teams").join("mysquad");
        std::fs::create_dir_all(&t).unwrap();
        std::fs::create_dir_all(dir.path().join("teams").join("ptc-123")).unwrap();
        std::fs::write(t.join("team.meta.json"), r#"{"cwd":"K:\\Proj","providerId":"anthropic","model":"claude-opus-5-5"}"#).unwrap();
        std::fs::write(
            t.join("members.meta.json"),
            r#"{"version":1,"members":[{"name":"developer","role":"member","workflow":"w","providerId":"codex","model":"gpt-6.3-astra","effort":"medium","color":"blue"},{"name":"gone","removedAt":5}]}"#,
        )
        .unwrap();
        let found = find_agent_teams_teams(dir.path());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].project_path, "K:\\Proj");
        assert_eq!(found[0].members.len(), 1);
        assert_eq!(found[0].lead.model.as_deref(), Some("claude-opus-5-5"));
    }

    #[cfg(windows)]
    #[test]
    fn local_state_key_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let aes = [5u8; 32];
        let mut blob = b"DPAPI".to_vec();
        blob.extend(crate::secrets::protect(&aes).unwrap());
        let ls = dir.path().join("Local State");
        std::fs::write(&ls, serde_json::json!({"os_crypt":{"encrypted_key":B64.encode(blob)}}).to_string()).unwrap();
        assert_eq!(safe_storage_key(&ls).unwrap(), aes.to_vec());
    }
}
