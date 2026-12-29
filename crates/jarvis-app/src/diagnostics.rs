use std::{collections::VecDeque, time::{Duration, Instant}};

use std::sync::{Arc, Mutex};

#[derive(Clone, Copy)]
struct Frame {
    started: Instant,
    /// The kind of page, never which one.
    route: &'static str,
    phase: &'static str,
    since: Instant,
    longest: (Duration, &'static str),
}

impl Frame {
    fn enter(&mut self, phase: &'static str) {
        let now = Instant::now();
        let spent = now.saturating_duration_since(self.since);
        if spent > self.longest.0 {
            self.longest = (spent, self.phase);
        }
        (self.phase, self.since) = (phase, now);
    }
}

#[derive(Default)]
struct Watched {
    current: Option<Frame>,
    /// A frame of a second or more, with the time it took in the end.
    ended: Option<(Frame, Duration)>,
}

type CurrentFrame = Arc<Mutex<Watched>>;

/// Keep one local sample. Never include requests, paths, team or window titles.
fn save(path: &std::path::Path, frame: &Frame, phase: &str, took: Duration, finished: bool) {
    let event = serde_json::json!({
        "phase": phase,
        "route": frame.route,
        "elapsed_ms": took.as_millis(),
        "finished": finished,
        "timestamp_ms": jarvis_core::model::now_ms(),
        "build": option_env!("ANTON_BUILD_COMMIT")
    });
    let temp = path.with_extension("tmp");
    if let Err(e) = std::fs::write(&temp, event.to_string())
        .and_then(|_| std::fs::rename(temp, path)) {
        eprintln!("Kunde inte spara UI-mätning: {e}");
    }
}

#[derive(Default)]
struct StallWatch {
    current: Option<CurrentFrame>,
}

impl StallWatch {
    fn start(&mut self, dir: &std::path::Path) {
        if self.current.is_some() {
            return;
        }
        let current = CurrentFrame::default();
        let observer = Arc::downgrade(&current);
        self.current = Some(current);
        let path = dir.join("ui-stall.json");
        std::thread::spawn(move || {
            let mut reported = None;
            loop {
                std::thread::sleep(std::time::Duration::from_millis(250));
                let Some(shared) = observer.upgrade() else { return };
                let (current, ended) = {
                    let mut watched = shared.lock().unwrap();
                    (watched.current, watched.ended.take())
                };
                if let Some((frame, took)) = ended.filter(|(frame, _)| reported == Some(frame.started)) {
                    save(&path, &frame, frame.longest.1, took, true);
                }
                let Some(frame) = current else { continue };
                if frame.started.elapsed().as_secs() == 0 || reported == Some(frame.started) {
                    continue;
                }
                reported = Some(frame.started);
                // The window may never come back, so say what is known now.
                save(&path, &frame, frame.phase, frame.started.elapsed(), false);
            }
        });
    }
}

#[derive(Default)]
pub struct Diagnostics {
    stalls: StallWatch,
    /// The kind of page that is open, for `ui-stall.json`.
    pub route: &'static str,
    last: Option<Instant>,
    intervals: VecDeque<u64>,
    samples: VecDeque<(Instant, usize)>,
    measured: Option<Instant>,
    pub display: String,
    previous_cpu: Option<(Instant, u64)>,
    #[cfg(feature = "desktop-probe")]
    phase_start: Option<(&'static str, Instant)>,
    #[cfg(feature = "desktop-probe")]
    pub(crate) phases: Vec<(&'static str, u128)>,
}

impl Diagnostics {
    pub fn watch(&mut self, dir: &std::path::Path) {
        self.stalls.start(dir);
    }

    pub fn phase(&mut self, phase: &'static str) {
        #[cfg(feature = "desktop-probe")]
        self.measure_until(Some(phase));
        if let Some(current) = &self.stalls.current {
            if let Some(frame) = current.lock().unwrap().current.as_mut() {
                frame.enter(phase);
            }
        }
    }

    #[cfg(feature = "desktop-probe")]
    fn measure_until(&mut self, next: Option<&'static str>) {
        let now = Instant::now();
        if let Some((name, since)) = self.phase_start.take() {
            self.phases.push((name, (now - since).as_micros()));
        }
        self.phase_start = next.map(|name| (name, now));
    }

    pub fn finish_frame(&mut self) {
        #[cfg(feature = "desktop-probe")]
        self.measure_until(None);
        if let Some(current) = &self.stalls.current {
            let mut watched = current.lock().unwrap();
            if let Some(mut frame) = watched.current.take() {
                frame.enter("");
                let took = frame.started.elapsed();
                if took.as_secs() > 0 {
                    watched.ended = Some((frame, took));
                }
            }
        }
    }

    pub fn frame(&mut self, now: Instant, visible: bool) {
        #[cfg(feature = "desktop-probe")]
        {
            self.phases.clear();
            self.phase_start = Some(("frame", now));
        }
        if let Some(current) = &self.stalls.current {
            current.lock().unwrap().current = visible.then_some(Frame {
                started: now, route: self.route, phase: "frame", since: now, longest: (Duration::ZERO, "frame"),
            });
        }
        if !visible {
            self.last = None;
            self.intervals.clear();
            self.measured = None;
            return;
        }
        if let Some(last) = self.last.replace(now) {
            if self.intervals.len() >= 480 {
                self.intervals.pop_front();
            }
            self.intervals
                .push_back(now.duration_since(last).as_micros().max(1) as u64);
        }
    }

    fn summary(&self) -> Option<(f64, u64)> {
        let mut values: Vec<_> = self.intervals.iter().copied().collect();
        if values.len() < 10 {
            return None;
        }
        values.sort_unstable();
        let fps = values.len() as f64 * 1_000_000.0 / values.iter().sum::<u64>() as f64;
        Some((fps, values[(values.len() * 95).div_ceil(100) - 1]))
    }
    fn growing(&self) -> bool {
        let (Some(&(first, low)), Some(&(last, high))) =
            (self.samples.front(), self.samples.back())
        else {
            return false;
        };
        self.samples.len() == 11
            && last.duration_since(first).as_secs() <= 720
            && high.saturating_sub(low) >= 128 * 1024 * 1024
            && self
                .samples
                .iter()
                .zip(self.samples.iter().skip(1))
                .all(|(a, b)| b.1 > a.1)
    }
    pub fn update(&mut self, now: Instant) -> bool {
        if self
            .measured
            .is_some_and(|t| now.duration_since(t).as_secs() < 1)
        {
            return false;
        }
        self.measured = Some(now);
        self.display = match self.summary() {
            Some((fps, p95)) => format!("{fps:.0} UI-bilder/s · p95 {:.2} ms", p95 as f64 / 1000.0),
            None => "Samlar mätvärden…".into(),
        };
        #[cfg(windows)]
        match process() {
            Ok((bytes, ticks)) => {
                self.display.push_str(&format!(
                    " · {:.0} MiB privat minne",
                    bytes as f64 / 1048576.0
                ));
                if let Some((at, old)) = self.previous_cpu.replace((now, ticks)) {
                    if let Ok(threads) = std::thread::available_parallelism() {
                        let cpu = ticks.saturating_sub(old) as f64
                            / (100_000.0
                                * now.duration_since(at).as_secs_f64()
                                * threads.get() as f64);
                        self.display.push_str(&format!(" · CPU {cpu:.1} %"));
                    }
                }
                if self
                    .samples
                    .back()
                    .is_none_or(|(t, _)| now.duration_since(*t).as_secs() >= 60)
                {
                    let was = self.growing();
                    if self.samples.len() == 11 {
                        self.samples.pop_front();
                    }
                    self.samples.push_back((now, bytes));
                    return !was && self.growing();
                }
            }
            Err(error) => self
                .display
                .push_str(&format!(" · Processmätning saknas ({error})")),
        }
        false
    }
}

#[cfg(windows)]
pub(crate) fn process() -> std::io::Result<(usize, u64)> {
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::{
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
            Threading::{GetCurrentProcess, GetProcessTimes},
        },
    };
    let mut m = PROCESS_MEMORY_COUNTERS_EX::default();
    m.cb = std::mem::size_of_val(&m) as u32;
    let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: pseudo-handle for this process. The extended counters struct begins
    // with PROCESS_MEMORY_COUNTERS and cb supplies the full allocated size.
    unsafe {
        let handle = GetCurrentProcess();
        if K32GetProcessMemoryInfo(handle, (&raw mut m).cast(), m.cb) == 0
            || GetProcessTimes(handle, &mut start, &mut end, &mut kernel, &mut user) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
    }
    let ticks = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    Ok((m.PrivateUsage, ticks(kernel) + ticks(user)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stall_is_recorded_with_its_whole_length_and_where_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ui-stall.json");
        let wait = |finished: bool| {
            let deadline = Instant::now() + Duration::from_secs(60);
            loop {
                let row = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
                if let Some(row) = row.filter(|r| r["finished"] == finished) { return row; }
                assert!(Instant::now() < deadline, "no record with finished={finished}");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let mut d = Diagnostics { route: "team", ..Default::default() };
        d.watch(dir.path());
        d.frame(Instant::now(), true);
        d.phase("view");
        let first = wait(false);
        assert_eq!(first["phase"], "view");
        assert_eq!(first["route"], "team");
        std::thread::sleep(Duration::from_millis(300));
        d.phase("dialogs");
        d.finish_frame();
        // Later frames are short and must not replace it.
        d.route = "home";
        d.frame(Instant::now(), true);
        d.finish_frame();
        let last = wait(true);
        assert_eq!(last["phase"], "view", "the phase that took the time");
        assert_eq!(last["route"], "team");
        assert!(last["elapsed_ms"].as_u64().unwrap() >= first["elapsed_ms"].as_u64().unwrap() + 300);
    }

    #[test]
    fn diagnostics_measure_intervals_not_paint_cost_and_reset_after_minimize() {
        let start = Instant::now();
        let mut d = Diagnostics::default();
        for n in 0..=500 {
            d.frame(start + Duration::from_millis(n * 5), true);
        }
        assert_eq!(d.summary(), Some((200.0, 5000)));
        assert!(d.intervals.len() <= 480);
        d.frame(start + Duration::from_secs(3), false);
        d.frame(start + Duration::from_secs(500), true);
        assert!(d.summary().is_none());
    }
    #[test]
    fn diagnostics_warn_only_about_persistent_large_growth() {
        let start = Instant::now();
        let mut d = Diagnostics::default();
        for n in 0..=10 {
            d.samples.push_back((
                start + Duration::from_secs(n * 60),
                n as usize * 16 * 1024 * 1024,
            ));
        }
        assert!(d.growing());
        d.samples[6].1 = 0;
        assert!(!d.growing());
    }
}
