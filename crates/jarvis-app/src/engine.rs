//! The engine is the loop that moves all work forward. A crash in one step is written to the
//! log and the next step runs. When the loop stands still, the window says so.
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const LOG_BYTES: u64 = 4 * 1024 * 1024;
/// How long the engine may be silent before the owner is told.
const SILENCE: Duration = Duration::from_secs(30);
/// The longest wait before the next attempt after repeated crashes.
const LONGEST_WAIT: Duration = Duration::from_secs(10);

static LOG: OnceLock<Mutex<Log>> = OnceLock::new();

struct Log {
    path: PathBuf,
    file: Option<std::fs::File>,
    bytes: u64,
    limit: u64,
}

impl Log {
    fn open(path: PathBuf, limit: u64) -> Self {
        let mut log = Log { path, file: None, bytes: 0, limit };
        log.reopen();
        log
    }

    fn reopen(&mut self) {
        self.file = std::fs::File::options().create(true).append(true).open(&self.path).ok();
        self.bytes = self.file.as_ref().and_then(|f| f.metadata().ok()).map_or(0, |m| m.len());
    }

    fn write(&mut self, line: &str) {
        if self.bytes > self.limit {
            self.file = None;
            let _ = std::fs::rename(&self.path, self.path.with_extension("old.log"));
            self.reopen();
        }
        let line = format!("{} {}\n", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), line.trim_end());
        if let Some(file) = &mut self.file {
            // The log is the last place to report anything, so a failed write is dropped.
            if file.write_all(line.as_bytes()).is_ok() {
                self.bytes += line.len() as u64;
            }
        }
    }
}

fn write(line: &str) {
    if let Some(log) = LOG.get() {
        log.lock().unwrap_or_else(|e| e.into_inner()).write(line);
    }
}

pub fn log_path(data_dir: &Path) -> PathBuf {
    data_dir.join("logs").join("anton.log")
}

/// The installed program has no console. From here on every reported error and every crash
/// lands in a file in the data folder.
pub fn start_log(data_dir: &Path) {
    let path = log_path(data_dir);
    if let Some(folder) = path.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    if LOG.set(Mutex::new(Log::open(path, LOG_BYTES))).is_err() {
        return;
    }
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        write(&format!(
            "CRASH in {}: {info}\n{}",
            thread.name().unwrap_or("an unnamed thread"),
            std::backtrace::Backtrace::force_capture()
        ));
        if cfg!(debug_assertions) {
            before(info);
        }
    }));
    #[cfg(all(windows, not(debug_assertions)))]
    if let Err(error) = capture_errors() {
        write(&format!("Error output is not collected: {error}"));
    }
    write(&format!("Anton {} started", env!("CARGO_PKG_VERSION")));
}

/// Sends `eprintln!` to the log through a pipe, so each line gets its time.
#[cfg(all(windows, not(debug_assertions)))]
fn capture_errors() -> std::io::Result<()> {
    use std::os::windows::io::IntoRawHandle;
    use windows_sys::Win32::System::Console::{SetStdHandle, STD_ERROR_HANDLE};
    let (read, write) = std::io::pipe()?;
    std::thread::Builder::new().name("anton-log".into()).spawn(move || copy_lines(read))?;
    // SAFETY: the handle is valid and is owned by the process from here on.
    if unsafe { SetStdHandle(STD_ERROR_HANDLE, write.into_raw_handle()) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Reads to the end whatever the lines contain. A reader that stopped would block every writer.
#[cfg_attr(not(all(windows, not(debug_assertions))), allow(dead_code))]
fn copy_lines(read: impl std::io::Read) {
    let mut read = std::io::BufReader::new(read);
    let mut line = Vec::new();
    loop {
        line.clear();
        match read.read_until(b'\n', &mut line) {
            Ok(0) => return,
            Ok(_) => write(&String::from_utf8_lossy(&line)),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

/// Anton could not start. Without this the window would just never appear.
pub fn cannot_start(data_dir: &Path, reason: &str) {
    write(&format!("Could not start: {reason}"));
    eprintln!("Anton kunde inte starta: {reason}");
    let text = format!(
        "{}\n\n{}\n\n{} {}",
        crate::language::tr("Anton kunde inte starta."),
        crate::language::tr_text(reason),
        crate::language::tr("Mer finns i loggen:"),
        log_path(data_dir).display()
    );
    rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title("Anton").set_description(text).show();
}

/// Shared between the loop and the window.
pub struct Pulse(Mutex<Beat>);

struct Beat {
    good: Instant,
    problem: Option<String>,
    crashes: u32,
    /// The same error comes three times a second while something is broken. Log it once a minute.
    logged: Option<(String, Instant)>,
}

impl Default for Pulse {
    fn default() -> Self {
        Pulse(Mutex::new(Beat { good: Instant::now(), problem: None, crashes: 0, logged: None }))
    }
}

impl Pulse {
    fn beat(&self) -> std::sync::MutexGuard<'_, Beat> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Runs one step of the engine. A crash ends only this step. Returns how long to wait
    /// before the next one, on top of the normal pace.
    pub fn step(&self, work: impl FnOnce() -> anyhow::Result<()>) -> Duration {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
        let mut beat = self.beat();
        let problem = match result {
            Ok(Ok(())) => {
                beat.good = Instant::now();
                beat.problem = None;
                beat.crashes = 0;
                return Duration::ZERO;
            }
            Ok(Err(error)) => {
                beat.crashes = 0;
                format!("{error:#}")
            }
            Err(crash) => {
                beat.crashes += 1;
                let text = crash.downcast_ref::<String>().map(String::as_str)
                    .or_else(|| crash.downcast_ref::<&str>().copied()).unwrap_or("okänt fel");
                format!("Internt fel: {text}")
            }
        };
        let repeated = beat.logged.as_ref()
            .is_some_and(|(text, at)| *text == problem && at.elapsed() < Duration::from_secs(60));
        if !repeated {
            write(&format!("Engine: {problem}"));
            beat.logged = Some((problem.clone(), Instant::now()));
        }
        beat.problem = Some(problem);
        match beat.crashes {
            0 => Duration::ZERO,
            n => Duration::from_millis(500 * u64::from(n)).min(LONGEST_WAIT),
        }
    }

    /// The last error, once no step has finished for a while.
    pub fn stopped(&self) -> Option<String> {
        let beat = self.beat();
        (beat.good.elapsed() > SILENCE).then(|| beat.problem.clone().unwrap_or_default())
    }
}

/// Above every page while the engine stands still.
pub fn banner(app: &mut crate::app::JarvisApp, ui: &mut egui::Ui) {
    use crate::{language::{tr, tr_text}, theme::*};
    let Some(problem) = app.engine.as_ref().and_then(|pulse| pulse.stopped()) else {
        app.engine_silent = None;
        return;
    };
    // After the computer has slept the first step needs a moment.
    if app.engine_silent.get_or_insert_with(Instant::now).elapsed() < Duration::from_secs(5) {
        return;
    }
    egui::Panel::top("engine-stopped")
        .frame(egui::Frame::new().fill(mix(pal().raised, pal().red, 0.12)).inner_margin(egui::Margin::symmetric(16, 10)))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(pal().red, tr("Antons motor har stannat. Inget arbete går framåt. Stäng Anton och starta igen om det inte går över."));
                if !problem.is_empty() {
                    ui.label(small(tr_text(&problem)));
                }
                if ui.add(secondary(tr("Öppna loggen"))).clicked() {
                    let folder = log_path(&app.data_dir).parent().map(|p| p.display().to_string()).unwrap_or_default();
                    app.open_folder(&folder);
                }
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_that_crashes_once_is_logged_and_the_next_step_runs() {
        let dir = tempfile::tempdir().unwrap();
        start_log(dir.path());
        let pulse = Pulse::default();
        let mut ran = 0;
        let wait = pulse.step(|| panic!("engine fixture 7341"));
        assert!(wait > Duration::ZERO, "a crash loop must not use a whole core");
        assert!(pulse.beat().problem.as_deref().unwrap().contains("engine fixture 7341"));
        assert_eq!(pulse.step(|| { ran += 1; Ok(()) }), Duration::ZERO);
        assert_eq!(ran, 1);
        assert!(pulse.beat().problem.is_none());
        // The log belongs to the process, so another test can have opened it first.
        let path = LOG.get().unwrap().lock().unwrap().path.clone();
        let log = std::fs::read_to_string(path).unwrap();
        assert!(log.contains("CRASH in") && log.contains("engine fixture 7341"), "{log}");
        assert!(log.contains("engine.rs"), "the place is missing: {log}");
    }

    #[test]
    fn the_owner_is_told_only_after_a_long_silence() {
        let pulse = Pulse::default();
        pulse.step(|| anyhow::bail!("database is broken"));
        assert_eq!(pulse.stopped(), None);
        let Some(earlier) = Instant::now().checked_sub(SILENCE + Duration::from_secs(1)) else { return };
        pulse.beat().good = earlier;
        assert_eq!(pulse.stopped().as_deref(), Some("database is broken"));
        pulse.step(|| Ok(()));
        assert_eq!(pulse.stopped(), None);
    }

    #[test]
    fn the_log_keeps_one_older_file_and_stays_small() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("anton.log");
        let mut log = Log::open(path.clone(), 200);
        for n in 0..50 {
            log.write(&format!("line {n}"));
        }
        assert!(std::fs::metadata(&path).unwrap().len() < 400);
        assert!(std::fs::read_to_string(&path).unwrap().contains("line 49"));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn error_lines_are_copied_even_when_they_are_not_text() {
        copy_lines(&b"one\n\xff\xfe\nlast without an end"[..]);
    }
}
