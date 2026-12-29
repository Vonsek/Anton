//! Learn from returned work. A review return is reduced to fixed mistake kinds.
//! A kind that repeats within a project becomes a short warning before similar
//! work, and the warning is kept only while it lowers the repeat rate.
//!
//! Agents never read review text through this path. They get the fixed guidance
//! below, so a comment cannot plant instructions in a later prompt.
use crate::model::{now_ms, Member, Task, TaskStatus};
use crate::store::Store;
use anyhow::Result;
use rusqlite::{params, OptionalExtension};
use std::collections::{BTreeMap, HashMap, HashSet};

const WINDOW_MS: i64 = 90 * 86_400_000;
/// One return can be a one-off. Two separate tasks show a pattern.
const MIN_TASKS: usize = 2;
/// Judge a warning only after this many reviewed tasks received it.
const TRIAL: usize = 8;
/// With fewer tasks than this, only a clearly worse result pauses a warning.
const FULL_TRIAL: usize = 30;
const MAX_WARNINGS: usize = 3;

pub struct Kind {
    pub id: &'static str,
    /// Interface label, translated by the desktop app.
    pub label: &'static str,
    guidance: &'static str,
    signs: &'static [&'static str],
}

// The reviewer names the kinds with `returned_for`. The keywords are the fallback.
// ponytail: keyword matching misreads negations and unusual wording. MIN_TASKS and
// the trial limit the damage.
pub const KINDS: &[Kind] = &[
    Kind { id: "missing_test", label: "Missing tests",
        guidance: "Add a test that fails without your change, then show that it passes.",
        signs: &["missing test", "no test", "add a test", "add test", "untested", "test coverage", "regression test",
            "saknar test", "saknas test", "test saknas", "inget test", "lägg till test", "lägg till ett test", "otestad"] },
    Kind { id: "failing_test", label: "Failing tests",
        guidance: "Run the relevant tests on the final version and fix every failure before review.",
        signs: &["test fail", "tests fail", "failing test", "test failure", "test is failing", "tests are failing",
            "testet faller", "testerna faller", "testet misslyckas", "tester misslyckas", "testerna misslyckas"] },
    Kind { id: "build", label: "Build errors and warnings",
        guidance: "Build the final version from a clean state and resolve compiler errors and new warnings.",
        signs: &["not compile", "n't compile", "build fail", "build error", "compile error", "compiler warning", "clippy",
            "kompilerar inte", "bygger inte", "byggfel", "kompileringsfel"] },
    Kind { id: "edge_case", label: "Missed edge cases",
        guidance: "Check empty, missing, duplicate and maximum-size input before review.",
        signs: &["edge case", "corner case", "empty ", "off-by-one", "off by one", "overflow", "boundary",
            "kantfall", "gränsfall", "specialfall", "tom lista", "tomma "] },
    Kind { id: "error_handling", label: "Unhandled errors",
        guidance: "Handle each failure path. Report errors instead of ignoring them, and keep the user's data.",
        signs: &["error handling", "unwrap", "panic", "swallow", "ignored error", "ignores the error", "unhandled",
            "felhantering", "kraschar", "sväljer fel"] },
    Kind { id: "scope", label: "Unrelated changes",
        guidance: "Change only what the task asks for. Remove unrelated edits from the diff before review.",
        signs: &["unrelated", "out of scope", "outside the scope", "scope creep", "unrequested",
            "orelatera", "utanför uppgiften", "hör inte till uppgiften"] },
    Kind { id: "incomplete", label: "Incomplete work",
        guidance: "Go through every requirement in the task and confirm each one in the result before review.",
        signs: &["incomplete", "not implemented", "acceptance criteria", "missing requirement", "still missing",
            "ofullständig", "inte implementerat", "inte klart", "kravet saknas", "krav saknas"] },
    Kind { id: "security", label: "Security problems",
        guidance: "Validate untrusted input and permissions, and keep secrets out of code, logs and messages.",
        signs: &["injection", "credential", "api key", "secret", "path traversal", "permission check", "vulnerab",
            "säkerhetshål", "säkerhetsproblem", "hemlighet", "api-nyckel"] },
    Kind { id: "concurrency", label: "Freezes and race conditions",
        guidance: "Keep slow work off the interface thread, and test the change while another process holds the lock.",
        signs: &["race condition", "deadlock", "concurrent", "ui thread", "blocks the ui", "freezes", "lock contention",
            "kapplöpning", "låser gränssnittet", "fryser"] },
    Kind { id: "outdated_branch", label: "Conflicts with the main branch",
        guidance: "Bring your branch up to date with the main branch, resolve conflicts and rerun the tests before review.",
        signs: &["rebase", "merge conflict", "conflicts with main", "conflicts in ", "behind main",
            "mergekonflikt", "konflikt med main"] },
    Kind { id: "wrong_text", label: "Wrong or damaged text",
        guidance: "Check that interface text and documentation match the behavior, and that special characters survived the edit.",
        signs: &["mojibake", "u+fffd", "encoding damage", "corrupted utf-8", "typo", "outdated doc", "docs still say",
            "stavfel", "trasiga tecken", "fel text"] },
];

/// Written by reviewers that leave the task's status alone, which most of them do.
const RETURNED: &[&str] = &["changes needed", "changes required", "changes requested", "not approved", "verdict: fail",
    "ändringar krävs", "ändringar behövs", "inte godkänd", "underkänd"];

/// Whether a comment opens with a return (`Some(true)`) or an approval (`Some(false)`). The first
/// clear verdict decides. "No further changes needed" and "not approved yet" are neither.
fn verdict(text: &str) -> Option<bool> {
    let head = text.chars().take(600).collect::<String>().to_lowercase();
    let find = |phrases: &[&str], negations: &[&str]| phrases.iter().flat_map(|phrase| head.match_indices(phrase))
        .filter(|(at, _)| {
            let before = &head[..*at];
            !before.ends_with(char::is_alphanumeric)
                && !before.rsplit(['.', ',', ';', ':', '\n']).next().unwrap_or_default()
                    .split_whitespace().rev().take(3).any(|word| negations.contains(&word))
        }).map(|(at, _)| at).min();
    let returned = find(RETURNED, &["no", "inga", "all", "alla", "without", "utan"]);
    let approved = find(&["approve", "godkänd", "godkänn"], &["not", "inte", "ej", "cannot", "can't", "until", "before", "innan"]);
    match (returned, approved) {
        (Some(returned), Some(approved)) => Some(returned < approved),
        (Some(_), None) => Some(true),
        (None, Some(_)) => Some(false),
        (None, None) => None,
    }
}

/// Members whose job is to judge others. They may hold the task during review.
fn grades(member: &str) -> bool {
    let name = member.to_lowercase();
    name.split(|c: char| !c.is_alphanumeric())
        .any(|part| part == "qa" || part.starts_with("review") || part.ends_with("reviewer") || part.starts_with("gransk"))
}

/// Whoever did the work may no longer hold it, so only these can grade it.
fn may_grade(store: &Store, task: &Task, actor: &str) -> Result<bool> {
    let own = task.assignee.as_deref().is_some_and(|name| name.eq_ignore_ascii_case(actor));
    Ok(grades(actor) || !own && store.member_by_name(&task.team_id, actor)?.is_some_and(|member| member.is_lead))
}

/// Runs inside the transaction that saves the comment. `comment` is its row and time. `reasons` are the kinds the
/// reviewer named. Without them only a clear verdict counts, matched by keywords.
pub(crate) fn observe_comment(store: &Store, task: &Task, actor: &str, comment: (i64, i64), text: &str, reasons: Option<&[String]>) -> Result<()> {
    let kinds: Vec<&str> = match reasons {
        Some(reasons) => {
            if let Some(unknown) = reasons.iter().find(|id| !KINDS.iter().any(|kind| kind.id == id.as_str())) {
                anyhow::bail!("Unknown reason {unknown}. Use: {}", KINDS.iter().map(|k| k.id).collect::<Vec<_>>().join(", "));
            }
            if !may_grade(store, task, actor)? { return Ok(()); }
            KINDS.iter().map(|kind| kind.id).filter(|id| reasons.iter().any(|reason| reason == id)).collect()
        }
        None if grades(actor) => match verdict(text) {
            Some(true) => classify(text).iter().map(|kind| kind.id).collect(),
            Some(false) => Vec::new(),
            None => return Ok(()),
        },
        None => return Ok(()),
    };
    record(store, task, comment, &kinds)
}

/// Learn once from the reviews that were written before this feature existed. Runs with the
/// upgrade, or later if that attempt failed. Forgetting lessons does not bring them back.
pub(crate) fn learn_from_history(store: &Store) -> Result<()> {
    const DONE: &str = "lessons_from_history";
    if store.get_meta(DONE).is_some() {
        return Ok(());
    }
    let tx = rusqlite::Transaction::new_unchecked(store.conn(), rusqlite::TransactionBehavior::Immediate)?;
    if store.get_meta(DONE).is_some() {
        return Ok(());
    }
    let comments = tx.prepare(
        "SELECT c.rowid,c.task_id,c.author,c.text,c.created_at FROM task_comments c JOIN tasks t ON t.id=c.task_id
         WHERE c.created_at>=?1 ORDER BY c.rowid")?
        .query_map([now_ms() - WINDOW_MS], |r| Ok((r.get(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get(4)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (row, task, author, text, at) in comments {
        observe_comment(store, &store.task(&task)?, &author, (row, at), &text, None)?;
    }
    store.set_meta(DONE, "1")?;
    tx.commit()?;
    Ok(())
}

/// The row without a kind is the round itself, the denominator for the repeat rate.
fn record(store: &Store, task: &Task, (comment, at): (i64, i64), kinds: &[&str]) -> Result<()> {
    let mut add = store.conn().prepare_cached(
        "INSERT INTO review_outcomes(team_id,task_id,kind,comment,at) VALUES(?1,?2,?3,?4,?5)")?;
    for kind in std::iter::once(None).chain(kinds.iter().map(Some)) {
        add.execute(params![task.team_id, task.id, kind, comment, at])?;
    }
    Ok(())
}

fn classify(text: &str) -> Vec<&'static Kind> {
    let text = text.to_lowercase();
    KINDS.iter().filter(|kind| kind.signs.iter().any(|sign| text.contains(sign))).collect()
}

/// The author name of the owner's own board changes.
pub(crate) const OWNER: &str = "user";

/// Runs inside the transaction that ends a review round. Comments already recorded
/// by `observe_comment` are not judged again.
pub(crate) fn observe(store: &Store, next: &Task, actor: &str) -> Result<()> {
    let old = store.task(&next.id)?;
    if old.status != TaskStatus::Review || next.status == TaskStatus::Review {
        return Ok(());
    }
    let db = store.conn();
    let returned = next.status != TaskStatus::Done;
    // The person who did the work cannot grade it. The owner decides on the board.
    if actor != OWNER && !may_grade(store, &old, actor)? {
        return Ok(());
    }
    let seen: i64 = db.query_row(
        "SELECT COALESCE(MAX(comment),0) FROM review_outcomes WHERE task_id=?1", [&old.id], |r| r.get(0))?;
    let feedback: Option<(i64, String)> = db.query_row(
        "SELECT rowid,text FROM task_comments WHERE task_id=?1 AND author=?2 AND rowid>?3 ORDER BY rowid DESC LIMIT 1",
        params![old.id, actor, seen], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    let (comment, text) = feedback.unwrap_or((seen, String::new()));
    let kinds: Vec<&str> = if returned { classify(&text).iter().map(|kind| kind.id).collect() } else { Vec::new() };
    record(store, &old, (comment, now_ms()), &kinds)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rate {
    pub repeated: usize,
    pub tasks: usize,
}

impl Rate {
    fn add(&mut self, repeated: bool) {
        self.tasks += 1;
        self.repeated += usize::from(repeated);
    }
}

#[derive(Clone, Debug)]
pub struct Lesson {
    pub id: &'static str,
    pub label: &'static str,
    guidance: &'static str,
    /// Separate tasks returned for this reason.
    pub seen: usize,
    pub with: Rate,
    pub without: Rate,
}

impl Lesson {
    pub fn new(kind: &Kind, seen: usize, with: Rate, without: Rate) -> Self {
        Self { id: kind.id, label: kind.label, guidance: kind.guidance, seen, with, without }
    }

    /// Paused once a full trial shows no improvement, or a short one is clearly worse.
    /// Old results leave the window, so a paused lesson gets another chance if the
    /// problem persists.
    pub fn active(&self) -> bool {
        self.with.tasks < TRIAL
            || self.without.tasks == 0
            || self.with.repeated * self.without.tasks < self.without.repeated * self.with.tasks
            // Very large counts give NaN, which must not pause anything.
            || self.with.tasks < FULL_TRIAL && !matches!(self.chance_of_worse(), chance if chance < 0.15)
    }

    /// The chance of at least this many repeats with the warning if it made no
    /// difference (one-sided Fisher exact test).
    fn chance_of_worse(&self) -> f64 {
        let choose = |n: usize, k: usize| (0..k).fold(1., |all, i| all * (n - i) as f64 / (i + 1) as f64);
        let (with, without) = (self.with.tasks, self.without.tasks);
        let repeated = self.with.repeated + self.without.repeated;
        (self.with.repeated.max(repeated.saturating_sub(without))..=with.min(repeated))
            .map(|n| choose(with, n) * choose(without, repeated - n)).sum::<f64>()
            / choose(with + without, repeated)
    }

    pub fn measured(&self) -> bool {
        self.with.tasks >= TRIAL && self.without.tasks > 0
    }
}

/// Everything learned about one project, most frequent first.
pub fn learned(store: &Store, team: &str) -> Result<Vec<Lesson>> {
    learned_at(store, team, now_ms())
}

#[derive(Clone, Copy)]
struct ReviewPoint {
    at: i64,
    id: i64,
}

struct Warning {
    at: i64,
    last_review_id: Option<i64>,
}

impl Warning {
    /// A waiting writer can publish the warning after a review with a later timestamp.
    /// A delayed import can publish an older review after the warning.
    fn applies_to(&self, review: ReviewPoint) -> Option<bool> {
        match self.last_review_id {
            Some(last) => Some(review.id > last && review.at >= self.at),
            None if review.at == self.at => None,
            None => Some(review.at > self.at),
        }
    }
}

fn learned_at(store: &Store, team: &str, now: i64) -> Result<Vec<Lesson>> {
    let since = now - WINDOW_MS;
    let mut rounds: HashMap<String, Vec<ReviewPoint>> = HashMap::new();
    let mut found: HashMap<String, Vec<(String, ReviewPoint)>> = HashMap::new();
    let mut query = store.conn().prepare_cached(
        "SELECT task_id,kind,at,id FROM review_outcomes WHERE team_id=?1 AND at>=?2 ORDER BY id")?;
    let mut rows = query.query(params![team, since])?;
    while let Some(row) = rows.next()? {
        let task = row.get(0)?;
        let point = ReviewPoint { at: row.get(2)?, id: row.get(3)? };
        match row.get::<_, Option<String>>(1)? {
            Some(kind) => found.entry(kind).or_default().push((task, point)),
            None => rounds.entry(task).or_default().push(point),
        }
    }
    let mut given: HashMap<String, HashMap<String, Warning>> = HashMap::new();
    let mut query = store.conn().prepare_cached(
        "SELECT kind,task_id,at,last_review_id FROM lessons_given WHERE team_id=?1 AND at>=?2")?;
    let mut rows = query.query(params![team, since])?;
    while let Some(row) = rows.next()? {
        let warning = Warning { at: row.get(2)?, last_review_id: row.get(3)? };
        given.entry(row.get(0)?).or_default().insert(row.get(1)?, warning);
    }
    let mut lessons = Vec::new();
    for kind in KINDS {
        let Some(findings) = found.get(kind.id) else { continue };
        let seen = findings.iter().map(|(task, _)| task).collect::<HashSet<_>>().len();
        if seen < MIN_TASKS {
            continue;
        }
        let warned = given.get(kind.id);
        let (mut with, mut without) = (Rate::default(), Rate::default());
        for (task, reviews) in &rounds {
            let warning = warned.and_then(|tasks| tasks.get(task));
            let applies = |point| warning.map_or(Some(false), |w| w.applies_to(point));
            let hit = |after: bool| findings.iter()
                .any(|(id, point)| id == task && applies(*point) == Some(after));
            // Count a task once per side, even when publication and clock order disagree.
            if reviews.iter().any(|point| applies(*point) == Some(false)) { without.add(hit(false)); }
            if reviews.iter().any(|point| applies(*point) == Some(true)) { with.add(hit(true)); }
        }
        lessons.push(Lesson::new(kind, seen, with, without));
    }
    lessons.sort_by_key(|lesson| std::cmp::Reverse(lesson.seen));
    Ok(lessons)
}

pub fn all(store: &Store) -> Result<BTreeMap<String, Vec<Lesson>>> {
    let mut teams = BTreeMap::new();
    for team in store.teams()? {
        let lessons = learned(store, &team.id)?;
        if !lessons.is_empty() {
            teams.insert(team.id, lessons);
        }
    }
    Ok(teams)
}

/// Start over for one project. Reviews, comments and the event log are kept.
pub fn forget(store: &Store, team: &str) -> Result<()> {
    store.retry_write(|| {
        let tx = rusqlite::Transaction::new_unchecked(store.conn(), rusqlite::TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM review_outcomes WHERE team_id=?1", [team])?;
        tx.execute("DELETE FROM lessons_given WHERE team_id=?1", [team])?;
        tx.commit()?;
        Ok(())
    })
}

/// Warnings for the member doing the task. The first delivery per task is recorded, because that is
/// what the later review is compared against. Work already handed in was done without the warning.
pub(crate) fn brief(store: &Store, member: &Member, task: &Task) -> Result<String> {
    if grades(&member.name) || task.status == TaskStatus::Done || task.assignee.as_deref() != Some(member.name.as_str()) {
        return Ok(String::new());
    }
    let lessons: Vec<_> = learned(store, &task.team_id)?.into_iter()
        .filter(Lesson::active).take(MAX_WARNINGS).collect();
    if lessons.is_empty() {
        return Ok(String::new());
    }
    let mut text = String::from("\n# Lessons from earlier reviews in this project\nWork here was returned for these reasons more than once. Check them before you ask for review.\n");
    for lesson in &lessons {
        text.push_str("- ");
        text.push_str(lesson.guidance);
        text.push('\n');
    }
    if task.status == TaskStatus::Review {
        return Ok(text);
    }
    let known: HashSet<String> = store.conn()
        .prepare_cached("SELECT kind FROM lessons_given WHERE task_id=?1")?
        .query_map([&task.id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    let now = now_ms();
    for lesson in lessons.iter().filter(|lesson| !known.contains(lesson.id)) {
        store.retry_write(|| {
            // Read the last outcome in the same write so a review cannot land between the two.
            store.conn().execute(
                "INSERT OR IGNORE INTO lessons_given(task_id,kind,team_id,at,last_review_id)
                 SELECT ?1,?2,?3,?4,COALESCE(MAX(id),0) FROM review_outcomes WHERE task_id=?1",
                params![task.id, lesson.id, task.team_id, now])?;
            Ok(())
        })?;
    }
    Ok(text)
}

#[cfg(test)]
mod tests;
