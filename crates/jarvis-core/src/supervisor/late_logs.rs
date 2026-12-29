//! Log lines while another program holds the database, or while the disk is full. Waiting for each one would slow a working
//! agent to a line every 15 seconds, so they are kept here and written together afterwards.
use super::*;

/// The oldest go first.
const KEEP: usize = 1_000;

pub(super) struct Line {
    team_id: String,
    member: String,
    kind: LogKind,
    text: String,
    at: i64,
}

impl Supervisor {
    /// Only the first line that meets a busy database waits for it. An error means that the line is
    /// not in the database yet.
    pub(super) fn log_line(&self, st: &Store, team_id: &str, member: &str, kind: LogKind, text: &str) -> Result<()> {
        if self.inner.lock().unwrap().late_logs.is_empty() {
            match st.add_log(team_id, member, kind, text) {
                Err(e) if endings::passes(&e) => {}
                done => return done,
            }
        }
        self.inner.lock().unwrap().late_logs.push_back(Line {
            team_id: team_id.into(), member: member.into(), kind, text: text.chars().take(8000).collect(), at: now_ms(),
        });
        self.save_late_logs(st)
    }

    /// Does not wait for the database.
    fn save_late_logs(&self, st: &Store) -> Result<()> {
        let mut lines = std::mem::take(&mut self.inner.lock().unwrap().late_logs);
        if lines.is_empty() {
            return Ok(());
        }
        let saved = st.try_write_now(|| {
            for line in &lines {
                match st.add_log_at(&line.team_id, &line.member, line.kind, &line.text, line.at) {
                    // One that can never be written must not hold the others.
                    Err(e) if !endings::passes(&e) => eprintln!("Left out a log line: {e:#}"),
                    done => done?,
                }
            }
            Ok(())
        });
        if matches!(saved, Ok(Some(()))) {
            return Ok(());
        }
        // Also when the disk is full. The next line tries again.
        let mut inner = self.inner.lock().unwrap();
        lines.append(&mut inner.late_logs);
        lines.drain(..lines.len().saturating_sub(KEEP));
        inner.late_logs = lines;
        drop(inner);
        saved?;
        bail!("The database is busy, so the log waits")
    }

    /// For when no agent writes a new line.
    pub(super) fn flush_late_logs(&self) {
        if self.inner.lock().unwrap().late_logs.is_empty() {
            return;
        }
        let _ = self.store().and_then(|s| self.save_late_logs(&s));
    }
}
