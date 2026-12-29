//! How well Anton thinks, measured in the real program with somebody else as the model.
//!
//! One scenario is a JSON file: a small invented world, what the owner writes, and what a good answer
//! must contain. This test builds the world in a new folder, runs the ordinary supervisor and gives every
//! turn to `scripts/mind/relay.py` instead of a service. Whoever plays the model reads the exact prompt,
//! uses Anton's own tools and hands in the answer. `scripts/mind/README.md` tells how to run and score it.
//!
//! Nothing here reads the owner's profile, signs in or opens a connection.
use jarvis_core::model::*;
use jarvis_core::providers::CliCommand;
use jarvis_core::store::Store;
use jarvis_core::supervisor::Supervisor;
use jarvis_core::mcp::{self, McpContext};
use jarvis_core::{asks, assistant, brain::taught, delegation, memory, threads};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const DAY: i64 = 86_400_000;
const ALL: usize = 100_000;

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

fn items(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

/// Days back from now, with fractions for hours. Later entries of the same day stay later.
fn ago(v: &Value) -> i64 {
    now_ms() - (v["days_ago"].as_f64().unwrap_or(1.0) * DAY as f64) as i64
}

fn git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git").current_dir(dir)
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "core.autocrlf=false"]).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn write_files(dir: &Path, files: &Value) {
    for (name, body) in files.as_object().into_iter().flatten() {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body.as_str().unwrap()).unwrap();
    }
}

struct World {
    root: PathBuf,
    data: PathBuf,
    db: PathBuf,
}

impl World {
    fn sql(&self) -> rusqlite::Connection {
        let c = rusqlite::Connection::open(&self.db).unwrap();
        c.busy_timeout(Duration::from_secs(10)).unwrap();
        c
    }

    fn project(&self, name: &str) -> PathBuf {
        self.root.join("projects").join(name)
    }

    /// Shows a message as written at another time.
    fn date(&self, message: &str, at: i64) {
        self.sql().execute("UPDATE messages SET created_at=?2 WHERE id=?1", rusqlite::params![message, at]).unwrap();
        // What was learned from it is as old. A new database has the table after the first turn.
        let _ = self.sql().execute("UPDATE owner_lessons SET created_at=?2,updated_at=?2 WHERE source_message_id=?1", rusqlite::params![message, at]);
        self.sql().execute("UPDATE inbox SET delivered_at=?2 WHERE message_id=?1 AND delivered_at IS NOT NULL", rusqlite::params![message, at + 1]).unwrap();
    }

    fn talk(&self, s: &Store, chat: &str, history: &Value) {
        for (n, turn) in items(history).iter().enumerate() {
            let at = ago(turn) + n as i64 * 2;
            for (from, to, key, add) in [(USER, assistant::NAME, "owner", 0), (assistant::NAME, USER, "anton", 1)] {
                if !text(turn, key).is_empty() {
                    let m = s.post_display_message(chat, from, to, text(turn, key)).unwrap();
                    self.date(&m.id, at + add);
                }
            }
        }
    }

    fn build(&self, s: &mut Store, setup: &Value) {
        assistant::ensure(s, &self.data).unwrap();
        for p in items(&setup["projects"]) {
            let dir = self.project(text(p, "name"));
            std::fs::create_dir_all(&dir).unwrap();
            write_files(&dir, &p["files"]);
            if p["git"].as_bool().unwrap_or(true) {
                git(&dir, &["init", "-q", "-b", "main"]);
                git(&dir, &["add", "."]);
                git(&dir, &["commit", "-qm", "Start"]);
                for c in items(&p["commits"]) {
                    write_files(&dir, &c["files"]);
                    git(&dir, &["add", "."]);
                    git(&dir, &["commit", "-qm", text(c, "message")]);
                }
            }
            s.touch_project(&dir.display().to_string()).unwrap();
        }
        for t in items(&setup["teams"]) {
            let folder = if text(t, "project").is_empty() { text(t, "name") } else { text(t, "project") };
            let dir = self.project(folder);
            std::fs::create_dir_all(&dir).unwrap();
            let team = Team {
                id: new_id(), name: text(t, "name").into(), description: text(t, "description").into(), project_path: dir.display().to_string(),
                permission_mode: PermissionMode::Auto, isolate_plugins: false, created_at: now_ms() - 40 * DAY,
            };
            let members = [Member::new(&team.id, "lead", true), Member::new(&team.id, "developer", false), Member::new(&team.id, "reviewer", false)];
            s.create_team(&team, &members).unwrap();
            for task in items(&t["tasks"]) {
                let assignee = task["assignee"].as_str();
                let made = s.create_task(&team.id, text(task, "title"), text(task, "description"), assignee, "lead").unwrap();
                for c in items(&task["comments"]) {
                    s.add_comment(&made.id, c["by"].as_str().unwrap_or("reviewer"), text(c, "text")).unwrap();
                }
                let sql = self.sql();
                sql.execute("UPDATE tasks SET status=?2,updated_at=?3 WHERE id=?1",
                    rusqlite::params![made.id, task["status"].as_str().unwrap_or("todo"), ago(task)]).unwrap();
            }
            // What the seeded board told the members is not new work.
            for m in s.members(&team.id).unwrap() {
                let ids: Vec<String> = s.pending_inbox(&m.id).unwrap().into_iter().map(|m| m.id).collect();
                s.mark_delivered(&m.id, &ids).unwrap();
            }
        }
        for n in items(&setup["notes"]) {
            let owner = n["by"].as_str().unwrap_or("owner") == "owner";
            let source = memory::Source { who: if owner { USER.into() } else { text(n, "by").into() }, kind: if owner { "owner".into() } else { "agent".into() }, team_id: None, message_id: None };
            assert!(memory::remember_from(s, text(n, "text"), source).unwrap(), "the note was not saved: {n}");
            self.sql().execute("UPDATE memories SET created_at=?2,updated_at=?2 WHERE text=?1", rusqlite::params![text(n, "text"), ago(n)]).unwrap();
        }
        for n in items(&setup["private"]) {
            memory::private::add(s, text(n, "text")).unwrap();
            self.sql().execute("UPDATE anton_notes SET created_at=?2,updated_at=?2 WHERE text=?1", rusqlite::params![text(n, "text"), ago(n)]).unwrap();
        }
        self.talk(s, assistant::ID, &setup["history"]);
        for t in items(&setup["threads"]) {
            let project = t["project"].as_str().map(|p| self.project(p).display().to_string());
            let team = threads::create(s, &self.data, text(t, "title"), project.as_deref()).unwrap();
            self.talk(s, &team.id, &t["history"]);
            if t["archived"].as_bool().unwrap_or(false) { threads::set_archived(s, &team.id, true).unwrap(); }
            if let Some(effort) = t["effort"].as_str() {
                let mut me = s.member_by_name(&team.id, assistant::NAME).unwrap().unwrap();
                me.effort = Effort::ALL.into_iter().find(|e| e.as_str() == effort).unwrap();
                s.update_member(&me).unwrap();
            }
            match text(t, "status") {
                "failed" => {
                    let me = s.member_by_name(&team.id, assistant::NAME).unwrap().unwrap();
                    s.update_runtime(&me.id, |r| { r.status = RunStatus::Error; r.last_error = Some(text(t, "error").to_owned()); }).unwrap();
                }
                _ => {}
            }
        }
    }

    /// Everything a check can look at. Written after every turn, so a run that is cut off can still be read.
    fn state(&self, s: &Store) -> Value {
        let chat = |id: &str| s.messages(id, ALL).unwrap().into_iter()
            .map(|m| json!({"id": m.id, "from": m.from, "to": m.to, "text": m.text, "at": m.created_at})).collect::<Vec<_>>();
        let questions = |id: &str| asks::all(s, id).unwrap().into_iter()
            .map(|(message, a)| json!({"message": message, "question": a.question, "options": a.options, "recommended": a.recommended, "state": a.state})).collect::<Vec<_>>();
        let threads: Vec<Value> = threads::list(s).unwrap().into_iter().map(|t| {
            let me = s.member_by_name(&t.id, assistant::NAME).unwrap().unwrap();
            json!({"id": t.id, "title": t.description, "project": t.project_path, "archived": threads::archived(s, &t.id), "model": me.model,
                "effort": me.effort.as_str(), "messages": chat(&t.id), "questions": questions(&t.id)})
        }).collect();
        let teams: Vec<Value> = s.teams().unwrap().into_iter().filter(|t| !assistant::is_direct(&t.id)).map(|t| {
            json!({"id": t.id, "name": t.name, "messages": chat(&t.id), "members": s.members(&t.id).unwrap().iter().map(|m| m.name.clone()).collect::<Vec<_>>()})
        }).collect();
        let lessons: Vec<Value> = taught::all(s).unwrap().into_iter().map(|l| json!({"kind": format!("{:?}", l.kind), "text": l.text})).collect();
        json!({
            "main": chat(assistant::ID), "questions": questions(assistant::ID), "threads": threads, "teams": teams, "lessons": lessons,
            "shared": memory::all(s).unwrap().into_iter().map(|m| m.text).collect::<Vec<_>>(),
            "private": memory::private::all(s).unwrap().into_iter().map(|m| m.text).collect::<Vec<_>>(),
        })
    }
}

fn context(db: &Path, team: &str) -> McpContext {
    McpContext { db: db.into(), team_id: team.into(), member: assistant::NAME.into(), approval_timeout: Duration::ZERO }
}

/// One request to Anton's tool server, read from MIND_CALL and answered in MIND_REPLY.
#[test]
#[ignore]
fn answer_one_tool_request() {
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("set {name}"));
    let db = PathBuf::from(var("MIND_DB"));
    let request: Value = serde_json::from_str(&std::fs::read_to_string(var("MIND_CALL")).unwrap()).unwrap();
    let reply = mcp::handle_request(&context(&db, &var("MIND_TEAM")), &mut Store::open(&db).unwrap(), &request).unwrap();
    std::fs::write(var("MIND_REPLY"), reply["result"].to_string()).unwrap();
}

/// MIND_SCENARIO is the scenario file, MIND_OUT a new folder for the run and MIND_RELAY the relay script.
#[test]
#[ignore]
fn play_one_scenario() {
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("set {name}"));
    let scenario: Value = serde_json::from_str(&std::fs::read_to_string(var("MIND_SCENARIO")).unwrap()).unwrap();
    let out = PathBuf::from(var("MIND_OUT"));
    let relay = var("MIND_RELAY");
    let world = World { root: out.join("world"), data: out.join("world").join("data"), db: out.join("world").join("data").join("jarvis.db") };
    std::fs::create_dir_all(&world.data).unwrap();
    let mut s = Store::open(&world.db).unwrap();
    world.build(&mut s, &scenario["setup"]);
    if let Some(model) = scenario["model"].as_str() {
        let mut me = s.member_by_name(assistant::ID, assistant::NAME).unwrap().unwrap();
        me.model = model.into();
        s.update_member(&me).unwrap();
    }

    let python = CliCommand { program: "python".into(), prefix_args: vec![relay] };
    let sup = Supervisor::new(world.db.clone(), world.data.clone(), "unused-mcp".into(), Arc::new(move |p| (p == Provider::Claude).then(|| python.clone())));
    sup.use_single_voice();
    sup.launch_automatically(assistant::ID).unwrap();
    let me = s.member_by_name(assistant::ID, assistant::NAME).unwrap().unwrap();
    // A seeded conversation is what the owner sees, but no service has a session for it.
    let quiet = |s: &Store| !s.runtime(&me.id).status.is_busy() && s.pending_inbox(&me.id).unwrap().is_empty();
    let settle = |s: &Store| {
        let (start, mut still) = (Instant::now(), Instant::now());
        while still.elapsed() < Duration::from_millis(1500) {
            assert!(start.elapsed() < Duration::from_secs(60 * 60), "nobody answered within an hour");
            sup.tick().unwrap();
            if !quiet(s) { still = Instant::now(); }
            std::thread::sleep(Duration::from_millis(60));
        }
    };
    let mut turns = Vec::new();
    for (n, turn) in items(&scenario["turns"]).iter().enumerate() {
        // The relay answers a turn with this text by itself, to build up a past.
        let canned = out.join("canned.txt");
        match turn["canned"].as_str() {
            Some(answer) => std::fs::write(&canned, answer).unwrap(),
            None => { let _ = std::fs::remove_file(&canned); }
        }
        if turn["new_session"].as_bool().unwrap_or(false) {
            s.update_runtime(&me.id, |r| r.session_id = None).unwrap();
        }
        let before = s.messages(assistant::ID, ALL).unwrap().len();
        // Something Anton has already done, such as a thread that still works.
        if let Some(tool) = turn["tool"].as_str() {
            let root = world.root.join("projects").display().to_string().replace('\\', "\\\\");
            let mut args: Value = serde_json::from_str(&turn["args"].to_string().replace("$projects", &root)).unwrap();
            // The scenario writes these briefs, so nobody is there to answer a question about them.
            if matches!(tool, "start_thread" | "send_to_thread" | "send_to_team" | "start_team") { args["limits_checked"] = json!(true); }
            let done = mcp::call_tool(&context(&world.db, assistant::ID), &mut s, tool, &args);
            assert_eq!(done["isError"], false, "{tool}: {done}");
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(4) { sup.tick().unwrap(); std::thread::sleep(Duration::from_millis(60)); }
        } else if let Some(said) = turn["say"].as_str() {
            assistant::send(&mut s, &sup, &world.data, said, &[]).unwrap();
        } else if let Some(pick) = turn["pick"].as_u64() {
            let open = asks::all(&s, assistant::ID).unwrap().into_iter().find(|(_, a)| a.state == asks::State::Open);
            let Some((message, _)) = open else { turns.push(json!({"n": n, "skipped": "no open question"})); continue };
            asks::answer(&mut s, &sup, assistant::ID, &message, pick as usize).unwrap();
        } else if turn["thread"].is_object() {
            // The wanted thread finishes with this answer. The relay holds every thread until then.
            let want = &turn["thread"];
            let all = threads::list(&s).unwrap();
            let word = text(want, "match").to_lowercase();
            let found = all.iter().find(|t| word.split('|').any(|w| t.description.to_lowercase().contains(w)
                || s.messages(&t.id, 50).unwrap().iter().any(|m| m.text.to_lowercase().contains(w))));
            let Some(t) = found else { turns.push(json!({"n": n, "skipped": "no such thread"})); continue };
            let mate = s.member_by_name(&t.id, assistant::NAME).unwrap().unwrap();
            if let Some(files) = want["files"].as_object() {
                // The checkout the thread works in is made when its turn starts.
                let start = Instant::now();
                while s.runtime(&mate.id).pid.is_none() && start.elapsed() < Duration::from_secs(60) { sup.tick().unwrap(); std::thread::sleep(Duration::from_millis(60)); }
                let dir = std::fs::read_to_string(out.join("held").join(format!("{}.cwd", t.id))).unwrap_or(t.project_path.clone());
                write_files(Path::new(dir.trim()), &Value::Object(files.clone()));
                if !text(want, "commit").is_empty() {
                    git(Path::new(dir.trim()), &["add", "."]);
                    git(Path::new(dir.trim()), &["commit", "-qm", text(want, "commit")]);
                }
            }
            for command in items(&want["ran"]) {
                s.add_log(&t.id, assistant::NAME, LogKind::Tool, &format!("Bash: {}", command.as_str().unwrap())).unwrap();
            }
            std::fs::create_dir_all(out.join("held")).unwrap();
            std::fs::write(out.join("held").join(format!("{}.answer", t.id)), text(want, "answer")).unwrap();
            let start = Instant::now();
            while quiet(&s) && start.elapsed() < Duration::from_secs(90) { sup.tick().unwrap(); std::thread::sleep(Duration::from_millis(60)); }
        } else if turn["report"].is_object() {
            let want = &turn["report"];
            let team = s.team_by_name(text(want, "team")).unwrap();
            let request = team.as_ref().and_then(|t| s.messages(&t.id, 200).unwrap().into_iter().rev().find(|m| m.from == delegation::REQUEST));
            let (Some(team), Some(request)) = (team, request) else { turns.push(json!({"n": n, "skipped": "the project got no request"})); continue };
            for change in items(&want["tasks"]) {
                let made = s.create_task(&team.id, text(change, "title"), text(change, "description"), None, "lead").unwrap();
                world.sql().execute("UPDATE tasks SET status=?2,updated_at=?3 WHERE id=?1", rusqlite::params![made.id, change["status"].as_str().unwrap_or("done"), now_ms()]).unwrap();
            }
            let lead = s.lead(&team.id).unwrap().name;
            delegation::report(&s, &team.id, &lead, &request.id, text(want, "text")).unwrap();
            if !sup.is_launched(assistant::ID) { sup.launch_automatically(assistant::ID).unwrap(); }
            sup.signal_work();
        }
        settle(&s);
        if let Some(days) = turn["days_ago"].as_f64() {
            for m in s.messages(assistant::ID, ALL).unwrap().iter().skip(before) { world.date(&m.id, now_ms() - (days * DAY as f64) as i64); }
        }
        let new: Vec<Value> = s.messages(assistant::ID, ALL).unwrap().into_iter().skip(before)
            .map(|m| json!({"from": m.from, "to": m.to, "text": m.text})).collect();
        turns.push(json!({"n": n, "messages": new, "canned": turn["canned"].is_string()}));
        std::fs::write(out.join("result.json"), serde_json::to_string_pretty(&json!({"turns": turns, "state": world.state(&s)})).unwrap()).unwrap();
    }
    let logs: Vec<Value> = s.recent_logs(assistant::ID, 400).unwrap().into_iter().map(|l| json!([format!("{:?}", l.kind), l.text])).collect();
    std::fs::write(out.join("result.json"), serde_json::to_string_pretty(&json!({"turns": turns, "state": world.state(&s), "logs": logs})).unwrap()).unwrap();
    std::fs::write(out.join("done"), "").unwrap();
    sup.stop_all_and_wait(Duration::from_secs(5));
}
