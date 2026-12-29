//! A map owns its reader. Only a visible map asks for work, and closing it
//! disconnects its reply channel without waiting for SQLite or the layout.
use super::layout::Places;
use crate::app::JarvisApp;
use jarvis_core::{
    brain::map::{self, Chat, Graph},
    store::Store,
};
use std::{
    path::{Path, PathBuf},
    sync::{mpsc, Arc},
    time::{Duration, Instant},
};

const INTERVAL: Duration = Duration::from_millis(500);

pub(super) struct Scene {
    pub(super) graph: Graph,
    pub(super) places: Places,
}

// Keep the same read-only connection between jobs. SQLite data_version is
// connection-local and catches forgotten notes even when chat_revision does not.
struct Observation {
    store: Store,
    version: i64,
    query: String,
    scene: Arc<Scene>,
}

impl Observation {
    fn read(path: &Path, chat: &Arc<Chat>, query: String, previous: Option<Self>) -> anyhow::Result<Self> {
        let (store, old) = match previous {
            Some(last) => (last.store, Some((last.version, last.query, last.scene))),
            None => (Store::open_reader(path, Duration::from_millis(75))?, None),
        };
        // Take the stamp first so a racing commit always prompts another read.
        let version = store.data_version();
        anyhow::ensure!(version != 0, "Map database unavailable");
        if let Some((stamp, previous_query, scene)) = &old {
            if version == *stamp && *previous_query == query {
                return Ok(Self { store, version, query, scene: scene.clone() });
            }
        }
        let graph = store.read_snapshot(|s| map::read_matching(s, chat, &query))?;
        // Only this job and its dialog hold this key. If the dialog was closed
        // during the query, there is no reason to start the layout.
        anyhow::ensure!(Arc::strong_count(chat) > 1, "Map closed");
        // Layout work must not hold the database transaction open.
        let scene = match old {
            Some((_, _, scene)) if scene.graph == graph => scene,
            other => {
                let mut places = other.map(|(_, _, scene)| scene.places.clone()).unwrap_or_default();
                places.sync(&graph);
                Arc::new(Scene { graph, places })
            }
        };
        Ok(Self { store, version, query, scene })
    }
}

#[derive(Default)]
pub(super) struct Reader {
    session: Option<Session>,
}

struct Session {
    path: PathBuf,
    chat: Arc<Chat>,
    idle: Option<Observation>,
    pending: Option<mpsc::Receiver<anyhow::Result<Observation>>>,
    shown: Result<Option<Arc<Scene>>, ()>,
    shown_query: Option<String>,
    observed_refresh: Instant,
    next: Instant,
}

impl Reader {
    pub(super) fn shown_query(&self) -> Option<&str> {
        self.session.as_ref()?.shown_query.as_deref()
    }

    pub(super) fn poll(
        &mut self,
        app: &JarvisApp,
        ctx: &egui::Context,
        chat: &Chat,
        query: &str,
    ) -> Result<Option<Arc<Scene>>, ()> {
        let path = app.store.path();
        if self.session.as_ref().is_some_and(|s| s.path != path || s.chat.as_ref() != chat) {
            self.session = None;
        }
        let session = self.session.get_or_insert_with(|| Session {
            path: path.to_owned(),
            chat: Arc::new(chat.clone()),
            idle: None,
            pending: None,
            shown: Ok(None),
            shown_query: None,
            observed_refresh: app.snapshot_time(),
            next: Instant::now(),
        });
        session.poll(app, ctx, query)
    }
}

impl Session {
    fn poll(&mut self, app: &JarvisApp, ctx: &egui::Context, query: &str) -> Result<Option<Arc<Scene>>, ()> {
        if let Some(reply) = &self.pending {
            self.idle = match reply.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return self.shown.clone(),
                Ok(Ok(observation)) => Some(observation),
                Ok(Err(_)) | Err(mpsc::TryRecvError::Disconnected) => None,
            };
            self.pending = None;
            self.shown = self.idle.as_ref().map(|o| Some(o.scene.clone())).ok_or(());
            // The next worker takes idle while these results remain clickable.
            self.shown_query = self.idle.as_ref().map(|o| o.query.clone());
            self.next = Instant::now() + INTERVAL;
        }

        let wait = self.next.saturating_duration_since(Instant::now());
        // A newly displayed snapshot already observed a write. Pull the map
        // forward once, even if the snapshot arrived during the previous read.
        // Keep the normal deadline for idle checks and failed reads.
        let changed = self.shown.is_ok() && self.observed_refresh != app.snapshot_time();
        if wait.is_zero() || changed {
            self.observed_refresh = app.snapshot_time();
            let (send, receive) = mpsc::channel();
            self.pending = Some(receive);
            let previous = self.idle.take();
            // Coalesce typing into the normal background refresh. The
            // current graph is filtered synchronously on each keystroke.
            let query = query.trim().to_lowercase();
            let path = self.path.clone();
            let chat = Arc::downgrade(&self.chat);
            let ctx = ctx.clone();
            app.sup.spawn_worker(move || {
                let Some(chat) = chat.upgrade() else { return };
                let result = Observation::read(&path, &chat, query, previous);
                if send.send(result).is_ok() {
                    ctx.request_repaint();
                }
            });
        } else {
            ctx.request_repaint_after(wait);
        }
        self.shown.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jarvis_core::{assistant, brain::map::Kind, memory::private, model::USER, supervisor::Supervisor};

    fn fixture() -> (tempfile::TempDir, egui::Context, JarvisApp, Chat) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let sup = Supervisor::new(root.join("jarvis.db"), root.into(), "fixture".into(), Arc::new(|_| None));
        let ctx = egui::Context::default();
        let mut app = JarvisApp::headless(&ctx, root.into(), sup).unwrap();
        assistant::ensure(&mut app.store, root).unwrap();
        let chat = Chat { team: assistant::ID.into(), conversation: None };
        (dir, ctx, app, chat)
    }

    fn settle(reader: &mut Reader, app: &JarvisApp, ctx: &egui::Context, chat: &Chat) -> Result<Arc<Scene>, ()> {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let result = reader.poll(app, ctx, chat, "");
            if reader.session.as_ref().unwrap().pending.is_none() {
                return result?.ok_or(());
            }
            assert!(Instant::now() < until, "map reader never replied");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn open_after_clearing_search(docked: bool) {
        use crate::app::{Dialog, Route};
        use crate::memory_map::{dock, source, View, Words};
        use egui_kittest::{kittest::Queryable, Harness};

        let (_dir, ctx, mut app, chat) = fixture();
        let target = app.store.post_display_message(&chat.team, assistant::NAME, USER, "The icebreaker docks here.").unwrap();
        for i in 0..70 {
            app.store.post_display_message(&chat.team, USER, assistant::NAME, &format!("Later question {i}")).unwrap();
        }
        app.refresh();
        app.go(Route::Home);
        assert!(map::read(&app.store, &chat).unwrap().nodes.iter().all(|n| n.source.as_ref() != Some(&target.id)));
        let mut view = View::new(chat.clone());
        view.browse.query = "icebreaker".into();
        view.reader.poll(&app, &ctx, &chat, &view.browse.query).unwrap();
        let scene = settle(&mut view.reader, &app, &ctx, &chat).unwrap();
        let index = scene.graph.nodes.iter().position(|n| n.source.as_ref() == Some(&target.id)).unwrap();
        view.browse.select(&scene.graph, index);
        // Hold the next read in flight so clearing the filter and clicking
        // the still-visible result never depends on beating a timer.
        let (_send, receive) = mpsc::channel();
        let session = view.reader.session.as_mut().unwrap();
        session.idle = None;
        session.pending = Some(receive);
        let words = Words::new(&app.prefs.ui_language);
        if docked { app.memory_panel = Some(view); } else { app.dialog = Some(Dialog::MemoryMap(view)); }
        let mut h = Harness::builder()
            .with_size(egui::vec2(1500.0, 920.0))
            .with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app| {
                dock(app, ui);
                crate::dialogs::show(app, ui.ctx());
            }, app);
        h.run_steps(4);
        let clear = words.text(if docked { "Show all" } else { "Clear search" });
        h.get_by_label(clear).click();
        h.run_steps(3);
        assert!(h.query_by_label(clear).is_none());
        assert!(h.query_by_label(&target.text).is_some());
        h.get_by_label(words.text("Open message")).click();
        h.run_steps(2);
        let app = h.state_mut();
        assert!(app.reading.pending_source.is_some());
        let until = Instant::now() + Duration::from_secs(5);
        while app.reading.pending_source.is_some() {
            source::poll(app, &chat.team);
            assert!(Instant::now() < until, "source lookup did not finish");
            std::thread::sleep(Duration::from_millis(5));
        }
        let page = app.reading.page(&chat.team);
        assert_eq!(page.as_ref().and_then(|p| p.last()), Some(&target));
    }

    #[test]
    fn dialog_opens_visible_history_match_after_clearing_search() {
        open_after_clearing_search(false);
    }

    #[test]
    fn dock_opens_visible_history_match_after_clearing_search() {
        open_after_clearing_search(true);
    }

    #[test]
    fn reuses_layout_when_idle_or_an_unrelated_setting_changes() {
        let (_dir, ctx, app, chat) = fixture();
        let mut reader = Reader::default();
        assert!(matches!(reader.poll(&app, &ctx, &chat, ""), Ok(None)));
        let first = settle(&mut reader, &app, &ctx, &chat).unwrap();
        reader.session.as_mut().unwrap().next = Instant::now();
        let idle = settle(&mut reader, &app, &ctx, &chat).unwrap();
        assert!(Arc::ptr_eq(&first, &idle));
        app.store.set_meta("map_test", "changed").unwrap();
        reader.session.as_mut().unwrap().next = Instant::now();
        let changed = settle(&mut reader, &app, &ctx, &chat).unwrap();
        assert!(Arc::ptr_eq(&idle, &changed));
    }

    #[test]
    fn new_app_snapshot_shows_a_committed_note_before_the_fallback_poll() {
        let (_dir, ctx, mut app, chat) = fixture();
        let mut reader = Reader::default();
        let initial = settle(&mut reader, &app, &ctx, &chat).unwrap();
        // Keep the periodic fallback out of this check, even on a busy machine.
        reader.session.as_mut().unwrap().next = Instant::now() + Duration::from_secs(60);
        let anton = app.store.member_by_name(&chat.team, assistant::NAME).unwrap().unwrap();
        let msg = app.store.post_display_message(&chat.team, USER, assistant::NAME, "Ring efter lunch").unwrap();
        let note = private::add_from_anton(&app.store, &anton, &msg.text, &msg.id, None).unwrap();
        app.refresh();
        let saved = settle(&mut reader, &app, &ctx, &chat).unwrap();
        assert!(saved.graph.nodes.iter().any(|n| n.kind == Kind::Private && n.text == msg.text));
        assert!(!Arc::ptr_eq(&initial, &saved));

        reader.session.as_mut().unwrap().next = Instant::now() + Duration::from_secs(60);
        for _ in 0..5 {
            reader.poll(&app, &ctx, &chat, "").unwrap();
            assert!(reader.session.as_ref().unwrap().pending.is_none());
        }
        private::forget(&app.store, &note).unwrap();
        app.refresh();
        let forgotten = settle(&mut reader, &app, &ctx, &chat).unwrap();
        assert_eq!(forgotten.graph, map::read(&app.store, &chat).unwrap());
        assert!(forgotten.graph.nodes.iter().all(|n| n.kind != Kind::Private));
    }

    #[test]
    fn messages_change_the_scene_and_forgetting_a_note_needs_no_new_message() {
        let (_dir, ctx, app, chat) = fixture();
        let mut reader = Reader::default();
        let initial = settle(&mut reader, &app, &ctx, &chat).unwrap();
        let anton = app.store.member_by_name(&chat.team, assistant::NAME).unwrap().unwrap();
        let msg = app.store.post_display_message(&chat.team, USER, assistant::NAME, "Include dates in reports").unwrap();
        let note = private::add_from_anton(&app.store, &anton, &msg.text, &msg.id, None).unwrap();
        reader.session.as_mut().unwrap().next = Instant::now();
        let saved = settle(&mut reader, &app, &ctx, &chat).unwrap();
        assert!(!Arc::ptr_eq(&initial, &saved));
        assert!(saved.graph.nodes.iter().any(|n| n.kind == Kind::Private));
        assert_eq!(saved.graph, map::read(&app.store, &chat).unwrap());
        for i in 0..saved.graph.nodes.len() {
            assert!(saved.places.bounds().contains(saved.places.at(i)));
        }
        let revision = app.store.chat_revision(&chat.team).unwrap();
        private::forget(&app.store, &note).unwrap();
        assert_eq!(app.store.chat_revision(&chat.team).unwrap(), revision);
        reader.session.as_mut().unwrap().next = Instant::now();
        let forgotten = settle(&mut reader, &app, &ctx, &chat).unwrap();
        assert!(!Arc::ptr_eq(&saved, &forgotten));
        assert!(forgotten.graph.nodes.iter().all(|n| n.kind != Kind::Private));
        assert_eq!(forgotten.graph, map::read(&app.store, &chat).unwrap());
    }

    #[test]
    fn failures_hide_old_graph_and_retry_on_the_next_deadline() {
        let (_dir, ctx, app, chat) = fixture();
        let mut reader = Reader::default();
        settle(&mut reader, &app, &ctx, &chat).unwrap();
        let (send, receive) = mpsc::channel();
        reader.session.as_mut().unwrap().pending = Some(receive);
        reader.session.as_mut().unwrap().next = Instant::now();
        for _ in 0..5 {
            assert!(matches!(reader.poll(&app, &ctx, &chat, ""), Ok(Some(_))));
        }
        send.send(Err(anyhow::anyhow!("busy"))).unwrap();
        assert!(reader.poll(&app, &ctx, &chat, "").is_err());
        let session = reader.session.as_mut().unwrap();
        assert!(session.pending.is_none());
        assert!(session.next > Instant::now());
        session.next = Instant::now();
        assert!(settle(&mut reader, &app, &ctx, &chat).is_ok());
    }

    #[test]
    fn a_late_reply_cannot_reach_another_conversation_or_a_reopened_dialog() {
        let (_dir, ctx, app, chat) = fixture();
        let mut reader = Reader::default();
        settle(&mut reader, &app, &ctx, &chat).unwrap();
        let (old, pending) = mpsc::channel();
        reader.session.as_mut().unwrap().pending = Some(pending);
        let other = Chat { conversation: Some("other".into()), ..chat.clone() };
        assert!(matches!(reader.poll(&app, &ctx, &other, ""), Ok(None)));
        assert!(old.send(Err(anyhow::anyhow!("late"))).is_err());
        let (late, pending) = mpsc::channel();
        reader.session.as_mut().unwrap().pending = Some(pending);
        drop(reader);
        let mut reopened = Reader::default();
        assert!(matches!(reopened.poll(&app, &ctx, &chat, ""), Ok(None)));
        assert!(late.send(Err(anyhow::anyhow!("closed"))).is_err());
        drop(reopened);
        app.sup.stop_all_and_wait(Duration::from_secs(5));
    }
}
