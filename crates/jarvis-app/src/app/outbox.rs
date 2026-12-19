//! Deliver from a worker without taking ownership of the live editor.
//! A confirmation applies only to the same conversation and submitted files.
use super::{JarvisApp, Route};
use crate::conv;
use jarvis_core::{assistant, store::Store, uploads};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{channel, Receiver, TryRecvError},
    Arc,
};
use std::time::Instant;

struct Pending {
    team: String,
    previous_channel: Option<String>,
    lead: Option<String>,
    welcome: Option<Instant>,
    draft: String,
    files: Vec<PathBuf>,
    result: Receiver<anyhow::Result<()>>,
    cancelled: Arc<AtomicBool>,
    context: egui::Context,
}

#[derive(Default)]
pub(super) struct Outbox {
    pending: HashMap<String, Pending>,
}

impl Outbox {
    pub(super) fn cancel(&self, team: Option<&str>) {
        for delivery in self.pending.values() {
            if team.is_none_or(|id| id == delivery.team) {
                delivery.cancelled.store(true, Ordering::Release);
            }
        }
    }
}

impl JarvisApp {
    pub(crate) fn sending(&self, key: &str) -> bool {
        self.outbox.pending.contains_key(key)
    }

    pub(crate) fn file_in_flight(&self, key: &str, path: &std::path::Path) -> bool {
        self.outbox
            .pending
            .get(key)
            .is_some_and(|p| p.files.iter().any(|file| file == path))
    }

    /// True means immediately confirmed. Normal windows wait for poll_outbox
    /// and leave the field available for further typing in the meantime.
    pub(crate) fn submit_composer(
        &mut self,
        ctx: &egui::Context,
        key: &str,
        draft: &str,
        sent: conv::Sent,
        project: Option<(&str, &str)>,
    ) -> bool {
        let team = project.map_or(assistant::ID, |(id, _)| id);
        if self.sending(key) || self.check_stopping(team) {
            return false;
        }
        if self.reader.is_none() {
            return match project {
                Some((id, lead)) => self.send_with_files(id, lead, &sent.text, &sent.files),
                None => self.build_idea_with_files(&sent.text, &sent.files),
            };
        }
        let team = team.to_owned();
        let lead = project.map(|(_, name)| name.to_owned());
        let previous_channel = project.map(|(id, _)| self.ui_for(id).conversation.clone());
        let (tx, result) = channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let pending = Pending {
            team: team.clone(),
            previous_channel,
            lead: lead.clone(),
            welcome: self.welcome.as_ref().map(|w| w.started),
            draft: draft.to_owned(),
            files: sent.files.clone(),
            result,
            cancelled: cancelled.clone(),
            context: ctx.clone(),
        };
        let dir = self.data_dir.clone();
        let path = self.store.path().to_owned();
        let sup = self.sup.clone();
        let wake = ctx.clone();
        self.outbox.pending.insert(key.to_owned(), pending);
        conv::set_delivery_pending(ctx, key, true);
        self.sup.spawn_worker(move || {
            let deliver = || -> anyhow::Result<()> {
                let mut store = Store::open_delivery(&path, cancelled.clone())?;
                let uploaded = uploads::copy_batch(&dir, &team, &sent.files)?;
                anyhow::ensure!(!cancelled.load(Ordering::Acquire), "Meddelandet avbröts.");
                if let Some(lead) = lead {
                    assistant::send_project(&mut store, &sup, &team, &lead, &sent.text, uploaded.paths())?;
                } else {
                    assistant::send(&mut store, &sup, &dir, &sent.text, uploaded.paths())?;
                }
                uploaded.commit();
                Ok(())
            };
            if let Err(std::sync::mpsc::SendError(Err(error))) = tx.send(deliver()) {
                eprintln!("Delivery interrupted during shutdown: {error:#}");
            }
            wake.request_repaint();
        });
        false
    }

    pub(super) fn poll_outbox(&mut self) {
        if self.outbox.pending.is_empty() {
            return;
        }
        let mut finished = Vec::new();
        for (key, pending) in &self.outbox.pending {
            let result = match pending.result.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => continue,
                Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!(
                    "Leveransen avbröts. Kontrollera samtalet innan du försöker igen."
                )),
            };
            finished.push((key.clone(), result));
        }
        for (key, result) in finished {
            let Some(p) = self.outbox.pending.remove(&key) else {
                continue;
            };
            conv::set_delivery_pending(&p.context, &key, false);
            if self.act(result).is_none() {
                continue;
            }
            conv::clear_selection(&p.context, &key);
            if let Some(paths) = self.attachments.get_mut(&key) {
                paths.retain(|file| !p.files.contains(file));
                if paths.is_empty() {
                    self.attachments.remove(&key);
                }
            }
            if let Some(lead) = p.lead {
                let here = self.route == Route::Team(p.team.clone());
                let ui = self.ui_for(&p.team);
                if ui.draft == p.draft {
                    ui.draft.clear();
                }
                if here && Some(&ui.conversation) == p.previous_channel.as_ref() {
                    ui.conversation = lead;
                    self.reading.latest();
                }
            } else {
                if self.idea == p.draft {
                    self.idea.clear();
                }
                if self.route == Route::Home {
                    self.reading.latest();
                }
                if let Some(w) = self
                    .welcome
                    .as_mut()
                    .filter(|w| Some(w.started) == p.welcome)
                {
                    w.delivered = true;
                }
            }
        }
    }
}
