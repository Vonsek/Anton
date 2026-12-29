//! The answer that is being written, drawn as the message it becomes. It has the finished
//! message's id and place, so the chat only swaps the text's owner when it is done.
use crate::language::Words;
use crate::state::TeamView;
use crate::theme::*;
use egui::RichText;
use jarvis_core::model::Message;
use jarvis_core::stream::{Row, State};
use jarvis_core::supervisor::Supervisor;
use std::sync::Arc;

type Marks = Arc<Vec<(String, State)>>;

fn marks() -> egui::Id {
    egui::Id::unique("answers-in-progress")
}

/// Texts in one chat that are not messages: growing ones and those that were cut.
pub struct Answers(Vec<Row>);

impl Answers {
    pub fn of(sup: &Supervisor, tv: &TeamView) -> Answers {
        let mut rows = tv.cut.as_ref().clone();
        for row in sup.drafts().view(tv.id(), std::time::Instant::now()) {
            if !rows.iter().any(|r| r.message.id == row.message.id) { rows.push(row); }
        }
        Answers(rows)
    }

    /// Put them where they belong among the chat's messages. One that is saved is already there.
    pub fn join<'a>(&'a self, ui: &egui::Ui, msgs: &mut Vec<&'a Message>, shown: impl Fn(&Message) -> bool) {
        let mut joined = vec![];
        for row in &self.0 {
            let m = &*row.message;
            if !shown(m) || msgs.iter().rev().any(|old| old.id == m.id) { continue; }
            if matches!(row.state, State::Writing | State::Posted) {
                msgs.push(m);
            } else if msgs.first().is_none_or(|first| first.created_at <= m.created_at) {
                msgs.insert(msgs.partition_point(|old| old.created_at <= m.created_at), m);
            } else {
                continue; // Older than the messages that are loaded.
            }
            joined.push((m.id.clone(), row.state));
        }
        let joined: Marks = Arc::new(joined);
        ui.data_mut(|d| d.insert_temp(marks(), joined));
    }

    /// When this agent last wrote, if writing is what it does now.
    pub fn writing(&self, member: &str) -> Option<i64> {
        self.0.iter().filter(|r| r.message.from == member).find_map(|r| r.writing)
    }
}

/// Lets a test show this message as one that is being written or was cut.
#[cfg(test)]
pub fn mark_as(ui: &egui::Ui, id: &str, state: State) {
    ui.data_mut(|d| d.insert_temp::<Marks>(marks(), Arc::new(vec![(id.to_owned(), state)])));
}

/// Whether a drawn row is one of these texts. It cannot be replied to yet.
pub fn mark(ui: &egui::Ui, id: &str) -> Option<State> {
    ui.data(|d| d.get_temp::<Marks>(marks()))?.iter().find(|m| m.0 == id).map(|m| m.1)
}

/// The line under a text that never became an answer.
pub fn note(ui: &mut egui::Ui, mark: Option<State>, words: Words) {
    let text = match mark {
        Some(State::Stopped) => words.text("Stopped. The answer is not finished."),
        Some(State::Interrupted) => words.text("Interrupted. The answer is not finished."),
        _ => return,
    };
    ui.label(RichText::new(text).size(14.0).color(pal().ink2));
}
