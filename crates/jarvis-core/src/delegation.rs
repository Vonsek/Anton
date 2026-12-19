//! Project handoffs sent by Anton. Reports are addressed to the assistant's
//! inbox. They never become owner-visible messages without a turn by Anton.
use crate::assistant::{self, ID};
use crate::model::*;
use crate::store::Store;
use crate::supervisor::{budget_state, Budget};
use anyhow::{anyhow, ensure, Result};
use rusqlite::params;

pub const REQUEST: &str = "@anton";
pub const RESULT: &str = "@result";
const QUEUE: &str = "anton_start:";
const OWNER_STOPPED: &str = "owner_stopped:";

#[test]
fn first_delegation_rolls_back_the_project_if_its_request_cannot_be_queued() {
    for failure in ["inbox", "wake", "managed"] {
        let root = tempfile::tempdir().unwrap();
        let mut store = Store::open(&root.path().join("test.db")).unwrap();
        let event = match failure {
            "inbox" => "INSERT ON inbox",
            "wake" => "INSERT ON meta WHEN NEW.key GLOB 'anton_start:*'",
            "managed" => "INSERT ON meta WHEN NEW.key GLOB 'anton_managed:*'",
            _ => unreachable!(),
        };
        store.conn().execute_batch(&format!(
            "CREATE TRIGGER reject_handoff BEFORE {event}
             BEGIN SELECT RAISE(ABORT, 'fixture delivery blocked'); END;"
        )).unwrap();
        let roles = ["developer".to_string()];
        let request = "Check the feature";
        let result = delegate(&mut store, "Product", request, Some(&roles));
        assert!(format!("{:#}", result.unwrap_err()).contains("fixture delivery blocked"));
        let workspaces = root.path().join("projects");
        let count = if workspaces.exists() { std::fs::read_dir(&workspaces).unwrap().count() } else { 0 };
        let persisted = store.team_by_name("Product").unwrap().is_some();
        println!("Failed {failure}: persisted={persisted}, workspaces={count}");
        assert!(!persisted, "a rejected handoff published a team without its first task");
        assert_eq!(count, 0, "unused project folder leaked");
        assert!(requested_starts(&store).unwrap().is_empty());

        store.conn().execute_batch("DROP TRIGGER reject_handoff").unwrap();
        delegate(&mut store, "Product", request, Some(&roles)).unwrap();
        let team = store.team_by_name("Product").unwrap().unwrap();
        let lead = store.lead(&team.id).unwrap();
        assert_eq!(store.pending_inbox(&lead.id).unwrap().len(), 1);
        assert_eq!(requested_starts(&store).unwrap(), [team.id]);
        assert_eq!(std::fs::read_dir(&workspaces).unwrap().count(), 1);
    }
}

#[test]
fn flash_only_anton_creates_neon_plan_and_review() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = Store::open(&tmp.path().join("test.db")).unwrap();
    delegate(&mut store, "Coding", "Build the feature", Some(&["developer".into()])).unwrap();
    let team = store.team_by_name("Coding").unwrap().unwrap();
    let lead = store.lead(&team.id).unwrap();
    assert_eq!(lead.provider, Provider::Antigravity);
    assert!(lead.prompt.starts_with(crate::templates::NEON_GATE));
    let developer = store.member_by_name(&team.id,"developer").unwrap().unwrap();
    assert_eq!(developer.model, crate::adaptive::FLASH);
    assert_eq!(store.member_by_name(&team.id,"reviewer").unwrap().unwrap().provider,Provider::Antigravity);
    assert_eq!(store.pending_inbox(&lead.id).unwrap().len(),1);
    assert!(store.pending_inbox(&developer.id).unwrap().is_empty());
}

#[test]
fn coding_staffing_protocol_explains_optional_advisers() {
    let tools = crate::mcp::tool_list();
    let start = tools.as_array().unwrap().iter().find(|t| t["name"] == "start_team").unwrap();
    let description = start["description"].as_str().unwrap();
    for guidance in [assistant::PROTOCOL, description] {
        assert!(guidance.contains("developer") && guidance.contains("adviser"), "{guidance}");
        assert!(!guidance.contains("single role developer"));
    }
}

#[test]
fn coding_staffing_keeps_distinct_requested_specialties_on_flash() {
    use crate::mcp::{call_tool, McpContext};
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("test.db");
    let mut store = Store::open(&db).unwrap();
    assistant::ensure(&mut store, dir.path()).unwrap();
    crate::adaptive::set_default_service(&store, Provider::Codex).unwrap();
    let mut actor = McpContext {
        db,
        team_id: ID.into(),
        member: assistant::NAME.into(),
        approval_timeout: std::time::Duration::from_secs(1),
    };
    let request = json!({
        "team": "Product",
        "text": "Build an accessible dashboard",
        "roles": ["Accessibility", "developer", "reviewer", " ACCESSIBILITY ", "Data analysis"],
    });
    let started = call_tool(&actor, &mut store, "start_team", &request);
    assert_eq!(started["isError"], false, "{started}");
    let team = store.team_by_name("Product").unwrap().unwrap();
    let members = store.members(&team.id).unwrap();
    assert_eq!(members.len(), 5, "two distinct advisers plus lead, developer and reviewer");
    let lead = store.lead(&team.id).unwrap();
    assert!(lead.prompt.starts_with(crate::templates::NEON_GATE));
    assert_eq!(lead.provider, Provider::Codex);
    assert_eq!(store.pending_inbox(&lead.id).unwrap().len(), 1);
    let reviewer = store.member_by_name(&team.id, "reviewer").unwrap().unwrap();
    assert_ne!(lead.id, reviewer.id);
    assert_eq!(reviewer.provider, lead.provider);
    for member in members.iter().filter(|m| !m.is_lead) {
        assert!(store.pending_inbox(&member.id).unwrap().is_empty());
        if member.name != reviewer.name {
            assert_eq!(member.provider, Provider::OpenCode);
            assert_eq!(member.model, crate::adaptive::FLASH);
        }
    }
    for role in ["Accessibility", "Data analysis"] {
        let adviser = members.iter().find(|m| !m.is_lead && m.prompt.contains(role)).unwrap();
        assert_ne!(adviser.name, "developer");
        assert_ne!(adviser.name, "reviewer");
        assert!(lead.prompt.contains(&adviser.name) && lead.prompt.contains(role));
    }
    let repeated = call_tool(&actor, &mut store, "start_team", &request);
    assert_eq!(repeated["isError"], false);
    assert_eq!(store.members(&team.id).unwrap(), members);
    assert_eq!(store.pending_inbox(&lead.id).unwrap().len(), 1);

    actor.team_id = team.id;
    actor.member = lead.name;
    let plan = json!({"title":"Build","description":"Test key navigation.","assignee":"developer"});
    assert_eq!(call_tool(&actor, &mut store, "create_task", &plan)["isError"], false);
    actor.member = "developer".into();
    let submit = json!({"number":1,"status":"review"});
    assert_eq!(call_tool(&actor, &mut store, "update_task", &submit)["isError"], false);
    actor.member = members.iter().find(|m| !m.is_lead && m.prompt.contains("Accessibility")).unwrap().name.clone();
    let approve = json!({"number":1,"status":"done"});
    assert_eq!(call_tool(&actor, &mut store, "update_task", &approve)["isError"], true);
    assert_eq!(store.task_by_number(&actor.team_id, 1).unwrap().status, TaskStatus::Review);
}

#[test]
fn coding_staffing_fits_the_active_limit_without_losing_a_specialty() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("test.db")).unwrap();
    let roles = ["Rust developer", "Accessibility", "Localization", "Design", "Performance"];
    delegate(&mut store, "Product", "Build", Some(&roles.map(String::from))).unwrap();
    let team = store.team_by_name("Product").unwrap().unwrap();
    let members = store.members(&team.id).unwrap();
    let lead = store.lead(&team.id).unwrap();
    let overview = crate::control::execute(&store, &lead, "orchestration_view", &serde_json::json!({})).unwrap();
    let counts: serde_json::Value = serde_json::from_str(&overview).unwrap();
    assert!(counts["active"].as_u64().unwrap() <= counts["limit"].as_u64().unwrap());
    assert_eq!(members.len(), 6);
    let developer = store.member_by_name(&team.id, "developer").unwrap().unwrap();
    assert!(developer.prompt.contains("Rust developer"));
    for role in &roles[1..] {
        assert!(members.iter().any(|m| !m.is_lead && m.prompt.contains(role)), "missing {role}");
    }
}

#[test]
fn anton_flow_repeat_after_restart_reuses_request_and_respects_owner_stop() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("test.db");
    let mut store = Store::open(&db).unwrap();
    let first = delegate(&mut store, "Batch", "Fixa testerna", Some(&["developer".into()])).unwrap();
    let team = store.team_by_name("Batch").unwrap().unwrap();
    let lead = store.lead(&team.id).unwrap();
    let request = store.pending_inbox(&lead.id).unwrap()[0].id.clone();
    assert!(first.contains(&request));
    store.set_meta(&start_key(&team.id), "").unwrap();
    set_owner_stopped(&store, &team.id, true).unwrap();
    drop(store);
    let mut store = Store::open(&db).unwrap();
    let duplicate = delegate(&mut store, "Batch", "  FIXA   testerna ", None).unwrap();
    assert_eq!(store.pending_inbox(&lead.id).unwrap().len(), 1);
    assert!(duplicate.contains(&request) && duplicate.contains("stopped"),"{duplicate}");
    assert!(requested_starts(&store).unwrap().is_empty());
    let other = delegate(&mut store, "Batch", "Fixa bilderna", None).unwrap();
    assert!(!other.contains(&request));
    assert_eq!(store.pending_inbox(&lead.id).unwrap().len(), 2);
    assert!(requested_starts(&store).unwrap().is_empty());
}

pub fn start_key(id: &str) -> String {
    format!("{QUEUE}{id}")
}

pub fn owner_stopped_key(id: &str) -> String {
    format!("{OWNER_STOPPED}{id}")
}

fn owner_stop_flag(store: &Store, id: &str) -> Result<bool> {
    Ok(store.conn().query_row(
        "SELECT EXISTS(SELECT 1 FROM meta WHERE key=?1 AND value='1')",
        [owner_stopped_key(id)], |row| row.get(0),
    )?)
}

pub fn is_owner_stopped(store: &Store, id: &str) -> bool {
    owner_stop_flag(store, id).unwrap_or(true)
}

pub fn can_auto_start(store: &Store, id: &str) -> Result<bool> {
    Ok(!crate::monitor::anton_paused(store)? && !owner_stop_flag(store, id)?)
}

pub fn set_owner_stopped(store: &Store, id: &str, stopped: bool) -> Result<()> {
    store.set_meta(&owner_stopped_key(id), if stopped { "1" } else { "" })
}

pub fn requested_starts(store: &Store) -> Result<Vec<String>> {
    if crate::monitor::anton_paused(store)? { return Ok(Vec::new()); }
    let mut q = store.conn().prepare("SELECT value FROM meta WHERE key GLOB 'anton_start:*' AND value <> ''")?;
    let rows = q.query_map([], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(crate) const ADVICE_ONLY: &str = "[advice-only]";

fn developer_word(word: &str) -> bool {
    matches!(word, "developer" | "coder" | "programmer" | "utvecklare" | "programmerare" | "kodare")
}

fn coding_role(role: &str) -> bool {
    role.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(developer_word)
}

/// Keep one code owner and one independent reviewer. Domain advisers receive
/// work only when the planner asks them a question, never on project creation.
fn coding_roster(store: &Store, id: &str, roles: &[String]) -> Result<Vec<Member>> {
    let mut members = crate::templates::coding_members(store, id)?;
    let mut seen = std::collections::HashSet::new();
    let mut topics = Vec::new();
    for role in roles {
        let topic = role.split_whitespace().collect::<Vec<_>>().join(" ");
        let key = topic.to_lowercase();
        if developer_word(&key)
            || matches!(key.as_str(), "lead" | "team lead" | "planner" | "reviewer" | "planerare" | "granskare")
            || !seen.insert(key)
        {
            continue;
        }
        if coding_role(&topic) {
            let developer = members.iter_mut().find(|m| m.name == "developer")
                .ok_or_else(|| anyhow!("The coding template needs a developer."))?;
            developer.prompt.push_str(&format!("\nImplementation specialty: {topic:?}."));
        } else {
            topics.push(topic);
        }
    }
    if topics.is_empty() {
        return Ok(members);
    }

    let seats = crate::control::LIMIT.saturating_sub(members.len());
    ensure!(seats > 0, "No adviser slots available on this team.");
    let mut directory = Vec::new();
    for (i, topic) in topics.iter().take(seats).enumerate() {
        // Group any remaining topics in the last slot to honor the active limit.
        let scope = if i + 1 == seats { topics[i..].join(", ") } else { topic.clone() };
        let mut adviser = Member::new(id, &format!("adviser-{}", i + 1), false);
        adviser.position = i64::try_from(members.len())?;
        adviser.provider = Provider::OpenCode;
        adviser.model = crate::adaptive::FLASH.into();
        adviser.prompt = format!(
            "{ADVICE_ONLY} Specialty: {scope:?}. Answer the lead's question by send_message to lead. Cite evidence and uncertainty. Do not edit files, claim or change tasks, approve work or contact the owner."
        );
        directory.push(format!("{}: {scope:?}", adviser.name));
        members.push(adviser);
    }
    let lead = members.iter_mut().find(|m| m.is_lead)
        .ok_or_else(|| anyhow!("The coding template needs a planner."))?;
    lead.prompt.push_str("\nUse send_message for focused questions only when needed. These advisers do not own tasks or approve work.\n");
    lead.prompt.push_str(&directory.join("\n"));
    Ok(members)
}

/// Only remove a directory we made exclusively, and only if it is still empty.
struct PendingProject {
    members: Vec<Member>,
    directory: Option<std::path::PathBuf>,
}

impl Drop for PendingProject {
    fn drop(&mut self) {
        if let Some(dir) = self.directory.take() {
            if let Err(error) = std::fs::remove_dir(dir) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("Could not remove unused project directory: {error}");
                }
            }
        }
    }
}

fn prepare(store: &Store, name: &str, roles: &[String]) -> Result<(Team, PendingProject)> {
    ensure!((1..=5).contains(&roles.len()), "Välj en till fem specialister utöver ledaren");
    ensure!(!name.is_empty() && name.chars().count() <= 60 && name.chars().all(|c| c.is_alphanumeric() || " -_".contains(c))
        && !matches!(name.to_lowercase().as_str(), "anton" | "jarvis"), "Välj ett eget projektnamn");
    for role in roles {
        ensure!(!role.trim().is_empty() && role.chars().count() <= 80 && !role.contains(['\n','\r']), "Ange en kort roll per specialist");
    }
    let id = new_id();
    let members = if roles.iter().any(|role| coding_role(role)) {
        coding_roster(store, &id, roles)?
    } else {
        let mut lead = assistant::new_agent(store, &id, "lead", true)?;
        lead.prompt = "You coordinate this project. Carry out Anton's decisions. Assign work to specialists, verify the outcome and return one concrete result using report_to_anton for requests from @anton.".into();
        let mut members = vec![lead];
        for (i, role) in roles.iter().enumerate() {
            let mut specialist = assistant::new_agent(store, &id, &format!("specialist-{}", i + 1), false)?;
            specialist.position = i as i64 + 1;
            specialist.prompt = format!("Specialty: {role}. Follow your lead's scope and report verified outcomes and blockers to the lead.");
            members.push(specialist);
        }
        members
    };
    let base = store.path().parent().ok_or_else(|| anyhow!("Ingen datamapp"))?;
    let projects = base.join("projects");
    std::fs::create_dir_all(&projects)?;
    let dir = projects.join(&id);
    std::fs::create_dir(&dir)?;
    let team = Team {
        id, name: name.into(), description: roles.join(", "), project_path: dir.to_string_lossy().into_owned(),
        permission_mode: PermissionMode::Auto, isolate_plugins: false, created_at: now_ms(),
    };
    Ok((team, PendingProject { members, directory: Some(dir) }))
}

pub fn delegate(store: &mut Store, name: &str, text: &str, roles: Option<&[String]>) -> Result<String> {
    ensure!(!text.trim().is_empty(), "Uppdraget är tomt");
    ensure!(!crate::monitor::anton_paused(store)?, "Automatisk delegering är pausad");
    let name = name.trim();
    let prefs = crate::prefs::Prefs::load(store);
    ensure!(budget_state(store, &prefs) != Budget::Out, "Månadsbudgeten är slut");
    let (team, mut pending) = match (store.team_by_name(name)?, roles) {
        (Some(t), _) if t.id != ID => (t, None),
        (None, Some(roles)) => {
            let (team, project) = prepare(store, name, roles)?;
            (team, Some(project))
        }
        _ => anyhow::bail!("Okänt projekt. Använd list_teams."),
    };
    // Publish a new project only with its first inbox entry and wake request.
    // Replayed handoffs keep their original ID without starting the team twice.
    let tx = rusqlite::Transaction::new_unchecked(
        store.conn(), rusqlite::TransactionBehavior::Immediate,
    )?;
    ensure!(!crate::monitor::anton_paused(store)?, "Automatisk delegering är pausad");
    let current_prefs = crate::prefs::Prefs::load(store);
    ensure!(budget_state(store, &current_prefs) != Budget::Out, "Månadsbudgeten är slut");
    if let Some(project) = &pending {
        Store::create_team_in(&tx, &team, &project.members)?;
        store.set_meta(&format!("anton_managed:{}", team.id), "1")?;
    }
    let outcome = crate::org::route_to_team(
        store, &team.id, REQUEST, text, None, crate::org::DEFAULT_ROUTE_DEDUPE_WINDOW_MS,
    )?;
    let stopped = is_owner_stopped(store, &team.id);
    let response = match outcome {
        crate::org::RouteOutcome::Routed { message, .. } => {
            if !stopped {
                store.set_meta(&start_key(&team.id), &team.id)?;
            }
            format!("Queued request {} for {}.", message.id, team.name)
        }
        crate::org::RouteOutcome::Deduplicated { existing_message_id, .. } => {
            let id = existing_message_id.ok_or_else(|| anyhow!("Det gamla uppdraget saknar meddelande. Inget skickades igen."))?;
            format!("Request {id} for {} already exists. No duplicate was sent.", team.name)
        }
    };
    tx.commit()?;
    if let Some(project) = &mut pending {
        project.directory = None;
    }
    if stopped {
        return Ok(format!("{response} The owner stopped this team manually so it was not started. Tell the owner it is stopped."));
    }
    Ok(format!("{response} Wait for its report. Do not claim completion."))
}

fn result_id(request: &str) -> String {
    format!("result-{request}")
}

/// An ordinary time window cannot tell whether a paused project has ever
/// handled a request. Preserve a pending inbox entry across a long pause. For
/// work already picked up, a newer owner instruction can authorize a repeat.
pub(crate) fn outstanding(store: &Store, team: &str, request: &str) -> Result<bool> {
    Ok(store.conn().query_row(
        "SELECT EXISTS(
            SELECT 1 FROM messages m JOIN inbox i ON i.message_id=m.id
            WHERE m.id=?1 AND m.team_id=?2 AND m.sender=?3
            AND NOT EXISTS (SELECT 1 FROM messages WHERE id=?4 AND team_id=?5 AND sender=?6)
            AND (i.delivered_at IS NULL OR NOT EXISTS (
                SELECT 1 FROM messages newer
                WHERE newer.team_id=?5 AND newer.sender=?7 AND newer.rowid>m.rowid
            ))
        )",
        params![request, team, REQUEST, result_id(request), ID, RESULT, USER],
        |row| row.get(0),
    )?)
}

pub fn report(store: &Store, team: &str, sender: &str, request: &str, text: &str) -> Result<String> {
    ensure!(!text.trim().is_empty() && text.chars().count() <= 3000, "Skriv en kort rapport");
    ensure!(team != ID && store.lead(team)?.name == sender, "Endast projektets ledare får rapportera");
    let me = store.member_by_name(ID, assistant::NAME)?.ok_or_else(|| anyhow!("Anton saknas"))?;
    // Reserve the writer before reading the request. A concurrent supervisor
    // commit would otherwise invalidate the snapshot before the inbox insert.
    let tx = rusqlite::Transaction::new_unchecked(
        store.conn(), rusqlite::TransactionBehavior::Immediate,
    )?;
    let project: String = tx.query_row(
        "SELECT t.name FROM messages m JOIN teams t ON t.id=m.team_id
         WHERE m.id=?1 AND m.team_id=?2 AND m.sender=?3 AND m.recipient=?4",
        params![request, team, REQUEST, sender], |r| r.get(0))?;
    let id = result_id(request);
    let body = format!("Project: {project}. Request: {request}.\n{text}");
    let n = tx.execute("INSERT OR IGNORE INTO messages(id,team_id,sender,recipient,text,created_at)
        VALUES(?1,?2,?3,?4,?5,?6)", params![id, ID, RESULT, assistant::NAME, body, now_ms()])?;
    ensure!(n == 1, "Resultatet är redan skickat");
    tx.execute("INSERT INTO inbox(message_id,member_id,delivered_at) VALUES(?1,?2,NULL)", params![id, me.id])?;
    tx.commit()?;
    Ok("Anton received the result. Do not send it to the owner separately.".into())
}
