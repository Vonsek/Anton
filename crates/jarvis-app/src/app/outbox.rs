//! Deliver from a worker without taking ownership of the live editor.
//! A confirmation applies only to the same conversation and submitted files.
use super::{drafts, JarvisApp, Route};
use crate::conv;
use crate::reviewed_png::Selection;
use jarvis_core::{assistant, model::Message, store::{drafts::Draft, Store}, uploads};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{channel, Receiver, TryRecvError},
    Arc,
};
use std::time::Instant;

enum Operation {
    Send(conv::Sent),
    Edit { id: String, expected: String, text: String },
    Answer { message: String, option: usize },
}

/// Where the answer to a question is on its way. The writing field is free meanwhile.
pub(crate) fn answer_key(message: &str) -> String {
    format!("answer:{message}")
}

pub(super) struct Pending {
    team: String,
    previous_channel: Option<String>,
    lead: Option<String>,
    welcome: Option<Instant>,
    draft: String,
    files: Vec<PathBuf>,
    crop: Option<Arc<Selection>>,
    edit_id: Option<String>,
    /// What a delivery takes with it. Only Send does.
    sent: Option<Draft>,
    result: Receiver<anyhow::Result<()>>,
    cancelled: Arc<AtomicBool>,
    context: egui::Context,
}

#[derive(Default)]
pub(super) struct Outbox {
    pub(super) pending: HashMap<String, Pending>,
}

impl Outbox {
    /// The draft is the message on its way, not something written after it. One that was called off may never
    /// get there, and the window can be gone before it says so. Keeping it is worth the risk that it was sent.
    pub(super) fn carries(&self, key: &str, draft: &Draft) -> bool {
        self.pending.get(key).is_some_and(|p| p.sent.as_ref() == Some(draft) && !p.cancelled.load(Ordering::Acquire))
    }

    /// The window now waits for this answer instead of the worker's.
    #[cfg(test)]
    pub(super) fn answer_from(&mut self, key: &str) -> std::sync::mpsc::Sender<anyhow::Result<()>> {
        let (answer, result) = channel();
        self.pending.get_mut(key).unwrap().result = result;
        answer
    }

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
        // Only the worker below saves reviewed pixels. Never send without them.
        if self.reader.is_none() && sent.crop.is_none() {
            return match project {
                Some((id, lead)) => self.send_with_files(id, lead, &sent.text, &sent.files),
                None => self.build_idea_with_files(&sent.text, &sent.files),
            };
        }
        self.enqueue(ctx, key, draft, team, project.map(|(_, name)| name), Operation::Send(sent));
        false
    }

    pub(crate) fn submit_edit(
        &mut self,
        ctx: &egui::Context,
        key: &str,
        draft: &str,
        message: Message,
        text: String,
    ) -> bool {
        let team = &message.team_id;
        if self.sending(key) || self.check_stopping(team) {
            return false;
        }
        if self.reader.is_none() {
            return self.act(self.store.edit_user_message(team, &message.id, &message.text, &text)).is_some();
        }
        let operation = Operation::Edit { id: message.id, expected: message.text, text };
        self.enqueue(ctx, key, draft, team, None, operation);
        false
    }

    /// The owner pressed an answer under a question from Anton.
    pub(crate) fn answer_question(&mut self, ctx: &egui::Context, chat: &str, message: &str, option: usize) {
        let key = answer_key(message);
        if self.sending(&key) || self.check_stopping(chat) {
            return;
        }
        if self.reader.is_none() {
            let sent = jarvis_core::asks::answer(&mut self.store, &self.sup, chat, message, option);
            if self.act(sent).is_some() {
                self.reading.latest();
                self.refresh();
            }
            return;
        }
        let operation = Operation::Answer { message: message.to_owned(), option };
        self.enqueue(ctx, &key, "", chat, None, operation);
    }

    fn enqueue(
        &mut self,
        ctx: &egui::Context,
        key: &str,
        draft: &str,
        team: &str,
        lead: Option<&str>,
        operation: Operation,
    ) {
        let previous_channel = lead.map(|_| self.ui_for(team).conversation.clone());
        let sent = match &operation {
            Operation::Send(sent) => Some(drafts::draft(draft, &sent.files, sent.crop.is_some(), conv::reply_quote(ctx, key))),
            // Nothing else than Send takes what is written in the field.
            _ => None,
        };
        let (saved, unsaved) = sent.clone().map_or_else(Default::default, |sent| self.send_draft(team, sent));
        let team = team.to_owned();
        let lead = lead.map(str::to_owned);
        let (files, crop, edit_id) = match &operation {
            Operation::Send(sent) => (sent.files.clone(), sent.crop.clone(), None),
            Operation::Edit { id, .. } => (Vec::new(), None, Some(id.clone())),
            Operation::Answer { .. } => (Vec::new(), None, None),
        };
        let (tx, result) = channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let pending = Pending {
            team: team.clone(),
            previous_channel,
            lead: lead.clone(),
            welcome: self.welcome.as_ref().map(|w| w.started),
            draft: draft.to_owned(),
            files,
            crop,
            edit_id,
            sent,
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
                let sent = match operation {
                    Operation::Send(sent) => sent,
                    Operation::Edit { id, expected, text } => {
                        return store.edit_user_message(&team, &id, &expected, &text);
                    }
                    Operation::Answer { message, option } => {
                        return jarvis_core::asks::answer(&mut store, &sup, &team, &message, option);
                    }
                };
                store.take_drafts_when_sent(&team, saved);
                if unsaved {
                    store.keep_draft_until_sent()?;
                }
                let mut uploaded = uploads::copy_batch(&dir, &team, &sent.files)?;
                if let Some(crop) = &sent.crop {
                    uploaded.save(&dir, &team, Selection::NAME, crop.bytes())?;
                }
                anyhow::ensure!(!cancelled.load(Ordering::Acquire), "Meddelandet avbröts.");
                if assistant::is_direct(&team) {
                    assistant::send_to(&mut store, &sup, &dir, &team, &sent.text, uploaded.paths())?;
                } else if let Some(lead) = lead {
                    assistant::send_project(&mut store, &sup, &team, &lead, &sent.text, uploaded.paths())?;
                }
                uploaded.commit();
                Ok(())
            };
            if let Err(std::sync::mpsc::SendError(Err(error))) = tx.send(deliver()) {
                eprintln!("Delivery interrupted during shutdown: {error:#}");
            }
            wake.request_repaint();
        });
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
            if let Some(sent) = &p.sent {
                self.draft_delivered(&p.team, sent);
            }
            if let Some(id) = p.edit_id {
                self.reading.edited(&id, &p.draft);
                let draft = if p.team == assistant::ID {
                    &mut self.idea
                } else {
                    &mut self.ui_for(&p.team).draft
                };
                conv::confirm_edit(&p.context, &key, &id, &p.draft, draft);
                continue;
            }
            conv::clear_selection(&p.context, &key);
            if let Some(crop) = &p.crop {
                conv::clear_crop(&p.context, &key, crop);
            }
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
                // An answer in a thread was often pressed on an older page.
                let here = match &self.route { Route::Home => Some(assistant::ID), Route::Team(id) => Some(id.as_str()), _ => None };
                if here == Some(p.team.as_str()) {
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
