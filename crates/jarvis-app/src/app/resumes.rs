//! Wait for the database and for programs off the UI thread. One piece of work at a time per key.
use super::{explain, JarvisApp};
use jarvis_core::supervisor::Supervisor;
use std::collections::HashMap;
use std::sync::mpsc::{channel, SendError, TryRecvError};

/// True when the work is done and its answer has been given.
type Poll = Box<dyn FnMut(&mut JarvisApp) -> bool>;

#[derive(Default)]
pub(super) struct Resumes {
    pub(super) pending: HashMap<String, Poll>,
}

impl JarvisApp {
    /// Runs `work` outside the window and gives its answer to `done` in a later frame.
    pub(crate) fn work<T: Send + 'static>(
        &mut self, key: &str, work: impl FnOnce(&Supervisor) -> anyhow::Result<T> + Send + 'static,
        done: impl FnOnce(&mut JarvisApp, anyhow::Result<T>) + 'static,
    ) {
        if self.working_on(key) {
            return;
        }
        if self.reader.is_none() {
            // Imports and synchronous headless rendering have no worker loop.
            let result = work(&self.sup);
            return done(self, result);
        }
        let supervisor = self.sup.clone();
        let (sender, receiver) = channel();
        self.sup.spawn_worker(move || {
            if let Err(SendError(Err(error))) = sender.send(work(&supervisor)) {
                eprintln!("Work failed while closing the window: {error:#}");
            }
        });
        let mut done = Some(done);
        self.resumes.pending.insert(key.to_owned(), Box::new(move |app| {
            let result = match receiver.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return false,
                Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("Försöket avbröts oväntat.")),
            };
            if let Some(done) = done.take() { done(app, result); }
            true
        }));
    }

    pub(crate) fn working_on(&self, key: &str) -> bool {
        self.resumes.pending.contains_key(key)
    }

    pub fn resume_member(&mut self, member: &str) {
        if self.working_on(member) {
            return;
        }
        let Some(view) = self.snap.chats().find(|t| t.members.iter().any(|m| m.id == member)) else {
            self.toast_err("Agenten finns inte längre.");
            return;
        };
        let team = view.id().to_owned();
        let rt = view.rt(member);
        if self.check_stopping(&team) {
            return;
        }
        let version = Some((rt.status, rt.updated_at));
        let id = member.to_owned();
        self.work(member, move |sup| sup.resume_if_current(&id, version), |app, result| {
            app.act(result);
        });
    }

    /// The team did not start by itself, and the owner wants another try.
    pub(super) fn start_again(&mut self, team: String) {
        let id = team.clone();
        self.work(&format!("start:{team}"), move |sup| sup.launch_automatically(&id), move |app, result| {
            if let Err(error) = result {
                app.toast_start(Some(team), format!("Kunde inte starta om teamet. {}", explain(&error)));
            }
            app.dirty = true;
        });
    }

    pub(super) fn poll_resumes(&mut self) {
        if self.resumes.pending.is_empty() {
            return;
        }
        for key in self.resumes.pending.keys().cloned().collect::<Vec<_>>() {
            let Some(mut poll) = self.resumes.pending.remove(&key) else { continue };
            if !poll(self) {
                self.resumes.pending.insert(key, poll);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Dialog;
    use egui_kittest::kittest::Queryable;
    use jarvis_core::model::{new_id, now_ms, Member, PermissionMode, Team};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    #[test]
    fn slow_work_answers_in_a_later_frame_and_a_second_click_does_not_repeat_it() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let sup = Supervisor::new(dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), Arc::new(|_| None));
        let mut app = JarvisApp::headless(&ctx, dir.path().into(), sup).unwrap();
        app.start_snapshot_reader(&ctx).unwrap();
        let answers = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let (first, second) = (answers.clone(), answers.clone());
        let (go, wait) = channel::<()>();
        app.work("key", move |_| { wait.recv()?; Ok(1) }, move |_, result| first.borrow_mut().push(result.unwrap()));
        app.work("key", |_| Ok(2), move |_, result| second.borrow_mut().push(result.unwrap()));
        app.poll_resumes();
        assert!(app.working_on("key") && answers.borrow().is_empty());
        go.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(60);
        while app.working_on("key") {
            assert!(Instant::now() < deadline);
            app.poll_resumes();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(*answers.borrow(), [1]);
    }

    #[test]
    fn a_member_list_stays_on_screen_until_it_is_saved() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let ctx = egui::Context::default();
        let sup = Supervisor::new(db.clone(), dir.path().into(), "fixture".into(), Arc::new(|_| None));
        let mut app = JarvisApp::headless(&ctx, dir.path().into(), sup).unwrap();
        app.prefs.ui_language = "en".into();
        let team = Team {
            id: new_id(), name: "Members".into(), description: String::new(), created_at: now_ms(),
            project_path: dir.path().display().to_string(), permission_mode: PermissionMode::Ask, isolate_plugins: true,
        };
        app.store.create_team(&team, &[Member::new(&team.id, "lead", true)]).unwrap();
        app.start_snapshot_reader(&ctx).unwrap();
        let list = r#"[{"name":"dev"}]"#;
        app.dialog = Some(Dialog::MembersJson { team_id: team.id.clone(), text: list.into(), error: None });
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1100.0, 900.0))
            .with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app: &mut JarvisApp| crate::dialogs::show(app, ui.ctx()), app);
        h.run_steps(16);
        let writer = rusqlite::Connection::open(&db).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        h.get_by_label("Replace members").click();
        h.run_steps(3);
        let key = format!("members:{}", team.id);
        assert!(h.state().working_on(&key));
        assert!(matches!(&h.state().dialog, Some(Dialog::MembersJson { text, .. }) if text == list));
        assert_eq!(h.state().store.members(&team.id).unwrap().len(), 1);
        writer.execute_batch("ROLLBACK").unwrap();
        let deadline = Instant::now() + Duration::from_secs(60);
        while h.state().working_on(&key) {
            assert!(Instant::now() < deadline);
            h.state_mut().poll_resumes();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(h.state().dialog.is_none());
        assert_eq!(h.state().store.members(&team.id).unwrap().len(), 2);
    }
}
