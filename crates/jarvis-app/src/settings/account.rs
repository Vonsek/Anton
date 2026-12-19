//! Prepare the login folder before registering an account or opening a provider.
use crate::language::Words;
use anyhow::{Context, Result};
use jarvis_core::model::{new_id, now_ms, Account, Provider};
use jarvis_core::store::Store;
use std::path::Path;

pub(super) fn save(
    store: &Store,
    data_dir: &Path,
    name: &str,
    provider: Provider,
    words: Words,
) -> Result<Account> {
    let name = name.trim();
    anyhow::ensure!(!name.is_empty(), words.text("Enter an account name first."));
    let id = new_id();
    let dir = data_dir.join("accounts").join(&id);
    std::fs::create_dir_all(&dir).context(words.text("Could not create the account folder."))?;
    let account = Account {
        id,
        name: name.to_owned(),
        provider,
        config_dir: dir.display().to_string(),
        created_at: now_ms(),
    };
    store.add_account(&account).context(words.text("Could not save the account."))?;
    Ok(account)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_account_folder_reports_the_cause_and_allows_retry() -> Result<()> {
        let store = Store::open_in_memory()?;
        let root = tempfile::tempdir()?;
        let occupied = root.path().join("accounts");
        std::fs::write(&occupied, "existing file")?;
        let words = Words::new("sv");
        let error = save(&store, root.path(), "Work", Provider::Codex, words).unwrap_err();
        assert_eq!(error.to_string(), "Kunde inte skapa kontots mapp.");
        assert!(error.downcast_ref::<std::io::Error>().is_some());
        assert_eq!(std::fs::read_to_string(&occupied)?, "existing file");
        assert!(store.accounts()?.is_empty());

        let retry = root.path().join("retry");
        let account = save(&store, &retry, " Work ", Provider::Codex, words)?;
        assert_eq!(account.name, "Work");
        assert_eq!(account.provider, Provider::Codex);
        assert!(Path::new(&account.config_dir).is_dir());
        assert_eq!(store.accounts()?, vec![account]);
        Ok(())
    }

    #[test]
    fn blank_account_name_creates_no_files_or_rows() -> Result<()> {
        let store = Store::open_in_memory()?;
        let root = tempfile::tempdir()?;
        let error = save(&store, root.path(), "  ", Provider::Claude, Words::new("en")).unwrap_err();
        assert_eq!(error.to_string(), "Enter an account name first.");
        assert!(!root.path().join("accounts").exists());
        assert!(store.accounts()?.is_empty());
        Ok(())
    }
}
