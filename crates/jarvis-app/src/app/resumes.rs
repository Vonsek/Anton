//! Wait for the database off the UI thread, once per interrupted member.
use super::JarvisApp;
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, TryRecvError};

#[derive(Default)]
pub(super) struct Resumes {
    pending: HashMap<String, Receiver<anyhow::Result<()>>>,
}

impl JarvisApp {
    pub fn resume_member(&mut self, member: &str) {
        if self.resumes.pending.contains_key(member) {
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
        if self.reader.is_none() {
            // Imports and synchronous headless rendering have no worker loop.
            self.act(self.sup.resume_if_current(member, version));
            return;
        }

        let id = member.to_owned();
        let supervisor = self.sup.clone();
        let (sender, receiver) = channel();
        self.resumes.pending.insert(id.clone(), receiver);
        self.sup.spawn_worker(move || {
            let result = supervisor.resume_if_current(&id, version);
            if let Err(std::sync::mpsc::SendError(Err(error))) = sender.send(result) {
                eprintln!("Retry failed while closing the window: {error:#}");
            }
        });
    }

    pub(super) fn poll_resumes(&mut self) {
        if self.resumes.pending.is_empty() {
            return;
        }
        let mut finished = Vec::new();
        self.resumes.pending.retain(|_, receiver| {
            let result = match receiver.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return true,
                Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("Försöket avbröts oväntat.")),
            };
            finished.push(result);
            false
        });
        for result in finished {
            self.act(result);
        }
    }
}
