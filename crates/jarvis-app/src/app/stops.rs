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
