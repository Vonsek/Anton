//! API keys, encrypted with Windows DPAPI (bound to the current Windows user).
//! Values are never logged and never shown in full in the UI.

use anyhow::{anyhow, bail, Result};
use base64::Engine;

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

#[cfg(windows)]
mod dpapi {
    use anyhow::{bail, Result};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    fn run(data: &[u8], protect: bool) -> Result<Vec<u8>> {
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        // SAFETY: input points at a live slice; out is filled by the OS and freed below.
        let ok = unsafe {
            if protect {
                CryptProtectData(&input, std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
            } else {
                CryptUnprotectData(&input, std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
            }
        };
        if ok == 0 || out.pbData.is_null() {
            bail!("Windows kunde inte {} datat", if protect { "kryptera" } else { "dekryptera" });
        }
        // SAFETY: the OS returned cbData bytes at pbData.
        let v = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec() };
        unsafe { LocalFree(out.pbData as _) };
        Ok(v)
    }

    pub fn protect(data: &[u8]) -> Result<Vec<u8>> {
        run(data, true)
    }
    pub fn unprotect(data: &[u8]) -> Result<Vec<u8>> {
        run(data, false)
    }
}

#[cfg(not(windows))]
mod dpapi {
    use anyhow::{bail, Result};
    pub fn protect(_: &[u8]) -> Result<Vec<u8>> {
        bail!("DPAPI finns bara på Windows")
    }
    pub fn unprotect(_: &[u8]) -> Result<Vec<u8>> {
        bail!("DPAPI finns bara på Windows")
    }
}

pub use dpapi::{protect, unprotect};

/// Encrypts a secret for storage (base64 of the DPAPI blob).
pub fn seal(value: &str) -> Result<String> {
    Ok(B64.encode(protect(value.as_bytes())?))
}

pub fn open(sealed: &str) -> Result<String> {
    let blob = B64.decode(sealed.trim()).map_err(|_| anyhow!("Trasig nyckel i databasen"))?;
    String::from_utf8(unprotect(&blob)?).map_err(|_| anyhow!("Nyckeln är inte text"))
}

/// Shows only the start and end: `sk-a…9xQ`.
pub fn mask(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    if chars.len() <= 8 {
        return "•".repeat(chars.len().max(4));
    }
    format!("{}…{}", chars[..4].iter().collect::<String>(), chars[chars.len() - 3..].iter().collect::<String>())
}

pub fn validate_env_name(name: &str) -> Result<()> {
    let n = name.trim();
    let ok = !n.is_empty()
        && n.len() <= 100
        && n.chars().next().map(|c| c.is_ascii_alphabetic() || c == '_').unwrap_or(false)
        && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !ok {
        bail!("Namnet ska se ut som en miljövariabel, till exempel DEEPSEEK_API_KEY");
    }
    Ok(())
}

/// Keys that change which account an agent CLI bills. Not sent to agents unless the user says so.
pub fn changes_billing(name: &str) -> bool {
    matches!(name.to_ascii_uppercase().as_str(), "ANTHROPIC_API_KEY" | "OPENAI_API_KEY" | "ANTHROPIC_AUTH_TOKEN" | "CODEX_API_KEY")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks() {
        assert_eq!(mask("sk-abcdefghijk"), "sk-a…ijk");
        assert_eq!(mask("abc"), "••••");
    }

    #[test]
    fn env_names() {
        assert!(validate_env_name("DEEPSEEK_API_KEY").is_ok());
        assert!(validate_env_name("1BAD").is_err());
        assert!(validate_env_name("has space").is_err());
    }

    #[cfg(windows)]
    #[test]
    fn dpapi_round_trip() {
        let sealed = seal("fake-test-key-123").unwrap();
        assert!(!sealed.contains("fake-test-key"));
        assert_eq!(open(&sealed).unwrap(), "fake-test-key-123");
        assert!(open("not base64 !!").is_err());
    }
}
