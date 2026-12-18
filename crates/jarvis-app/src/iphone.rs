//! Fixtures for archived iPhone packages. Desktop builds never check or dispatch iOS builds.

use jarvis_core::ios::{self, Gh};
use jarvis_core::model::now_ms;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
/// The newest build on disk per data folder, read once and again after each check,
/// so the settings page does not scan the disk every frame.
fn installed_cache() -> &'static Mutex<HashMap<PathBuf, Option<String>>> {
    static C: OnceLock<Mutex<HashMap<PathBuf, Option<String>>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

/// "0.1.0 (bygge 2)" for the newest build kept on this PC.
pub fn installed(data_dir: &Path) -> Option<String> {
    installed_cache().lock().unwrap().entry(data_dir.to_path_buf()).or_insert_with(|| ios::newest(data_dir).map(|b| b.label())).clone()
}

fn reload_installed(data_dir: &Path) {
    installed_cache().lock().unwrap().insert(data_dir.to_path_buf(), ios::newest(data_dir).map(|b| b.label()));
}

/// Tests never reach GitHub.
#[cfg(test)]
fn gh() -> Box<dyn Gh + Send> {
    struct NoGh;
    impl Gh for NoGh {
        fn run(&self, _: &[&str]) -> anyhow::Result<Vec<u8>> {
            anyhow::bail!("gh används inte i testerna")
        }
    }
    Box::new(NoGh)
}

/// One check: ask GitHub, note the time and read the newest build again.
fn check_job(data_dir: &Path, gh: &dyn Gh) -> anyhow::Result<String> {
    let r = ios::check(data_dir, gh);
    ios::mark_checked(data_dir, now_ms());
    reload_installed(data_dir);
    Ok(r?.message())
}

/// The daily look: only with the phone app on, and not more than once a day.
fn wants_check(mobile_on: bool, last: Option<i64>, now: i64) -> bool {
    mobile_on && ios::due(last, now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_installed_build_is_read_once_and_after_a_check() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(installed(tmp.path()), None);
        let dir = tmp.path().join("ios").join("3");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Jarvis.ipa"), b"ipa").unwrap();
        std::fs::write(dir.join("build.json"), r#"{"app":{},"version":{"version":"0.2.0","sha256":"ab"}}"#).unwrap();
        assert_eq!(installed(tmp.path()), None, "not read again every frame");
        // Run the check job itself, so this test never takes the one updater slot
        // the settings-page test needs.
        let _ = check_job(tmp.path(), &*gh());
        assert_eq!(installed(tmp.path()).as_deref(), Some("0.2.0 (bygge 3)"), "a finished check reads the disk again");
    }

    #[test]
    fn looks_daily_only_with_the_phone_app_on() {
        let day = 86_400_000;
        assert!(wants_check(true, None, day));
        assert!(!wants_check(false, None, day), "phone app off: no GitHub calls");
        assert!(!wants_check(true, Some(day), day + 1000));
        assert!(wants_check(true, Some(day), 2 * day));
    }
}
