use std::{collections::VecDeque, time::Instant};

use std::sync::{Arc, Mutex};

type CurrentFrame = Arc<Mutex<Option<(Instant, &'static str)>>>;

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
                let snapshot = *shared.lock().unwrap();
                let Some((started, phase)) = snapshot else { continue };
                if started.elapsed().as_secs() == 0 || reported == Some(started) {
                    continue;
                }
                reported = Some(started);
                // Keep one local sample. Never include requests, paths, team or window titles.
                let event = serde_json::json!({
                    "phase": phase,
                    "elapsed_ms": started.elapsed().as_millis(),
                    "timestamp_ms": jarvis_core::model::now_ms(),
                    "build": option_env!("ANTON_BUILD_COMMIT")
                });
                let temp = path.with_extension("tmp");
                if let Err(e) = std::fs::write(&temp, event.to_string())
                    .and_then(|_| std::fs::rename(temp, &path)) {
                    eprintln!("Kunde inte spara UI-mätning: {e}");
                }
            }
        });
    }
}

#[derive(Default)]
pub struct Diagnostics {
    stalls: StallWatch,
    last: Option<Instant>,
    intervals: VecDeque<u64>,
    samples: VecDeque<(Instant, usize)>,
    measured: Option<Instant>,
    pub display: String,
    previous_cpu: Option<(Instant, u64)>,
}

impl Diagnostics {
    pub fn watch(&mut self, dir: &std::path::Path) {
        self.stalls.start(dir);
    }

    pub fn phase(&self, phase: &'static str) {
        if let Some(current) = &self.stalls.current {
            if let Some((_, name)) = current.lock().unwrap().as_mut() {
                *name = phase;
            }
        }
    }

    pub fn finish_frame(&self) {
        if let Some(current) = &self.stalls.current {
            *current.lock().unwrap() = None;
        }
    }

    pub fn frame(&mut self, now: Instant, visible: bool) {
        if let Some(current) = &self.stalls.current {
            *current.lock().unwrap() = visible.then_some((now, "frame"));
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
fn process() -> std::io::Result<(usize, u64)> {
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
    use std::time::Duration;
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
