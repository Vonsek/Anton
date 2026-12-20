//! Stop requests are ordered per team. Process shutdown and SQLite writes
//! can take seconds, so the desktop receives the result on a later frame.
use super::JarvisApp;
use jarvis_core::supervisor::Supervisor;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{channel, Receiver, TryRecvError};

#[derive(Clone, Debug)]
enum Request {
    Turns(HashSet<String>),
    Team,
}

impl Request {
    fn run(&self, sup: &Supervisor, team: &str) -> anyhow::Result<()> {
        match self {
            Self::Team => sup.stop(team),
            Self::Turns(ids) => {
                let failures: Vec<_> = ids.iter()
                    .filter_map(|id| sup.interrupt(id).err())
                    .map(|error| format!("{error:#}"))
                    .collect();
                anyhow::ensure!(failures.is_empty(), "{}", failures.join("\n"));
                Ok(())
            }
        }
    }

    fn success(&self, team: &str) -> &'static str {
        match self {
            Self::Team => "Teamet är stoppat",
            Self::Turns(_) if team == jarvis_core::assistant::ID => "Anton har stannat.",
            Self::Turns(_) => "Arbetet har stoppats.",
        }
    }
}

struct Pending {
    active: Request,
    next: Option<Request>,
    result: Receiver<anyhow::Result<()>>,
}

impl Pending {
    // A second click cannot interrupt a future turn. A full stop takes priority
    // over any individual turns that have not yet been interrupted.
    fn extend(&mut self, request: Request) {
        let Request::Turns(active) = &self.active else { return };
        match request {
            Request::Team => self.next = Some(Request::Team),
            Request::Turns(mut more) => {
                more.retain(|id| !active.contains(id));
                if more.is_empty() { return; }
                match &mut self.next {
                    None => self.next = Some(Request::Turns(more)),
                    Some(Request::Turns(ids)) => ids.extend(more),
                    Some(Request::Team) => {}
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Stops {
    pending: HashMap<String, Pending>,
}

impl JarvisApp {
    pub fn stop(&mut self, team_id: &str) {
        self.request_stop(team_id, Request::Team);
    }

    pub fn interrupt_member(&mut self, team_id: &str, member_id: &str) {
        self.request_stop(team_id, Request::Turns(HashSet::from([member_id.to_owned()])));
    }

    pub fn stop_work(&mut self, team_id: &str) {
        let Some(team) = self.snap.team(team_id) else { return };
        let busy: HashSet<_> = team.members.iter().filter(|m| team.rt(&m.id).status.is_busy())
            .map(|m| m.id.clone()).collect();
        if !busy.is_empty() {
            self.request_stop(team_id, Request::Turns(busy));
        }
    }

    pub fn check_stopping(&mut self, team: &str) -> bool {
        if self.stops.pending.contains_key(team) {
            self.toast_info("Stopp pågår. Vänta ett ögonblick.");
            true
        } else {
            false
        }
    }

    fn request_stop(&mut self, team: &str, request: Request) {
        self.outbox.cancel(Some(team));
        if let Some(pending) = self.stops.pending.get_mut(team) {
            pending.extend(request);
            return;
        }
        // Synchronous imports and headless rendering have no background reader.
        if self.reader.is_none() {
            let result = request.run(&self.sup, team);
            if self.act(result).is_some() { self.toast(request.success(team)); }
            return;
        }
        let (tx, result) = channel();
        let supervisor = self.sup.clone();
        let id = team.to_owned();
        let work = request.clone();
        self.sup.spawn_worker(move || {
            // The receiver only disappears if the window closes.
            if let Err(std::sync::mpsc::SendError(Err(error))) = tx.send(work.run(&supervisor, &id)) {
                eprintln!("Stop request failed during shutdown: {error:#}");
            }
        });
        self.stops.pending.insert(team.to_owned(), Pending { active: request, next: None, result });
    }

    pub(super) fn poll_stops(&mut self) {
        if self.stops.pending.is_empty() { return; }
        let mut finished = Vec::new();
        self.stops.pending.retain(|team, pending| {
            let result = match pending.result.try_recv() {
                Err(TryRecvError::Empty) => return true,
                Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("Stoppet avbröts oväntat.")),
                Ok(result) => result,
            };
            finished.push((team.clone(), pending.active.success(team), pending.next.take(), result));
            false
        });
        for (team, message, next, result) in finished {
            self.dirty = true;
            match result {
                Err(error) => self.toast_err(format!("Kunde inte stoppa arbetet. {error:#}")),
                Ok(()) if next.is_none() => self.toast(message),
                Ok(()) => {}
            }
            if let Some(more) = next { self.request_stop(&team, more); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Route, TeamTab};
    use egui_kittest::kittest::Queryable;
    use jarvis_core::delegation;
    use jarvis_core::model::{new_id, now_ms, Member, PermissionMode, RunStatus, Team};
    use jarvis_core::providers::CliCommand;
    use jarvis_core::store::Store;
    use jarvis_core::supervisor::LaunchOptions;
    use std::sync::Arc;

    #[test]
    fn closing_after_team_stop_keeps_owner_intent_behind_a_pending_interrupt() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let sup = Supervisor::new(db.clone(), dir.path().into(), "fixture".into(),
            Arc::new(|_| Some(CliCommand::plain("fake-cli"))));
        let mut app = JarvisApp::headless(&egui::Context::default(), dir.path().into(), sup).unwrap();
        let team = Team {
            id: new_id(), name: "Stop fixture".into(), description: String::new(),
            project_path: dir.path().display().to_string(), created_at: now_ms(),
            permission_mode: PermissionMode::Ask, isolate_plugins: true,
        };
        let mut lead = Member::new(&team.id, "lead", true);
        lead.model = "fixture".into();
        app.store.create_team(&team, std::slice::from_ref(&lead)).unwrap();
        app.sup.launch(&team.id, LaunchOptions::default()).unwrap();
        let inbox = app.store.send_owner_message(&team.id, "lead", "Keep this request").unwrap();
        app.store.update_runtime(&lead.id, |rt| rt.status = RunStatus::Working).unwrap();
        assert!(delegation::can_auto_start(&app.store, &team.id).unwrap());
        app.refresh();
        app.go(Route::Team(team.id.clone()));
        app.layout.tab = TeamTab::Agents;
        let mut window = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1500.0, 920.0))
            .with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app: &mut JarvisApp| app.frame(ui), app);
        let ctx = window.ctx.clone();
        window.state_mut().start_snapshot_reader(&ctx).unwrap();
        window.run_steps(8);

        // Hold the real interrupt worker in SQLite until both controls have been pressed.
        let writer = rusqlite::Connection::open(&db).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        window.get_by_label("Avbryt").click();
        window.step();
        assert!(matches!(&window.state().stops.pending[&team.id].active,
            Request::Turns(ids) if ids.contains(&lead.id)));
        let pos = window.get_by_label("\u{E46C}  Stoppa").rect().center();
        window.hover_at(pos);
        window.drag_at(pos);
        window.step();
        // Queue only the release. A synthetic pointer-leave would render an extra frame.
        window.input_mut().events.push(egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE,
        });
        window.step();
        writer.execute_batch("ROLLBACK").unwrap();
        eframe::App::on_exit(window.state_mut(), None);
        drop(window);

        let reopened = Store::open(&db).unwrap();
        assert!(delegation::is_owner_stopped(&reopened, &team.id), "the queued full stop disappeared on exit");
        assert!(!delegation::can_auto_start(&reopened, &team.id).unwrap());
        assert_eq!(reopened.runtime(&lead.id).status, RunStatus::Offline);
        assert_eq!(reopened.pending_inbox(&lead.id).unwrap()[0].id, inbox.id);
    }
}
