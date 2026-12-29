//! Write each permission decision once, outside the paint loop. One batch
//! shares a worker and a connection, but each request gets its own result.
use super::{JarvisApp, Resolved};
use crate::theme;
use jarvis_core::store::Store;
use std::collections::HashMap;
use std::sync::{mpsc, Arc};
use std::time::Instant;

pub(super) struct Pending {
    allow: bool,
    label: String,
    result: mpsc::Receiver<anyhow::Result<()>>,
}

#[derive(Default)]
pub(super) struct Approvals {
    pub(super) pending: HashMap<String, Pending>,
}

impl JarvisApp {
    pub(crate) fn deciding(&self, id: &str) -> bool {
        self.approvals.pending.contains_key(id)
    }

    pub fn decide(&mut self, id: &str, allow: bool) {
        self.decide_many(&[id], allow);
    }

    pub(crate) fn decide_many(&mut self, ids: &[&str], allow: bool) {
        let reason = (!allow).then_some("The user denied this. Ask them via send_message if you need it.");
        let words = crate::language::Words::new(&self.prefs.ui_language);
        let mut jobs = Vec::new();
        let mut pending = HashMap::new();
        for &id in ids {
            if self.deciding(id) || pending.contains_key(id) || self.resolved.iter().any(|r| r.key == id) {
                continue;
            }
            let label = self.snap.chats().flat_map(|t| t.perms.iter()).find(|p| p.id == id)
                .map(|p| format!("{} · {}", p.member, crate::shell::friendly_in(words, &p.tool)))
                .unwrap_or_default();
            if self.reader.is_none() {
                // Synchronous imports and headless rendering have no worker loop.
                let result = self.store.decide_permission(id, allow, reason);
                self.finish_decision(id.to_owned(), label, allow, result);
                continue;
            }
            let (send, result) = mpsc::channel();
            pending.insert(id.to_owned(), Pending { allow, label, result });
            jobs.push((id.to_owned(), send));
        }
        if jobs.is_empty() {
            return;
        }

        let path = self.store.path().to_owned();
        let started = self.sup.try_spawn_worker(std::thread::Builder::new(), move || {
            let store = Store::open_delivery(&path, Arc::default());
            for (id, send) in jobs {
                // The conditional update rejects requests already answered on another device.
                let result = match &store {
                    Ok(db) => db.decide_permission(&id, allow, reason),
                    Err(error) => Err(anyhow::anyhow!("{error:#}")),
                };
                if let Err(mpsc::SendError(Err(error))) = send.send(result) {
                    eprintln!("Permission decision failed during shutdown: {error:#}");
                }
            }
        });
        match started {
            Ok(()) => self.approvals.pending.extend(pending),
            Err(error) => self.toast_err(format!("Kunde inte spara beslutet. {error}")),
        }
    }

    pub(super) fn poll_approvals(&mut self) {
        if self.approvals.pending.is_empty() {
            return;
        }
        let mut finished = Vec::new();
        self.approvals.pending.retain(|id, pending| {
            let result = match pending.result.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => return true,
                Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!("Beslutet avbröts. Kontrollera frågan igen.")),
            };
            finished.push((id.clone(), std::mem::take(&mut pending.label), pending.allow, result));
            false
        });
        for (id, label, allow, result) in finished {
            self.finish_decision(id, label, allow, result);
        }
    }

    fn finish_decision(&mut self, id: String, label: String, allow: bool, result: anyhow::Result<()>) {
        if self.act(result).is_some() {
            let words = crate::language::Words::new(&self.prefs.ui_language);
            let (word, color) = if allow { (words.text("Allowed"), theme::pal().green) } else { (words.text("Denied"), theme::pal().red) };
            self.resolved.push(Resolved { key: id, text: format!("{word}: {label}"), color, at: Instant::now() });
        }
    }
}
