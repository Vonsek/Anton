//! A source is a jump inside the selected transcript. It never routes the
//! window, restores a thread, edits a draft or changes the conversation tab.
use crate::app::JarvisApp;
use jarvis_core::{
    assistant,
    brain::map::{self, Chat},
    model::{Member, Message, EVERYONE},
    store::Store,
};
use std::{
    path::PathBuf,
    sync::{mpsc, Arc, Weak},
    time::Duration,
};

pub(crate) struct Jump {
    path: PathBuf,
    chat: Chat,
    query: String,
    member: String,
    lead: bool,
    id: String,
    // Older owner pages follow edits and deletions through Reading itself.
    rows: Option<Weak<Vec<Message>>>,
}

// Keep the displayed page guarded until a replacement is actually accepted.
pub(crate) struct Pending {
    jump: Jump,
    private_ids: Vec<String>,
    reply: mpsc::Receiver<anyhow::Result<Message>>,
}

impl Jump {
    fn current(&self, app: &JarvisApp, team: &str) -> bool {
        team == self.chat.team && self.path == app.store.path()
            && selected(app, &self.chat).is_some_and(|m| m.id == self.member && m.is_lead == self.lead)
    }
}

fn selected<'a>(app: &'a JarvisApp, chat: &Chat) -> Option<&'a Member> {
    if !super::current(app, chat) { return None; }
    let view = app.snap.team(&chat.team)?;
    match chat.conversation.as_deref() {
        None => view.member(assistant::NAME),
        Some(EVERYONE) => view.lead(),
        Some(name) => view.member(name),
    }
}

fn unavailable(app: &mut JarvisApp) {
    let words = crate::language::Words::new(&app.prefs.ui_language);
    app.toast_info(words.text("Source message unavailable"));
}

pub(super) fn open(app: &mut JarvisApp, chat: &Chat, message: &str, query: &str) {
    let Some(who) = selected(app, chat) else { return unavailable(app) };
    let Some(view) = app.snap.team(&chat.team) else { return unavailable(app) };
    let (send, receive) = mpsc::channel();
    let jump = Jump {
        path: app.store.path().to_owned(), chat: chat.clone(), id: message.to_owned(), query: query.to_owned(),
        member: who.id.clone(), lead: who.is_lead, rows: Some(Arc::downgrade(&view.messages)),
    };
    let (path, chat, id) = (jump.path.clone(), jump.chat.clone(), jump.id.clone());
    let query = jump.query.clone();
    let (name, member, lead) = (who.name.clone(), who.id.clone(), who.is_lead);
    app.reading.pending_source = Some(Pending {
        jump, reply: receive,
        private_ids: view.saved.get(message).into_iter().flatten()
            .filter(|note| !note.removed).map(|note| note.id.clone()).collect(),
    });
    app.sup.spawn_worker(move || {
        let result = Store::open_reader(&path, Duration::from_millis(75)).and_then(|store| {
            store.read_snapshot(|s| {
                anyhow::ensure!(!jarvis_core::threads::archived(s, &chat.team), "Archived");
                anyhow::ensure!(s.member_by_name(&chat.team, &name)?
                    .is_some_and(|m| m.id == member && m.is_lead == lead), "Role changed");
                // Recheck the same access and source filters as the map, including
                // links to messages older than either visible window.
                anyhow::ensure!(map::read_matching(s, &chat, &query)?.nodes.iter()
                    .any(|n| n.source.as_deref() == Some(id.as_str())), "Source gone");
                s.message(&id)?.filter(|m| m.team_id == chat.team).ok_or_else(|| anyhow::anyhow!("Message gone"))
            })
        });
        // The channel is private to this jump. Leaving the tab drops its receiver.
        drop(send.send(result));
    });
}

fn accept(app: &mut JarvisApp, team: &str, pending: Pending) {
    // Never navigate behind a new modal, even if it closes before the reply.
    if app.dialog.is_some() || !pending.jump.current(app, team) { return; }
    let row = match pending.reply.try_recv() {
        Err(mpsc::TryRecvError::Empty) => {
            app.reading.pending_source = Some(pending);
            return;
        }
        Ok(Ok(row)) => row,
        Ok(Err(_)) | Err(mpsc::TryRecvError::Disconnected) => return unavailable(app),
    };
    let Some(view) = app.snap.team(team) else { return };
    let mut jump = pending.jump;
    // Forgetting changes the saved facts without changing the chat.
    // Guard the jump only. The original transcript remains readable.
    let saved = view.saved.get(&jump.id);
    if pending.private_ids.iter().any(|id| !saved.is_some_and(|notes|
        notes.iter().any(|note| !note.removed && note.id == *id)))
    {
        return unavailable(app);
    }
    let loaded = view.messages.iter().any(|m| m == &row);
    let rows = Arc::downgrade(&view.messages);
    if !loaded && jump.rows.as_ref().is_some_and(|old| !old.ptr_eq(&rows)) {
        // A deletion or edit might have overtaken the reply.
        return open(app, &jump.chat, &jump.id, &jump.query);
    }
    let owner = jump.chat.conversation.is_none()
        || (jump.lead && jump.chat.conversation.as_deref() != Some(EVERYONE));
    if owner && loaded {
        app.reading.open(view, &jump.id);
    } else {
        app.reading.source_page(row, owner);
    }
    jump.rows = (!owner || loaded).then_some(rows);
    app.reading.source = Some(jump);
}

pub(crate) fn poll(app: &mut JarvisApp, team: &str) {
    if let Some(pending) = app.reading.pending_source.take() { accept(app, team, pending); }
    let Some(mut jump) = app.reading.source.take() else { return };
    if !jump.current(app, team) { return app.reading.latest(); }
    let Some(view) = app.snap.team(team) else { return app.reading.latest() };
    let Some(page) = app.reading.page(team) else { return };
    let Some(row) = page.last().filter(|m| m.id == jump.id) else { return app.reading.latest() };
    if let Some(previous) = &mut jump.rows {
        let rows = Arc::downgrade(&view.messages);
        if !previous.ptr_eq(&rows) {
            if !view.messages.iter().any(|m| m == row) {
                // Refreshing a deleted row must never supersede a newer click.
                let pending = app.reading.pending_source.take();
                app.reading.latest();
                app.reading.pending_source = pending;
                if app.reading.pending_source.is_none() { open(app, &jump.chat, &jump.id, &jump.query); }
                return;
            }
            *previous = rows;
        }
    }
    app.reading.source = Some(jump);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Route;
    use jarvis_core::{
        memory::{self, private},
        model::{Member, PermissionMode, Team, USER},
        supervisor::Supervisor,
    };
    use std::{sync::Arc, time::Instant};

    fn setup() -> (tempfile::TempDir, JarvisApp) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let sup = Supervisor::new(root.join("jarvis.db"), root.into(), "fixture".into(), Arc::new(|_| None));
        let mut app = JarvisApp::headless(&egui::Context::default(), root.into(), sup).unwrap();
        assistant::ensure(&mut app.store, root).unwrap();
        let team = Team {
            id: "atlas".into(), name: "Atlas".into(), description: String::new(),
            project_path: root.to_string_lossy().into(), permission_mode: PermissionMode::Ask,
            isolate_plugins: false, created_at: 1,
        };
        app.store.create_team(&team, &[Member::new("atlas", "chief", true), Member::new("atlas", "dev", false)]).unwrap();
        app.refresh();
        (dir, app)
    }

    fn project(app: &mut JarvisApp, tab: &str) -> Chat {
        app.go(Route::Team("atlas".into()));
        app.ui_for("atlas").conversation = tab.into();
        app.ui_for("atlas").draft = "do not send".into();
        Chat { team: "atlas".into(), conversation: Some(tab.into()) }
    }

    fn settle(app: &mut JarvisApp, chat: &Chat) {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            poll(app, &chat.team);
            if app.reading.pending_source.is_none() { return; }
            assert!(Instant::now() < until, "source lookup did not finish");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn direct_and_lead_sources_older_than_the_window_open_at_the_exact_row() {
        let (_dir, mut app) = setup();
        for (team, to) in [(assistant::ID, assistant::NAME), ("atlas", "chief")] {
            let msg = app.store.post_display_message(team, USER, to, "Keep report dates visible").unwrap();
            let mut other = None;
            if team == assistant::ID {
                let anton = app.store.member_by_name(team, to).unwrap().unwrap();
                private::add_from_anton(&app.store, &anton, &msg.text, &msg.id, None).unwrap();
            } else {
                assert!(memory::remember_from(&app.store, "Show the report date", memory::Source {
                    who: to.into(), kind: "agent".into(), team_id: Some(team.into()), message_id: Some(msg.id.clone()),
                }).unwrap());
                let second = app.store.post_display_message(team, USER, to, "Use the coastal route").unwrap();
                assert!(memory::remember_from(&app.store, &second.text, memory::Source {
                    who: to.into(), kind: "agent".into(), team_id: Some(team.into()), message_id: Some(second.id.clone()),
                }).unwrap());
                other = Some(second);
            }
            rusqlite::Connection::open(app.store.path()).unwrap().execute(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<401)
                 INSERT INTO messages(id,team_id,sender,recipient,text,created_at)
                 SELECT ?1||i,?1,'user',?2,'Later message '||i,?3+i FROM n",
                rusqlite::params![team, to, other.as_ref().unwrap_or(&msg).created_at],
            ).unwrap();
            app.refresh();
            assert!(!app.snap.team(team).unwrap().messages.iter().any(|m| m.id == msg.id));
            let chat = if team == assistant::ID {
                app.go(Route::Home);
                Chat { team: team.into(), conversation: None }
            } else {
                project(&mut app, to)
            };
            open(&mut app, &chat, &msg.id, "");
            settle(&mut app, &chat);
            let page = app.reading.page(team).unwrap();
            assert_eq!(page.last(), Some(&msg));
            app.reading.older(app.snap.team(team).unwrap(), &page);
            assert!(app.reading.more());
            if team == assistant::ID {
                let saved = private::all(&app.store).unwrap().remove(0);
                private::forget(&app.store, &saved).unwrap();
                app.store.post_display_message(team, USER, to, "Later question about travel").unwrap();
                app.refresh();
                poll(&mut app, team);
                assert_eq!(app.reading.page(team).unwrap().last(), Some(&msg));
                assert!(app.reading.source.is_some() && app.reading.pending_source.is_none());
                app.reading.older(app.snap.team(team).unwrap(), &page);
                let request = app.reading.wanted().unwrap();
                let rows = request.read(&app.store);
                app.reading.receive(crate::state::OlderPage { request, rows }).unwrap();
                assert_eq!(app.reading.page(team).unwrap().last(), Some(&msg));
            } else if let Some(second) = other {
                assert!(!app.snap.team(team).unwrap().messages.iter().any(|m| m.id == second.id));
                app.reading.ask();
                let request = app.reading.wanted().unwrap();
                let rows = request.read(&app.store);
                open(&mut app, &chat, &second.id, "");
                settle(&mut app, &chat);
                let next = app.reading.page(team).unwrap();
                assert_eq!(next.last(), Some(&second));
                app.reading.older(app.snap.team(team).unwrap(), &next);
                app.reading.receive(crate::state::OlderPage { request, rows }).unwrap();
                assert_eq!(app.reading.page(team).unwrap().last(), Some(&second));
            }
        }
    }

    #[test]
    fn only_the_selected_group_or_agent_row_opens_and_switching_clears_it() {
        let (_dir, mut app) = setup();
        app.store.post_display_message("atlas", USER, "chief", "Lead traffic").unwrap();
        let group = app.store.post_display_message("atlas", "chief", "dev", "Check the blueprints").unwrap();
        let dev = app.store.post_display_message("atlas", USER, "dev", "Review the icon").unwrap();
        app.refresh();
        for (tab, message, other) in [(EVERYONE, &group, &dev), ("dev", &dev, &group)] {
            let chat = project(&mut app, tab);
            open(&mut app, &chat, &other.id, "");
            settle(&mut app, &chat);
            assert!(app.reading.page("atlas").is_none());
            open(&mut app, &chat, &message.id, "");
            settle(&mut app, &chat);
            assert_eq!(app.reading.page("atlas").unwrap().as_slice(), std::slice::from_ref(message));
            assert_eq!(app.ui_for("atlas").conversation, tab);
            assert_eq!(app.ui_for("atlas").draft, "do not send");
            app.ui_for("atlas").conversation = "chief".into();
            poll(&mut app, "atlas");
            assert!(app.reading.page("atlas").is_none());
        }
    }

    #[test]
    fn loaded_lead_history_ends_at_the_source_and_drops_deleted_rows() {
        let (_dir, mut app) = setup();
        let say = |to, text| app.store.post_display_message("atlas", USER, to, text).unwrap();
        let first = say("chief", "Review the report");
        say("dev", "Keep this in the agent tab");
        let target = say("lead", "Include the approval date");
        say("chief", "Later message");
        app.refresh();
        let chat = project(&mut app, "chief");
        let version = app.store.data_version();
        open(&mut app, &chat, &target.id, "");
        settle(&mut app, &chat);
        assert_eq!(app.store.data_version(), version);
        assert_eq!(app.reading.page("atlas").unwrap().as_slice(), &[first, target.clone()]);
        rusqlite::Connection::open(app.store.path()).unwrap()
            .execute("DELETE FROM messages WHERE id=?1", [&target.id]).unwrap();
        app.refresh();
        settle(&mut app, &chat);
        assert!(app.reading.page("atlas").is_none());
    }

    #[test]
    fn a_stale_thread_view_cannot_restore_an_archived_source() {
        use jarvis_core::threads;
        let (dir, mut app) = setup();
        let thread = threads::create(&mut app.store, dir.path(), "Hidden", None).unwrap();
        let msg = app.store.post_display_message(&thread.id, USER, assistant::NAME, "Examine the receipts").unwrap();
        app.refresh();
        app.go(Route::Team(thread.id.clone()));
        threads::set_archived(&app.store, &thread.id, true).unwrap();
        let chat = Chat { team: thread.id, conversation: None };
        open(&mut app, &chat, &msg.id, "");
        settle(&mut app, &chat);
        assert!(app.reading.page(&chat.team).is_none());
        assert!(threads::archived(&app.store, &chat.team));
    }

    fn ready_reply(app: &mut JarvisApp, expected: &Message) {
        let pending = app.reading.pending_source.as_mut().unwrap();
        let row = pending.reply.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        assert_eq!(&row, expected);
        let (send, receive) = mpsc::channel();
        send.send(Ok(row)).unwrap();
        pending.reply = receive;
    }

    #[test]
    fn forgetting_while_a_source_reply_waits_cancels_the_jump_but_not_normal_history() {
        let (_dir, mut app) = setup();
        let team = assistant::ID;
        let anton = app.store.member_by_name(team, assistant::NAME).unwrap().unwrap();
        let msg = app.store.post_display_message(team, USER, assistant::NAME, "We meet at the waterfront").unwrap();
        let note = private::add_from_anton(&app.store, &anton, &msg.text, &msg.id, None).unwrap();
        app.refresh();
        app.go(Route::Home);
        let chat = Chat { team: team.into(), conversation: None };
        let revision = app.store.chat_revision(team).unwrap();
        open(&mut app, &chat, &msg.id, "");
        // The successful read must predate the change, independent of thread scheduling.
        ready_reply(&mut app, &msg);
        private::forget(&app.store, &note).unwrap();
        app.refresh();
        assert_eq!(app.store.chat_revision(team).unwrap(), revision);
        settle(&mut app, &chat);
        assert!(app.reading.page(team).is_none());
        app.reading.open(app.snap.team(team).unwrap(), &msg.id);
        poll(&mut app, team);
        assert_eq!(app.reading.page(team).unwrap().last(), Some(&msg));
    }

    #[test]
    fn a_new_modal_cancels_the_pending_jump_without_replacing_open_history() {
        let (_dir, mut app) = setup();
        let first = app.store.post_display_message("atlas", USER, "chief", "Review the report").unwrap();
        let next = app.store.post_display_message("atlas", USER, "chief", "Compare the dates").unwrap();
        app.refresh();
        let chat = project(&mut app, "chief");
        app.reading.open(app.snap.team("atlas").unwrap(), &first.id);
        open(&mut app, &chat, &next.id, "");
        ready_reply(&mut app, &next);
        app.dialog = Some(crate::app::Dialog::Shortcuts);
        poll(&mut app, "atlas");
        app.dialog = None;
        settle(&mut app, &chat);
        assert_eq!(app.reading.page("atlas").unwrap().last(), Some(&first));
    }

    #[test]
    fn leaving_the_conversation_cancels_pending_navigation_and_keeps_history_and_draft() {
        use crate::app::TeamTab;
        use egui_kittest::{kittest::Queryable, Harness};
        let (_dir, mut app) = setup();
        let first = app.store.post_display_message("atlas", USER, "chief", "Review the report").unwrap();
        let next = app.store.post_display_message("atlas", USER, "chief", "Compare the dates").unwrap();
        app.refresh();
        let chat = project(&mut app, "chief");
        app.reading.open(app.snap.team("atlas").unwrap(), &first.id);
        let words = crate::language::Words::new(&app.prefs.ui_language);
        let mut h = Harness::builder()
            .with_size(egui::vec2(1280.0, 900.0))
            .with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app| crate::team::workspace(app, ui, "atlas"), app);
        h.run_steps(3);
        for by_click in [true, false] {
            open(h.state_mut(), &chat, &next.id, "");
            ready_reply(h.state_mut(), &next);
            let (send, receive) = mpsc::channel();
            h.state_mut().reading.pending_source.as_mut().unwrap().reply = receive;
            if by_click {
                h.get_by_label(words.text("Tasks")).click();
            } else {
                h.state_mut().layout.tab = TeamTab::Tasks;
            }
            h.run_steps(3);
            assert_eq!(h.state().layout.tab, TeamTab::Tasks);
            assert!(send.send(Ok(next.clone())).is_err());
            h.state_mut().layout.tab = TeamTab::Conversation;
            h.run_steps(3);
            assert_eq!(h.state().reading.page("atlas").unwrap().last(), Some(&first));
            assert_eq!(h.state().team_ui["atlas"].draft, "do not send");
        }
    }

    #[test]
    fn a_failed_or_cancelled_second_jump_preserves_the_first_sources_role_guard() {
        for cancelled in [false, true] {
            let (_dir, mut app) = setup();
            let first = app.store.post_display_message("atlas", USER, "dev", "Review the sketch").unwrap();
            let second = app.store.post_display_message("atlas", USER, "dev", "Compare the colours").unwrap();
            app.refresh();
            let chat = project(&mut app, "dev");
            open(&mut app, &chat, &first.id, "");
            settle(&mut app, &chat);
            if cancelled {
                open(&mut app, &chat, &second.id, "");
                ready_reply(&mut app, &second);
                app.dialog = Some(crate::app::Dialog::Shortcuts);
            } else {
                open(&mut app, &chat, "missing", "");
            }
            settle(&mut app, &chat);
            app.dialog = None;
            assert_eq!(app.reading.page("atlas").unwrap().last(), Some(&first));
            for member in &mut app.snap.teams.iter_mut().find(|t| t.id() == "atlas").unwrap().members {
                member.is_lead = member.name == "dev";
            }
            poll(&mut app, "atlas");
            assert!(app.reading.page("atlas").is_none());
            assert_eq!(app.team_ui["atlas"].draft, "do not send");
        }
    }

    #[test]
    fn a_late_source_cannot_replace_another_tab_or_a_new_leads_history() {
        let (_dir, mut app) = setup();
        let msg = app.store.post_display_message("atlas", USER, "dev", "Review this sketch").unwrap();
        app.refresh();
        let chat = project(&mut app, "dev");
        open(&mut app, &chat, &msg.id, "");
        app.reading.latest();
        app.ui_for("atlas").conversation = "chief".into();
        settle(&mut app, &chat);
        assert!(app.reading.page("atlas").is_none());
        app.ui_for("atlas").conversation = "dev".into();
        open(&mut app, &chat, &msg.id, "");
        for member in &mut app.snap.teams.iter_mut().find(|t| t.id() == "atlas").unwrap().members {
            member.is_lead = member.name == "dev";
        }
        settle(&mut app, &chat);
        assert!(app.reading.page("atlas").is_none());
        app.sup.stop_all_and_wait(Duration::from_secs(5));
    }
}
