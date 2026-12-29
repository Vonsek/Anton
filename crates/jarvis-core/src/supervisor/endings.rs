//! The end of a turn, saved once. When the database cannot take it, it waits here, and so does the
//! member's next turn.
use super::*;

/// A fault that is not a busy database or a full disk rarely passes, so it does not hold the
/// member for ever.
const TRIES: usize = 10;

pub(super) struct Ending {
    pub(super) member: Member,
    /// Its place in the run ledger.
    pub(super) run: String,
    pub(super) ids: Vec<String>,
    pub(super) tries: usize,
    pub(super) how: How,
}

pub(super) enum How {
    Answered {
        pid: u32,
        cancelled: Arc<AtomicBool>,
        /// For the report. What else the report needs from outside the database belongs here too,
        /// read once when the turn ends: not at every try, and not while Anton closes.
        reply: Option<String>,
        /// For the owner's chat, unless the agent wrote there itself (`heard`).
        answer: Option<Message>,
        heard: bool,
        draft: crate::stream::Writer,
        counted: bool,
        answered: bool,
        /// What the main chat asked a thread for, taken when the answer was saved.
        brief: Option<String>,
        /// A thread's own checkout, and what the app saw there for the report.
        checkout: Option<PathBuf>,
        seen: Option<String>,
    },
    /// The answer was saved before Anton closed, and its report was not.
    Unreported { reply: Option<String>, brief: Option<String> },
    Failed {
        error: String,
        partial: bool,
        /// Why the thread stopped, when the main chat hears it from here.
        tell: Option<String>,
        saved: bool,
    },
}

pub(super) fn passes(e: &anyhow::Error) -> bool {
    use rusqlite::ErrorCode::{DiskFull, SystemIoFailure};
    crate::store::is_busy_anyhow(e) || e.downcast_ref::<rusqlite::Error>()
        .and_then(|e| e.sqlite_error_code()).is_some_and(|code| matches!(code, DiskFull | SystemIoFailure))
}

impl Ending {
    /// Goes on where the last try stopped.
    fn save(&mut self, sup: &Supervisor, st: &Store) -> Result<()> {
        let (tries, member, run, ids) = (self.tries, &self.member, &self.run, &self.ids);
        let team = &member.team_id;
        let leads = member.is_lead && !crate::assistant::is_direct(team);
        // What matters most is the answer. The rest must not keep the member's next turn back for ever.
        let done = |step: Result<()>| match step {
            Err(e) if tries >= TRIES && !passes(&e) => {
                eprintln!("Left out a part of a turn's end: {e:#}");
                Ok(true)
            }
            step => step.map(|()| true),
        };
        // Each part can be repeated, so a crash between them does nothing twice.
        let report = |reply: Option<&str>, brief: Option<&str>, seen: Option<&str>| {
            let reported = match brief {
                Some(brief) => crate::threads::finish(st, team, brief, reply, seen),
                None if leads => sup.lead_answered(st, member, ids, reply),
                None => return Ok(()),
            };
            // One that is left out stays in the database for the next start.
            if reported.is_ok() { st.drop_unreported(&member.id) } else { done(reported).map(|_| ()) }
        };
        match &mut self.how {
            How::Answered { pid, cancelled, reply, answer, heard, draft, counted, answered, brief, checkout, seen } => {
                if !*counted {
                    *counted = done(st.update_runtime_quietly(&member.id, |r| {
                        r.turns += 1;
                        if r.pid == Some(*pid) {
                            r.pid = None;
                        }
                        // The owner can stop the agent while its finished turn is being recorded.
                        if matches!(r.status, RunStatus::Paused | RunStatus::Offline) || cancelled.load(Ordering::SeqCst) {
                            return;
                        }
                        r.status = RunStatus::Idle;
                        r.updated_at = now_ms();
                        r.activity = "Klar, väntar på nästa meddelande".into();
                    }).map(|_| ()))?;
                }
                if !*answered {
                    let taken = st.write(|| {
                        st.finish_turn(&member.id, run, ids, answer.as_ref())?;
                        let taken = crate::threads::take_answered(st, team).or_else(|e| {
                            if passes(&e) { return Err(e); }
                            // A damaged list of briefs must not keep the answer back.
                            eprintln!("Could not read what the thread was asked for: {e:#}");
                            Ok(None)
                        })?;
                        if leads || taken.is_some() {
                            st.keep_unreported(&member.id, ids, reply.as_deref(), taken.as_ref().map(|(brief, _)| brief.as_str()))?;
                        }
                        Ok(taken)
                    })?;
                    *answered = true;
                    if answer.is_some() || *heard {
                        draft.answered(st);
                    }
                    if let Some((request, since)) = taken {
                        // Only the turn itself asks Git. A later try is made by the engine, and a close waits for nothing.
                        *seen = checkout.as_deref().and_then(|cwd| if tries > 0 || sup.starts_held() {
                            Some(crate::threads::unseen())
                        } else {
                            // The answer is saved, so the owner is not told that it waits, however slow Git is.
                            sup.count_wait_from(&member.id, None);
                            let seen = crate::threads::seen(st, team, cwd, since);
                            sup.count_wait_from(&member.id, Some(Instant::now()));
                            seen
                        });
                        *brief = Some(request);
                    }
                }
                report(reply.as_deref(), brief.as_deref(), seen.as_deref())?;
            }
            How::Unreported { reply, brief } => {
                let seen = (brief.is_some() && member.worktree).then(crate::threads::unseen);
                report(reply.as_deref(), brief.as_deref(), seen.as_deref())?;
            }
            How::Failed { error, partial, tell, saved } => {
                if !*saved {
                    let failed = st.write(|| {
                        // A stop since then has already decided what happens to the work.
                        if !st.turn_runs(&member.id, run, ids)? {
                            return Ok(false);
                        }
                        st.fail_turn(&member.id, ids, error, *partial).map(|()| true)
                    })?;
                    if !failed {
                        return Ok(());
                    }
                    *saved = true;
                }
                if let Some(why) = tell {
                    done(crate::threads::failed(st, team, why).map(|_| ()))?;
                }
            }
        }
        Ok(())
    }
}

impl Supervisor {
    /// Call it while the member still counts as running. False when the end is not saved yet.
    pub(super) fn end_turn(&self, st: &Store, mut ending: Ending) -> bool {
        let id = ending.member.id.clone();
        // It can have been removed while its program ended.
        if st.members(&ending.member.team_id).is_ok_and(|members| members.iter().all(|m| m.id != id)) {
            return true;
        }
        // The empty place holds the next turn back, also when a stop has already made the agent free.
        self.inner.lock().unwrap().unsaved_endings.insert(id.clone(), (Some(Instant::now()), None));
        // After a crash in it the place would stay empty, and hold the agent back for good.
        let Err(e) = crate::background::caught(|| ending.save(self, st)) else {
            self.inner.lock().unwrap().unsaved_endings.remove(&id);
            return true;
        };
        let text = format!("Could not save the end of the turn yet: {e:#}");
        eprintln!("{}: {text}", ending.member.name);
        let _ = st.add_log(&ending.member.team_id, &ending.member.name, LogKind::Error, &text);
        ending.tries = 1;
        self.wait_with(&id, ending);
        false
    }

    fn count_wait_from(&self, member: &str, since: Option<Instant>) {
        if let Some(place) = self.inner.lock().unwrap().unsaved_endings.get_mut(member) { place.0 = since; }
    }

    /// The place keeps the time of the first try.
    fn wait_with(&self, member: &str, ending: Ending) {
        if let Some(place) = self.inner.lock().unwrap().unsaved_endings.get_mut(member) {
            place.1 = Some(ending);
        }
    }

    /// What an agent did last has not been saved for this long, so the owner should know.
    pub fn an_end_waits(&self, time: Duration) -> bool {
        self.inner.lock().unwrap().unsaved_endings.values().any(|(since, _)| since.is_some_and(|since| since.elapsed() >= time))
    }

    /// Anton closed between a turn's answer and its report. That work is done, so nobody hears
    /// that it failed.
    pub(super) fn report_lost_answer(&self, st: &Store, m: &Member) {
        match st.unreported(&m.id) {
            Ok(None) => {}
            Ok(Some((ids, reply, brief))) => {
                self.end_turn(st, Ending { member: m.clone(), run: String::new(), ids, tries: 0, how: How::Unreported { reply, brief } });
            }
            Err(e) => eprintln!("Could not read what {} has not reported: {e:#}", m.name),
        }
    }

    pub(super) fn ends_late(&self, member: &str) -> bool {
        self.inner.lock().unwrap().unsaved_endings.contains_key(member)
    }

    /// Tries again to save the ends that the database could not take.
    pub(super) fn save_late_endings(&self) {
        let waiting: Vec<String> = self.inner.lock().unwrap().unsaved_endings.keys().cloned().collect();
        if waiting.is_empty() {
            return;
        }
        let Ok(s) = self.store() else { return };
        for id in waiting {
            // The empty place still holds the member's next turn back.
            let Some(mut ending) = self.inner.lock().unwrap().unsaved_endings.get_mut(&id).and_then(|place| place.1.take()) else { continue };
            let saved = s.members(&ending.member.team_id).and_then(|members| {
                // The member can have been removed since.
                if members.iter().any(|m| m.id == id) { crate::background::caught(|| ending.save(self, &s)) } else { Ok(()) }
            });
            let Err(e) = saved else {
                self.inner.lock().unwrap().unsaved_endings.remove(&id);
                self.signal_work();
                continue;
            };
            ending.tries += 1;
            if ending.tries > TRIES + 1 && !passes(&e) {
                eprintln!("Gave up saving the end of a turn: {e:#}");
                // The owner can try again instead.
                if let Err(e) = recover::keep_lost_turn(&s, &ending.member, false) {
                    eprintln!("Could not keep what {} was working on: {e:#}", ending.member.name);
                }
                self.inner.lock().unwrap().unsaved_endings.remove(&id);
                continue;
            }
            self.wait_with(&id, ending);
            // Every write would wait as long as this one.
            if crate::store::is_busy_anyhow(&e) {
                return;
            }
        }
    }
}
