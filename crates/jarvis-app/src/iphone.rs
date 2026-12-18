//! The iPhone app in settings: fetches new builds from GitHub in the background, once a day
//! while Jarvis runs with the phone app on, and whenever the owner asks.

use crate::app::JarvisApp;
use jarvis_core::ios::{self, Gh};
use jarvis_core::model::now_ms;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Default)]
pub struct Status {
    /// What is running right now.
    pub busy: Option<&'static str>,
    pub message: Option<String>,
    pub error: Option<String>,
}

pub fn status() -> Arc<Mutex<Status>> {
    static S: OnceLock<Arc<Mutex<Status>>> = OnceLock::new();
    S.get_or_init(Default::default).clone()
}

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

#[cfg(not(test))]
fn gh() -> Box<dyn Gh + Send> {
    Box::new(ios::GhCli)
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

/// The Tailscale address and the phone key, when the phone can reach this PC.
pub fn link(app: &JarvisApp) -> Option<(String, String)> {
    match &crate::mobile::status().lock().unwrap().tailscale {
        crate::mobile::Tailscale::Ready(url) if app.prefs.mobile_token.len() >= 20 => Some((url.clone(), app.prefs.mobile_token.clone())),
        _ => None,
    }
}

fn run(busy: &'static str, job: impl FnOnce() -> anyhow::Result<String> + Send + 'static) {
    let st = status();
    {
        let mut s = st.lock().unwrap();
        if s.busy.is_some() {
            return;
        }
        *s = Status { busy: Some(busy), ..Default::default() };
    }
    std::thread::spawn(move || {
        let r = job();
        let mut s = st.lock().unwrap();
        s.busy = None;
        match r {
            Ok(m) => s.message = Some(m),
            Err(e) => s.error = Some(format!("{e:#}")),
        }
    });
}

/// Looks for a newer build now.
pub fn check_now(data_dir: PathBuf) {
    run("Letar efter ny version…", move || check_job(&data_dir, &*gh()));
}

/// One check: ask GitHub, note the time and read the newest build again.
fn check_job(data_dir: &Path, gh: &dyn Gh) -> anyhow::Result<String> {
    let r = ios::check(data_dir, gh);
    ios::mark_checked(data_dir, now_ms());
    reload_installed(data_dir);
    Ok(r?.message())
}

/// Asks GitHub Actions to build a new version.
pub fn build_now() {
    run("Startar ett bygge på GitHub…", || {
        ios::dispatch(&*gh())?;
        Ok("GitHub bygger en ny version. Det tar ett par minuter; tryck sedan Leta efter ny version.".into())
    });
}

/// The daily look: only with the phone app on, and not more than once a day.
fn wants_check(mobile_on: bool, last: Option<i64>, now: i64) -> bool {
    mobile_on && ios::due(last, now)
}

/// Runs every frame; reads the disk at most every ten minutes.
pub fn tick(app: &JarvisApp) {
    static LOOKED: Mutex<Option<Instant>> = Mutex::new(None);
    if cfg!(test) || !app.prefs.mobile_on {
        return;
    }
    let mut looked = LOOKED.lock().unwrap();
    if looked.is_some_and(|t| t.elapsed() < Duration::from_secs(600)) {
        return;
    }
    *looked = Some(Instant::now());
    if wants_check(app.prefs.mobile_on, ios::last_check(&app.data_dir), now_ms()) {
        check_now(app.data_dir.clone());
    }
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
