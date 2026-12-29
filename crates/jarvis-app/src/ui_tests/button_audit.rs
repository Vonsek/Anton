//! Exercise the visible controls on disposable desktop profiles.
use super::*;

fn pending_id(env: &Env) -> String {
    let requests = store(env).pending_permissions(None).unwrap();
    assert_eq!(requests.len(), 1);
    requests[0].id.clone()
}

fn project(h: &mut Harness<'static, JarvisApp>, env: &Env) {
    let name = store(env).team(&env.team_id).unwrap().name;
    h.get_by_label(&format!("{name}, 1 väntar på dig")).click();
    settle(h);
    assert_eq!(h.state().route, Route::Team(env.team_id.clone()));
}

#[test]
fn direct_permission_title_keeps_anton_in_his_personal_conversation() {
    let env = seed();
    let direct = seed_jarvis(&env);
    let request = store(&env).create_permission(&direct, "Anton", "Read", "{}").unwrap();
    let mut h = harness(&env);
    h.state_mut().idea = "Keep this draft".into();
    settle(&mut h);

    h.get_by_label("Anton vill använda Read").click();
    settle(&mut h);

    assert_eq!(h.state().route, Route::Home, "personal request opened a team workspace");
    assert_eq!(h.state().idea, "Keep this draft");
    assert_eq!(store(&env).permission(&request.id).unwrap().state, PermissionState::Pending);
    assert!(h.query_by_label("Karta").is_none());
}

fn modal_must_block_decision(in_project: bool, key: egui::Key, expected: PermissionState) {
    let env = seed();
    let id = pending_id(&env);
    let mut h = harness(&env);
    settle(&mut h);
    if in_project {
        project(&mut h, &env);
    }
    h.key_press(egui::Key::F1);
    settle(&mut h);
    assert!(matches!(&h.state().dialog, Some(Dialog::Shortcuts)));

    h.key_press_modifiers(egui::Modifiers::COMMAND, key);
    settle(&mut h);
    assert_eq!(store(&env).permission(&id).unwrap().state, PermissionState::Pending,
               "a shortcut decided a request behind the help dialog");
    assert!(matches!(&h.state().dialog, Some(Dialog::Shortcuts)));

    h.key_press(egui::Key::Escape);
    settle(&mut h);
    assert!(h.state().dialog.is_none());
    h.key_press_modifiers(egui::Modifiers::COMMAND, key);
    settle(&mut h);
    assert_eq!(store(&env).permission(&id).unwrap().state, expected,
               "the same shortcut should work again after closing the dialog");
}

#[test]
fn help_blocks_the_home_approval_shortcut() {
    modal_must_block_decision(false, egui::Key::Enter, PermissionState::Allowed);
}

#[test]
fn help_blocks_the_project_rejection_shortcut() {
    modal_must_block_decision(true, egui::Key::Backspace, PermissionState::Denied);
}

#[test]
fn search_shortcut_escapes_without_leaving_a_project_or_losing_its_draft() {
    let env = seed();
    let mut h = harness(&env);
    settle(&mut h);
    project(&mut h, &env);
    h.state_mut().ui_for(&env.team_id).draft = "Keep the project draft".into();
    settle(&mut h);
    h.ctx.memory_mut(|m| m.request_focus(egui::Id::unique("sidebar-search")));
    settle(&mut h);
    h.input_mut().events.push(egui::Event::Text("filter-marker".into()));
    settle(&mut h);
    assert_eq!(h.state().search, "filter-marker");

    h.key_press(egui::Key::Escape);
    settle(&mut h);
    assert!(h.state().search.is_empty());
    assert_eq!(h.state().route, Route::Team(env.team_id.clone()));
    assert_eq!(h.state().team_ui[&env.team_id].draft, "Keep the project draft");
    assert_eq!(store(&env).pending_permissions(None).unwrap().len(), 1);
}

#[test]
fn settings_tabs_and_project_menu_keep_the_selected_project_unchanged() {
    use egui::accesskit::Role;
    let env = seed();
    let original = store(&env).team(&env.team_id).unwrap();
    let mut h = harness(&env);
    settle(&mut h);
    h.get_by_label("Inställningar").click();
    settle(&mut h);
    for (label, tab) in [
        ("Budget", SettingsTab::Budget),
        ("Minne", SettingsTab::Memory),
        ("Allmänt", SettingsTab::General),
    ] {
        h.get_by_role_and_label(Role::Tab, label).click();
        settle(&mut h);
        assert_eq!(h.state().route, Route::Settings(tab));
    }

    project(&mut h, &env);
    h.get_by_label("Mer").click();
    settle(&mut h);
    h.get_by_label("\u{E3B4}  Teaminställningar").click();
    settle(&mut h);
    assert!(matches!(&h.state().dialog, Some(Dialog::EditTeam(team)) if team.id == original.id));
    h.get_by_label("Avbryt").click();
    settle(&mut h);
    assert!(h.state().dialog.is_none());
    assert_eq!(h.state().route, Route::Team(env.team_id.clone()));
    assert_eq!(store(&env).team(&env.team_id).unwrap(), original);
}

#[test]
fn agent_details_open_the_selected_messages_and_filtered_logs() {
    let env = seed();
    let mut h = harness(&env);
    settle(&mut h);
    project(&mut h, &env);
    let db = store(&env);
    let agent = db.members(&env.team_id).unwrap().into_iter()
        .find(|m| !m.is_lead && db.runtime(&m.id).status == RunStatus::Working)
        .unwrap();
    let tab = "Agenter, 1 väntar";
    h.get_by_label(tab).click();
    settle(&mut h);
    h.get_by_label(&format!("{}, {}", agent.name, RunStatus::Working.label())).click();
    settle(&mut h);
    assert_eq!(h.state().team_ui[&env.team_id].selected.as_ref(), Some(&agent.name));
    h.get_by_label("Visa meddelanden").click();
    settle(&mut h);
    assert_eq!(h.state().layout.tab, TeamTab::Conversation);
    assert_eq!(h.state().team_ui[&env.team_id].conversation, agent.name);
    h.get_by_label("Tillbaka till Lead").click();
    settle(&mut h);
    assert_eq!(h.state().team_ui[&env.team_id].conversation, "lead");

    h.get_by_label(tab).click();
    settle(&mut h);
    h.get_by_label("Loggar").click();
    settle(&mut h);
    assert_eq!(h.state().layout.tab, TeamTab::Log);
    assert_eq!(h.state().team_ui[&env.team_id].log_member.as_ref(), Some(&agent.name));
}

#[test]
fn approving_all_requests_from_one_lead_leaves_other_teams_pending() {
    let env = seed();
    let db = store(&env);
    db.decide_permission(&pending_id(&env), false, None).unwrap();
    let mut requests = Vec::new();
    for team in db.teams().unwrap() {
        for tool in ["Read", "Write"] {
            requests.push(db.create_permission(&team.id, "lead", tool, "{}").unwrap());
        }
    }
    assert_eq!(requests.len(), 4);
    let mut h = harness(&env);
    settle(&mut h);
    h.get_by_label("Inställningar").click();
    settle(&mut h);
    let first = h.state().snap.chats().find(|team| !team.perms.is_empty()).unwrap().id().to_owned();
    h.get_by_label("Visa alla 4 som väntar").click();
    h.run_steps(40);
    h.get_by_label_contains("Tillåt alla från ").click();
    settle(&mut h);

    for request in &requests {
        let expected = if request.team_id == first { PermissionState::Allowed } else { PermissionState::Pending };
        assert_eq!(db.permission(&request.id).unwrap().state, expected,
                   "an agent name must not identify an agent across teams");
    }
}

enum ApprovalTarget {
    Home,
    Banner,
    Batch,
}

fn delayed_release_on_replaced_request(target: ApprovalTarget) {
    let env = seed();
    let db = store(&env);
    let initial = db.permission(&pending_id(&env)).unwrap();
    let another_request = || db.create_permission(&initial.team_id, &initial.member, &initial.tool, &initial.input).unwrap();
    let sibling = matches!(target, ApprovalTarget::Batch).then(another_request);
    let button = |h: &Harness<'static, JarvisApp>| match target {
        ApprovalTarget::Batch => h.get_by_label_contains("Tillåt alla från ").rect(),
        _ => h.get_by_label("Tillåt").rect(),
    };
    let mut h = harness(&env);
    settle(&mut h);
    if !matches!(target, ApprovalTarget::Home) {
        h.get_by_label("Inställningar").click();
    }
    if matches!(target, ApprovalTarget::Batch) {
        settle(&mut h);
        h.get_by_label("Visa alla 2 som väntar").click();
    }
    h.run_steps(28);
    let position = button(&h).center();
    h.hover_at(position);
    h.step();
    h.drag_at(position);
    h.step();

    // A separate device answers while the owner's desktop click is in progress.
    db.decide_permission(&initial.id, false, None).unwrap();
    let replacement = another_request();
    h.state_mut().refresh();
    h.step();
    assert!(button(&h).contains(position),
            "the replacement must occupy the same hit target");
    h.drop_at(position);
    settle(&mut h);

    assert_eq!(db.permission(&initial.id).unwrap().state, PermissionState::Denied);
    assert_eq!(db.permission(&replacement.id).unwrap().state, PermissionState::Pending,
               "a release on the old control accepted a different request");
    if let Some(other) = &sibling {
        assert_eq!(db.permission(&other.id).unwrap().state, PermissionState::Pending);
    }
    h.hover_at(position);
    h.drag_at(position);
    h.drop_at(position);
    settle(&mut h);
    assert_eq!(db.permission(&replacement.id).unwrap().state, PermissionState::Allowed);
    if let Some(other) = &sibling {
        assert_eq!(db.permission(&other.id).unwrap().state, PermissionState::Allowed);
    }
}

#[test]
fn banner_mouse_release_cannot_answer_a_replacement_request() {
    delayed_release_on_replaced_request(ApprovalTarget::Banner);
}

#[test]
fn home_mouse_release_cannot_answer_a_replacement_request() {
    delayed_release_on_replaced_request(ApprovalTarget::Home);
}

#[test]
fn batch_mouse_release_cannot_answer_a_changed_group() {
    delayed_release_on_replaced_request(ApprovalTarget::Batch);
}

#[test]
fn compact_home_keeps_approval_shortcuts_on_the_visible_row() {
    let env = seed();
    let id = pending_id(&env);
    let mut h = harness(&env);
    h.set_size(egui::vec2(1024.0, 392.0));
    settle(&mut h);
    h.get_by_label_contains("Visa alla");
    h.get_by_label("Tillåt");

    h.key_press(egui::Key::J);
    settle(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
    settle(&mut h);
    assert_eq!(store(&env).permission(&id).unwrap().state, PermissionState::Allowed,
               "a collapsed section must not move keyboard focus to an invisible row");
}

fn hold_decision_key(in_settings: bool, key: egui::Key, expected: PermissionState) {
    let env = seed();
    let db = store(&env);
    let initial = pending_id(&env);
    let next = db.create_permission(&env.team_id, "engine", "Read", "{}").unwrap();
    let mut h = harness(&env);
    settle(&mut h);
    if in_settings {
        h.get_by_label("Inställningar").click();
        settle(&mut h);
    }

    // Repeat the down event without releasing the key, as an OS keyboard repeat does.
    h.key_down_modifiers(egui::Modifiers::COMMAND, key);
    settle(&mut h);
    assert_eq!(db.pending_permissions(None).unwrap().len(), 1);
    h.state_mut().refresh();
    h.key_down_modifiers(egui::Modifiers::COMMAND, key);
    settle(&mut h);
    h.key_up_modifiers(egui::Modifiers::COMMAND, key);
    settle(&mut h);
    assert_eq!(db.pending_permissions(None).unwrap().len(), 1, "holding a key answered two requests");

    h.key_press_modifiers(egui::Modifiers::COMMAND, key);
    settle(&mut h);
    for id in [initial, next.id] {
        assert_eq!(db.permission(&id).unwrap().state, expected);
    }
}

#[test]
fn holding_approve_on_home_decides_only_one_request() {
    hold_decision_key(false, egui::Key::Enter, PermissionState::Allowed);
}

#[test]
fn holding_deny_on_the_banner_decides_only_one_request() {
    hold_decision_key(true, egui::Key::Backspace, PermissionState::Denied);
}

/// The harness records viewport and platform commands. No OS clipboard is involved.
#[test]
fn desktop_text_menus_round_trip_synthetic_clipboard_across_editors() {
    use egui::accesskit::Role;
    fn round_trip(
        h: &mut Harness<'static, JarvisApp>,
        role: Role,
        index: usize,
        name: &'static str,
        missing: &mut Vec<&'static str>,
    ) {
        h.get_all_by_role(role).nth(index).unwrap_or_else(|| panic!("missing editor: {name}")).click_secondary();
        settle(h);
        if h.query_by_label("Klistra in").is_none() {
            missing.push(name);
            return;
        }
        for item in ["Klipp ut", "Kopiera", "Markera allt"] {
            assert!(h.query_by_label(item).is_some(), "{name}: missing {item}");
        }
        h.get_by_label("Klistra in").click();
        h.step();
        assert!(
            h.output().viewport_output.values().any(|v| v.commands.iter().any(|c| matches!(c, egui::ViewportCommand::RequestPaste))),
            "{name}: did not request paste"
        );
        let text = format!("Räksmörgås ☕ {name}");
        h.input_mut().events.push(egui::Event::Paste(text.clone()));
        settle(h);
        assert_eq!(h.get_all_by_role(role).nth(index).unwrap().value().as_deref(), Some(text.as_str()),
            "{name}: paste missed the target, search {:?}, focus {:?}, field {:?}", h.state().search, h.ctx.memory(|m| m.focused()), egui::Id::unique("sidebar-search"));
        h.get_all_by_role(role).nth(index).unwrap().click_secondary();
        settle(h);
        h.get_by_label("Markera allt").click();
        settle(h);
        for action in ["Kopiera", "Klipp ut"] {
            h.get_all_by_role(role).nth(index).unwrap().click_secondary();
            settle(h);
            h.get_by_label(action).click();
            h.step();
            assert!(
                h.output().platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(t) if t == &text)),
                "{name}: {action} lost the selection"
            );
            settle(h);
            let current = h.get_all_by_role(role).nth(index).unwrap().value().unwrap_or_default();
            assert_eq!(current, if action == "Kopiera" { text.as_str() } else { "" }, "{name}: {action} changed the wrong text");
        }
    }

    let env = seed();
    let mut h = harness(&env);
    let mut missing = Vec::new();
    settle(&mut h);
    round_trip(&mut h, Role::MultilineTextInput, 0, "composer", &mut missing);
    round_trip(&mut h, Role::TextInput, 0, "search", &mut missing);

    h.set_size(egui::vec2(1500.0, 2200.0));
    h.state_mut().go(Route::Settings(SettingsTab::General));
    settle(&mut h);
    round_trip(&mut h, Role::MultilineTextInput, 0, "house rules", &mut missing);

    h.state_mut().go(Route::Settings(SettingsTab::Usage));
    settle(&mut h);
    h.get_by_label("Projektverktyg").click();
    settle(&mut h);
    assert_eq!(h.query_all_by_role(Role::MultilineTextInput).count(), 1);
    round_trip(&mut h, Role::MultilineTextInput, 0, "project memory", &mut missing);

    h.state_mut().go(Route::Night);
    settle(&mut h);
    round_trip(&mut h, Role::MultilineTextInput, 0, "night job", &mut missing);
    assert!(missing.is_empty(), "editors without a paste menu: {missing:?}");
}

#[test]
fn home_approval_click_stays_responsive_and_confirms_only_after_commit() {
    use std::time::{Duration, Instant};
    let env = seed();
    let db = store(&env);
    let id = pending_id(&env);
    let mut h = harness(&env);
    let ctx = h.ctx.clone();
    h.state_mut().start_snapshot_reader(&ctx).unwrap();
    settle(&mut h);

    let writer = rusqlite::Connection::open(env.dir.join("jarvis.db")).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(750));
        writer.execute_batch("ROLLBACK").unwrap();
    });

    let start = Instant::now();
    h.get_by_label("Tillåt").click();
    h.step();
    let elapsed = start.elapsed();
    let before_release = db.permission(&id).unwrap().state;
    let premature = h.state().resolved.iter().any(|row| row.key == id);
    if before_release == PermissionState::Pending {
        // A second click while waiting must not submit another answer.
        h.get_by_label("Tillåt").click();
        h.step();
    }
    release.join().unwrap();
    eprintln!("Home approval click with a 750ms SQLite writer: {elapsed:?}");
    assert!(elapsed < Duration::from_millis(250), "the approval blocked the window for {elapsed:?}");
    assert_eq!(before_release, PermissionState::Pending);
    assert!(!premature, "the owner saw a checkmark before the write was committed");

    let until = Instant::now() + Duration::from_secs(8);
    while h.state().snap.chats().any(|t| t.perms.iter().any(|p| p.id == id))
        || !h.state().resolved.iter().any(|row| row.key == id)
    {
        assert!(Instant::now() < until, "the committed answer never reached Home");
        h.run_steps(2);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(db.permission(&id).unwrap().state, PermissionState::Allowed);
    assert_eq!(h.state().resolved.iter().filter(|row| row.key == id).count(), 1);
    assert!(!h.state().toasts.iter().any(|toast| toast.kind == crate::app::ToastKind::Error),
        "a repeated click reported a spurious error");
}
