//! Runtime operations shared by Anton, project leads and the scheduler.
//! The caller is authenticated by the MCP transport. No read opens a project folder.
use crate::{assistant, model::*, org, store::Store};
use anyhow::{bail, ensure, Result};
use rusqlite::OptionalExtension;
use serde_json::{json, Value};

const READS: &[(&str, &str)] = &[
    (
        "anton_team_overview",
        "Runtime status, configured engines, session presence and error category",
    ),
    (
        "anton_team_config",
        "Permission mode and configured models. Never returns credentials",
    ),
    (
        "anton_team_tasks",
        "Board state with task titles, assignees and current checkout holders",
    ),
    (
        "anton_member_log",
        "What one member does now or waits for, and the kinds and times of its latest events. Their text is withheld",
    ),
    (
        "anton_team_costs",
        "Recorded tokens by member and active budget usage",
    ),
    (
        "anton_health",
        "Team status, activity and pending permission counts",
    ),
];
const OPS: &[(&str, &str)] = &[
    (
        "orchestration_view",
        "Inspect roster and latest coordination events",
    ),
    (
        "agent_create",
        "Add one stopped specialist. Supply member and role",
    ),
    ("agent_start", "Allow a specialist to take queued work"),
    (
        "agent_stop",
        "Pause a specialist without discarding history",
    ),
    ("agent_reshape", "Change a stopped specialist's role only"),
    (
        "agent_retire",
        "Permanently retire a stopped specialist while preserving history",
    ),
];
pub(crate) const LIMIT: usize = 6;
const MAX_ROSTER: usize = 30;

pub fn schemas(direct: bool, lead: bool) -> Vec<Value> {
    if !direct && !lead {
        return vec![];
    }
    OPS.iter()
        .chain(READS.iter().filter(|_| direct))
        .map(|(name, desc)| {
            let mut props = json!({"member":{"type":"string"},"role":{"type":"string"}});
            if *name == "agent_create" {
                props["advice_only"] = json!({
                    "type":"boolean",
                    "description":"Set true for a read-only adviser. Anton forwards the final answer to the lead. Omit for a regular worker."
                });
            }
            if direct {
                props["team"] = json!({"type":"string","description":"Exact project name or ID"});
            }
            json!({"name":name,"description":desc,"inputSchema":{
                "type":"object","properties":props,"additionalProperties":false,
                "required": if direct {vec!["team"]} else {Vec::<&str>::new()}
            }})
        })
        .collect()
}

pub fn handles(name: &str) -> bool {
    READS.iter().chain(OPS.iter()).any(|(n, _)| name == *n)
}

pub fn key(id: &str) -> String {
    format!("agent_state:{id}")
}
pub fn state(s: &Store, id: &str) -> Result<String> {
    Ok(s.conn()
        .query_row("SELECT value FROM meta WHERE key=?1", [key(id)], |r| {
            r.get(0)
        })
        .optional()?
        .unwrap_or_else(|| "active".into()))
}

/// The members of a team whose state has been set, by their IDs.
pub fn states(s: &Store, team: &str) -> Result<std::collections::HashMap<String, String>> {
    let mut rows = s.conn().prepare_cached(
        "SELECT m.id,x.value FROM members m JOIN meta x ON x.key='agent_state:'||m.id WHERE m.team_id=?1",
    )?;
    let states = rows.query_map([team], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    Ok(states)
}

fn active(s: &Store, team: &str) -> Result<usize> {
    let mut count = 0;
    for m in s.members(team)? {
        if state(s, &m.id)? == "active" {
            count += 1;
        }
    }
    Ok(count)
}

fn error_category(error: &str) -> &'static str {
    let text = error.to_lowercase();
    if text.contains("timeout") || text.contains("timed out") {
        "timeout"
    } else if text.contains("overload") {
        "overloaded"
    } else if text.contains("context") {
        "context"
    } else if text.contains("limit") {
        "limit"
    } else {
        "[dold]"
    }
}

fn clock(at: i64) -> String {
    chrono::DateTime::from_timestamp_millis(at).map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()
}

/// What a member does now or waits for, in the app's own words. Its activity can hold a command or a file name, so that
/// is only shown when it is one of the app's reasons for waiting.
fn why(s: &Store, t: &Team, m: &Member, rt: &MemberRuntime, refused: bool) -> Result<String> {
    let state = state(s, &m.id)?;
    let asked = s.pending_permissions(Some(&t.id))?.iter().filter(|p| p.member == m.name).count();
    let unread = s.pending_inbox(&m.id)?.len();
    // The pause only holds back projects that do not run already.
    Ok(if rt.status == RunStatus::Offline && crate::monitor::anton_paused(s)? {
        "The owner has paused Anton.".into()
    } else if crate::delegation::is_owner_stopped(s, &t.id) {
        "The owner has stopped the project.".into()
    } else if state != "active" {
        format!("The member is {}.", state.replace('_', " "))
    } else if asked > 0 {
        format!("Waits for the owner to answer {asked} permission questions.")
    } else if rt.status.is_busy() {
        "Works on a turn now.".into()
    } else if rt.status == RunStatus::Error {
        format!("The last turn failed ({}). {unread} unread messages.", rt.last_error.as_deref().map_or("unknown", error_category))
    } else if rt.status == RunStatus::Paused {
        format!("Paused. {unread} unread messages.")
    } else if crate::supervisor::Waiting::of(rt).is_some() || crate::supervisor::accounts::is_waiting(&rt.activity) {
        format!("{} ({unread} unread messages)", crate::threads::reason(rt, refused))
    } else if rt.status == RunStatus::Offline {
        format!("The project is not running. {unread} unread messages.")
    } else if unread > 0 {
        format!("Has {unread} unread messages and has not started on them yet.")
    } else {
        "Has nothing unread. It does nothing until somebody writes to it.".into()
    })
}

/// `caller` has the service that runs this turn. It decides what may be read.
fn inspect(s: &Store, caller: &Member, t: &Team, op: &str, member: &str) -> Result<Value> {
    let mut rows = vec![];
    let refused = crate::service_rules::Access::of(s, caller).check(t).is_err();
    match op {
        "anton_member_log" => {
            let Some(m) = s.member_by_name(&t.id, member)? else { bail!("Okänd medlem") };
            let last = s.conn().prepare_cached("SELECT created_at,kind FROM logs WHERE team_id=?1 AND member=?2 ORDER BY id DESC LIMIT 8")?
                .query_map([&t.id, &m.name], |r| Ok(json!({"at":clock(r.get(0)?),"kind":r.get::<_, String>(1)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
            let rt = s.runtime(&m.id);
            rows.push(json!({"member":m.name,"runtime":rt.status.as_str(),"since":clock(rt.updated_at),"turns":rt.turns,"why":why(s, t, &m, &rt, refused)?,
                "text":"[dold]","last_first":last}));
        }
        "anton_team_tasks" => {
            let access = crate::service_rules::Access::of(s, caller);
            for task in s.tasks(&t.id)? {
                let shown = access.check_task(t, Some(&task.id)).is_ok() && !crate::brain::withheld(caller, &task.title);
                rows.push(json!({"task":task.number,"title":if shown { task.title.as_str() } else { "[withheld]" },"state":task.status.as_str(),
                    "assignee":task.assignee,"holder":task.checkout_by,"since":task.checkout_at}));
            }
        }
        "anton_team_costs" => {
            let mut query=s.conn().prepare("SELECT member,SUM(input_tokens),SUM(output_tokens) FROM turn_usage WHERE team_id=?1 GROUP BY member")?;
            for row in query.query_map([&t.id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })? {
                let (name, input, output) = row?;
                rows.push(json!({"member":name,"input":input,"output":output}));
            }
            let mut q=s.conn().prepare("SELECT metric,used_val,limit_val FROM org_budgets WHERE scope_type='team' AND scope_id=?1 AND (window_start=0 OR window_start<=?2) AND (window_end=0 OR window_end>?2)")?;
            for row in q.query_map(rusqlite::params![t.id, now_ms()], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, f64>(1)?,
                    r.get::<_, f64>(2)?,
                ))
            })? {
                let (metric, used, limit) = row?;
                rows.push(json!({"metric":metric,"used":used,"limit":limit}));
            }
        }
        _ => {
            for m in s.members(&t.id)? {
                let r = s.runtime(&m.id);
                rows.push(
                    json!({"member":m.name,"lead":m.is_lead,"state":state(s,&m.id)?,
                "advice_only":crate::delegation::advice_only(&m),
                "provider":m.provider.as_str(),"model":m.model,"effort":m.effort.as_str(),
                "runtime":r.status.as_str(),"session":r.session_id.is_some(),
                "error":r.last_error.as_deref().map(error_category),"turns":r.turns,
                "waits":crate::threads::held(&r).then(|| crate::threads::reason(&r, refused))}),
                );
            }
        }
    }
    let audit: Vec<_> = org::events_for_team(s, &t.id, 20)?
        .into_iter()
        .filter(|e| e.event_type.starts_with("orchestration."))
        .map(|e| json!({"event":e.event_type,"at":e.created_at}))
        .collect();
    Ok(
        json!({"team":t.name,"rows":rows,"active":active(s,&t.id)?,"limit":LIMIT,
        "mode":t.permission_mode.as_str(),"pending":s.pending_permissions(Some(&t.id))?.len(),"audit":audit}),
    )
}

fn change(s: &Store, t: &Team, op: &str, name: &str, role: &str, advice_only: bool) -> Result<Value> {
    ensure!(!crate::monitor::anton_paused(s)?, "Anton är pausad");
    if matches!(op, "agent_create" | "agent_reshape") {
        ensure!(
            !role.is_empty() && role.chars().count() <= 1200,
            "Skriv en kort rollbeskrivning"
        );
    }
    let prompt = |restricted| {
        if restricted { crate::delegation::adviser_prompt(role) } else { role.to_owned() }
    };
    let m = if op == "agent_create" {
        ensure!(
            s.members(&t.id)?.len() < MAX_ROSTER,
            "Teamets medlemsgräns är nådd"
        );
        let coding = crate::adaptive::managed(&s.lead(&t.id)?.prompt);
        let mut m = if coding {
            let mut specialist = Member::new(&t.id, name, false);
            (specialist.provider, specialist.model) = crate::adaptive::worker(s, &t.name, &t.project_path);
            specialist
        } else {
            assistant::new_agent(s, &t.id, name, false)?
        };
        ensure!(
            coding || m.provider == Provider::OpenCode
                && (m.model == crate::adaptive::FLASH || m.model == "deepseek/deepseek-flash"),
            "Konfigurera ett DeepSeek-konto innan automatisk bemanning"
        );
        m.position = i64::try_from(s.members(&t.id)?.len())?;
        m.prompt = prompt(advice_only);
        s.add_member(&m)?;
        m
    } else {
        s.member_by_name(&t.id, name)?
            .ok_or_else(|| anyhow::anyhow!("Okänd medlem"))?
    };
    ensure!(!m.is_lead, "Ledaren kan inte ändras här");
    ensure!(
        !(m.name == "reviewer"
            && crate::adaptive::managed(&s.lead(&t.id)?.prompt)
            && matches!(op, "agent_retire" | "agent_reshape")),
        "Granskaren måste vara oberoende"
    );
    let before = state(s, &m.id)?;
    ensure!(before != "stopped_by_owner", "Ägaren har stoppat agenten");
    ensure!(before != "retired", "Agenten är pensionerad");
    let after = match op {
        "agent_create" | "agent_stop" => "stopped_by_lead",
        "agent_start" => {
            ensure!(
                before == "active" || active(s, &t.id)? < LIMIT,
                "Teamets gräns är nådd"
            );
            if before == "stopped_by_lead" {
                s.update_runtime(&m.id, |r| {
                    r.status = RunStatus::Idle;
                    r.activity = "Redo".into();
                })?;
            }
            "active"
        }
        "agent_retire" | "agent_reshape" => {
            let r = s.runtime(&m.id);
            ensure!(
                !r.status.is_busy() && r.pid.is_none(),
                "Stoppa agenten först"
            );
            if op == "agent_retire" {
                // New implementation tasks and review feedback both target
                // this named member, even when its current queue is empty.
                if m.name.eq_ignore_ascii_case("developer") {
                    ensure!(
                        !crate::adaptive::managed(&s.lead(&t.id)?.prompt),
                        "Managed coding teams require a developer. Use agent_stop to pause it."
                    );
                }
                ensure!(
                    s.held_inputs(&m.id)?.is_empty(),
                    "Resolve the interrupted work before retiring this agent."
                );
                ensure!(
                    s.pending_inbox(&m.id)?.is_empty()
                        && !s
                            .tasks(&t.id)?
                            .iter()
                            .any(|task| task.status != TaskStatus::Done
                                && (task.assignee.as_ref() == Some(&m.name)
                                    || task.checkout_by.as_ref() == Some(&m.name))),
                    "Fördela om arbetet innan agenten pensioneras"
                );
                "retired"
            } else {
                ensure!(
                    before == "stopped_by_lead",
                    "Stoppa agenten innan rollen ändras"
                );
                let mut next = m.clone();
                next.prompt = prompt(crate::delegation::advice_only(&m));
                s.update_member(&next)?;
                s.update_runtime(&m.id, |r| r.session_id = None)?;
                &before
            }
        }
        _ => bail!("Okänd åtgärd"),
    };
    s.set_meta(&key(&m.id), after)?;
    Ok(json!({"member":m.name,"state":after}))
}

pub fn execute(s: &Store, caller: &Member, op: &str, args: &Value) -> Result<String> {
    let direct = assistant::is_direct(&caller.team_id) && caller.name == assistant::NAME;
    let read = READS.iter().any(|(n, _)| op == *n);
    ensure!(direct || (caller.is_lead && !read), "Saknar behörighet");
    let field = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or("").trim();
    ensure!(
        args.as_object().is_some_and(|o| o
            .keys()
            .all(|k| matches!(k.as_str(), "team" | "member" | "role" | "advice_only"))),
        "Okända inställningar kräver ägarens beslut"
    );
    let advice_only = match args.get("advice_only") {
        None => false,
        Some(Value::Bool(flag)) if op == "agent_create" => *flag,
        _ => bail!("Only agent_create accepts the boolean advice_only option."),
    };
    let target = field("team");
    let team = if direct {
        ensure!(!target.is_empty(), "Ange ett projekt");
        s.workspace(target)?
            .or(s.team_by_name(target)?)
            .ok_or_else(|| anyhow::anyhow!("Okänt projekt"))?
    } else {
        ensure!(
            target.is_empty() || target == caller.team_id,
            "Endast eget team"
        );
        s.team(&caller.team_id)?
    };
    ensure!(!assistant::is_direct(&team.id), "Huvudchatten är privat");
    let member = field("member");
    if read || op == "orchestration_view" {
        return Ok(inspect(s, caller, &team, op, member)?.to_string());
    }
    let event = |kind: &str| {
        org::NewEvent::new(kind, &caller.name, &json!({"operation":op,"member":member}))
            .with_team(Some(team.id.clone()))
    };
    let tx = rusqlite::Transaction::new_unchecked(s.conn(), rusqlite::TransactionBehavior::Immediate)?;
    match change(s, &team, op, member, field("role"), advice_only) {
        Ok(result) => {
            org::append_event(s, event("orchestration.changed"))?;
            tx.commit()?;
            Ok(result.to_string())
        }
        Err(err) => {
            tx.rollback()?;
            org::append_event(s, event("orchestration.denied"))?;
            Err(err)
        }
    }
}

#[test]
fn late_adviser_catalog_offers_a_boolean_only_on_specialist_creation() {
    for catalog in [schemas(true, false), schemas(false, true)] {
        let create = catalog.iter().find(|t| t["name"] == "agent_create").unwrap();
        assert_eq!(create["inputSchema"]["properties"]["advice_only"]["type"], "boolean");
        for tool in catalog.iter().filter(|t| t["name"] != "agent_create") {
            assert!(tool["inputSchema"]["properties"].get("advice_only").is_none());
        }
    }
    assert!(schemas(false, false).is_empty());
}

#[test]
fn late_adviser_lifecycle_preserves_permissions_and_active_capacity() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("test.db")).unwrap();
    assistant::ensure(&mut store, dir.path()).unwrap();
    let roles = ["developer", "Accessibility", "Localization", "Design"].map(String::from);
    crate::delegation::delegate(&mut store, "Product", "Build", Some(&roles)).unwrap();
    let team = store.team_by_name("Product").unwrap().unwrap();
    let lead = store.lead(&team.id).unwrap();
    let anton = store.member_by_name(assistant::ID, assistant::NAME).unwrap().unwrap();
    let developer = store.member_by_name(&team.id, "developer").unwrap().unwrap();
    let create = json!({"team":"Product","member":"audit","role":"Private details","advice_only":true});
    assert_eq!(active(&store, &team.id).unwrap(), LIMIT);
    assert!(execute(&store, &developer, "agent_create", &create).is_err());
    for invalid in [json!("true"), json!(1), Value::Null] {
        let mut bad = create.clone();
        bad["advice_only"] = invalid;
        assert!(execute(&store, &anton, "agent_create", &bad).is_err());
    }
    execute(&store, &anton, "agent_create", &create).unwrap();
    let adviser = store.member_by_name(&team.id, "audit").unwrap().unwrap();
    assert!(crate::delegation::advice_only(&adviser));
    assert_eq!(adviser.provider, Provider::OpenCode);
    assert_eq!(adviser.model, crate::adaptive::FLASH);
    assert_eq!(state(&store, &adviser.id).unwrap(), "stopped_by_lead");
    let inspect = execute(&store, &lead, "orchestration_view", &json!({})).unwrap();
    assert!(!inspect.contains("Private details"));
    let view: Value = serde_json::from_str(&inspect).unwrap();
    let rows = view["rows"].as_array().unwrap();
    for (name, expected) in [("audit", true), ("adviser-1", true), ("developer", false)] {
        let row = rows.iter().find(|row| row["member"] == name).unwrap();
        assert_eq!(row["advice_only"], expected);
    }
    let member = json!({"member":"audit"});
    let elevate = json!({"member":"audit","role":"Research","advice_only":false});
    assert!(execute(&store, &lead, "agent_reshape", &elevate).is_err());
    execute(&store, &lead, "agent_reshape", &json!({"member":"audit","role":"Research"})).unwrap();
    assert!(crate::delegation::advice_only(&store.member(&adviser.id).unwrap()));
    assert!(execute(&store, &lead, "agent_start", &member).is_err());
    execute(&store, &lead, "agent_stop", &json!({"member":"adviser-1"})).unwrap();
    execute(&store, &lead, "agent_start", &member).unwrap();
    assert_eq!(active(&store, &team.id).unwrap(), LIMIT);
    execute(&store, &lead, "agent_stop", &member).unwrap();
    execute(&store, &lead, "agent_retire", &member).unwrap();
    assert!(execute(&store, &lead, "agent_start", &member).is_err());
    let worker = json!({"member":"backup","role":"Implementation","advice_only":false});
    execute(&store, &lead, "agent_create", &worker).unwrap();
    let backup = store.member_by_name(&team.id, "backup").unwrap().unwrap();
    assert!(!crate::delegation::advice_only(&backup));
    assert_eq!(backup.prompt, "Implementation");
}

#[test]
fn managed_developer_retirement_preserves_the_required_coder_but_allows_manual_changes() {
    for managed in [false, true] {
        let mut store = Store::open_in_memory().unwrap();
        let team = Team {
            id: new_id(),
            name: "Product".into(),
            description: String::new(),
            project_path: String::new(),
            permission_mode: PermissionMode::Ask,
            isolate_plugins: true,
            created_at: now_ms(),
        };
        let mut members = crate::templates::coding_members(&store, &team.id).unwrap();
        if !managed {
            members.iter_mut().find(|m| m.is_lead).unwrap().prompt.clear();
        }
        store.create_team(&team, &members).unwrap();
        let lead = store.lead(&team.id).unwrap();
        let dev = store.member_by_name(&team.id, "developer").unwrap().unwrap();
        let args = json!({"member":"developer"});
        execute(&store, &lead, "agent_stop", &args).unwrap();
        let result = execute(&store, &lead, "agent_retire", &args);
        if managed {
            assert!(result.is_err(), "managed coding tasks require developer");
            assert_eq!(state(&store, &dev.id).unwrap(), "stopped_by_lead");
            execute(&store, &lead, "agent_start", &args).unwrap();
            assert_eq!(state(&store, &dev.id).unwrap(), "active");
        } else {
            result.unwrap();
            assert_eq!(state(&store, &dev.id).unwrap(), "retired");
        }
    }
}
