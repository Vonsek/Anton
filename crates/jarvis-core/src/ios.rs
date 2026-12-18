//! The iPhone app. A manual CI run in the public repository builds an unsigned IPA;
//! Jarvis fetches the newest build with `gh`, checks its SHA-256 and keeps the last few in
//! `<data_dir>/ios/<build>/`. The phone server hands them to SideStore together with a
//! source.json it builds on each request, whose links point back at this PC and carry the
//! phone key (the key is never written to disk here).

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const REPO: &str = "Vonsek/Anton";
pub const WORKFLOW: &str = "build.yml";
pub const BUNDLE_ID: &str = "org.antonlocal.app";
/// How many builds stay on disk; SideStore can go back to any of them.
pub const KEEP: usize = 3;
const ICON_PATH: &str = "ios/App/Resources/Assets.xcassets/AppIcon.appiconset/AppIcon.png";
const DAY_MS: i64 = 86_400_000;

/// Runs the GitHub CLI. A trait so tests can stand in for GitHub.
pub trait Gh {
    fn run(&self, args: &[&str]) -> Result<Vec<u8>>;
}

/// The real `gh`, logged in on this PC.
pub struct GhCli;

impl Gh for GhCli {
    fn run(&self, args: &[&str]) -> Result<Vec<u8>> {
        let mut c = std::process::Command::new("gh");
        c.args(args);
        crate::providers::hide_window(&mut c);
        let (ok, out, err) = output_within(c, deadline(args)).map_err(|e| match e {
            Waited::NotStarted => anyhow!("Hittar inte gh. Installera GitHub CLI och logga in med \"gh auth login\"."),
            Waited::TimedOut => anyhow!("GitHub svarade inte i tid."),
        })?;
        if !ok {
            bail!("GitHub svarade: {}", crate::supervisor::one_line(&String::from_utf8_lossy(&err), 200));
        }
        Ok(out)
    }
}

/// Downloading a build may take a while; everything else is a quick question.
fn deadline(args: &[&str]) -> Duration {
    if args.starts_with(&["run", "download"]) {
        Duration::from_secs(600)
    } else {
        Duration::from_secs(60)
    }
}

#[derive(Debug, PartialEq)]
enum Waited {
    NotStarted,
    TimedOut,
}

/// Runs a command and gives up after `limit`, killing it and its children, so a hung
/// `gh` never leaves the settings page waiting forever. Returns (success, stdout, stderr).
fn output_within(mut c: std::process::Command, limit: Duration) -> std::result::Result<(bool, Vec<u8>, Vec<u8>), Waited> {
    use std::process::Stdio;
    let mut child = c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|_| Waited::NotStarted)?;
    let pipe = |p: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = vec![];
            if let Some(mut p) = p {
                let _ = p.read_to_end(&mut buf);
            }
            buf
        })
    };
    let out = pipe(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let err = pipe(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(st)) => return Ok((st.success(), out.join().unwrap_or_default(), err.join().unwrap_or_default())),
            Ok(None) if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                crate::supervisor::kill_tree(child.id());
                let _ = child.kill();
                let _ = child.wait();
                return Err(Waited::TimedOut);
            }
        }
    }
}

/// One build kept on this PC.
#[derive(Clone, Debug, PartialEq)]
pub struct Build {
    /// The CI run number, also the app's build number.
    pub number: u64,
    pub version: String,
    pub size: u64,
    pub sha256: String,
    pub dir: PathBuf,
}

impl Build {
    pub fn ipa(&self) -> PathBuf {
        self.dir.join("Jarvis.ipa")
    }
    pub fn label(&self) -> String {
        format!("{} (bygge {})", self.version, self.number)
    }
    fn meta(&self) -> Value {
        std::fs::read(self.dir.join("build.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null)
    }
    /// The app's own icon when GitHub had it, else None.
    pub fn icon(&self) -> Option<PathBuf> {
        Some(self.dir.join("icon.png")).filter(|p| p.is_file())
    }
}

pub fn root(data_dir: &Path) -> PathBuf {
    data_dir.join("ios")
}

/// Every complete build on disk, newest first.
pub fn builds(data_dir: &Path) -> Vec<Build> {
    let mut out: Vec<Build> = std::fs::read_dir(root(data_dir))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<u64>().ok().and_then(|n| read_build(&e.path(), n)))
        .collect();
    out.sort_by(|a, b| b.number.cmp(&a.number));
    out
}

pub fn newest(data_dir: &Path) -> Option<Build> {
    builds(data_dir).into_iter().next()
}

pub fn build(data_dir: &Path, number: u64) -> Option<Build> {
    read_build(&root(data_dir).join(number.to_string()), number)
}

fn read_build(dir: &Path, number: u64) -> Option<Build> {
    let meta: Value = serde_json::from_slice(&std::fs::read(dir.join("build.json")).ok()?).ok()?;
    let size = std::fs::metadata(dir.join("Jarvis.ipa")).ok()?.len();
    let v = &meta["version"];
    Some(Build { number, version: v["version"].as_str()?.to_string(), size, sha256: v["sha256"].as_str()?.to_string(), dir: dir.to_path_buf() })
}

/// A successful CI run of the build workflow.
#[derive(Debug, PartialEq)]
pub struct Run {
    pub id: u64,
    pub number: u64,
    pub sha: String,
}

/// The newest successful run in `gh run list --json databaseId,number,headSha,conclusion`.
pub fn newest_run(json: &[u8]) -> Result<Option<Run>> {
    let v: Value = serde_json::from_slice(json).context("Kunde inte läsa listan med byggen från GitHub")?;
    Ok(v.as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["conclusion"] == "success")
        .filter_map(|r| Some(Run { id: r["databaseId"].as_u64()?, number: r["number"].as_u64()?, sha: r["headSha"].as_str().unwrap_or("").to_string() }))
        .max_by_key(|r| r.number))
}

#[derive(Debug, PartialEq)]
pub enum Checked {
    /// GitHub has no successful build yet.
    NoBuilds,
    UpToDate(Build),
    Installed(Build),
}

impl Checked {
    /// What the settings page says. Never carries the key.
    pub fn message(&self) -> String {
        match self {
            Checked::NoBuilds => "GitHub har inget färdigt bygge än. Tryck Bygg ny version.".into(),
            Checked::UpToDate(b) => format!("Senaste versionen finns redan: {}.", b.label()),
            Checked::Installed(b) => format!("Hämtade {}. SideStore hittar den nästa gång telefonen uppdaterar.", b.label()),
        }
    }
}

/// Looks for a newer build on GitHub and keeps it when its SHA-256 matches.
pub fn check(data_dir: &Path, gh: &dyn Gh) -> Result<Checked> {
    let list = gh.run(&["run", "list", "-R", REPO, "--workflow", WORKFLOW, "--status", "success", "--limit", "10", "--json", "databaseId,number,headSha,conclusion"])?;
    let have = newest(data_dir);
    let Some(run) = newest_run(&list)? else {
        return Ok(have.map(Checked::UpToDate).unwrap_or(Checked::NoBuilds));
    };
    if let Some(b) = have.filter(|b| b.number >= run.number) {
        return Ok(Checked::UpToDate(b));
    }
    let root = root(data_dir);
    std::fs::create_dir_all(&root)?;
    let tmp = root.join(format!(".hamtar-{}", run.number));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp)?;
    let r = (|| {
        let id = run.id.to_string();
        let dl = tmp.join("artefakt");
        gh.run(&["run", "download", &id, "-R", REPO, "-D", &dl.to_string_lossy()])
            .map_err(|e| anyhow!("Kunde inte hämta bygge {} (bygget kan ha gått ut på GitHub). {e}", run.number))?;
        // The app icon at the same commit; without it SideStore shows the Jarvis icon.
        let icon = gh
            .run(&["api", "-H", "Accept: application/vnd.github.raw", &format!("repos/{REPO}/contents/{ICON_PATH}?ref={}", run.sha)])
            .ok()
            .filter(|b| b.starts_with(b"\x89PNG"));
        install(&dl, &root, run.number, icon.as_deref())
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    let b = r?;
    prune(data_dir, KEEP);
    Ok(Checked::Installed(b))
}

fn find(dir: &Path, name: &str, depth: u32) -> Option<PathBuf> {
    let p = dir.join(name);
    if p.is_file() {
        return Some(p);
    }
    if depth == 0 {
        return None;
    }
    std::fs::read_dir(dir).ok()?.flatten().filter(|e| e.path().is_dir()).find_map(|e| find(&e.path(), name, depth - 1))
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Checks a downloaded artifact (Jarvis.ipa, Jarvis.ipa.sha256, source.preview.json)
/// and moves it into `<root>/<number>/`. Nothing is kept when anything is off.
fn install(dl: &Path, root: &Path, number: u64, icon: Option<&[u8]>) -> Result<Build> {
    let ipa = find(dl, "Jarvis.ipa", 2).ok_or_else(|| anyhow!("Bygget saknar Jarvis.ipa"))?;
    let dir = ipa.parent().unwrap_or(dl);
    let expected = std::fs::read_to_string(dir.join("Jarvis.ipa.sha256")).map_err(|_| anyhow!("Bygget saknar Jarvis.ipa.sha256"))?;
    let expected = expected.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
    let actual = sha256_file(&ipa)?;
    if expected.len() != 64 || expected != actual {
        bail!("Bygge {number} stämmer inte med sin SHA-256 och sparades inte.");
    }
    let preview: Value = serde_json::from_slice(&std::fs::read(dir.join("source.preview.json")).map_err(|_| anyhow!("Bygget saknar source.preview.json"))?)
        .context("Bygget har en trasig source.preview.json")?;
    let mut app = preview["apps"].as_array().and_then(|a| a.iter().find(|a| a["bundleIdentifier"] == BUNDLE_ID)).cloned().ok_or_else(|| anyhow!("Bygget är inte Anton-appen"))?;
    let version = app["versions"][0].clone();
    if version["sha256"].as_str() != Some(actual.as_str()) || version["buildVersion"].as_str() != Some(number.to_string().as_str()) {
        bail!("Bygge {number} beskriver en annan fil än den som hämtades.");
    }
    if let Some(o) = app.as_object_mut() {
        for k in ["versions", "version", "versionDate", "versionDescription", "downloadURL", "size"] {
            o.remove(k);
        }
    }
    let staging = root.join(format!(".ny-{number}"));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)?;
    std::fs::copy(&ipa, staging.join("Jarvis.ipa"))?;
    if let Some(icon) = icon {
        std::fs::write(staging.join("icon.png"), icon)?;
    }
    std::fs::write(staging.join("build.json"), serde_json::to_vec_pretty(&json!({"app": app, "version": version}))?)?;
    let dest = root.join(number.to_string());
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::rename(&staging, &dest)?;
    read_build(&dest, number).ok_or_else(|| anyhow!("Bygge {number} gick inte att läsa efter hämtningen"))
}

/// Keeps the newest `keep` builds and removes the rest.
pub fn prune(data_dir: &Path, keep: usize) {
    for b in builds(data_dir).into_iter().skip(keep) {
        let _ = std::fs::remove_dir_all(&b.dir);
    }
}

/// The address to add in SideStore.
pub fn source_url(base: &str, key: &str) -> String {
    format!("{}/ios/source.json?k={key}", base.trim_end_matches('/'))
}

/// The SideStore source for every build on disk, newest first, with links back to this PC.
/// Same shape as scripts/make-source.py in the iOS distribution.
pub fn source_json(data_dir: &Path, base: &str, key: &str) -> Option<Value> {
    let builds = builds(data_dir);
    let newest = builds.first()?;
    let base = base.trim_end_matches('/');
    let icon = format!("{base}/ios/icon.png?k={key}");
    let versions: Vec<Value> = builds
        .iter()
        .map(|b| {
            let mut v = b.meta()["version"].clone();
            v["downloadURL"] = json!(format!("{base}/ios/{}/Jarvis.ipa?k={key}", b.number));
            v["size"] = json!(b.size);
            v
        })
        .collect();
    let mut app = newest.meta()["app"].clone();
    if !app.is_object() {
        return None;
    }
    let first = &versions[0];
    app["name"] = json!("Anton");
    app["iconURL"] = json!(icon);
    app["versions"] = json!(versions);
    app["version"] = first["version"].clone();
    app["versionDate"] = first["date"].clone();
    app["versionDescription"] = first["localizedDescription"].clone();
    app["downloadURL"] = json!(format!("{base}/ios/Jarvis.ipa?k={key}"));
    app["size"] = json!(newest.size);
    let tint = app["tintColor"].clone();
    Some(json!({
        "name": "Anton",
        "identifier": format!("{BUNDLE_ID}.source"),
        "sourceURL": source_url(base, key),
        "iconURL": icon,
        "tintColor": tint,
        "apps": [app],
        "news": [],
    }))
}

/// Asks GitHub to build a new version now.
pub fn dispatch(gh: &dyn Gh) -> Result<()> {
    gh.run(&["workflow", "run", WORKFLOW, "-R", REPO])?;
    Ok(())
}

/// When GitHub was last asked, in ms.
pub fn last_check(data_dir: &Path) -> Option<i64> {
    std::fs::read_to_string(root(data_dir).join("checked-at")).ok()?.trim().parse().ok()
}

pub fn mark_checked(data_dir: &Path, at_ms: i64) {
    let r = root(data_dir);
    let _ = std::fs::create_dir_all(&r);
    let _ = std::fs::write(r.join("checked-at"), at_ms.to_string());
}

/// Once a day is enough: builds only happen when someone asks for one.
pub fn due(last: Option<i64>, now_ms: i64) -> bool {
    last.is_none_or(|t| now_ms - t >= DAY_MS || t > now_ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const KEY: &str = concat!("0123456789abcdef", "0123456789abcdef", "0123456789abcdef", "0123456789abcdef");

    fn sha(bytes: &[u8]) -> String {
        Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
    }

    fn preview(number: u64, sha: &str) -> Value {
        json!({"name": "Anton", "identifier": "org.antonlocal.app.source", "sourceURL": "https://example.invalid/source.json", "tintColor": "2E3B45",
            "apps": [{"name": "Anton", "bundleIdentifier": BUNDLE_ID, "developerName": "Anton", "subtitle": "Dina AI-team i fickan",
                "localizedDescription": "Anton i telefonen.", "iconURL": "https://example.invalid/AppIcon.png", "tintColor": "2E3B45", "category": "utilities", "screenshots": [],
                "versions": [{"version": "0.1.0", "buildVersion": number.to_string(), "date": "2026-12-16T11:54:58Z", "localizedDescription": format!("Bygge {number}"),
                    "downloadURL": "https://example.invalid/Jarvis.ipa", "size": 1, "sha256": sha, "minOSVersion": "17.0"}],
                "appPermissions": {"entitlements": [], "privacy": {"NSMicrophoneUsageDescription": "Mikrofonen."}},
                "version": "0.1.0", "versionDate": "2026-12-16T11:54:58Z", "versionDescription": "x", "downloadURL": "https://example.invalid/Jarvis.ipa", "size": 1}],
            "news": []})
    }

    /// GitHub as `gh` sees it: some runs, and an artifact per run.
    struct FakeGh {
        runs: Vec<(u64, u64)>,
        /// Breaks the checksum file of the artifact.
        bad_sha: bool,
        calls: RefCell<Vec<String>>,
    }

    impl FakeGh {
        fn new(runs: &[(u64, u64)]) -> FakeGh {
            FakeGh { runs: runs.to_vec(), bad_sha: false, calls: RefCell::default() }
        }
        fn ipa(number: u64) -> Vec<u8> {
            format!("PK fake ipa {number}").into_bytes()
        }
        fn downloads(&self) -> usize {
            self.calls.borrow().iter().filter(|c| c.starts_with("run download")).count()
        }
    }

    impl Gh for FakeGh {
        fn run(&self, args: &[&str]) -> Result<Vec<u8>> {
            self.calls.borrow_mut().push(args.join(" "));
            match args {
                ["run", "list", ..] => {
                    let v: Vec<Value> = self.runs.iter().map(|(id, n)| json!({"databaseId": id, "number": n, "headSha": format!("sha{n}"), "conclusion": "success"})).collect();
                    Ok(serde_json::to_vec(&v)?)
                }
                ["run", "download", id, "-R", _, "-D", dir] => {
                    let n = self.runs.iter().find(|(i, _)| i.to_string() == *id).map(|r| r.1).ok_or_else(|| anyhow!("no such run"))?;
                    // Several artifacts land in one folder each.
                    let d = Path::new(dir).join(format!("jarvis-ios-0.1.0-{n}"));
                    std::fs::create_dir_all(&d)?;
                    let ipa = Self::ipa(n);
                    std::fs::write(d.join("Jarvis.ipa"), &ipa)?;
                    let s = if self.bad_sha { "f".repeat(64) } else { sha(&ipa) };
                    std::fs::write(d.join("Jarvis.ipa.sha256"), format!("{s}  Jarvis.ipa\n"))?;
                    std::fs::write(d.join("source.preview.json"), preview(n, &sha(&ipa)).to_string())?;
                    Ok(vec![])
                }
                ["api", ..] => Ok(b"\x89PNG icon".to_vec()),
                ["workflow", "run", ..] => Ok(vec![]),
                _ => bail!("unexpected gh {}", args.join(" ")),
            }
        }
    }

    fn walk(dir: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(dir).unwrap().flatten().flat_map(|e| if e.path().is_dir() { walk(&e.path()) } else { vec![e.path()] }).collect()
    }

    #[test]
    fn a_hung_command_is_stopped_in_time() {
        // ping waits about a second per round: a stand-in for a gh that never answers.
        let mut c = std::process::Command::new("ping");
        c.args(["-n", "30", "127.0.0.1"]);
        let start = Instant::now();
        assert_eq!(output_within(c, Duration::from_millis(800)), Err(Waited::TimedOut));
        assert!(start.elapsed() < Duration::from_secs(10), "gave up after {:?}", start.elapsed());
        let mut quick = std::process::Command::new("cmd");
        quick.args(["/C", "echo hej"]);
        let (ok, out, _) = output_within(quick, Duration::from_secs(30)).unwrap();
        assert!(ok && String::from_utf8_lossy(&out).contains("hej"));
        assert_eq!(output_within(std::process::Command::new("finns-inte-alls-123"), Duration::from_secs(5)), Err(Waited::NotStarted));
        assert_eq!(deadline(&["run", "download", "1"]), Duration::from_secs(600), "downloads get ten minutes");
        assert_eq!(deadline(&["run", "list"]), Duration::from_secs(60));
        assert_eq!(deadline(&["workflow", "run", "build.yml"]), Duration::from_secs(60));
    }

    #[test]
    fn picks_the_newest_successful_run() {
        let list = br#"[{"databaseId":11,"number":1,"headSha":"a","conclusion":"success"},
                        {"databaseId":33,"number":3,"headSha":"c","conclusion":"failure"},
                        {"databaseId":22,"number":2,"headSha":"b","conclusion":"success"}]"#;
        assert_eq!(newest_run(list).unwrap(), Some(Run { id: 22, number: 2, sha: "b".into() }));
        assert_eq!(newest_run(b"[]").unwrap(), None);
        assert!(newest_run(b"not json").is_err());
    }

    #[test]
    fn fetches_a_new_build_once_and_verifies_it() {
        let tmp = tempfile::tempdir().unwrap();
        let gh = FakeGh::new(&[(500, 2), (400, 1)]);
        let got = check(tmp.path(), &gh).unwrap();
        let Checked::Installed(b) = &got else { panic!("{got:?}") };
        assert_eq!((b.number, b.version.as_str()), (2, "0.1.0"));
        assert_eq!(std::fs::read(b.ipa()).unwrap(), FakeGh::ipa(2));
        assert_eq!(b.sha256, sha(&FakeGh::ipa(2)));
        assert!(b.icon().is_some(), "the app's own icon comes along");
        assert!(gh.calls.borrow().iter().any(|c| c.contains("contents/ios/App/Resources/Assets.xcassets/AppIcon.appiconset/AppIcon.png?ref=sha2")), "icon from the same commit");
        assert!(!root(tmp.path()).join(".hamtar-2").exists(), "the download folder is cleaned up");
        // Asking again downloads nothing.
        assert!(matches!(check(tmp.path(), &gh).unwrap(), Checked::UpToDate(b) if b.number == 2));
        assert_eq!(gh.downloads(), 1);
    }

    #[test]
    fn a_build_with_the_wrong_checksum_is_not_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let mut gh = FakeGh::new(&[(500, 2)]);
        gh.bad_sha = true;
        let e = check(tmp.path(), &gh).unwrap_err().to_string();
        assert!(e.contains("SHA-256"), "{e}");
        assert!(builds(tmp.path()).is_empty());
        assert_eq!(std::fs::read_dir(root(tmp.path())).unwrap().count(), 0, "no half-written folders left");
    }

    #[test]
    fn keeps_the_last_three_builds() {
        let tmp = tempfile::tempdir().unwrap();
        for n in 1..=5u64 {
            check(tmp.path(), &FakeGh::new(&[(100 + n, n)])).unwrap();
        }
        let kept: Vec<u64> = builds(tmp.path()).iter().map(|b| b.number).collect();
        assert_eq!(kept, vec![5, 4, 3]);
        assert!(build(tmp.path(), 2).is_none());
    }

    #[test]
    fn source_points_at_this_pc_with_the_key() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(source_json(tmp.path(), "https://pc.tail.ts.net", KEY).is_none(), "no builds, no source");
        check(tmp.path(), &FakeGh::new(&[(1, 1)])).unwrap();
        check(tmp.path(), &FakeGh::new(&[(2, 2)])).unwrap();
        let v = source_json(tmp.path(), "https://pc.tail.ts.net/", KEY).unwrap();
        assert_eq!(v["identifier"], "org.antonlocal.app.source");
        assert_eq!(v["sourceURL"], format!("https://pc.tail.ts.net/ios/source.json?k={KEY}"));
        let app = &v["apps"][0];
        assert_eq!(app["bundleIdentifier"], BUNDLE_ID);
        assert_eq!(app["iconURL"], format!("https://pc.tail.ts.net/ios/icon.png?k={KEY}"));
        assert_eq!(app["downloadURL"], format!("https://pc.tail.ts.net/ios/Jarvis.ipa?k={KEY}"));
        assert_eq!(app["appPermissions"]["privacy"]["NSMicrophoneUsageDescription"], "Mikrofonen.");
        let vs = app["versions"].as_array().unwrap();
        assert_eq!(vs.len(), 2, "both kept builds are offered");
        assert_eq!(vs[0]["buildVersion"], "2", "newest first");
        assert_eq!(vs[0]["downloadURL"], format!("https://pc.tail.ts.net/ios/2/Jarvis.ipa?k={KEY}"));
        assert_eq!(vs[1]["downloadURL"], format!("https://pc.tail.ts.net/ios/1/Jarvis.ipa?k={KEY}"));
        assert_eq!(vs[0]["size"], FakeGh::ipa(2).len() as u64);
        assert_eq!(vs[0]["sha256"], sha(&FakeGh::ipa(2)));
        for k in ["version", "buildVersion", "date", "downloadURL", "size", "sha256", "minOSVersion"] {
            assert!(!vs[0][k].is_null(), "{k} is required by SideStore");
        }
        // The key lives only in the answer, never in a file next to the builds.
        for e in walk(&root(tmp.path())) {
            let bytes = std::fs::read(&e).unwrap();
            assert!(!String::from_utf8_lossy(&bytes).contains(KEY), "{} holds the key", e.display());
        }
    }

    #[test]
    fn messages_never_carry_the_key() {
        let tmp = tempfile::tempdir().unwrap();
        let got = check(tmp.path(), &FakeGh::new(&[(1, 1)])).unwrap();
        let again = check(tmp.path(), &FakeGh::new(&[(1, 1)])).unwrap();
        for m in [got.message(), again.message(), Checked::NoBuilds.message()] {
            assert!(!m.contains(KEY) && !m.contains("k="), "{m}");
        }
        assert!(got.message().contains("0.1.0 (bygge 1)"));
    }

    #[test]
    fn build_button_dispatches_the_workflow() {
        let gh = FakeGh::new(&[]);
        dispatch(&gh).unwrap();
        assert_eq!(gh.calls.borrow()[0], format!("workflow run build.yml -R {REPO}"));
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(check(tmp.path(), &gh).unwrap(), Checked::NoBuilds);
    }

    /// Against the real repo with the logged-in gh: `cargo test -p jarvis-core real_github -- --ignored`.
    #[test]
    #[ignore]
    fn real_github() {
        let tmp = tempfile::tempdir().unwrap();
        let got = check(tmp.path(), &GhCli).unwrap();
        let Checked::Installed(b) = &got else { panic!("{got:?}") };
        assert_eq!(sha256_file(&b.ipa()).unwrap(), b.sha256);
        assert!(b.icon().is_some(), "icon from GitHub");
        eprintln!("{}", got.message());
    }

    #[test]
    fn checks_once_a_day() {
        let now = 10 * DAY_MS;
        assert!(due(None, now), "never checked");
        assert!(!due(Some(now - DAY_MS / 2), now));
        assert!(due(Some(now - DAY_MS), now));
        assert!(due(Some(now + DAY_MS), now), "a clock that went backwards does not block it forever");
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(last_check(tmp.path()), None);
        mark_checked(tmp.path(), now);
        assert_eq!(last_check(tmp.path()), Some(now));
    }
}
