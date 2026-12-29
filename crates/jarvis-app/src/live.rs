//! What an agent does right now, in plain words, and the card that shows it under a
//! conversation. Words come from `jarvis_core::turn`, which drops everything secret.
use crate::language::Words;
use crate::motion;
use crate::scene::{Look, Scene};
use crate::state::TeamView;
use crate::theme::{self, *};
use egui::{vec2, Id, RichText, Sense};
use jarvis_core::model::*;
use jarvis_core::turn::{self, Step, Turn};
use std::sync::Arc;

/// Say that nothing is new instead of only counting on.
const QUIET_MS: i64 = 60_000;
const STEP_H: f32 = 22.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Live {
    pub member: String,
    /// `waiting`, `starting`, `thinking`, `writing` (only under a chat) or `turn::What::id`.
    pub kind: &'static str,
    /// Catalog key of the short phrase.
    pub key: &'static str,
    pub object: Option<String>,
    pub started: Option<i64>,
    pub updated: i64,
    pub steps: usize,
    pub more: bool,
}

impl Live {
    fn of(tv: &TeamView, m: &Member, turn: Option<&Turn>, now: i64) -> Option<Live> {
        let rt = tv.runtime.get(&m.id).filter(|rt| rt.status.is_busy())?;
        let waiting = rt.status == RunStatus::NeedsApproval || tv.perms.iter().any(|p| p.member == m.name);
        // The log line that begins a turn is written just after the status, so until
        // then the latest turn in the log is the previous one.
        let turn = turn.filter(|t| rt.status != RunStatus::Starting || t.started >= rt.updated_at);
        // The log cannot say that an agent thinks in silence, or that a tool returned nothing.
        let thinks = rt.activity == jarvis_core::supervisor::THINKING && turn.is_some_and(|t| rt.updated_at > t.last);
        let (kind, key, object) = match turn.filter(|_| !thinks).and_then(|t| t.current(now)) {
            _ if waiting => ("waiting", "Waiting for your OK", None),
            Some(step) => (step.what.id(), step.what.key(step.object.is_some()), step.object.clone()),
            None if rt.status == RunStatus::Starting => ("starting", "Starting", None),
            None => ("thinking", "Thinking…", None),
        };
        Some(Live {
            member: m.name.clone(),
            kind,
            key,
            object,
            started: turn.map(|t| t.started).or((rt.status == RunStatus::Starting).then_some(rt.updated_at)),
            updated: turn.map_or(rt.updated_at, |t| t.last.max(rt.updated_at)),
            steps: turn.map_or(0, |t| t.count),
            more: turn.is_some_and(|t| t.more),
        })
    }

    /// "Reading main.rs", for lists where the name is already shown.
    pub fn short(&self, words: Words) -> String {
        phrase(words, self.key, self.object.as_deref())
    }

    /// "Anton is reading main.rs".
    pub fn sentence(&self, words: Words, name: &str) -> String {
        let fixed = match self.kind {
            "waiting" => "{name} is waiting for your OK",
            "starting" => "{name} is starting…",
            "thinking" => "{name} is thinking…",
            "writing" => "{name} is writing…",
            _ => {
                // Only the phrase starts in lower case, never the file name in it.
                let mut rest = words.text(self.key).chars();
                let phrase: String = rest.next().into_iter().flat_map(char::to_lowercase).chain(rest).collect();
                let step = fill(&phrase, &[("{object}", self.object.as_deref().unwrap_or_default())]);
                return fill(words.text("{name} is {step}"), &[("{name}", name), ("{step}", &step)]);
            }
        };
        fill(words.text(fixed), &[("{name}", name)])
    }

    /// Nothing new has come for a while. To wait for the owner is not silence.
    fn quiet(&self, now: i64) -> bool {
        self.kind != "waiting" && now - self.updated >= QUIET_MS
    }

    fn look(&self, now: i64) -> Look {
        Look { scene: Scene::of(self.kind), quiet: self.quiet(now) }
    }

    fn silence(&self, words: Words, now: i64) -> Option<String> {
        self.quiet(now).then(|| silent(words, now - self.updated))
    }

    /// "2 min", and an honest note when nothing has happened for a while.
    fn time(&self, words: Words, now: i64) -> String {
        let mut out = self.started.map(|at| span(now - at)).unwrap_or_default();
        if self.more { out.push('+'); }
        if let Some(note) = self.silence(words, now) {
            if !out.is_empty() { out.push_str(" · "); }
            out.push_str(&note);
        }
        out
    }
}

fn silent(words: Words, ms: i64) -> String {
    words.text("Nothing new for {time}").replace("{time}", &span(ms))
}

/// A line for a list. Its end may be cut off, so silence comes first.
pub fn listed(silence: Option<String>, line: String) -> String {
    match silence {
        Some(note) => format!("{note} · {line}"),
        None => line,
    }
}

/// One pass over the template, so a name with braces in it stays as it is.
fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some((at, (slot, value))) = values.iter().filter_map(|v| rest.find(v.0).map(|at| (at, v))).min_by_key(|v| v.0) {
        out.push_str(&rest[..at]);
        out.push_str(value);
        rest = &rest[at + slot.len()..];
    }
    out + rest
}

pub fn phrase(words: Words, key: &'static str, object: Option<&str>) -> String {
    fill(words.text(key), &[("{object}", object.unwrap_or_default())])
}

fn step_text(words: Words, step: &Step) -> String {
    phrase(words, step.what.key(step.object.is_some()), step.object.as_deref())
}

/// "12 s", "4 min", "1 h 5 min".
pub fn span(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min", s / 60),
        _ => format!("{} h {} min", s / 3600, s % 3600 / 60),
    }
}

impl TeamView {
    /// Read what the agents are doing. Runs with the rest of the snapshot, never while drawing.
    pub fn read_turns(&mut self, store: &jarvis_core::store::Store) -> anyhow::Result<()> {
        let Some(id) = self.team.as_ref().map(|t| t.id.clone()) else { return Ok(()) };
        let read = |m: &Member| -> anyhow::Result<Option<Arc<Turn>>> { Ok(turn::latest(store, &id, &m.name)?.map(Arc::new)) };
        let (lead, worker) = self.followed();
        let turn = lead.map(read).transpose()?.flatten();
        let worker = match worker {
            Some(m) if lead.is_some_and(|l| l.id == m.id) => Some((m.id.clone(), turn.clone())),
            Some(m) => Some((m.id.clone(), read(m)?)),
            None => None,
        };
        (self.turn, self.worker) = (turn, worker);
        Ok(())
    }

    /// Read whether the latest turn was cut off. Follows `read_turns`.
    pub fn read_end(&mut self, store: &jarvis_core::store::Store) -> anyhow::Result<()> {
        self.cut_off = match (self.partner(), &self.turn) {
            (Some(m), Some(t)) if !self.lead_busy() => turn::cut_off(store, self.id(), &m.name, t.started)?,
            _ => false,
        };
        Ok(())
    }

    /// Whose turns `read_turns` reads: the agent the owner talks to, and in a project the one
    /// that last did something.
    pub fn followed(&self) -> (Option<&Member>, Option<&Member>) {
        if self.team.as_ref().is_some_and(|t| jarvis_core::assistant::is_direct(&t.id)) { return (self.members.first(), None); }
        // Idle projects are read often and have many writers. Only look at who works.
        let busy = |m: &&Member| self.runtime.get(&m.id).is_some_and(|rt| rt.status.is_busy());
        (self.members.iter().find(|m| m.is_lead).filter(busy),
            self.members.iter().filter(busy).max_by_key(|m| self.runtime[&m.id].updated_at))
    }

    /// The agent the owner talks to in this conversation.
    fn partner(&self) -> Option<&Member> {
        if self.team.as_ref().is_some_and(|t| jarvis_core::assistant::is_direct(&t.id)) { self.members.first() } else { self.lead() }
    }

    pub fn live(&self, now: i64) -> Option<Live> {
        Live::of(self, self.partner()?, self.turn.as_deref(), now)
    }

    /// The short activity for lists: the conversation partner's, or the project's latest agent's.
    pub fn now_line(&self, words: Words) -> String {
        let now = now_ms();
        if jarvis_core::assistant::is_direct(self.id()) {
            return self.live(now).map_or_else(|| self.headline(words).1, |l| listed(l.silence(words, now), l.short(words)));
        }
        let live = self.worker.as_ref().filter(|_| self.launched && self.perms.is_empty())
            .and_then(|(id, turn)| Live::of(self, self.members.iter().find(|m| &m.id == id)?, turn.as_deref(), now));
        live.map_or_else(|| self.headline(words).1, |l| listed(l.silence(words, now), l.sentence(words, &l.member)))
    }

    /// The state of an agent and what it looks like, from the line the supervisor keeps for it.
    pub fn look(&self, m: &Member, now: i64) -> (RunStatus, Look) {
        let status = self.status_of(m);
        let Some(rt) = self.runtime.get(&m.id).filter(|_| status != RunStatus::Offline) else {
            return (RunStatus::Offline, Look { scene: Scene::Rest, quiet: false });
        };
        let scene = Scene::of_agent(status, &rt.activity);
        (status, Look { scene, quiet: scene.moves() && scene != Scene::Wait && now - rt.updated_at >= QUIET_MS })
    }

    /// "Nothing new for 3 min", when that is so for an agent that works.
    pub fn silence(&self, m: &Member, now: i64, words: Words) -> Option<String> {
        self.look(m, now).1.quiet.then(|| silent(words, now - self.runtime[&m.id].updated_at))
    }

    /// The one who was heard last of those who work and are given.
    fn latest<'a>(&self, members: impl Iterator<Item = &'a Member>) -> Option<&'a Member> {
        members.filter(|m| self.runtime.get(&m.id).is_some_and(|rt| rt.status.is_busy())).max_by_key(|m| self.runtime[&m.id].updated_at)
    }

    /// The picture of what happens here, for lists. None when nobody works.
    pub fn scene(&self, now: i64) -> Option<Look> {
        if !self.launched || !self.perms.is_empty() { return None; }
        let worker = self.worker.as_ref()
            .and_then(|(id, turn)| Live::of(self, self.members.iter().find(|m| &m.id == id)?, turn.as_deref(), now));
        worker.or_else(|| self.live(now)).map(|l| l.look(now))
            .or_else(|| self.latest(self.members.iter()).map(|m| self.look(m, now).1))
    }

    /// What is being done here and since when, for the list of work in progress. None when nobody
    /// works, and also when all who do wait for the owner's OK: that is not progress.
    pub fn going_on(&self, words: Words, now: i64) -> Option<(String, Option<i64>, Look)> {
        let moving = |live: &Live| live.kind != "waiting";
        let own = self.live(now).filter(moving);
        if jarvis_core::assistant::is_direct(self.id()) {
            return own.map(|l| (listed(l.silence(words, now), l.short(words)), l.started, l.look(now)));
        }
        let worker = self.worker.as_ref()
            .and_then(|(id, turn)| Live::of(self, self.members.iter().find(|m| &m.id == id)?, turn.as_deref(), now));
        if let Some(l) = worker.filter(moving).or(own) {
            return Some((listed(l.silence(words, now), l.sentence(words, &l.member)), l.started, l.look(now)));
        }
        // Someone else works, whose log is not read here.
        let busy: Vec<&Member> = self.members.iter().filter(|m| Live::of(self, m, None, now).is_some_and(|l| moving(&l))).collect();
        let heard = self.latest(busy.iter().copied())?;
        let line = words.text("{working} of {total} working")
            .replace("{working}", &busy.len().to_string()).replace("{total}", &self.members.len().to_string());
        Some((listed(self.silence(heard, now, words), line), None, self.look(heard, now).1))
    }

    /// The live activity for the phone app, or null when nobody works on an answer. In a
    /// project it is the lead's, or the working agent's while the lead is idle.
    pub fn live_json(&self, words: Words, now: i64, recent: bool) -> serde_json::Value {
        use serde_json::json;
        let direct = jarvis_core::assistant::is_direct(self.id());
        let own = self.live(now).map(|l| (l, self.turn.as_ref()));
        let other = || {
            let (id, turn) = self.worker.as_ref()?;
            let m = self.members.iter().find(|m| &m.id == id)?;
            Some((Live::of(self, m, turn.as_deref(), now)?, turn.as_ref()))
        };
        let Some((live, turn)) = own.or_else(other) else { return serde_json::Value::Null };
        let steps = |turn: &Arc<Turn>| turn.steps.iter().map(|s| json!({
            "kind": s.what.id(), "key": s.what.key(s.object.is_some()), "object": s.object, "text": step_text(words, s), "at": s.at, "failed": s.failed
        })).collect::<Vec<_>>();
        let mut out = json!({
            "text": live.sentence(words, if direct { "Anton" } else { &live.member }),
            "short": live.short(words),
            "kind": live.kind, "key": live.key, "object": live.object, "member": live.member,
            "waiting": live.kind == "waiting",
            "started_at": live.started, "updated_at": live.updated,
            "steps": live.steps, "steps_more": live.more,
        });
        if recent {
            // A turn that has not reached the log yet has no steps of its own.
            out["recent"] = json!(turn.filter(|t| live.started == Some(t.started)).map(steps).unwrap_or_default());
        }
        out
    }

    /// The mark of a turn that ended without being done: it failed, was stopped, was lost when
    /// Anton closed or waits for quota.
    fn cut_short(&self) -> Option<Scene> {
        let rt = self.runtime.get(&self.partner()?.id)?;
        match rt.status {
            RunStatus::Error => Some(Scene::Fault),
            RunStatus::Paused => Some(Scene::Rest),
            _ if self.cut_off || jarvis_core::supervisor::accounts::is_waiting(&rt.activity) => Some(Scene::Rest),
            _ => None,
        }
    }

    /// How much work the latest finished turn took, or null while one runs.
    pub fn last_turn_json(&self) -> serde_json::Value {
        match &self.turn {
            Some(t) if !self.lead_busy() && !t.more => serde_json::json!({
                "started_at": t.started, "ended_at": t.last, "steps": t.count, "end": self.cut_short().unwrap_or(Scene::Done).id(),
            }),
            _ => serde_json::Value::Null,
        }
    }
}

/// What stands under the latest message: what happens now, or how much work the answer took.
pub struct Under {
    live: Option<Live>,
    turn: Option<Arc<Turn>>,
    now: i64,
    /// The mark of the work when nobody works any more.
    end: Scene,
}

impl Under {
    pub fn of(tv: &TeamView, last: Option<&Message>, now: i64) -> Option<Under> {
        let live = tv.live(now);
        let turn = tv.turn.clone().filter(|t| match &live {
            Some(l) => l.started == Some(t.started),
            // A newer message from the owner has not been answered by this turn.
            None => !t.more && last.is_some_and(|m| m.from != USER || m.created_at <= t.started),
        });
        // Done is only what has an answer. Work that was cut short is not, even if something was
        // said on the way.
        let answered = turn.as_ref().zip(last).is_some_and(|(t, m)| m.from != USER && m.created_at >= t.started);
        let end = tv.cut_short().unwrap_or(if answered { Scene::Done } else { Scene::Rest });
        (live.is_some() || turn.is_some()).then_some(Under { live, turn, now, end })
    }

    /// The answer grows above this line. That says more than the log, which only gets whole texts.
    pub fn writing(mut self, at: impl FnOnce(&str) -> Option<i64>) -> Under {
        if let Some(live) = self.live.as_mut().filter(|l| l.kind != "waiting") {
            if let Some(at) = at(&live.member) {
                (live.kind, live.object, live.updated) = ("writing", None, live.updated.max(at));
            }
        }
        self
    }

    fn text(&self, words: Words, name: &str) -> (String, String) {
        if let Some(live) = &self.live {
            return (live.sentence(words, name), live.time(words, self.now));
        }
        let Some(turn) = &self.turn else { return Default::default() };
        let key = match turn.count {
            0 => "Worked {time}",
            1 => "Worked {time}, 1 step",
            _ => "Worked {time}, {count} steps",
        };
        (fill(words.text(key), &[("{time}", &span(turn.last - turn.started)), ("{count}", &turn.count.to_string())]), String::new())
    }
}

mod stage;
#[cfg(test)]
mod tests;
