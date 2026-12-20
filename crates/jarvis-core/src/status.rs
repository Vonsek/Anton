//! One verified status source for the whole system.
//!
//! Status is derived from three real sources only: the task board (SQLite), Git (`main` and
//! local branches) and the running executable. It has exactly five states:
//!
//! `planned` -> `in_progress` -> `implemented` -> `tested` -> `active`
//!
//! * `planned`: the task exists on the board and has no claim, branch or commit on `main`.
//! * `in_progress`: branch/claim or task in progress/review, no matching commit on `main`.
//! * `implemented`: a commit on `main` matches the task/feature.
//! * `tested`: a passing test result in `org_verified_results` matches that exact commit.
//! * `active`: the release build committed the current `main` commit (running build commit
//!   equals `main`), and the change is tested.
//!
//! No free text from agents or quick replies feeds this module.

use crate::model::{Id, Task, TaskStatus};
use crate::org::VerificationStatus;
use crate::store::Store;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The five and only five states a task or feature can have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Planned,
    InProgress,
    Implemented,
    Tested,
    Active,
}

impl State {
    pub const ALL: [State; 5] = [
        State::Planned,
        State::InProgress,
        State::Implemented,
        State::Tested,
        State::Active,
    ];

    /// Exact state word used in all replies and tools.
    pub fn as_str(self) -> &'static str {
        match self {
            State::Planned => "planned",
            State::InProgress => "in_progress",
            State::Implemented => "implemented",
            State::Tested => "tested",
            State::Active => "active",
        }
    }

    pub fn parse(s: &str) -> Option<State> {
        match s.trim().to_ascii_lowercase().as_str() {
            "planned" => Some(State::Planned),
            "in_progress" | "in progress" => Some(State::InProgress),
            "implemented" => Some(State::Implemented),
            "tested" => Some(State::Tested),
            "active" => Some(State::Active),
            _ => None,
        }
    }

    /// Progress rank, for tests and comparisons.
    pub fn rank(self) -> u8 {
        match self {
            State::Planned => 0,
            State::InProgress => 1,
            State::Implemented => 2,
            State::Tested => 3,
            State::Active => 4,
        }
    }
}

/// Verified status for one task or feature, with the evidence behind it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusInfo {
    pub state: State,
    /// Human label: "#12 Task title" or the feature query.
    pub subject: String,
    pub task_id: Option<Id>,
    pub task_number: Option<i64>,
    pub task_title: Option<String>,
    pub task_status: Option<TaskStatus>,
    pub team_id: Option<Id>,
    pub team_name: String,
    pub claimed_by: Option<String>,
    pub branch: Option<String>,
    pub main_commit: Option<String>,
    pub commit: Option<String>,
    pub tested_commit: Option<String>,
    pub release_commit: Option<String>,
    /// Short evidence explanation; never contains "klart"/"klar".
    pub detail: String,
}

impl StatusInfo {
    pub fn state_word(&self) -> &'static str {
        self.state.as_str()
    }

    /// One-line answer that always quotes the exact state word.
    pub fn describe(&self) -> String {
        format!("{}: {} ({})", self.subject, self.state.as_str(), self.detail)
    }
}

#[derive(Debug, Clone, Default)]
struct GitFacts {
    main_commit: Option<String>,
    commits: Vec<(String, String)>,
    branches: Vec<String>,
}

/// Reads main, its recent commit messages and local branches with a read-only git runner.
fn read_git_facts<F>(cwd: &Path, git: &F) -> GitFacts
where
    F: Fn(&Path, &[String]) -> Result<String>,
{
    let mut facts = GitFacts::default();
    if !cwd.is_dir() {
        return facts;
    }
    let arg = |v: &str| v.to_string();
    if let Ok(out) = git(cwd, &[arg("rev-parse"), arg("main")]) {
        let m = out.trim();
        if !m.is_empty() {
            facts.main_commit = Some(m.to_string());
        }
    }
    if let Ok(out) = git(
        cwd,
        &[arg("log"), arg("main"), arg("-n"), arg("500"), arg("--format=%H%x1f%s%x1f%b%x1e")],
    ) {
        for entry in out.split('\x1e') {
            let entry = entry.trim();
            if entry.is_empty() {
                continue;
            }
            let mut parts = entry.splitn(3, '\x1f');
            let sha = parts.next().unwrap_or("").trim();
            let subject = parts.next().unwrap_or("").trim();
            let body = parts.next().unwrap_or("").trim();
            if !sha.is_empty() {
                facts.commits.push((sha.to_string(), format!("{subject}\n{body}")));
            }
        }
    }
    if let Ok(out) = git(cwd, &[arg("for-each-ref"), arg("--format=%(refname:short)"), arg("refs/heads")]) {
        facts.branches = out.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
    }
    facts
}

fn commits_match(a: Option<&str>, b: Option<&str>) -> bool {
    let (Some(a), Some(b)) = (a, b) else { return false };
    matches!(a.len(), 40 | 64)
        && a.bytes().all(|c| c.is_ascii_hexdigit())
        && a.eq_ignore_ascii_case(b)
}

fn short(commit: &str) -> String {
    commit.chars().take(7).collect()
}

fn is_stopword(w: &str) -> bool {
    const STOP: &[&str] = &[
        "the", "and", "for", "with", "from", "that", "this", "these", "those", "are", "was",
        "were", "has", "have", "had", "not", "but", "you", "your", "our", "its", "into", "onto",
        "than", "then", "when", "what", "which", "who", "how", "why", "where", "all", "any",
        "can", "will", "should", "does", "did", "done", "ready", "status", "statusen", "task",
        "tasks", "uppgift", "uppgiften", "uppgifter", "feature", "funktionen", "funktion",
        "klar", "klart", "klara", "fardig", "färdig", "review", "granskning", "main", "release",
        "aktiv", "active", "implemented", "implementerad", "implementerat", "tested", "testad",
        "testat", "planned", "planerad", "is", "ar", "är", "det", "den", "denna", "detta", "att",
        "som", "och", "med", "for", "för", "på", "pa", "av", "till", "i", "en", "ett", "om",
        "vad", "hur", "när", "nar", "var", "vilken", "vilket", "vilka", "har", "hade", "kan",
        "blir", "blev", "star", "står", "gar", "går", "finns", "fungerar", "funkar", "live",
        "slappt", "släppt", "utgiven", "publicerad", "mergad", "merged", "shipped", "released",
        "in_progress", "pågår", "pagar", "pågående", "pagande", "på", "gör", "gor", "vad",
        "already", "yet", "still",
    ];
    STOP.contains(&w)
}

fn norm_words(s: &str) -> Vec<String> {
    let lower = s.to_lowercase();
    lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 2)
        .map(str::to_string)
        .collect()
}

fn significant(s: &str) -> Vec<String> {
    norm_words(s).into_iter().filter(|w| !is_stopword(w)).collect()
}

fn token_hit(a: &str, b: &str) -> bool {
    a == b || (a.len().min(b.len()) >= 4 && (a.starts_with(b) || b.starts_with(a)))
}

/// How many unique tokens of `needles` occur in `haystack`.
fn matched_tokens(needles: &[String], haystack: &[String]) -> usize {
    let mut used = vec![false; haystack.len()];
    let mut n = 0usize;
    for needle in needles {
        if let Some(i) = haystack.iter().enumerate().position(|(i, w)| !used[i] && token_hit(needle, w)) {
            used[i] = true;
            n += 1;
        }
    }
    n
}

pub(crate) fn refers_to_number(text: &str, number: i64) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j > i + 1 {
                if let Ok(n) = text[i + 1..j].parse::<i64>() {
                    if n == number {
                        return true;
                    }
                }
            }
            i = j;
        } else {
            i += 1;
        }
    }
    false
}

fn commit_matches(commit: &(String, String), task: Option<&Task>, query: &str) -> bool {
    let msg_words = norm_words(&commit.1);
    if let Some(t) = task {
        if refers_to_number(&commit.1, t.number) {
            return true;
        }
        let title_tokens = significant(&t.title);
        if title_tokens.is_empty() {
            return false;
        }
        let need = title_tokens.len().min(2);
        if matched_tokens(&title_tokens, &msg_words) >= need {
            return true;
        }
        // Also accept all significant words from a short query inside the task title.
        let q = significant(query);
        if !q.is_empty() && matched_tokens(&q, &msg_words) >= q.len().min(2) && matched_tokens(&q, &msg_words) > 0 {
            return true;
        }
        false
    } else {
        let q = significant(query);
        if q.is_empty() {
            return false;
        }
        let need = if q.len() == 1 { 1 } else { 2 };
        matched_tokens(&q, &msg_words) >= need
    }
}

fn branch_matches(branch: &str, task: Option<&Task>, query: &str) -> bool {
    let words = norm_words(branch);
    if let Some(t) = task {
        if refers_to_number(branch, t.number) {
            return true;
        }
        let title_tokens = significant(&t.title);
        if !title_tokens.is_empty() && matched_tokens(&title_tokens, &words) >= title_tokens.len().min(2) {
            return true;
        }
    }
    let q = significant(query);
    if q.is_empty() {
        return false;
    }
    matched_tokens(&q, &words) >= if q.len() == 1 { 1 } else { 2 }
}

fn parse_hash_number(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j > i + 1 {
                if let Ok(n) = text[i + 1..j].parse::<i64>() {
                    return Some(n);
                }
            }
            i = j;
        } else {
            i += 1;
        }
    }
    None
}

fn find_task_by_text(store: &Store, teams: &[crate::model::Team], query: &str) -> Result<Option<Task>> {
    let q = significant(query);
    if q.is_empty() {
        return Ok(None);
    }
    let mut best: Option<(usize, Task)> = None;
    for team in teams {
        for task in store.tasks(&team.id)? {
            let title_words = norm_words(&task.title);
            let desc_words = norm_words(&task.description);
            let mut score = matched_tokens(&q, &title_words) * 3 + matched_tokens(&q, &desc_words);
            // An exact phrase in the title wins.
            let phrase = q.join(" ");
            if !phrase.is_empty() && task.title.to_lowercase().contains(&phrase) {
                score += 10;
            }
            if score == 0 {
                continue;
            }
            let all = q.iter().all(|w| title_words.iter().chain(desc_words.iter()).any(|h| token_hit(w, h)));
            if !all && q.len() > 1 {
                continue;
            }
            let replace = match &best {
                None => true,
                Some((s, t)) => score > *s || (score == *s && task.number > t.number),
            };
            if replace {
                best = Some((score, task));
            }
        }
    }
    Ok(best.map(|(_, t)| t))
}

/// Pure state transition. Tests call this directly; `status_of` builds the inputs from real data.
#[allow(clippy::too_many_arguments)]
pub fn derive_state(
    has_task: bool,
    task_status: Option<TaskStatus>,
    claimed: bool,
    branch: bool,
    impl_commit: Option<&str>,
    tested: bool,
    release_commit: Option<&str>,
    main_commit: Option<&str>,
) -> Option<State> {
    if impl_commit.is_some() {
        // Active is strictly the running release build being on the current main commit;
        // an older release build never counts as active even when the task is implemented.
        if tested && commits_match(release_commit, main_commit) {
            return Some(State::Active);
        }
        if tested {
            return Some(State::Tested);
        }
        return Some(State::Implemented);
    }
    if has_task {
        let untouched = task_status == Some(TaskStatus::Todo) && !claimed && !branch;
        return Some(if untouched { State::Planned } else { State::InProgress });
    }
    if branch || claimed {
        return Some(State::InProgress);
    }
    None
}

/// Release build commit recorded in a release folder (`build-info.json`/`build.json`/`build-commit.txt`).
pub fn release_commit_from_dir(dir: &Path) -> Option<String> {
    for name in ["build-info.json", "build.json"] {
        if let Ok(text) = std::fs::read_to_string(dir.join(name)) {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                for key in ["commit", "commit_sha", "git_commit", "build_commit"] {
                    if let Some(c) = v.get(key).and_then(|x| x.as_str()).map(str::trim).filter(|c| !c.is_empty()) {
                        return Some(c.to_string());
                    }
                }
            }
        }
    }
    for name in ["build-commit.txt", "commit.txt"] {
        if let Ok(text) = std::fs::read_to_string(dir.join(name)) {
            let c = text.trim();
            if !c.is_empty() {
                return Some(c.lines().next().unwrap_or(c).trim().to_string());
            }
        }
    }
    None
}

/// Only a process that has opened the profile can report the running version.
/// A release directory and the updater's staged commit describe candidates.
pub fn running_release_commit(store: &Store) -> Option<String> {
    store.get_meta("running_build_commit")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && s != "unknown")
}

/// Clear the previous process's version when the new executable has no stamp.
pub fn record_running_build(store: &Store, commit: &str) -> Result<()> {
    let c = commit.trim();
    if c.is_empty() || c == "unknown" {
        return store.retry_write(|| {
            store.conn().execute("DELETE FROM meta WHERE key='running_build_commit'", [])?;
            Ok(())
        });
    }
    store.set_meta("running_build_commit", c)
}

/// The single read function: status of a task (#number/title) or feature.
///
/// An explicit project is a hard boundary. Only an unscoped owner query searches all boards.
pub fn status_of(store: &Store, team: Option<&str>, query: &str) -> Result<Option<StatusInfo>> {
    let runner = |cwd: &Path, argv: &[String]| crate::gitops::run_git(cwd, argv);
    status_of_with_git(store, team, query, &runner)
}

/// Same as `status_of`, with the Git runner injected for tests.
pub fn status_of_with_git<F>(store: &Store, team: Option<&str>, query: &str, git: &F) -> Result<Option<StatusInfo>>
where
    F: Fn(&Path, &[String]) -> Result<String>,
{
    let query = query.trim();
    if query.is_empty() {
        return Ok(None);
    }
    let scope_team = match team {
        Some(id) => match store.workspace(id)?.or(store.team_by_name(id)?) {
            Some(t) => Some(t),
            None => return Ok(None),
        },
        None => None,
    };
    let teams = match &scope_team {
        Some(t) => vec![t.clone()],
        None => store.teams()?,
    };
    let number = parse_hash_number(query).or_else(|| query.trim_start_matches('#').parse::<i64>().ok());
    let task = if let Some(n) = number {
        let mut found = None;
        for t in &teams {
            if let Some(item) = store.tasks(&t.id)?.into_iter().find(|item| item.number == n) {
                if found.is_some() {
                    anyhow::bail!("Ange projekt för uppgift #{n}.");
                }
                found = Some(item);
            }
        }
        found
    } else {
        find_task_by_text(store, &teams, query)?
    };

    // Pick the project folder used for Git facts.
    let team_for_git = task
        .as_ref()
        .and_then(|t| store.team(&t.team_id).ok())
        .or_else(|| scope_team.clone())
        .or_else(|| {
            store
                .teams()
                .ok()
                .and_then(|ts| ts.into_iter().find(|t| t.name == crate::selfbuild::TEAM_NAME))
        });
    let cwd = match &team_for_git {
        Some(t) => {
            let p = Path::new(&t.project_path).to_path_buf();
            p.is_dir().then_some(p)
        }
        None => crate::selfbuild::find_source(store),
    };
    let facts = cwd.as_deref().map(|c| read_git_facts(c, git)).unwrap_or_default();

    let branch = facts
        .branches
        .iter()
        .find(|b| branch_matches(b.as_str(), task.as_ref(), query))
        .cloned();
    let committed = facts
        .commits
        .iter()
        .find(|c| commit_matches(*c, task.as_ref(), query))
        .map(|(sha, _)| sha.clone());

    // Tested = a passing test result for the exact implemented commit.
    let tested_commit = match (committed.as_deref(), team_for_git.as_ref()) {
        (Some(sha), Some(team)) => crate::org::latest_runner_test(
            store, &team.id, task.as_ref().map(|t| t.id.as_str()),
        )?
        .filter(|v| v.status == VerificationStatus::Pass && commits_match(Some(&v.commit_sha), Some(sha)))
        .map(|v| v.commit_sha),
        _ => None,
    };

    let claimed = task.as_ref().and_then(|t| t.checkout_by.clone());
    let release = running_release_commit(store);
    let state = derive_state(
        task.is_some(),
        task.as_ref().map(|t| t.status),
        claimed.is_some(),
        branch.is_some(),
        committed.as_deref(),
        tested_commit.is_some(),
        release.as_deref(),
        facts.main_commit.as_deref(),
    );
    let Some(state) = state else { return Ok(None) };

    let detail = match state {
        State::Planned => "finns på tavlan, inte påbörjad".to_string(),
        State::InProgress => {
            if claimed.is_some() || task.as_ref().is_some_and(|t| t.status == TaskStatus::Review) {
                "pågår eller i granskning, ingen commit på main".to_string()
            } else if branch.is_some() {
                "branch finns, ingen commit på main".to_string()
            } else {
                "påbörjad, ingen commit på main".to_string()
            }
        }
        State::Implemented => format!(
            "commit {} finns på main, ingen grön fullkörning registrerad",
            short(committed.as_deref().unwrap_or(""))
        ),
        State::Tested => {
            let mut d = format!(
                "commit {} på main har grön fullkörning",
                short(committed.as_deref().unwrap_or(""))
            );
            match &release {
                Some(r) if !facts.main_commit.as_deref().is_some_and(|m| commits_match(Some(r), Some(m))) => {
                    d.push_str(&format!("; release-builden kör {} som inte är main", short(r)));
                }
                Some(_) => d.push_str("; release-builden kör main"),
                None => d.push_str("; release-builden har ingen känd commit"),
            }
            d
        }
        State::Active => format!("release-builden kör main {}", short(facts.main_commit.as_deref().unwrap_or(""))),
    };
    let (team_id, team_name) = if let Some(t) = &task {
        let tm = store.team(&t.team_id).ok();
        (tm.as_ref().map(|x| x.id.clone()), tm.map(|x| x.name).unwrap_or_default())
    } else {
        (team_for_git.as_ref().map(|t| t.id.clone()), team_for_git.as_ref().map(|t| t.name.clone()).unwrap_or_default())
    };
    let subject = match &task {
        Some(t) => format!("#{} {}", t.number, t.title),
        None => query.to_string(),
    };
    Ok(Some(StatusInfo {
        state,
        subject,
        task_id: task.as_ref().map(|t| t.id.clone()),
        task_number: task.as_ref().map(|t| t.number),
        task_title: task.as_ref().map(|t| t.title.clone()),
        task_status: task.as_ref().map(|t| t.status),
        team_id,
        team_name,
        claimed_by: claimed,
        branch,
        main_commit: facts.main_commit,
        commit: committed,
        tested_commit,
        release_commit: release,
        detail,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::org::{OrgVerifiedResult, VerificationKind};
    use crate::model::{new_id, now_ms, Member, PermissionMode, Team};


    fn team_and_task(status: TaskStatus) -> (Store, String, Task, tempfile::TempDir) {
        let tmp = tempfile::tempdir().unwrap();
        let mut s = Store::open_in_memory().unwrap();
        let team = Team {
            id: new_id(),
            name: "alpha".into(),
            description: String::new(),
            project_path: tmp.path().to_string_lossy().to_string(),
            permission_mode: PermissionMode::Auto,
            isolate_plugins: false,
            created_at: 0,
        };
        let lead = Member::new(&team.id, "lead", true);
        s.create_team(&team, &[lead]).unwrap();
        let mut t = s.create_task(&team.id, "Fix the status source", "verified status model", Some("dev"), "lead").unwrap();
        s.set_task_status(&t.id, status).unwrap();
        t = s.task(&t.id).unwrap();
        (s, team.id, t, tmp)
    }

    fn fake_git(main: &str, log: &str, branches: &str) -> impl Fn(&Path, &[String]) -> Result<String> {
        let main = main.to_string();
        let log = log.to_string();
        let branches = branches.to_string();
        move |_cwd: &Path, argv: &[String]| {
            match argv.first().map(String::as_str).unwrap_or("") {
                "rev-parse" => Ok(main.clone()),
                "log" => Ok(log.clone()),
                "for-each-ref" => Ok(branches.clone()),
                other => Err(anyhow::anyhow!("unexpected git command {other}")),
            }
        }
    }

    fn log(entries: &[(&str, &str)]) -> String {
        entries
            .iter()
            .map(|(sha, msg)| format!("{sha}\x1f{msg}\x1f\x1e"))
            .collect()
    }

    #[test]
    fn states_are_exactly_five_and_round_trip() {
        assert_eq!(State::ALL.len(), 5);
        for s in State::ALL {
            assert_eq!(State::parse(s.as_str()), Some(s));
        }
        assert_eq!(State::parse("done"), None);
    }

    #[test]
    fn planned_in_progress_and_no_commit_cannot_be_claimed_implemented() {
        let (s, team, _, _tmp) = team_and_task(TaskStatus::Todo);
        let git = fake_git("main1234567890", "", "");
        let info = status_of_with_git(&s, Some(&team), "#1", &git).unwrap().unwrap();
        assert_eq!(info.state, State::Planned);
        assert!(info.describe().contains("planned"), "{}", info.describe());

        let (s, team, _, _tmp) = team_and_task(TaskStatus::InProgress);
        let info = status_of_with_git(&s, Some(&team), "#1", &git).unwrap().unwrap();
        assert_eq!(info.state, State::InProgress);
        assert!(info.describe().contains("in_progress"), "{}", info.describe());

        // Task in review must not be reported as done/klart.
        let (s, team, _, _tmp) = team_and_task(TaskStatus::Review);
        let info = status_of_with_git(&s, Some(&team), "#1", &git).unwrap().unwrap();
        assert_eq!(info.state, State::InProgress);
        let text = info.describe().to_lowercase();
        assert!(!text.contains("klart") && !text.contains("klar"), "review must not say klart: {text}");
        assert!(text.contains("in_progress"), "{text}");
    }

    #[test]
    fn status_requires_scoped_current_runner_evidence() {
        let (s, team, task, _tmp) = team_and_task(TaskStatus::Done);
        let rev = "b".repeat(40);
        let git = fake_git(&rev, &log(&[(&rev, "Implement #1")]), "main");
        let state = || {
            status_of_with_git(&s, Some(&team), "#1", &git)
                .unwrap()
                .unwrap()
                .state
        };
        let record = |project: &str, item: Option<&str>, status: &str, source: &str, sha: &str| {
            s.conn().execute("INSERT INTO org_verified_results(id,team_id,task_id,kind,commit_sha,branch,status,summary,verified_by,verified_at,origin)
                VALUES(?1,?2,?3,'test',?4,'main',?5,'check','fixture',10,?6)",
                rusqlite::params![new_id(),project,item,sha,status,source]).unwrap();
        };
        record("other", Some(&task.id), "pass", "runner", &rev);
        assert_eq!(state(), State::Implemented, "other team");
        record(&team, None, "pass", "runner", &rev);
        assert_eq!(state(), State::Implemented, "project-wide result");
        record(&team, Some(&task.id), "pass", "mcp", &rev);
        assert_eq!(state(), State::Implemented, "model-generated proof");
        record(&team, Some(&task.id), "pass", "runner", &rev[..7]);
        assert_eq!(state(), State::Implemented, "a prefix is not an exact revision");
        record(&team, Some(&task.id), "pass", "runner", &rev);
        assert_eq!(state(), State::Tested);
        record(&team, Some(&task.id), "fail", "runner", &rev);
        assert_eq!(
            state(),
            State::Implemented,
            "later failure overrides earlier pass"
        );
    }

    #[test]
    fn status_does_not_skip_newer_evidence_for_the_same_task() {
        let (s, team, task, _tmp) = team_and_task(TaskStatus::Done);
        let rev = "b".repeat(40);
        let git = fake_git(&rev, &log(&[(&rev, "Implement #1")]), "main");
        for outcome in ["pass", "fail"] {
            s.conn().execute("INSERT INTO org_verified_results(id,team_id,task_id,kind,commit_sha,branch,status,summary,verified_by,verified_at,origin)
              VALUES(?1,?2,?3,'test',?4,'main',?5,'check','fixture',10,'runner')",
              rusqlite::params![new_id(),team,task.id,rev,outcome]).unwrap();
        }
        let info = status_of_with_git(&s, Some(&team), "#1", &git).unwrap().unwrap();
        assert_eq!(info.state, State::Implemented);
        assert_eq!(info.tested_commit, None);
    }

    #[test]
    fn deployed_without_matching_evidence_is_not_active() {
        let main = "a".repeat(40);
        let release = |tested: bool, commit: &str| {
            derive_state(
                true,
                Some(TaskStatus::Done),
                false,
                false,
                Some(&main),
                tested,
                Some(commit),
                Some(&main),
            )
        };
        assert_eq!(release(false, &main), Some(State::Implemented));
        assert_eq!(release(true, &main[..7]), Some(State::Tested));
        assert_eq!(release(true, &main), Some(State::Active));
        let earlier = "b".repeat(40);
        assert_eq!(
            derive_state(true, Some(TaskStatus::Done), false, false,
                Some(&earlier), true, Some(&main), Some(&main)),
            Some(State::Tested),
            "a passing test for an earlier revision cannot certify a new binary"
        );
    }

    fn project_status_and_roadmap(anton_source: bool) -> (StatusInfo, bool) {
        let (s, team, task, tmp) = team_and_task(TaskStatus::Done);
        if anton_source {
            let app = tmp.path().join("crates/jarvis-app");
            std::fs::create_dir_all(&app).unwrap();
            std::fs::write(app.join("Cargo.toml"), "").unwrap();
        }
        crate::roadmap::execute(&s, "set_roadmap", &serde_json::json!({
            "team":team,"title":"Delivery","milestones":[
                {"title":"Release","acceptance":"Check the running revision",
                 "tasks":[{"team":team,"number":task.number}]}
            ]
        })).unwrap();
        let rev = "f".repeat(40);
        let git = fake_git(&rev, &log(&[(&rev, "Implement #1")]), "main");
        s.conn().execute("INSERT INTO org_verified_results(
            id,team_id,task_id,kind,commit_sha,branch,status,summary,verified_by,verified_at,origin)
            VALUES(?1,?2,?3,'test',?4,'main','pass','check','fixture',10,'runner')",
            rusqlite::params![new_id(),team,task.id,rev]).unwrap();
        record_running_build(&s, &rev.to_ascii_uppercase()).unwrap();
        let info = status_of_with_git(&s, Some(&team), "#1", &git).unwrap().unwrap();
        let map = crate::roadmap::read(&s, &team).unwrap().unwrap();
        let step = &map.milestones[0].tasks[0];
        assert_eq!(step.tested_revision.as_deref(), Some(rev.as_str()));
        (info, step.running)
    }

    #[test]
    fn running_revision_cannot_certify_an_unrelated_project() {
        let (info, on_roadmap) = project_status_and_roadmap(false);
        assert_eq!(info.state, State::Tested);
        assert!(info.release_commit.is_none(), "the desktop stamp belongs to Anton");
        assert!(!on_roadmap);
    }

    #[test]
    fn running_revision_matches_the_same_full_hex_id_on_the_roadmap() {
        let (info, on_roadmap) = project_status_and_roadmap(true);
        assert_eq!(info.state, State::Active);
        assert!(on_roadmap, "the roadmap and task status should agree on the same Git ID");
    }

    #[test]
    fn implemented_tested_and_active_follow_git_and_release_commit() {
        let main = "a".repeat(40);
        let impl_sha = "b".repeat(40);
        let older = "c".repeat(40);
        let (s, team, task, tmp) = team_and_task(TaskStatus::Done);
        let app = tmp.path().join("crates/jarvis-app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("Cargo.toml"), "").unwrap();
        // Commit on main that references #1 (newest first).
        let main_log = log(&[(&main, "docs: later commit"), (&impl_sha, &format!("Implement status source #{}", task.number)), (&older, "old")]);
        let git = fake_git(&main, &main_log, "main\nstatus-source");

        // Implemented: commit on main, no verified pass yet.
        let info = status_of_with_git(&s, Some(&team), "#1", &git).unwrap().unwrap();
        assert_eq!(info.state, State::Implemented, "{info:?}");
        assert_eq!(info.commit.as_deref(), Some(impl_sha.as_str()));

        // Tested: passing test result for that exact commit.
        crate::org::record_verified_result(
            &s,
            &OrgVerifiedResult {
                id: new_id(),
                project_id: None,
                team_id: Some(team.clone()),
                task_id: Some(task.id.clone()),
                kind: VerificationKind::Test,
                commit_sha: impl_sha.clone(),
                origin: "runner".into(),
                commit_author: "fixture".into(),
                branch: "main".into(),
                status: VerificationStatus::Pass,
                summary: "full workspace: 405 passed".into(),
                artifact_path: None,
                verified_by: "QA".into(),
                verified_at: now_ms(),
            },
            Some("ver:status-source-test"),
        )
        .unwrap();
        let info = status_of_with_git(&s, Some(&team), "#1", &git).unwrap().unwrap();
        assert_eq!(info.state, State::Tested, "{info:?}");

        // A release may be staged on disk or left over from an older process.
        s.set_meta("release_commit", &main).unwrap();
        let info = status_of_with_git(&s, Some(&team), "#1", &git).unwrap().unwrap();
        assert_eq!(info.state, State::Tested, "a staged build is not running");
        assert!(info.release_commit.is_none());

        // Running build is older than main: active != implemented; it stays tested.
        s.set_meta("running_build_commit", &older).unwrap();
        let info = status_of_with_git(&s, Some(&team), "#1", &git).unwrap().unwrap();
        assert_eq!(info.state, State::Tested, "older release build must not be active: {info:?}");
        assert_ne!(info.state, State::Active);

        // The current main commit has not been tested for this task.
        s.set_meta("running_build_commit", &main).unwrap();
        let info = status_of_with_git(&s, Some(&team), "#1", &git).unwrap().unwrap();
        assert_eq!(info.state, State::Tested, "a different binary inherited the pass: {info:?}");
        assert_eq!(info.release_commit.as_deref(), Some(main.as_str()));
        assert_eq!(info.tested_commit.as_deref(), Some(impl_sha.as_str()));

        // A release from the exact tested main revision is active.
        let exact = fake_git(&impl_sha, &log(&[(&impl_sha, "Implement #1")]), "main");
        record_running_build(&s, &impl_sha).unwrap();
        let info = status_of_with_git(&s, Some(&team), "#1", &exact).unwrap().unwrap();
        assert_eq!(info.state, State::Active, "{info:?}");
        assert!(info.describe().contains("active"), "{}", info.describe());
        for rollback in [older.as_str(), "unknown"] {
            record_running_build(&s, rollback).unwrap();
            let info = status_of_with_git(&s, Some(&team), "#1", &exact).unwrap().unwrap();
            assert_eq!(info.state, State::Tested, "rollback retained an active badge: {info:?}");
        }
    }

    #[test]
    fn feature_query_uses_git_commit_and_branch_without_a_task() {
        let (s, team, _, _tmp) = team_and_task(TaskStatus::Todo);
        let main = "m".repeat(40);
        let feature_sha = "f".repeat(40);
        let main_log = log(&[(&main, "chore: other"), (&feature_sha, "Voice glossary prompt and conversation mode")]);
        let git = fake_git(&main, &main_log, "main\nfeature-voice-glossary");
        let info = status_of_with_git(&s, Some(&team), "voice glossary", &git).unwrap().unwrap();
        assert_eq!(info.state, State::Implemented, "{info:?}");
        assert!(info.task_id.is_none());

        let git2 = fake_git(&main, "", "main\nfeature-voice-glossary");
        let info = status_of_with_git(&s, Some(&team), "voice glossary", &git2).unwrap().unwrap();
        assert_eq!(info.state, State::InProgress, "{info:?}");
    }

    #[test]
    fn release_metadata_is_read_from_the_release_dir() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(release_commit_from_dir(tmp.path()).is_none());
        std::fs::write(tmp.path().join("build-info.json"), r#"{"commit":"abc1234def"}"#).unwrap();
        assert_eq!(release_commit_from_dir(tmp.path()).as_deref(), Some("abc1234def"));
        let tmp2 = tempfile::tempdir().unwrap();
        std::fs::write(tmp2.path().join("build-commit.txt"), "deadbeef\n").unwrap();
        assert_eq!(release_commit_from_dir(tmp2.path()).as_deref(), Some("deadbeef"));
    }

    #[test]
    fn running_build_commit_meta_wins_and_unknown_is_not_recorded() {
        let (s, _, _, _tmp) = team_and_task(TaskStatus::Todo);
        record_running_build(&s, "unknown").unwrap();
        assert!(s.get_meta("running_build_commit").is_none());
        record_running_build(&s, "1234567890").unwrap();
        assert_eq!(s.get_meta("running_build_commit").as_deref(), Some("1234567890"));
        record_running_build(&s, "unknown").unwrap();
        assert!(running_release_commit(&s).is_none(), "must not inherit a prior process version");
    }
}
