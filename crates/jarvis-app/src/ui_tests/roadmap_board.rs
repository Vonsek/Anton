//! Exercise the live board and its milestone strip on disposable profiles.
use super::*;

fn linked_board(env: &Env) -> (Store, Team, Task) {
    let mut db = store(env);
    let project = Team { id: new_id(), name: "Saknas".into(), ..db.team(&env.team_id).unwrap() };
    db.create_team(&project, &[Member::new(&project.id, "lead", true)]).unwrap();
    let external = db.create_task(&project.id, "Integration", "", Some("lead"), "lead").unwrap();
    let mut links = vec![serde_json::json!({"team":project.id,"number":external.number})];
    links.extend((1..=7).map(|number| serde_json::json!({"team":env.team_id,"number":number})));
    jarvis_core::roadmap::execute(&db, "set_roadmap", &serde_json::json!({
        "team":env.team_id, "title":"Playback", "milestones":[
            {"title":"Timing","acceptance":"Stable","tasks":links}
        ]
    })).unwrap();
    (db, project, external)
}

#[test]
fn live_missing_link_keeps_real_project_names_and_marks_deleted_projects() {
    let env = seed();
    let (db, project, external) = linked_board(&env);
    let mut prefs = jarvis_core::prefs::Prefs::load(&db);
    prefs.ui_language = "en".into();
    prefs.save(&db).unwrap();
    let mut h = tasks(&env);
    assert!(h.query_by_label("Saknas #1 · Integration").is_some());
    db.delete_task(&external.id).unwrap();
    h.state_mut().refresh();
    settle(&mut h);
    assert!(h.query_by_label("Saknas #1 · Unavailable").is_some());
    assert!(h.query_by_label("Saknas · Ej tilldelad").is_none());
    db.delete_team(&project.id).unwrap();
    h.state_mut().refresh();
    settle(&mut h);
    assert!(h.query_by_label("Task #1 · The project is no longer available.").is_some());
    let plan = h.state().snap.roadmaps[&env.team_id].as_ref().unwrap();
    assert_eq!((plan.done, plan.total), (2, 8));
}

#[test]
fn live_update_above_a_shared_step_does_not_move_the_reader() {
    let env = seed();
    let (db, _, mut external) = linked_board(&env);
    let local = db.task_by_number(&env.team_id, 4).unwrap();
    let label = format!("{} #4 · {}", db.team(&env.team_id).unwrap().name, local.title);
    let mut h = tasks(&env);
    let initial = h.get_by_label(&label).rect().top();
    h.get_by_label(&label).scroll_to_me();
    h.run_steps(45);
    let before = h.get_by_label(&label).rect().top();
    assert!(initial - before > 100., "reading position never scrolled: {initial} to {before}");
    external.title = "Updated requirement\nMust pass on desktop\nAnd mobile\nAcross projects".into();
    db.update_task(&external).unwrap();
    h.state_mut().refresh();
    let mut peak = 0_f32;
    for _ in 0..15 {
        h.step();
        peak = peak.max((h.get_by_label(&label).rect().top() - before).abs());
    }
    eprintln!("Remote title update moved the visible milestone row by {peak} points");
    assert!(peak <= 1., "a remote edit pushed the current step out of view");
    h.get_by_label("Saknas #1 · Updated requirement\nMust pass on desktop\nAnd mobile\nAcross projects").scroll_to_me();
    h.run_steps(45);
    assert!(h.get_by_label(&label).rect().top() > before + 100., "restoration blocked manual scrolling");
}

// Sample the painted tracks, independent of the labels which update immediately.
fn painted_progress(h: &mut Harness<'static, JarvisApp>, time: f64) -> [f32; 2] {
    h.input_mut().time = Some(time);
    h.step();
    let mut board = None;
    let mut stage = None;
    for pair in h.output().shapes.windows(2) {
        match (&pair[0].shape, &pair[1].shape) {
            (egui::Shape::LineSegment { points: track, stroke }, egui::Shape::LineSegment { points: fill, .. })
                if stroke.width == 4. && track[0] == fill[0] && track[1].x - track[0].x > 500. => {
                board = Some((fill[1].x - fill[0].x) / (track[1].x - track[0].x));
            }
            (egui::Shape::Rect(track), egui::Shape::Rect(fill))
                if track.rect.height() == 4. && track.rect.width() > 200. && track.rect.min == fill.rect.min => {
                stage = Some(fill.rect.width() / track.rect.width());
            }
            _ => {}
        }
    }
    [board.expect("project board track"), stage.expect("shared milestone track")]
}

#[test]
fn live_progress_continues_across_task_updates_and_relinked_work() {
    let env = seed();
    let mut db = store(&env);
    let project = Team { id: new_id(), name: "Orbit".into(), ..db.team(&env.team_id).unwrap() };
    db.create_team(&project, &[Member::new(&project.id, "lead", true)]).unwrap();
    let external = db.create_task(&project.id, "Integration", "", Some("lead"), "lead").unwrap();
    let local = db.task_by_number(&env.team_id, 1).unwrap();
    let link = |include: bool| {
        let mut links = vec![serde_json::json!({"team":env.team_id,"number":6}),
                             serde_json::json!({"team":env.team_id,"number":local.number})];
        if include {
            links.push(serde_json::json!({"team":project.id,"number":external.number}));
        }
        jarvis_core::roadmap::execute(&db, "set_roadmap", &serde_json::json!({
            "team":env.team_id, "title":"Playback", "milestones":[
                {"title":"Timing","acceptance":"Stable","tasks":links}
            ]
        })).unwrap();
    };
    link(true);
    let mut h = tasks(&env);
    let near = |got: [f32; 2], expected: [f32; 2]| {
        assert!((got[0] - expected[0]).abs() < 0.002 && (got[1] - expected[1]).abs() < 0.002,
                "painted progress {got:?}, expected {expected:?}");
    };
    near(painted_progress(&mut h, 20.), [0.29, 1./3.]);
    db.set_task_status(&local.id, TaskStatus::Done).unwrap();
    h.state_mut().refresh();
    near(painted_progress(&mut h, 21.), [0.29, 1./3.]);
    assert!(h.query_by_label("2 av 3 klara på tavlorna").is_some());
    let partial = painted_progress(&mut h, 21.15);
    assert!((0.291..0.429).contains(&partial[0]) && (0.334..0.666).contains(&partial[1]), "{partial:?}");
    link(false);
    h.state_mut().refresh();
    let relinking = painted_progress(&mut h, 21.16);
    assert!(relinking[0] >= partial[0] && relinking[1] >= partial[1], "{partial:?} to {relinking:?}");
    near(painted_progress(&mut h, 22.), [0.43, 1.]);
    link(true);
    h.state_mut().refresh();
    near(painted_progress(&mut h, 23.), [0.43, 1.]);
    near(painted_progress(&mut h, 24.), [0.43, 2./3.]);
    db.set_task_status(&external.id, TaskStatus::Done).unwrap();
    h.state_mut().refresh();
    near(painted_progress(&mut h, 25.), [0.43, 2./3.]);
    near(painted_progress(&mut h, 26.), [0.43, 1.]);
    h.state_mut().prefs.reduce_motion = true;
    db.set_task_status(&external.id, TaskStatus::Review).unwrap();
    h.state_mut().refresh();
    let reduced = painted_progress(&mut h, 27.);
    h.state_mut().prefs.reduce_motion = false;
    h.step();
    near(reduced, [0.43, 2./3.]);
}

fn tasks(env: &Env) -> Harness<'static, JarvisApp> {
    let mut h = harness(env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    h.state_mut().layout.tab = TeamTab::Tasks;
    h.run_steps(28);
    h
}

fn card(h: &Harness<'static, JarvisApp>, task: &Task) -> egui::Rect {
    let label = format!("Uppgift {}: {}, {}", task.number, task.title, task.status.label());
    h.get_by_label(&label).rect()
}

#[test]
fn active_worker_matches_the_milestone_in_wide_and_narrow_columns() {
    let env = seed();
    let db = store(&env);
    let task = db.task_by_number(&env.team_id, 1).unwrap();
    db.claim_task(&task.id, "reviewer", 60_000).unwrap();
    jarvis_core::roadmap::execute(&db, "set_roadmap", &serde_json::json!({
        "team":env.team_id, "title":"Playback", "milestones":[{
            "title":"Timing", "acceptance":"Frame timing is stable",
            "tasks":[{"team":env.team_id, "number":task.number}]
        }]
    })).unwrap();
    let mut h = tasks(&env);
    for width in [1500., 960.] {
        h.set_size(egui::vec2(width, 920.));
        settle(&mut h);
        assert!(h.query_by_label("Pågår · reviewer").is_some());
        let bounds = card(&h, &task);
        assert!(h.query_all_by_label("reviewer").any(|n| bounds.contains(n.rect().center())),
                "card at width {width} shows the assignee instead of the active worker");
    }
    assert!(db.release_task_checkout(&task.id, "reviewer").unwrap());
    h.state_mut().refresh();
    settle(&mut h);
    assert!(h.query_by_label("Pågår · engine").is_some());
    let bounds = card(&h, &task);
    assert!(h.query_all_by_label("engine").any(|n| bounds.contains(n.rect().center())));
}

// The release stays inside the window but outside the new team's clip.
// Egui computes pointer targets from the previous pass.
fn release_after_resize(h: &mut Harness<'static, JarvisApp>, point: egui::Pos2) {
    h.hover_at(point);
    h.step();
    h.drag_at(point);
    h.step();
    h.set_size(egui::vec2(point.x + 4., 920.));
    h.drop_at(point);
    settle(h);
    let window = h.ctx.content_rect();
    assert!(window.contains(point));
    assert!(point.x > window.right() - crate::theme::S5);
}

#[test]
fn releasing_outside_the_resized_board_does_not_open_a_card() {
    let env = seed();
    let task = store(&env).task_by_number(&env.team_id, 6).unwrap();
    let mut h = tasks(&env);
    let bounds = card(&h, &task);
    let title = h.get_by_label(&task.title).rect();
    let point = egui::pos2(bounds.right() - 12., title.center().y);
    assert!(bounds.contains(point));
    release_after_resize(&mut h, point);
    assert!(h.state().dialog.is_none(), "a clipped card accepted the release");
    assert!(!card(&h, &task).contains(point));
    h.get_by_label(&task.title).click();
    settle(&mut h);
    assert!(matches!(&h.state().dialog, Some(Dialog::Task(edit)) if edit.task.id == task.id));
}

#[test]
fn releasing_outside_the_resized_board_does_not_move_a_task() {
    let env = seed();
    let db = store(&env);
    let task = db.task_by_number(&env.team_id, 6).unwrap();
    let mut h = tasks(&env);
    let bounds = card(&h, &task);
    let arrow = h.query_all_by_label("\u{E138}")
        .find(|n| bounds.contains(n.rect().center())).expect("move left arrow").rect();
    release_after_resize(&mut h, arrow.center());
    assert_eq!(db.task(&task.id).unwrap().status, TaskStatus::Done);
    assert!(h.state().dialog.is_none());
    let bounds = card(&h, &task);
    h.query_all_by_label("\u{E138}")
        .find(|n| bounds.contains(n.rect().center())).expect("resized move left arrow").click();
    settle(&mut h);
    assert_eq!(db.task(&task.id).unwrap().status, TaskStatus::Review);
    assert!(h.state().dialog.is_none());
}

#[test]
fn releasing_outside_the_resized_board_does_not_create_a_draft() {
    let env = seed();
    let mut h = tasks(&env);
    let button = h.get_by_label("+ Ny uppgift").rect();
    release_after_resize(&mut h, button.center());
    assert!(h.state().dialog.is_none(), "the old button bounds still opened a draft");
    h.get_by_label("+ Ny uppgift").click();
    settle(&mut h);
    assert!(matches!(&h.state().dialog, Some(Dialog::Task(edit)) if edit.is_new));
}

#[test]
fn dropping_outside_the_resized_board_does_not_move_a_task() {
    let env = seed();
    let db = store(&env);
    let task = db.task_by_number(&env.team_id, 5).unwrap();
    let target = db.task_by_number(&env.team_id, 6).unwrap();
    let mut h = tasks(&env);
    let from = h.get_by_label(&task.title).rect().center();
    let to = h.get_by_label(&target.title).rect().center();
    h.hover_at(from);
    h.step();
    h.drag_at(from);
    h.step();
    h.hover_at(from + egui::vec2(20., 0.));
    h.step();
    h.hover_at(to);
    h.step();
    h.set_size(egui::vec2(to.x + 4., 920.));
    h.drop_at(to);
    settle(&mut h);
    assert!(h.ctx.content_rect().contains(to));
    assert!(to.x > h.ctx.content_rect().right() - crate::theme::S5);
    assert!(h.state().dialog.is_none());
    assert_eq!(db.task(&task.id).unwrap().status, TaskStatus::Review);
    assert_eq!(db.task(&target.id).unwrap().status, TaskStatus::Done);
}

#[test]
fn cross_project_counts_keep_old_tasks_and_separate_test_evidence_from_runtime() {
    let env = seed();
    let mut db = store(&env);
    let source = env.dir.join("release-target");
    let app = source.join("crates/jarvis-app");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("Cargo.toml"), "").unwrap();
    let project = Team {
        id: new_id(),
        name: "Orbit".into(),
        project_path: source.display().to_string(),
        ..db.team(&env.team_id).unwrap()
    };
    db.create_team(&project, &[Member::new(&project.id, "lead", true)]).unwrap();
    let old = db.create_task(&project.id, "Earlier check", "", Some("lead"), "lead").unwrap();
    db.set_task_status(&old.id, TaskStatus::Done).unwrap();
    let local = db.task_by_number(&env.team_id, 6).unwrap();
    let sql = rusqlite::Connection::open(env.dir.join("jarvis.db")).unwrap();
    sql.execute("UPDATE tasks SET updated_at=1 WHERE id=?1", [&old.id]).unwrap();
    let revision = "a".repeat(40);
    let receipt = |task: &Task, status: &str, when: i64| {
        sql.execute(
            "INSERT INTO org_verified_results(
                id,team_id,task_id,kind,commit_sha,branch,status,summary,verified_by,verified_at,origin)
             VALUES(?1,?2,?3,'test',?4,'main',?5,'','reviewer',?6,'runner')",
            rusqlite::params![new_id(), task.team_id, task.id, revision, status, when],
        ).unwrap();
    };
    receipt(&local, "pass", 1);
    receipt(&old, "pass", 1);
    jarvis_core::roadmap::execute(&db, "set_roadmap", &serde_json::json!({
        "team":env.team_id,"title":"Playback","milestones":[
            {"title":"Timing","acceptance":"Stable","tasks":[{"team":env.team_id,"number":1}]},
            {"title":"Tests","acceptance":"Passed","tasks":[{"team":env.team_id,"number":local.number}]},
            {"title":"Release","acceptance":"Running","tasks":[{"team":project.id,"number":old.number}]}
        ]
    })).unwrap();

    let mut h = tasks(&env);
    jarvis_core::status::record_running_build(&db, &revision).unwrap();
    h.state_mut().refresh();
    settle(&mut h);
    assert!(h.query_by_label("5 öppna · 2 klara").is_some());
    assert!(h.query_by_label("2 av 3 klara på tavlorna").is_some());
    assert!(h.query_by_label("Orbit #1 · Earlier check").is_some());
    assert_eq!(h.query_all_by_label("Test och drift ej bekräftade").count(), 1);
    assert_eq!(h.query_all_by_label("Testad aaaaaaaa · Drift ej bekräftad").count(), 1);
    assert_eq!(h.query_all_by_label("Testad aaaaaaaa · I drift").count(), 1);

    receipt(&old, "fail", 2);
    h.state_mut().refresh();
    settle(&mut h);
    assert!(h.query_by_label("2 av 3 klara på tavlorna").is_some());
    assert!(h.query_by_label("Testad aaaaaaaa · I drift").is_none());
    assert_eq!(h.query_all_by_label("Test och drift ej bekräftade").count(), 2);
}

#[test]
fn keyboard_activation_of_a_visible_card_does_not_require_pointer_hover() {
    let env = seed();
    let task = store(&env).task_by_number(&env.team_id, 6).unwrap();
    let mut h = tasks(&env);
    let label = format!("Uppgift {}: {}, {}", task.number, task.title, task.status.label());
    h.hover_at(egui::pos2(4., 4.));
    h.step();
    h.get_by_label(&label).focus();
    settle(&mut h);
    h.key_press(egui::Key::Enter);
    settle(&mut h);
    assert!(matches!(&h.state().dialog, Some(Dialog::Task(edit)) if edit.task.id == task.id));
}
