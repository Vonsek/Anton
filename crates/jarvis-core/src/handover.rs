//! Handovers: other sessions on the same project leave notes in a shared folder
//! (by default R:\DemoAtlas-coord\handover). Jarvis watches it and tells the lead of the
//! team that owns the project when a note is new or changed, so nothing is left unread.

use crate::model::Team;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

pub const SENDER: &str = "jarvis";
pub const SEEN_KEY: &str = "handover_seen";
pub const CHECK_EVERY: Duration = Duration::from_secs(30);
/// A file must be untouched this long before it is reported, so half-written notes wait.
pub const SETTLE_MS: i64 = 60_000;

/// Relative path → "modified-ms:size" for every file in the folder (and its subfolders).
pub fn scan(dir: &Path) -> BTreeMap<String, (i64, u64)> {
    let mut out = BTreeMap::new();
    walk(dir, dir, 0, &mut out);
    out
}

fn walk(root: &Path, dir: &Path, depth: usize, out: &mut BTreeMap<String, (i64, u64)>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(md) = e.metadata() else { continue };
        if md.is_dir() {
            if depth < 3 {
                walk(root, &p, depth + 1, out);
            }
            continue;
        }
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.starts_with('.') || name.starts_with('~') {
            continue;
        }
        let modified = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
        let rel = p.strip_prefix(root).unwrap_or(&p).to_string_lossy().replace('\\', "/");
        out.insert(rel, (modified, md.len()));
    }
}

#[derive(Debug, PartialEq)]
pub struct Change {
    pub path: String,
    pub new: bool,
}

/// What to report now, and what to remember. Files still being written (changed within
/// SETTLE_MS) keep their old entry so they are reported once they settle.
/// With no memory yet (`seen` is None) everything is remembered and nothing reported.
pub fn changes(seen: Option<&BTreeMap<String, String>>, now: &BTreeMap<String, (i64, u64)>, now_ms: i64) -> (Vec<Change>, BTreeMap<String, String>) {
    let stamp = |(m, s): &(i64, u64)| format!("{m}:{s}");
    let Some(seen) = seen else {
        return (vec![], now.iter().map(|(k, v)| (k.clone(), stamp(v))).collect());
    };
    let mut fresh = vec![];
    let mut next = BTreeMap::new();
    for (path, v) in now {
        let old = seen.get(path);
        if old == Some(&stamp(v)) {
            next.insert(path.clone(), stamp(v));
        } else if now_ms - v.0 < SETTLE_MS {
            if let Some(o) = old {
                next.insert(path.clone(), o.clone());
            }
        } else {
            fresh.push(Change { path: path.clone(), new: old.is_none() });
            next.insert(path.clone(), stamp(v));
        }
    }
    (fresh, next)
}

pub fn compose(dir: &str, changes: &[Change]) -> String {
    let mut out = format!("Handover notes from other sessions on this project, new or updated in {dir}:\n");
    for c in changes {
        out.push_str(&format!("- {} ({})\n", c.path, if c.new { "new" } else { "updated" }));
    }
    out.push_str("\nRead them (only the parts that changed matter), then act as your role says: put real work on the board, answer questions, and tell `user` in one short Swedish line if something needs the owner. Do not edit the handover files.");
    out
}

/// The team that gets the notes: the one named in settings, else the team whose name or
/// project folder matches the folder's project (DemoAtlas-coord → demoatlas).
pub fn pick_team<'a>(teams: &'a [Team], wanted: &str, dir: &str) -> Option<&'a Team> {
    let wanted = wanted.trim();
    if !wanted.is_empty() {
        return teams.iter().find(|t| t.name.eq_ignore_ascii_case(wanted));
    }
    let parent = Path::new(dir).parent()?.file_name()?.to_str()?.to_ascii_lowercase();
    let project = parent.split(['-', '_', ' ']).next().unwrap_or("").to_string();
    if project.len() < 3 {
        return None;
    }
    let folder = |t: &Team| Path::new(&t.project_path).file_name().and_then(|n| n.to_str()).map(|n| n.to_ascii_lowercase()).unwrap_or_default();
    teams
        .iter()
        .find(|t| t.name.eq_ignore_ascii_case(&project))
        .or_else(|| teams.iter().find(|t| folder(t) == project))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn team(name: &str, path: &str) -> Team {
        Team { id: name.into(), name: name.into(), description: String::new(), project_path: path.into(), permission_mode: Default::default(), isolate_plugins: false, created_at: 0 }
    }

    #[test]
    fn first_look_reports_nothing_then_new_and_changed_files() {
        let now = 10_000_000;
        let a = BTreeMap::from([("3.3.md".to_string(), (1_000, 10)), ("player-bugs/x.json".to_string(), (1_000, 5))]);
        let (fresh, seen) = changes(None, &a, now);
        assert!(fresh.is_empty(), "what was there before Jarvis looked is not news");
        let (fresh, seen) = changes(Some(&seen), &a, now);
        assert!(fresh.is_empty());
        let b = BTreeMap::from([("3.3.md".to_string(), (2_000, 12)), ("player-bugs/x.json".to_string(), (1_000, 5)), ("release-3.2.md".to_string(), (3_000, 7))]);
        let (fresh, _) = changes(Some(&seen), &b, now);
        assert_eq!(fresh, vec![Change { path: "3.3.md".into(), new: false }, Change { path: "release-3.2.md".into(), new: true }]);
    }

    #[test]
    fn a_file_being_written_waits_until_it_settles() {
        let seen = BTreeMap::from([("pentest.md".to_string(), "1000:10".to_string())]);
        let writing = BTreeMap::from([("pentest.md".to_string(), (50_000, 20))]);
        let (fresh, next) = changes(Some(&seen), &writing, 60_000);
        assert!(fresh.is_empty());
        assert_eq!(next["pentest.md"], "1000:10", "keeps the old stamp so it is reported later");
        let (fresh, _) = changes(Some(&next), &writing, 50_000 + SETTLE_MS);
        assert_eq!(fresh.len(), 1);
        // A brand-new file that is still being written is not remembered yet either.
        let (fresh, next) = changes(Some(&BTreeMap::new()), &writing, 60_000);
        assert!(fresh.is_empty() && next.is_empty());
    }

    #[test]
    fn scans_subfolders_with_forward_slashes() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("player-bugs")).unwrap();
        std::fs::write(tmp.path().join("3.3.md"), "hej").unwrap();
        std::fs::write(tmp.path().join("player-bugs").join("b1.json"), "{}").unwrap();
        std::fs::write(tmp.path().join("~lock.md"), "").unwrap();
        let s = scan(tmp.path());
        assert_eq!(s.keys().cloned().collect::<Vec<_>>(), vec!["3.3.md", "player-bugs/b1.json"]);
        assert_eq!(s["3.3.md"].1, 3);
    }

    #[test]
    fn finds_the_team_from_the_folder() {
        let teams = vec![team("island-demo", r"R:\DemoAtlas-lc"), team("demoatlas", r"R:\DemoAtlas")];
        assert_eq!(pick_team(&teams, "", r"R:\DemoAtlas-coord\handover").unwrap().name, "demoatlas");
        assert_eq!(pick_team(&teams, "Island-Demo", r"R:\DemoAtlas-coord\handover").unwrap().name, "island-demo");
        assert!(pick_team(&teams, "", r"R:\Other\handover").is_none());
        let by_folder = vec![team("spelet", r"R:\DemoAtlas")];
        assert_eq!(pick_team(&by_folder, "", r"R:\DemoAtlas-coord\handover").unwrap().name, "spelet");
    }

    #[test]
    fn the_message_lists_each_file() {
        let m = compose(r"R:\c\handover", &[Change { path: "3.3.md".into(), new: true }, Change { path: "pentest.md".into(), new: false }]);
        assert!(m.contains("- 3.3.md (new)") && m.contains("- pentest.md (updated)") && m.contains(r"R:\c\handover"));
    }
}
