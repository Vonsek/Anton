//! The owner's choices about accounts: which ones Anton leaves alone, and which to use first.
//! `usable` is the one place to ask when an account is chosen for a turn.

use crate::model::Provider;
use crate::quota::key;
use crate::store::Store;
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

const META: &str = "account_choice";
pub(crate) const UNREADABLE: &str = "Dina val för tjänster och konton går inte att läsa. Ingenting ändrades.";

/// Accounts are named like quota readings: `provider:account id`, or `provider:default`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AccountChoice {
    pub paused: BTreeSet<String>,
    pub order: Vec<String>,
}

impl AccountChoice {
    /// For display. Ask `read` before work starts.
    pub fn load(s: &Store) -> Self {
        Self::read(s).unwrap_or_default()
    }

    /// Fails when the saved choices cannot be read, so a pause is never forgotten.
    pub fn read(s: &Store) -> Result<Self> {
        parse(s.read_meta(META)?)
    }

    pub fn is_paused(&self, provider: Provider, account: Option<&str>) -> bool {
        self.paused.contains(&key(provider, account))
    }

    /// The owner's order first. New accounts come last, in the order given.
    pub fn sort<T>(&self, provider: Provider, accounts: &mut [T], id: impl Fn(&T) -> Option<&str>) {
        accounts.sort_by_key(|a| {
            let name = key(provider, id(a));
            self.order.iter().position(|k| *k == name).unwrap_or(usize::MAX)
        });
    }
}

fn parse(raw: Option<String>) -> Result<AccountChoice> {
    raw.map(|raw| serde_json::from_str(&raw)).transpose().map(Option::unwrap_or_default)
        .map_err(|e| { eprintln!("Saved choices: {e}"); anyhow!(UNREADABLE) })
}

fn change(s: &Store, edit: impl FnOnce(&mut AccountChoice)) -> Result<()> {
    s.with_meta(META, |raw| match parse(raw) {
        Ok(mut choice) => {
            edit(&mut choice);
            (serde_json::to_string(&choice).ok(), Ok(()))
        }
        Err(e) => (None, Err(e)),
    })?
}

/// Removes pauses and an order that cannot be read. Readable ones stay.
pub(crate) fn reset_damaged(s: &Store) -> Result<()> {
    s.with_meta(META, |raw| (parse(raw).is_err().then(|| serde_json::json!(AccountChoice::default()).to_string()), ()))
}

pub fn set_paused(s: &Store, provider: Provider, account: Option<&str>, paused: bool) -> Result<()> {
    change(s, |c| {
        if paused {
            c.paused.insert(key(provider, account));
        } else {
            c.paused.remove(&key(provider, account));
        }
    })
}

/// Every account of the provider, `None` being the usual sign-in, in the owner's order.
pub fn all(s: &Store, provider: Provider) -> Result<Vec<Option<String>>> {
    let mut list = vec![None];
    list.extend(s.accounts()?.into_iter().filter(|a| a.provider == provider).map(|a| Some(a.id)));
    AccountChoice::read(s)?.sort(provider, &mut list, |id| id.as_deref());
    Ok(list)
}

/// The accounts Anton may use, best first. Paused accounts are left out.
pub fn usable(s: &Store, provider: Provider) -> Result<Vec<Option<String>>> {
    let choice = AccountChoice::read(s)?;
    Ok(all(s, provider)?.into_iter().filter(|id| !choice.is_paused(provider, id.as_deref())).collect())
}

/// Moves an account one step: earlier when `earlier`, otherwise later.
pub fn shift(s: &Store, provider: Provider, account: Option<&str>, earlier: bool) -> Result<()> {
    let mut keys: Vec<String> = all(s, provider)?.iter().map(|id| key(provider, id.as_deref())).collect();
    let Some(at) = keys.iter().position(|k| *k == key(provider, account)) else { return Ok(()) };
    let to = if earlier { at.checked_sub(1) } else { Some(at + 1).filter(|n| *n < keys.len()) };
    let Some(to) = to else { return Ok(()) };
    keys.swap(at, to);
    change(s, |c| {
        c.order.retain(|k| !keys.contains(k));
        c.order.extend(keys);
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Account;

    fn store() -> Store {
        let s = Store::open_in_memory().unwrap();
        for (id, provider) in [("a", Provider::Claude), ("b", Provider::Claude), ("c", Provider::Codex)] {
            s.add_account(&Account { id: id.into(), name: id.into(), provider, config_dir: String::new(), created_at: 1 }).unwrap();
        }
        s
    }

    #[test]
    fn the_owner_decides_the_order_and_new_accounts_come_last() {
        let s = store();
        assert_eq!(usable(&s, Provider::Claude).unwrap(), [None, Some("a".into()), Some("b".into())]);
        shift(&s, Provider::Claude, Some("b"), true).unwrap();
        shift(&s, Provider::Claude, Some("b"), true).unwrap();
        shift(&s, Provider::Claude, Some("b"), true).unwrap();
        shift(&s, Provider::Claude, None, false).unwrap();
        assert_eq!(usable(&s, Provider::Claude).unwrap(), [Some("b".into()), Some("a".into()), None]);
        s.add_account(&Account { id: "0".into(), name: "0".into(), provider: Provider::Claude, config_dir: String::new(), created_at: 2 }).unwrap();
        assert_eq!(usable(&s, Provider::Claude).unwrap().last(), Some(&Some("0".into())));
        assert_eq!(usable(&s, Provider::Codex).unwrap(), [None, Some("c".into())]);
    }

    #[test]
    fn a_paused_account_is_left_out_until_it_is_resumed() {
        let s = store();
        set_paused(&s, Provider::Claude, None, true).unwrap();
        assert_eq!(usable(&s, Provider::Claude).unwrap(), [Some("a".into()), Some("b".into())]);
        assert_eq!(usable(&s, Provider::Codex).unwrap().len(), 2, "another provider's usual account was paused too");
        assert_eq!(all(&s, Provider::Claude).unwrap().len(), 3);
        set_paused(&s, Provider::Claude, None, false).unwrap();
        assert_eq!(usable(&s, Provider::Claude).unwrap().len(), 3);
    }

    #[test]
    fn pauses_that_cannot_be_read_are_never_overwritten() {
        let s = store();
        s.set_meta(META, "{broken").unwrap();
        assert!(set_paused(&s, Provider::Claude, None, true).is_err());
        assert!(shift(&s, Provider::Claude, None, false).is_err());
        assert!(usable(&s, Provider::Claude).is_err());
        assert_eq!(s.get_meta(META).unwrap(), "{broken");
    }

    #[test]
    fn renaming_keeps_the_account_and_todays_use_is_counted_per_account() {
        let s = store();
        s.rename_account("a", "  Work ").unwrap();
        assert!(s.rename_account("a", " ").is_err());
        assert!(s.accounts().unwrap().iter().any(|a| a.id == "a" && a.name == "Work"));
        s.add_spend("alpha", "claude", "sonnet", "a", 0.1, 300).unwrap();
        s.add_spend("alpha", "claude", "opus", "a", 0.1, 200).unwrap();
        s.add_spend("beta", "claude", "opus", "", 0.1, 50).unwrap();
        let today = s.used_today().unwrap();
        assert_eq!(today.len(), 2);
        assert!(today.iter().any(|u| (u.account.as_str(), u.team.as_str(), u.tokens) == ("a", "alpha", 500)));
    }
}
