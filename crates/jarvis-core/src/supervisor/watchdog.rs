//! Finds agents whose service has stopped answering, and keeps one team's error with that team.
use super::*;
use std::collections::BTreeSet;

/// A build in a queue can be silent for long, so with a tool running the owner is only told.
const SILENT_MS: i64 = 20 * 60_000;
/// Longer between two checks means that the computer slept, not that the service was silent.
const GAP_MS: i64 = 2 * 60_000;
/// How often a sign of life is written down for the lists.
const SHOWN_MS: i64 = 10_000;

pub(super) const NO_ANSWER: &str = "Tjänsten har inte svarat på 20 minuter. Turen stoppades.";

/// A program that the owner can be working in closes together with the turn, so he hears about it first.
const SAVE: &str = "Tjänsten har inte svarat på 20 minuter. Spara det du vill ha kvar i {programs}. Om den fortfarande inte har svarat om tre minuter stoppar Anton arbetet av {name}, och då stängs {programs}.";
/// `SAVE` says how long it is.
const NOTICE_MS: i64 = 3 * 60_000;

/// Signs of life from one turn.
#[derive(Default)]
pub(super) struct Pulse {
    at: AtomicI64,
    checked: AtomicI64,
    tools: AtomicU32,
    told: AtomicBool,
    stopped: AtomicBool,
    filled: AtomicBool,
    asked: Mutex<Asked>,
    shown: AtomicI64,
}

/// What the owner has been asked to save, because of the silence that began at `silent`.
#[derive(Clone, Default)]
struct Asked {
    silent: i64,
    programs: BTreeSet<String>,
    at: i64,
}

#[derive(Debug, PartialEq)]
enum Silence {
    Stop,
    Tell,
}

impl Pulse {
    pub(super) fn event(&self, ev: &AgentEvent) {
        match ev {
            AgentEvent::Tool { .. } => {
                self.tools.fetch_add(1, Ordering::SeqCst);
            }
            AgentEvent::ToolResult { .. } => {
                // Only the turn's own thread writes here.
                self.tools.store(self.tools.load(Ordering::SeqCst).saturating_sub(1), Ordering::SeqCst);
            }
            // The agent only goes on once its tools are done. Some services never report the end.
            AgentEvent::Text(_) | AgentEvent::Thinking(_) => self.tools.store(0, Ordering::SeqCst),
            _ => {}
        }
    }

    pub(super) fn line(&self, now: i64) {
        self.at.store(now, Ordering::SeqCst);
        self.told.store(false, Ordering::SeqCst);
    }

    /// True now and then while the service is heard. Streamed text and a tool's result change no
    /// line in the lists, so the lists would otherwise take them for silence.
    pub(super) fn show(&self, now: i64) -> bool {
        let due = now - self.shown.load(Ordering::SeqCst) >= SHOWN_MS;
        if due { self.shown.store(now, Ordering::SeqCst); }
        due
    }

    pub(super) fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    /// Whether the turn stops now. Not when the service has answered since `silent`.
    fn stop(&self, silent: i64) -> bool {
        self.at.load(Ordering::SeqCst) == silent && !self.stopped.swap(true, Ordering::SeqCst)
    }

    /// The agent is stopped because its files were about to fill the disk.
    pub(super) fn fill(&self) {
        self.filled.store(true, Ordering::SeqCst);
    }

    pub(super) fn filled(&self) -> bool {
        self.filled.load(Ordering::SeqCst)
    }

    /// One `Tell` per silence, and `Stop` until the turn is stopped.
    fn check(&self, now: i64, waits_for_owner: bool) -> Option<Silence> {
        let last = self.checked.swap(now, Ordering::SeqCst);
        let at = self.at.load(Ordering::SeqCst);
        // A sign of life in the future means that the clock was set back.
        if waits_for_owner || now - last > GAP_MS || now < at {
            self.at.store(now, Ordering::SeqCst);
            return None;
        }
        if now - at < SILENT_MS || self.stopped() {
            return None;
        }
        if self.tools.load(Ordering::SeqCst) > 0 {
            return (!self.told.swap(true, Ordering::SeqCst)).then_some(Silence::Tell);
        }
        Some(Silence::Stop)
    }
}

/// Writes down a sign of life, which changes nothing but the time. While the agent starts, that
/// time says when it began, and a warning from the service must not start the clock over.
pub(super) fn heard(s: &Store, member: &str, cancelled: &AtomicBool) -> Result<()> {
    s.update_runtime_quietly(member, |r| if r.status != RunStatus::Starting && !cancelled.load(Ordering::SeqCst) {
        r.updated_at = now_ms();
    }).map(|_| ())
}

impl Supervisor {
    pub(super) fn start_pulse(&self, member: &str) -> Arc<Pulse> {
        let pulse = Arc::new(Pulse::default());
        pulse.line(now_ms());
        self.inner.lock().unwrap().pulses.insert(member.to_owned(), pulse.clone());
        pulse
    }

    /// `seen` gives the programs with a window, and None when Windows cannot say.
    pub(super) fn check_silence(&self, s: &Store, team: &Team, m: &Member, waits_for_owner: bool, now: i64, seen: fn() -> Option<HashSet<u32>>) -> Result<()> {
        let (pulse, pid) = {
            let inner = self.inner.lock().unwrap();
            (inner.pulses.get(&m.id).cloned(), inner.running.get(&m.id).and_then(|r| r.pid))
        };
        let Some(pulse) = pulse else { return Ok(()) };
        // Read first, so that an answer from now on calls a stop off.
        let silent = pulse.at.load(Ordering::SeqCst);
        let said = match (pulse.check(now, waits_for_owner), pid) {
            (None, _) => return Ok(()),
            (Some(Silence::Stop), Some(pid)) => return self.stop_silent(s, &m.id, &pulse, silent, pid, now, seen),
            // Without a process it is only told, and once.
            (Some(Silence::Stop), None) if !pulse.stop(silent) => return Ok(()),
            (Some(Silence::Tell), Some(_)) => "har varit tyst i 20 minuter medan ett verktyg arbetar. Det kan vara ett långt bygge, så arbetet fortsätter. Stoppa agenten om något ser fel ut.",
            // It has no process yet, so there is nothing to end.
            (Some(_), None) => "har inte kommit igång på 20 minuter. Något håller upp starten, till exempel en mycket stor projektmapp eller en disk som inte svarar. Starta om Anton om det inte går vidare. Det du har skrivit finns kvar.",
        };
        s.post_display_message(&crate::threads::origin_of_team(s, &team.id)?, crate::assistant::NAME, USER, &format!("{} i {} {said}", m.name, team.name))?;
        Ok(())
    }

    /// Asks the owner to save first, when he can be working in a program that closes with the turn.
    /// One that he has not been told about gives him the time again. `silent` is when the silence began.
    fn stop_silent(&self, s: &Store, member: &str, pulse: &Pulse, silent: i64, pid: u32, now: i64, seen: fn() -> Option<HashSet<u32>>) -> Result<()> {
        // An answer ends the silence, and what he saved before that is old at the next one.
        let asked = Some(pulse.asked.lock().unwrap().clone()).filter(|asked| asked.silent == silent).unwrap_or_default();
        if !asked.programs.is_empty() && now - asked.at < NOTICE_MS {
            return Ok(());
        }
        if let Some((_, programs)) = self.shown_by_turn(member, seen().as_ref()).filter(|(_, programs)| !programs.is_subset(&asked.programs)) {
            let (chat, name) = leftovers::about(s, member)?;
            leftovers::tell(s, &chat, SAVE, &[("name", &name), ("programs", &leftovers::listed(&programs))])?;
            *pulse.asked.lock().unwrap() = Asked { silent, programs: &asked.programs | &programs, at: now };
        } else if pulse.stop(silent) {
            // The turn's own thread sees the end and decides how the work goes on.
            kill_tree(pid);
        }
        Ok(())
    }

    /// Reported once, until it changes or the team works again.
    pub(super) fn note_team_result(&self, s: &Store, team: &str, result: Result<()>) {
        let changed = {
            let mut inner = self.inner.lock().unwrap();
            match result {
                Ok(()) => {
                    inner.team_errors.remove(team);
                    None
                }
                Err(e) => {
                    let text = format!("{e:#}");
                    (inner.team_errors.insert(team.to_owned(), text.clone()).as_ref() != Some(&text)).then_some(text)
                }
            }
        };
        if let Some(text) = changed {
            eprintln!("tick {team}: {text}");
            let _ = s.add_log(team, "jarvis", LogKind::Error, &format!("Teamet kunde inte kontrolleras: {text}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60_000;

    fn run(pulse: &Pulse, from: i64, to: i64, waits: bool) -> Vec<(i64, Silence)> {
        (from..=to).filter_map(|m| {
            let said = pulse.check(m * MIN, waits)?;
            assert!(said == Silence::Tell || pulse.stop(pulse.at.load(Ordering::SeqCst)));
            Some((m, said))
        }).collect()
    }

    fn started() -> Pulse {
        let p = Pulse::default();
        p.line(0);
        p.check(0, false);
        p
    }

    #[test]
    fn a_clock_that_is_set_back_does_not_hide_a_silent_agent() {
        let p = Pulse::default();
        p.line(180 * MIN);
        p.check(180 * MIN, false);
        assert_eq!(run(&p, 0, 60, false), [(20, Silence::Stop)]);
    }

    #[test]
    fn silence_stops_once_without_a_tool_and_is_only_told_with_one() {
        assert_eq!(run(&started(), 1, 60, false), [(20, Silence::Stop)]);
        let tool = || AgentEvent::Tool { name: "Bash".into(), detail: String::new() };
        let done = || AgentEvent::ToolResult { text: String::new(), is_error: false };
        let p = started();
        p.event(&tool());
        p.event(&tool());
        p.event(&done());
        assert_eq!(run(&p, 1, 60, false), [(20, Silence::Tell)], "one of two tools still runs");
        p.event(&done());
        p.line(60 * MIN);
        assert_eq!(run(&p, 61, 90, false), [(80, Silence::Stop)]);
    }

    #[test]
    fn a_stop_can_wait_and_an_answer_calls_it_off() {
        let p = started();
        assert!((1..20).all(|m| p.check(m * MIN, false).is_none()));
        assert!((20..=22).all(|m| p.check(m * MIN, false) == Some(Silence::Stop)));
        p.line(22 * MIN);
        assert!(!p.stop(0), "it answered at the last moment");
        assert_eq!(run(&p, 23, 60, false), [(42, Silence::Stop)]);
    }

    #[test]
    fn a_sign_of_life_is_written_down_now_and_then() {
        let p = Pulse::default();
        let shown: Vec<i64> = (100..=130).filter(|s| p.show(s * 1000)).collect();
        assert_eq!(shown, [100, 110, 120, 130]);
    }

    #[test]
    fn waiting_for_the_owner_and_a_sleeping_computer_are_not_silence() {
        let p = started();
        assert!(run(&p, 1, 60, true).is_empty());
        assert!(run(&p, 61, 79, false).is_empty(), "the time before the answer was counted");
        assert!(run(&p, 600, 619, false).is_empty(), "the computer slept");
        assert_eq!(run(&p, 620, 620, false), [(620, Silence::Stop)]);
    }

    #[test]
    fn no_source_file_has_damaged_letters() {
        fn look(dir: &Path, bad: &mut Vec<PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let path = e.path();
                if path.is_dir() {
                    look(&path, bad);
                } else if path.extension().is_some_and(|x| x == "rs")
                    && std::fs::read_to_string(&path).unwrap().contains('\u{FFFD}') {
                    bad.push(path);
                }
            }
        }
        let mut bad = Vec::new();
        look(&Path::new(env!("CARGO_MANIFEST_DIR")).join(".."), &mut bad);
        assert!(bad.is_empty(), "{bad:?}");
    }
}
