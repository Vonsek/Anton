//! Level-0 local answers: responds instantly from SQLite to simple status, task, team
//! and time questions in the Jarvis chat without creating an inbox entry or waking a model.

use crate::model::*;
use crate::store::Store;
use anyhow::Result;
use chrono::{DateTime, Local};

/// Sender name used for instant local answers in the Jarvis chat.
pub const SENDER: &str = "jarvis";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    Time,
    Teams,
    Tasks,
    Status,
}

/// Action / engineering words (Swedish and English) that indicate real work rather than
/// a pure status check. Shared with `quick` so both layers agree on what requires a real turn.
pub const ACTION_WORDS: &[&str] = &[
    "fixa", "bygg", "skapa", "ändra", "lägg", "ta bort", "uppdatera", "implementera",
    "refaktor", "granska", "pusha", "release", "deploy", "installera", "starta", "stoppa",
    "öppna", "skriv", "kör", "testa", "commit", "merge", "kolla", "släpp", "rätta",
    "felsök", "debugga", "undersök", "förklara", "berätta", "hjälp", "kika", "skicka", "ladda", "byt",
    "fix", "build", "create", "add", "remove", "update", "implement", "refactor", "review",
    "push", "install", "start", "stop", "check", "run", "test", "debug", "explain", "help",
];

/// Recognises simple status/time/task/team questions using plain rules.
/// Returns `None` for any real work request so it goes to the lead as usual.
pub fn recognize(text: &str) -> Option<Intent> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 90 {
        return None;
    }
    let lower = trimmed.to_lowercase();

    // "öppna" is also an adjective: "öppna uppgifter" asks for the open tasks.
    let open_tasks = lower.trim_end_matches(['?', '!', '.']).trim() == "öppna uppgifter";
    if !open_tasks && ACTION_WORDS.iter().any(|w| contains_word(&lower, w)) {
        return None;
    }

    // Strip punctuation and polite openings ("hej", "jarvis", "kan du säga", "visa").
    let mut clean: String = lower
        .chars()
        .map(|c| if c.is_alphanumeric() || c.is_whitespace() { c } else { ' ' })
        .collect();
    clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    for prefix in ["hej anton ", "anton ", "hej jarvis ", "jarvis ", "hej ", "kan du visa ", "kan du säga ", "visa ", "säg "] {
        if let Some(rest) = clean.strip_prefix(prefix) {
            clean = rest.trim().to_string();
        }
    }
    if clean.is_empty() {
        return None;
    }

    // Exact whole-phrase matches only so topic-specific questions ("hur går det med röstläget?",
    // "status på bygget och kolla loggarna", "vad är kvar på röstläget?") always go to the lead.

    // Time / date.
    if matches!(
        clean.as_str(),
        "klockan" | "vad är klockan" | "hur mycket är klockan" | "vad är det för tid" | "vilken tid"
            | "datum" | "vilket datum" | "vad är det för datum" | "dagens datum" | "tid"
            | "what time" | "what time is it" | "time"
    ) {
        return Some(Intent::Time);
    }

    // Teams activity.
    if matches!(
        clean.as_str(),
        "vad gör teamen" | "vad gör teamen nu" | "vad gör agenterna" | "vad gör agenterna nu"
            | "vad jobbar teamen med" | "vad jobbar agenterna med" | "vilka team" | "vilka team kör"
            | "vilka team är igång" | "teamstatus" | "what are the teams doing"
    ) {
        return Some(Intent::Teams);
    }

    // Open tasks / remaining work.
    if matches!(
        clean.as_str(),
        "vilka uppgifter" | "vilka uppgifter finns" | "vilka uppgifter finns det"
            | "vilka uppgifter är öppna" | "vilka uppgifter är kvar" | "vad är kvar"
            | "vad är kvar att göra" | "öppna uppgifter" | "uppgifter kvar" | "vad finns att göra"
            | "uppgifter" | "att göra" | "open tasks" | "what tasks" | "tasks"
    ) {
        return Some(Intent::Tasks);
    }

    // General status.
    if matches!(
        clean.as_str(),
        "status" | "status nu" | "hur går det" | "hur går det nu" | "hur är läget" | "läget"
            | "vad händer" | "översikt" | "hur ser det ut" | "all status"
    ) {
        return Some(Intent::Status);
    }

    None
}

/// True when `to` targets the team's lead (either the `"lead"` alias or the lead's member name).
pub fn is_lead_target(store: &Store, team_id: &str, to: &str) -> bool {
    if to.eq_ignore_ascii_case("lead") {
        return true;
    }
    store
        .members(team_id)
        .ok()
        .and_then(|ms| ms.into_iter().find(|m| m.is_lead))
        .map(|lead| lead.name.eq_ignore_ascii_case(to))
        .unwrap_or(false)
}

/// Answers a recognised level-0 question directly from the store, or returns `None`.
pub fn answer(store: &Store, launched: &[String], text: &str) -> Option<String> {
    let intent = recognize(text)?;
    Some(answer_intent_at(store, launched, intent, Local::now()))
}

pub fn answer_intent_at(store: &Store, launched: &[String], intent: Intent, now: DateTime<Local>) -> String {
    match intent {
        Intent::Time => format!("Klockan är {} ({}).", now.format("%H:%M"), now.format("%Y-%m-%d")),
        Intent::Teams => format_teams(store, launched),
        Intent::Tasks => format_tasks(store),
        Intent::Status => format_status(store, launched),
    }
}

/// Answers a recognised level-0 question directly from the store for a specific team,
/// or returns `None`. For the Jarvis team this answers across all teams; for other teams
/// `Tasks` and `Status` focus on that team while `Teams` and `Time` stay global.
pub fn answer_team(store: &Store, launched: &[String], team_id: &str, text: &str) -> Option<String> {
    let intent = recognize(text)?;
    let is_jarvis = store
        .team(team_id)
        .map(|t| crate::selfbuild::is_builders(&t))
        .unwrap_or(false);
    if is_jarvis {
        return Some(answer_intent_at(store, launched, intent, Local::now()));
    }
    let now = Local::now();
    Some(match intent {
        Intent::Time => format!("Klockan är {} ({}).", now.format("%H:%M"), now.format("%Y-%m-%d")),
        Intent::Teams => format_teams(store, launched),
        Intent::Tasks => format_team_tasks(store, team_id),
        Intent::Status => format_team_status(store, launched, team_id),
    })
}

/// If `text` is a level-0 question for a non-Jarvis team, posts the owner's question and an
/// instant quick reply from the team's lead (no inbox entry, no model call).
pub fn try_answer_team(
    store: &Store,
    launched: &[String],
    team_id: &str,
    lead_name: &str,
    text: &str,
) -> Result<Option<String>> {
    let Some(reply) = answer_team(store, launched, team_id, text) else {
        return Ok(None);
    };
    let formatted = crate::quick::format_reply(&reply);
    store.try_interactive_write(|| {
        store.post_display_message(team_id, USER, lead_name, text.trim())?;
        store.post_display_message(team_id, lead_name, USER, &formatted)?;
        Ok(Some(formatted))
    })
}

/// If `text` is a level-0 question or an unambiguous cross-project request, handles it locally
/// using `post_display_message` (no Jarvis lead inbox entry, so the lead is never woken).
/// Returns `Ok(Some(reply))` when handled locally, or `Ok(None)` when the message should go to the lead.
pub fn try_answer_jarvis(store: &Store, launched: &[String], jarvis_team_id: &str, text: &str) -> Result<Option<String>> {
    let direct = crate::assistant::is_direct(jarvis_team_id);
    let to = if direct { crate::assistant::NAME } else { "lead" };
    // A status question needs Anton: he knows the threads and what was said before. So does a request for a project:
    // he starts it if it is off, writes the brief and gets its report.
    let local = answer(store, launched, text).filter(|_| !direct || recognize(text) == Some(Intent::Time));
    if local.is_none() && (direct || !crate::org::has_route_prefix(text)) {
        return Ok(None);
    }
    store.try_interactive_write(|| {
        let reply = if let Some(reply) = local {
            reply
        } else if let Some(outcome) = crate::org::route_request(store, USER, text, Some(jarvis_team_id), None)? {
            if outcome.is_routed() {
                format!("Skickat till {}.", outcome.team_name())
            } else {
                format!("Redan skickat till {} (dubblett hoppades över).", outcome.team_name())
            }
        } else {
            return Ok(None);
        };
        store.post_display_message(jarvis_team_id, USER, to, text.trim())?;
        store.post_display_message(jarvis_team_id, SENDER, USER, &reply)?;
        Ok(Some(reply))
    })
}

fn format_teams(store: &Store, launched: &[String]) -> String {
    let snap = match crate::org::snapshot(store, launched) {
        Ok(snap) => snap,
        Err(_) => return "Kunde inte läsa teamstatus från databasen just nu.".into(),
    };
    if snap.teams.is_empty() {
        return "Det finns inga team ännu.".into();
    }
    let mut lines = Vec::new();
    for team in &snap.teams {
        if !team.launched {
            lines.push(format!("• {}: avstängt", team.team_name));
            continue;
        }
        let mut busy = Vec::new();
        let mut errs = 0usize;
        let mut waiting = 0usize;
        for m in &team.members {
            match m.status {
                RunStatus::Working | RunStatus::Starting => {
                    let act = m.activity.trim();
                    if act.is_empty() {
                        busy.push(m.name.clone());
                    } else {
                        busy.push(format!("{} ({})", m.name, crate::supervisor::one_line(act, 60)));
                    }
                }
                RunStatus::NeedsApproval => waiting += 1,
                RunStatus::Error => errs += 1,
                _ => {}
            }
        }
        let summary = if waiting > 0 {
            format!("väntar på ditt OK ({waiting})")
        } else if !busy.is_empty() {
            format!("jobbar: {}", busy.join(", "))
        } else if errs > 0 {
            format!("{errs} agent{} har fel", if errs == 1 { "" } else { "er" })
        } else {
            "igång, väntar på uppdrag".into()
        };
        lines.push(format!("• {}: {summary}", team.team_name));
    }
    lines.join("\n")
}

fn format_tasks(store: &Store) -> String {
    let teams = store.teams().unwrap_or_default();
    let mut open = Vec::new();
    for team in &teams {
        for t in store.tasks(&team.id).unwrap_or_default() {
            if t.status != TaskStatus::Done {
                let owner = t.assignee.as_deref().map(|a| format!(", {a}")).unwrap_or_default();
                open.push(format!("• [{}] #{} {} ({}{})", team.name, t.number, t.title, t.status.label(), owner));
            }
        }
    }
    if open.is_empty() {
        return "Inga öppna uppgifter kvar just nu.".into();
    }
    let total = open.len();
    let mut out = vec![format!("Öppna uppgifter ({total}):")];
    out.extend(open.into_iter().take(12));
    if total > 12 {
        out.push(format!("… och {} till.", total - 12));
    }
    out.join("\n")
}

fn format_status(store: &Store, launched: &[String]) -> String {
    let snap = match crate::org::snapshot(store, launched) {
        Ok(snap) => snap,
        Err(_) => return "Kunde inte läsa status från databasen just nu.".into(),
    };
    if snap.teams.is_empty() {
        return "Inga team skapade ännu.".into();
    }
    let running = snap.teams.iter().filter(|t| t.launched).count();
    let mut working = Vec::new();
    let mut errors = Vec::new();
    let mut open_tasks = 0usize;
    let mut in_progress = 0usize;
    let mut in_review = 0usize;

    for team in &snap.teams {
        if team.launched {
            for m in &team.members {
                if m.status.is_busy() {
                    let act = m.activity.trim();
                    let desc = if act.is_empty() {
                        format!("{}/{}", team.team_name, m.name)
                    } else {
                        format!("{}/{}: {}", team.team_name, m.name, crate::supervisor::one_line(act, 60))
                    };
                    working.push(desc);
                } else if m.status == RunStatus::Error {
                    errors.push(format!("{}/{}", team.team_name, m.name));
                }
            }
        }
        open_tasks += team.open_tasks();
        in_progress += team.in_progress_tasks;
        in_review += team.review_tasks;
    }
    let perms = store.pending_permissions(None).unwrap_or_default().len();

    let mut lines = vec![format!(
        "Status: {running} av {} team igång, {} agent{} jobbar just nu.",
        snap.teams.len(),
        working.len(),
        if working.len() == 1 { "" } else { "er" }
    )];
    if perms > 0 {
        lines.push(format!("Väntar på ditt OK: {perms} fråg{}.", if perms == 1 { "a" } else { "or" }));
    }
    if !errors.is_empty() {
        lines.push(format!("Fel: {}.", errors.join(", ")));
    }
    if !working.is_empty() {
        for w in working.iter().take(4) {
            lines.push(format!("• {w}"));
        }
        if working.len() > 4 {
            lines.push(format!("• … och {} till", working.len() - 4));
        }
    }
    if open_tasks > 0 {
        lines.push(format!("Uppgifter: {open_tasks} öppna ({in_progress} pågår, {in_review} i granskning)."));
    } else {
        lines.push("Uppgifter: inga öppna uppgifter.".into());
    }
    if !snap.open_blockers.is_empty() {
        let shown: Vec<&str> = snap.open_blockers.iter().take(3).map(|b| b.title.as_str()).collect();
        let suffix = if snap.open_blockers.len() > 3 { " …" } else { "" };
        lines.push(format!("Blockerare ({}): {}{}.", snap.open_blockers.len(), shown.join(", "), suffix));
    }
    if !snap.pending_decisions.is_empty() {
        let shown: Vec<&str> = snap.pending_decisions.iter().take(3).map(|d| d.title.as_str()).collect();
        let suffix = if snap.pending_decisions.len() > 3 { " …" } else { "" };
        lines.push(format!("Beslut väntar ({}): {}{}.", snap.pending_decisions.len(), shown.join(", "), suffix));
    }
    if !snap.latest_verified.is_empty() {
        let shown: Vec<String> = snap
            .latest_verified
            .iter()
            .take(3)
            .map(|v| {
                let short_sha: String = v.commit_sha.chars().take(7).collect();
                let outcome = match v.status {
                    crate::org::VerificationStatus::Pass => "OK",
                    crate::org::VerificationStatus::Fail => "fel",
                };
                format!("{} {} ({})", v.branch, short_sha, outcome)
            })
            .collect();
        lines.push(format!("Senast verifierat: {}.", shown.join(", ")));
    }
    lines.join("\n")
}

fn format_team_tasks(store: &Store, team_id: &str) -> String {
    let mut open = Vec::new();
    for t in store.tasks(team_id).unwrap_or_default() {
        if t.status != TaskStatus::Done {
            let owner = t.assignee.as_deref().map(|a| format!(", {a}")).unwrap_or_default();
            open.push(format!("• #{} {} ({}{})", t.number, t.title, t.status.label(), owner));
        }
    }
    if open.is_empty() {
        return "Inga öppna uppgifter kvar i teamet just nu.".into();
    }
    let total = open.len();
    let mut out = vec![format!("Öppna uppgifter ({total}):")];
    out.extend(open.into_iter().take(12));
    if total > 12 {
        out.push(format!("… och {} till.", total - 12));
    }
    out.join("\n")
}

fn format_team_status(store: &Store, launched: &[String], team_id: &str) -> String {
    let Ok(team) = store.team(team_id) else {
        return format_status(store, launched);
    };
    let on = launched.contains(&team.id);
    let members = store.members(&team.id).unwrap_or_default();
    let tasks = store.tasks(&team.id).unwrap_or_default();
    let open = tasks.iter().filter(|t| t.status != TaskStatus::Done).count();
    let in_progress = tasks.iter().filter(|t| t.status == TaskStatus::InProgress).count();
    let in_review = tasks.iter().filter(|t| t.status == TaskStatus::Review).count();

    if !on {
        return format!("{}: avstängt. Öppna uppgifter: {open}.", team.name);
    }
    let mut working = Vec::new();
    for m in &members {
        let rt = store.runtime(&m.id);
        if rt.status.is_busy() {
            let act = rt.activity.trim();
            if act.is_empty() {
                working.push(m.name.clone());
            } else {
                working.push(format!("{}: {}", m.name, crate::supervisor::one_line(act, 60)));
            }
        }
    }
    let mut lines = vec![if working.is_empty() {
        format!("{}: igång, väntar på uppdrag.", team.name)
    } else {
        format!("{}: {} jobbar just nu ({}).", team.name, working.len(), working.join(", "))
    }];
    if open > 0 {
        lines.push(format!("Uppgifter: {open} öppna ({in_progress} pågår, {in_review} i granskning)."));
    } else {
        lines.push("Uppgifter: inga öppna uppgifter.".into());
    }
    lines.join("\n")
}

fn contains_word(haystack: &str, word: &str) -> bool {
    let mut start = 0;
    while let Some(rel) = haystack[start..].find(word) {
        let idx = start + rel;
        let end = idx + word.len();
        let before_ok = haystack[..idx].chars().next_back().map(|c| !c.is_alphanumeric()).unwrap_or(true);
        let after_ok = haystack[end..].chars().next().map(|c| !c.is_alphanumeric()).unwrap_or(true);
        if before_ok && after_ok {
            return true;
        }
        start = end;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_tasks_is_a_question_not_an_order() {
        assert_eq!(recognize("öppna uppgifter?"), Some(Intent::Tasks));
        assert_eq!(recognize("öppna loggarna"), None);
    }

    #[test]
    fn recognises_level0_questions_and_leaves_real_work_for_lead() {
        assert_eq!(recognize("status"), Some(Intent::Status));
        assert_eq!(recognize("Status?"), Some(Intent::Status));
        assert_eq!(recognize("Hej Jarvis, hur går det?"), Some(Intent::Status));
        assert_eq!(recognize("Hej Anton, hur går det?"), Some(Intent::Status));
        assert_eq!(recognize("Vad gör teamen?"), Some(Intent::Teams));
        assert_eq!(recognize("vilka uppgifter finns?"), Some(Intent::Tasks));
        assert_eq!(recognize("vad är kvar?"), Some(Intent::Tasks));
        assert_eq!(recognize("klockan"), Some(Intent::Time));
        assert_eq!(recognize("Jarvis, vad är klockan?"), Some(Intent::Time));
        assert_eq!(recognize("Anton, vad är klockan?"), Some(Intent::Time));

        // Real tasks and topic-specific questions must NOT be caught by level 0.
        assert_eq!(recognize("Fixa bugg på status-sidan"), None);
        assert_eq!(recognize("Bygg en klocka i sidhuvudet"), None);
        assert_eq!(recognize("Skapa en ny uppgift om röststyrning"), None);
        assert_eq!(recognize("Gör en release nu"), None);
        assert_eq!(recognize("Kan du uppdatera telefonappen?"), None);
        assert_eq!(recognize("hur går det med röstläget?"), None);
        assert_eq!(recognize("status på bygget och kolla loggarna"), None);
        assert_eq!(recognize("vad är kvar på röstläget?"), None);
        assert_eq!(recognize("vilka uppgifter har developer?"), None);
        assert_eq!(recognize("vad gör teamen med telefonappen?"), None);
    }

    #[test]
    fn answers_from_store_without_creating_any_inbox_entry() {
        let mut s = Store::open_in_memory().unwrap();
        let jarvis = Team {
            id: new_id(),
            name: crate::selfbuild::TEAM_NAME.into(),
            description: String::new(),
            project_path: r"R:\Jarvis".into(),
            permission_mode: PermissionMode::Full,
            isolate_plugins: true,
            created_at: now_ms(),
        };
        let lead = Member::new(&jarvis.id, "lead", true);
        let dev = Member::new(&jarvis.id, "developer", false);
        s.create_team(&jarvis, &[lead.clone(), dev.clone()]).unwrap();
        s.update_runtime(&dev.id, |r| {
            r.status = RunStatus::Working;
            r.activity = "Bygger modellrouter".into();
        })
        .unwrap();
        let t = s.create_task(&jarvis.id, "Model router", "", Some("developer"), "lead").unwrap();
        s.set_task_status(&t.id, TaskStatus::InProgress).unwrap();

        let launched = vec![jarvis.id.clone()];

        // Status question answered locally, zero inbox entries created for lead.
        let reply = try_answer_jarvis(&s, &launched, &jarvis.id, "hur går det?").unwrap().expect("handled at level 0");
        assert!(reply.contains("1 av 1 team igång"), "{reply}");
        assert!(reply.contains("Bygger modellrouter"), "{reply}");
        assert!(s.pending_inbox(&lead.id).unwrap().is_empty(), "lead must NOT be woken");
        assert!(s.pending_inbox(&dev.id).unwrap().is_empty());

        let msgs = s.messages(&jarvis.id, 10).unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].from, USER);
        assert_eq!(msgs[0].text, "hur går det?");
        assert_eq!(msgs[1].from, SENDER);
        assert_eq!(msgs[1].to, USER);
        assert_eq!(msgs[1].text, reply);

        // Tasks question lists open tasks cleanly.
        let tasks_reply = try_answer_jarvis(&s, &launched, &jarvis.id, "vilka uppgifter?").unwrap().expect("tasks handled");
        assert!(tasks_reply.contains("Model router"), "{tasks_reply}");
        assert!(s.pending_inbox(&lead.id).unwrap().is_empty(), "still no inbox entry");

        // Non-level-0 message returns None so callers forward it to the lead.
        assert!(try_answer_jarvis(&s, &launched, &jarvis.id, "Lägg till en knapp i menyn").unwrap().is_none());
    }

    #[test]
    fn hur_gar_det_answers_under_500ms_with_org_registry_facts() {
        use crate::org::*;
        let mut s = Store::open_in_memory().unwrap();
        let mut launched = Vec::new();
        let mut jarvis_id = String::new();
        let mut jarvis_lead_id = String::new();

        for i in 0..20 {
            let name = if i == 0 { crate::selfbuild::TEAM_NAME.to_string() } else { format!("Proj-{i}") };
            let team = Team {
                id: new_id(),
                name,
                description: String::new(),
                project_path: format!(r"R:\Proj-{i}"),
                permission_mode: PermissionMode::Auto,
                isolate_plugins: false,
                created_at: now_ms(),
            };
            let lead = Member::new(&team.id, "lead", true);
            let dev = Member::new(&team.id, "dev", false);
            if i == 0 {
                jarvis_id = team.id.clone();
                jarvis_lead_id = lead.id.clone();
            }
            s.create_team(&team, &[lead, dev]).unwrap();
            if i % 2 == 0 {
                launched.push(team.id.clone());
            }
            for j in 0..10 {
                let t = s.create_task(&team.id, &format!("Task {i}-{j}"), "", Some("dev"), "lead").unwrap();
                if j % 3 == 0 {
                    s.set_task_status(&t.id, TaskStatus::InProgress).unwrap();
                }
            }
        }
        sync_teams_to_projects(&s).unwrap();
        record_blocker(
            &s,
            &OrgBlocker {
                id: new_id(),
                project_id: None,
                team_id: Some(jarvis_id.clone()),
                task_id: None,
                title: "Lågt diskutrymme på K:".into(),
                owner: Some("BRAIN".into()),
                severity: BlockerSeverity::High,
                status: BlockerStatus::Open,
                created_at: now_ms(),
                resolved_at: None,
            },
            Some("blk:disk"),
        )
        .unwrap();
        record_decision(
            &s,
            &OrgDecision {
                id: new_id(),
                project_id: None,
                team_id: Some(jarvis_id.clone()),
                title: "Arkivera gamla byggmappar".into(),
                decision: "Flytta till H:".into(),
                rationale: "Frigör K:".into(),
                decided_by: "lead".into(),
                status: DecisionStatus::PendingOwner,
                created_at: now_ms(),
                updated_at: now_ms(),
                expires_at: None,
                payload_hash: String::new(),
                target: String::new(),
                consumed_at: None,
            },
            Some("dec:archive"),
        )
        .unwrap();
        record_verified_result(
            &s,
            &OrgVerifiedResult {
                id: new_id(),
                project_id: None,
                team_id: Some(jarvis_id.clone()),
                task_id: None,
                kind: VerificationKind::Test,
                commit_sha: "da3d4ae12345".into(),
                branch: "main".into(),
                status: VerificationStatus::Pass,
                summary: "org tests green".into(),
                artifact_path: None,
                verified_by: "QA".into(),
                verified_at: now_ms(),
                origin: "runner".into(),
                commit_author: "BRAIN2".into(),
            },
            Some("ver:da3d4ae"),
        )
        .unwrap();

        let started = std::time::Instant::now();
        let reply = try_answer_jarvis(&s, &launched, &jarvis_id, "Hur går det?")
            .unwrap()
            .expect("handled locally");
        let elapsed = started.elapsed();

        assert!(elapsed.as_millis() < 500, "Hur går det? took {} ms", elapsed.as_millis());
        assert!(reply.contains("10 av 20 team igång"), "{reply}");
        assert!(reply.contains("Blockerare (1): Lågt diskutrymme på K:."), "{reply}");
        assert!(reply.contains("Beslut väntar (1): Arkivera gamla byggmappar."), "{reply}");
        assert!(reply.contains("Senast verifierat: main da3d4ae (OK)."), "{reply}");
        assert!(s.pending_inbox(&jarvis_lead_id).unwrap().is_empty());
    }

    #[test]
    fn status_uses_only_actual_test_runs_and_never_resurrects_withdrawn_evidence() {
        let mut s=Store::open_in_memory().unwrap();
        let id=new_id();
        let team=Team {
            id:id.clone(), name:"Test status".into(), project_path:String::new(),
            description:String::new(), permission_mode:PermissionMode::Ask, isolate_plugins:true,created_at:now_ms(),
        };
        s.create_team(&team,&[Member::new(&id,"lead",true)]).unwrap();
        let insert=|name:&str,origin:&str,kind:&str,verdict:&str| {
            s.conn().execute("INSERT INTO org_verified_results(id,team_id,kind,commit_sha,branch,status,summary,verified_by,verified_at,origin)
                               VALUES(?1,?2,?3,'123abcd','main-'||?1,?4,'','fixture',10,?5)",
                              rusqlite::params![name,id,kind,verdict,origin]).unwrap();
        };
        let report=||answer(&s,&[],"Hur går det?").unwrap();
        insert("summary","mcp","test","pass");
        assert!(!report().contains("Senast verifierat"),"a reported result was presented as verified");
        insert("good","runner","test","pass");
        insert("failed","runner","test","fail");
        for (i,(origin,kind)) in [("legacy","test"),("runner","build"),("runner","review"),("mcp","test")].into_iter().enumerate(){
            insert(&format!("other-{i}"),origin,kind,"pass");
            let reply=report();
            assert!(reply.contains("main-failed 123abcd (fel)"),"{reply}");
            assert!(!reply.contains("main-good") && !reply.contains("main-other-"),"{reply}");
        }
        s.conn().execute("INSERT INTO org_retired_tests(result_id) VALUES('failed')",[]).unwrap();
        assert!(!report().contains("Senast verifierat"),"withdrawal must not revive the older pass");
    }

    #[test]
    fn snapshot_db_error_is_reported_not_empty_teams() {
        let s = Store::open_in_memory().unwrap();
        s.conn().execute_batch("DROP TABLE org_events;").unwrap();
        let status = answer(&s, &[], "Hur går det?").unwrap();
        assert!(status.contains("Kunde inte läsa status"), "{status}");
        assert!(!status.contains("Inga team skapade ännu"), "{status}");
        let teams = answer(&s, &[], "Vad gör teamen?").unwrap();
        assert!(teams.contains("Kunde inte läsa teamstatus"), "{teams}");
        assert!(!teams.contains("Det finns inga team ännu"), "{teams}");
    }

    #[test]
    fn try_answer_jarvis_routes_project_request_without_duplicates() {
        let mut s = Store::open_in_memory().unwrap();
        let jarvis = Team {
            id: new_id(),
            name: crate::selfbuild::TEAM_NAME.into(),
            description: String::new(),
            project_path: r"R:\Jarvis".into(),
            permission_mode: PermissionMode::Full,
            isolate_plugins: false,
            created_at: now_ms(),
        };
        let game = Team {
            id: new_id(),
            name: "DemoAtlas".into(),
            description: String::new(),
            project_path: r"R:\DemoAtlas".into(),
            permission_mode: PermissionMode::Auto,
            isolate_plugins: false,
            created_at: now_ms(),
        };
        let j_lead = Member::new(&jarvis.id, "lead", true);
        let g_lead = Member::new(&game.id, "lead", true);
        s.create_team(&jarvis, &[j_lead.clone()]).unwrap();
        s.create_team(&game, &[g_lead.clone()]).unwrap();

        let launched = vec![jarvis.id.clone()];
        let first = try_answer_jarvis(&s, &launched, &jarvis.id, "Skicka till DemoAtlas: fixa skuggor")
            .unwrap()
            .expect("routed locally on explicit positive intent");
        assert!(first.contains("Skickat till DemoAtlas"), "{first}");
        assert!(s.pending_inbox(&j_lead.id).unwrap().is_empty());
        assert_eq!(s.pending_inbox(&g_lead.id).unwrap().len(), 1);

        let dup = try_answer_jarvis(&s, &launched, &jarvis.id, "skicka till DemoAtlas:  fixa   skuggor")
            .unwrap()
            .expect("deduplicated locally");
        assert!(dup.contains("Redan skickat till DemoAtlas"), "{dup}");
        assert_eq!(s.pending_inbox(&g_lead.id).unwrap().len(), 1);

        // Plain mention without explicit routing intent, questions, negation, privacy,
        // and multi-team ambiguity must all stay with Jarvis.
        for stay_with_jarvis in [
            "Fixa skuggor i DemoAtlas",
            "Hur går det för DemoAtlas?",
            "Be DemoAtlas att inte ändra menyn",
            "Skicka till DemoAtlas: det här är privat",
            "Be DemoAtlas jämföra med Jarvis",
            "Skicka till DemoAtlas:",
        ] {
            assert!(
                try_answer_jarvis(&s, &launched, &jarvis.id, stay_with_jarvis)
                    .unwrap()
                    .is_none(),
                "must stay with Jarvis: {stay_with_jarvis}"
            );
        }
        assert_eq!(s.pending_inbox(&g_lead.id).unwrap().len(), 1);
    }

    #[test]
    fn qa_do_not_forward_an_explicitly_private_message() {
        let mut s = Store::open_in_memory().unwrap();
        let jarvis = Team {
            id: new_id(),
            name: crate::selfbuild::TEAM_NAME.into(),
            description: String::new(),
            project_path: r"R:\Jarvis".into(),
            permission_mode: PermissionMode::Full,
            isolate_plugins: false,
            created_at: now_ms(),
        };
        let game = Team {
            id: new_id(),
            name: "Alpha".into(),
            description: String::new(),
            project_path: r"R:\Alpha".into(),
            permission_mode: PermissionMode::Auto,
            isolate_plugins: false,
            created_at: now_ms(),
        };
        let j_lead = Member::new(&jarvis.id, "lead", true);
        let g_lead = Member::new(&game.id, "lead", true);
        s.create_team(&jarvis, &[j_lead.clone()]).unwrap();
        s.create_team(&game, &[g_lead.clone()]).unwrap();

        let launched = vec![jarvis.id.clone()];
        let text = "Skicka inte detta till Alpha. Det här är privat.";
        let reply = try_answer_jarvis(&s, &launched, &jarvis.id, text).unwrap();
        assert!(s.pending_inbox(&g_lead.id).unwrap().is_empty(), "{reply:?}");
    }

    #[test]
    fn qa_do_not_route_to_a_partial_recipient_or_leak_private_text() {
        let mut s = Store::open_in_memory().unwrap();
        let team = Team {
            id: new_id(),
            name: "Alpha".into(),
            description: String::new(),
            project_path: r"R:\Alpha".into(),
            permission_mode: PermissionMode::Auto,
            isolate_plugins: false,
            created_at: now_ms(),
        };
        let lead = Member::new(&team.id, "lead", true);
        s.create_team(&team, &[lead.clone()]).unwrap();
        let mut forwarded = Vec::new();
        for text in [
            "Skicka till Alpha Support: kontrollera kontot",
            "Skicka till Alpha: det här stannar mellan oss.",
            "Skicka till Alpha-test: granska rapporten",
            "Send to Alpha@example.org: review the draft",
            "Skicka till Alpha: det här är privata uppgifter",
            "Skicka till Alpha: detta är bara mellan  oss",
        ] {
            if crate::org::route_request(&s, USER, text, None, None).unwrap().is_some() {
                forwarded.push(text);
            }
        }
        assert!(s.pending_inbox(&lead.id).unwrap().is_empty(), "{forwarded:?}");
    }
}
