//! Desktop-only model choice. Keep the local path out of shared preferences.
use crate::{prefs::Prefs, store::Store};
use anyhow::{ensure, Context, Result};
use std::path::{Path, PathBuf};

const KEY: &str = "local_semantic_memory_v1";
const OFF: &str = "off";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Setting {
    Unset,
    Off,
    On(PathBuf),
}

impl Setting {
    /// Resolve the previous launch override only for a profile without a choice.
    /// No filesystem access here, so even a missing drive can be deselected.
    pub fn folder(&self) -> Option<PathBuf> {
        self.resolve(|| std::env::var_os("ANTON_SEMANTIC_DIR").map(PathBuf::from))
    }

    fn resolve(&self, legacy: impl FnOnce() -> Option<PathBuf>) -> Option<PathBuf> {
        let folder = match self {
            Self::Unset => legacy()?,
            Self::Off => return None,
            Self::On(folder) => folder.clone(),
        };
        super::local_model_path(&folder).then_some(folder)
    }
}

pub fn load(s: &Store) -> Result<Setting> {
    match s.read_meta(KEY)?.as_deref() {
        None => Ok(Setting::Unset),
        Some(OFF) => Ok(Setting::Off),
        Some(value) if super::local_model_path(Path::new(value)) => Ok(Setting::On(value.into())),
        Some(_) => anyhow::bail!("The saved local model folder is invalid."),
    }
}

/// Evidence of the byte check for this selection. The encoder checks again on cold start.
#[derive(Debug)]
pub struct VerifiedFolder(PathBuf);

impl VerifiedFolder {
    pub fn path(&self) -> &Path {
        &self.0
    }
}

/// Run on a background thread. No profile is opened or changed here.
pub fn prepare(folder: &Path) -> Result<VerifiedFolder> {
    ensure!(folder.to_str().is_some() && super::verify_semantic_model(folder),
        "The model could not be verified. Choose another folder or try again.");
    Ok(VerifiedFolder(folder.to_owned()))
}

pub(super) fn advice_enabled(s: &Store) -> Result<bool> {
    let (prefs, unknown) = Prefs::read_with_unknown(s)?;
    Ok(prefs.project_advice && !unknown.iter().any(|key| key == "project_advice"))
}

/// Commit on the foreground thread only while the same selection and profile are current.
pub fn enable(s: &Store, folder: &VerifiedFolder) -> Result<()> {
    let value = folder.path().to_str().context("Invalid model path.")?;
    s.try_interactive_write(|| {
        ensure!(advice_enabled(s)?, "Paused while project advice is off.");
        s.set_meta(KEY, value)
    })
}

/// Explicit opt-out is always available, even after a drive is removed or a read fails.
pub fn disable(s: &Store) -> Result<()> {
    s.try_interactive_write(|| s.set_meta(KEY, OFF))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_folder_by_default_and_only_unset_consults_the_environment() {
        let legacy = || Some(PathBuf::from(r"C:\Legacy"));
        assert_eq!(Setting::Unset.resolve(|| None), None);
        assert_eq!(Setting::Unset.resolve(legacy), legacy());
        assert_eq!(Setting::Unset.resolve(|| Some("relative".into())), None);
        assert_eq!(Setting::Off.resolve(|| panic!("read environment while off")), None);
        let chosen = PathBuf::from(r"R:\Modell åäö");
        assert_eq!(Setting::On(chosen.clone()).resolve(|| panic!("ignored chosen path")), Some(chosen));
    }

    #[test]
    fn profile_selection_does_not_change_shared_preferences_or_require_files_to_turn_off() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(&dir.path().join("profile.db")).unwrap();
        Prefs::change(&s, |prefs| prefs.project_advice = false).unwrap();
        let prefs = s.read_meta("prefs").unwrap();
        assert_eq!(load(&s).unwrap(), Setting::Unset);
        let folder = dir.path().join("missing");
        s.set_meta(KEY, folder.to_str().unwrap()).unwrap();
        assert_eq!(load(&s).unwrap(), Setting::On(folder.clone()));
        assert!(prepare(dir.path()).is_err());
        assert_eq!(load(&s).unwrap().folder(), Some(folder));
        disable(&s).unwrap();
        assert_eq!(load(&s).unwrap(), Setting::Off);
        s.set_meta(KEY, "invalid").unwrap();
        assert!(load(&s).is_err());
        disable(&s).unwrap();
        assert_eq!(load(&s).unwrap(), Setting::Off);
        assert_eq!(s.read_meta("prefs").unwrap(), prefs);
    }
}
