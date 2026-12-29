//! Opens what was clicked in an answer: a web page in the browser, a conversation here.
use super::*;
use jarvis_core::assistant::{is_direct, ID};
use jarvis_core::threads;

impl JarvisApp {
    pub(super) fn open_links(&mut self, ctx: &egui::Context) {
        let (inside, web) = crate::answer::open_clicked(ctx);
        if let Err(e) = web { self.toast_err(e.to_string()); }
        for address in inside { self.open_chat(&address); }
    }

    /// Opens `#conversation` or `#conversation/message`. An archived thread comes back to the list.
    pub(crate) fn open_chat(&mut self, address: &str) {
        let Some((chat, _)) = threads::links::target(address) else { return };
        if self.snap.archived_threads.iter().any(|(id, _)| id == chat) {
            let (chat, address, from) = (chat.to_owned(), address.to_owned(), self.route.clone());
            return self.save_click(move |s| s.write(|| threads::set_archived(s, &chat, false)), move |app| {
                app.refresh();
                if app.route == from { app.show_chat(&address); }
            });
        }
        self.show_chat(address);
    }

    fn show_chat(&mut self, address: &str) {
        let Some((chat, message)) = threads::links::target(address) else { return };
        if self.snap.team(chat).is_none() {
            self.toast_err("Samtalet finns inte längre");
            return;
        }
        self.search.clear();
        if chat == ID {
            self.go(Route::Home);
        } else {
            if !is_direct(chat) {
                self.layout.tab = TeamTab::Conversation;
                self.ui_for(chat).conversation.clear();
            }
            self.go(Route::Team(chat.to_owned()));
        }
        // A thread points at its brief. The main chat shows the reply that told about it.
        let Some(message) = message else { return };
        let shown = if chat == ID { self.reply_about(message) } else { None };
        let message = shown.as_deref().unwrap_or(message);
        let Some(view) = self.snap.team(chat) else { return };
        if view.messages.iter().any(|m| m.id == message) {
            self.reading.open(view, message);
        } else if let Some(page) = self.act(self.store.owner_messages(chat, Some(message), 60)) {
            // Older than what the window keeps in memory.
            let more = page.len() == 60;
            self.reading.show(page, more);
        }
    }

    /// The first reply in the main chat after the thread got the brief `id`.
    fn reply_about(&self, id: &str) -> Option<String> {
        let (thread, at) = self.snap.threads.iter().find_map(|t| {
            t.messages.iter().find(|m| m.id == id && m.from == jarvis_core::delegation::REQUEST).map(|m| (t.id(), m.created_at))
        })?;
        self.snap.assistant.as_ref()?.messages.iter()
            .find(|m| m.created_at >= at && self.snap.handed.get(&m.id).is_some_and(|all| all.iter().any(|t| t == thread)))
            .map(|m| m.id.clone())
    }
}
