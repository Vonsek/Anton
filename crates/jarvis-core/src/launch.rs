//! The one way Anton starts a helper program: a fixed command, its data beside it on stdin, a
//! time limit, and output that stays readable when it is not UTF-8.
//!
//! PowerShell ends a quoted string at five different quote characters, so text that is put
//! inside a command can become a command of its own. `powershell` therefore only takes a script
//! that is written in the source code. Everything else reaches the script as `$d`.

use anyhow::{bail, Result};
use serde_json::Value;
use std::io::{BufRead, BufReader, Cursor, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long to wait for the rest of the output once the command itself has ended.
const DRAIN: Duration = Duration::from_secs(2);

/// What a finished or stopped program left behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    /// None when the program ran out of time and was stopped.
    pub status: Option<std::process::ExitStatus>,
    pub out: Vec<u8>,
    pub err: Vec<u8>,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.status.is_some_and(|s| s.success())
    }

    pub fn timed_out(&self) -> bool {
        self.status.is_none()
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.out).into_owned()
    }

    pub fn error(&self) -> String {
        String::from_utf8_lossy(&self.err).trim().to_owned()
    }
}

type Pipe = (Arc<Mutex<Vec<u8>>>, std::io::Result<Receiver<()>>);

/// Reads a pipe in the background. What has arrived can be used before the pipe closes.
fn collect(mut pipe: impl Read + Send + 'static) -> Pipe {
    let text = Arc::new(Mutex::new(Vec::new()));
    let sink = text.clone();
    let done = crate::background::result(move || {
        let mut part = [0; 8192];
        loop {
            match pipe.read(&mut part) {
                Ok(0) => return,
                Ok(n) => sink.lock().unwrap().extend_from_slice(&part[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return,
            }
        }
    });
    (text, done)
}

/// How often a quiet pipe is asked whether its program has ended.
const LOOK: Duration = Duration::from_millis(200);
/// Parts that may wait to be read. After that the program waits too, as with the pipe alone.
const PARTS: usize = 64;
const PART: usize = 8192;
/// More than all the parts and a pipe can hold, so what comes after it is not the program's own.
const LATE: usize = 2 * PARTS * PART;

/// Reads what a program writes until that program ends. What it leaves running keeps the pipe
/// open for as long as it lives, so the end of the pipe must not be the only end.
pub(crate) struct UntilEnd<F> {
    parts: Receiver<std::io::Result<Vec<u8>>>,
    part: Cursor<Vec<u8>>,
    /// Says whether the program has ended.
    ended: F,
    gone: bool,
    /// Time without output, and output, after the program was seen to have ended.
    waited: Duration,
    late: usize,
    over: bool,
}

impl<F: FnMut() -> bool> UntilEnd<F> {
    pub(crate) fn new(mut pipe: impl Read + Send + 'static, ended: F) -> Self {
        let (send, parts) = sync_channel(PARTS);
        let reader = send.clone();
        let started = crate::background::run(move || loop {
            let mut part = vec![0; PART];
            let part = match pipe.read(&mut part) {
                Ok(0) => return,
                Ok(n) => {
                    part.truncate(n);
                    Ok(part)
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => Err(e),
            };
            let failed = part.is_err();
            // Goes on when nobody listens any more. A closed pipe could end a server that was left running.
            let _ = reader.send(part);
            if failed {
                return;
            }
        });
        if let Err(e) = started {
            let _ = send.try_send(Err(e));
        }
        Self { parts, part: Cursor::default(), ended, gone: false, waited: Duration::ZERO, late: 0, over: false }
    }
}

impl<F: FnMut() -> bool> Read for UntilEnd<F> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let n = self.part.read(buf)?;
            if n > 0 || self.over {
                return Ok(n);
            }
            let start = Instant::now();
            let next = self.parts.recv_timeout(LOOK);
            // Only waiting counts. Rows that wait here for a slow reader are never cut off.
            if self.gone {
                self.waited += start.elapsed().min(LOOK);
            } else {
                self.gone = (self.ended)();
            }
            match next {
                Ok(part) => {
                    let part = part?;
                    if self.gone {
                        self.late += part.len();
                    }
                    self.part = Cursor::new(part);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => self.over = true,
            }
            self.over |= self.waited >= DRAIN || self.late > LATE;
        }
    }
}

/// Rows as text. One damaged letter must not hide the rows after it.
pub(crate) fn rows(output: impl Read) -> impl Iterator<Item = String> {
    BufReader::new(output).split(b'\n').map_while(Result::ok)
        .map(|row| String::from_utf8_lossy(&row).trim().to_owned())
}

/// Starts the program hidden and writes `input` to it without waiting for it to be read.
fn spawn(c: &mut Command, input: &[u8]) -> std::io::Result<Child> {
    crate::providers::hide_window(c);
    c.stdin(if input.is_empty() { Stdio::null() } else { Stdio::piped() });
    let mut child = c.spawn()?;
    if let Some(mut pipe) = child.stdin.take() {
        let input = input.to_vec();
        // A program that ends without reading everything is not an error here.
        let written = crate::background::run(move || drop(pipe.write_all(&input)));
        if let Err(e) = written {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
    }
    Ok(child)
}

/// Runs the program to its end. After `limit` it is stopped together with everything it started,
/// and what it had written so far is returned. An error means that it never started.
pub fn run(c: &mut Command, input: &[u8], limit: Duration) -> std::io::Result<Output> {
    run_while(c, input, &|spent| spent < limit)
}

/// The same, for as long as `waits` says yes to the time that has gone.
pub(crate) fn run_while(c: &mut Command, input: &[u8], waits: &dyn Fn(Duration) -> bool) -> std::io::Result<Output> {
    run_and_read(c, input, waits, DRAIN).map(|(out, _)| out)
}

/// For a program whose whole answer counts, such as git: one that did not finish in time is an error.
pub(crate) fn finished(c: &mut Command, limit: Duration) -> std::io::Result<Output> {
    match run_and_read(c, b"", &|spent| spent < limit, limit)? {
        (out, true) if !out.timed_out() => Ok(out),
        _ => Err(std::io::Error::new(std::io::ErrorKind::TimedOut, format!("no answer within {} seconds", limit.as_secs()))),
    }
}

/// Also says whether the output was read to its end within `drain`.
fn run_and_read(c: &mut Command, input: &[u8], waits: &dyn Fn(Duration) -> bool, drain: Duration) -> std::io::Result<(Output, bool)> {
    let mut child = spawn(c.stdout(Stdio::piped()).stderr(Stdio::piped()), input)?;
    let pipes = [
        child.stdout.take().map(collect),
        child.stderr.take().map(collect),
    ];
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if waits(start.elapsed()) => std::thread::sleep(Duration::from_millis(25)),
            _ => {
                crate::supervisor::kill_tree(child.id());
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    // A program the command left behind can keep the pipes open long after the command has ended.
    let deadline = Instant::now() + if status.is_some() { drain } else { DRAIN };
    let mut whole = true;
    let [out, err] = pipes.map(|pipe| {
        let Some((text, done)) = pipe else { return Vec::new() };
        whole &= done.is_ok_and(|done| done.recv_timeout(deadline.saturating_duration_since(Instant::now())).is_ok());
        let bytes = std::mem::take(&mut *text.lock().unwrap());
        bytes
    });
    Ok((Output { status, out, err }, whole))
}

/// Stops at the first error, writes UTF-8, and reads the data into `$d`.
const PRELUDE: &str = "$ErrorActionPreference = 'Stop'; [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false; \
    $d = [Console]::In.ReadToEnd() | ConvertFrom-Json; ";

fn script_command(script: &'static str) -> Command {
    let mut c = Command::new("powershell");
    // A native process started by pwsh can pass PowerShell 7 modules to
    // Windows PowerShell. These fixed scripts only need its built-in modules.
    #[cfg(windows)]
    c.env_remove("PSModulePath");
    c.args(["-NoProfile", "-NonInteractive", "-Command"]).arg(format!("{PRELUDE}{script}"));
    c
}

/// JSON in plain ASCII, because Windows PowerShell reads stdin in the computer's old code page.
fn ascii_json(data: &Value) -> Vec<u8> {
    let mut out = String::new();
    for c in data.to_string().chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            for unit in c.encode_utf16(&mut [0; 2]) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    out.into_bytes()
}

/// Runs a PowerShell script that is written in the source code. It finds `data` in `$d`.
pub fn powershell(script: &'static str, data: &Value, limit: Duration) -> Result<String> {
    let out = run(&mut script_command(script), &ascii_json(data), limit)?;
    if out.timed_out() {
        bail!("PowerShell svarade inte inom {} sekunder", limit.as_secs());
    }
    if !out.ok() {
        bail!("{}", out.error());
    }
    Ok(out.text().trim().to_owned())
}

/// Starts a PowerShell script like `powershell`, without waiting for it. Its output is dropped.
pub fn powershell_start(script: &'static str, data: &Value) -> std::io::Result<Child> {
    spawn(script_command(script).stdout(Stdio::null()).stderr(Stdio::null()), &ascii_json(data))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use serde_json::json;

    const LIMIT: Duration = Duration::from_secs(60);

    fn cmd(line: &str) -> Command {
        let mut c = Command::new("cmd");
        c.args(["/d", "/c", line]);
        c
    }

    #[test]
    fn a_program_that_is_left_running_does_not_hold_the_output_open() {
        let start = Instant::now();
        let mut child = cmd("start /b ping -n 61 127.0.0.1& echo the last words").stdout(Stdio::piped()).spawn().unwrap();
        let pipe = child.stdout.take().unwrap();
        let mut output = UntilEnd::new(pipe, || matches!(child.try_wait(), Ok(Some(_))));
        let mut text = String::new();
        output.read_to_string(&mut text).unwrap();
        assert!(text.contains("the last words"), "{text}");
        assert!(start.elapsed() < Duration::from_secs(40), "{:?}", start.elapsed());
        assert_eq!(output.read(&mut [0; 8]).unwrap(), 0, "the output began again");
    }

    /// Anton can be told to close while a program has a long time left.
    #[test]
    fn a_wait_that_becomes_shorter_ends_at_once() {
        let closing = std::cell::Cell::new(false);
        let start = Instant::now();
        let out = run_while(&mut cmd("ping -n 61 127.0.0.1 >nul"), b"", &|spent| {
            closing.set(spent > Duration::from_millis(200));
            spent < if closing.get() { Duration::from_millis(400) } else { LIMIT }
        }).unwrap();
        assert!(closing.get() && out.timed_out());
        assert!(start.elapsed() < Duration::from_secs(40), "{:?}", start.elapsed());
    }

    #[test]
    fn a_slow_reader_gets_every_row_and_holds_the_program_back() {
        let dir = tempfile::tempdir().unwrap();
        // More than the parts and the pipe can hold, and no line break at the end.
        let mut text: String = (0..200_000).map(|n| format!("row {n}\n")).collect();
        text.push_str("the last row");
        assert!(text.len() > LATE);
        std::fs::write(dir.path().join("rows.txt"), &text).unwrap();
        let mut child = cmd("type rows.txt").current_dir(dir.path()).stdout(Stdio::piped()).spawn().unwrap();
        let pipe = child.stdout.take().unwrap();
        let mut output = UntilEnd::new(pipe, || matches!(child.try_wait(), Ok(Some(_))));
        // The program cannot end while nobody reads, however long that takes.
        std::thread::sleep(DRAIN + LOOK);
        assert!(!(output.ended)(), "the output was kept in memory");
        let mut back = String::new();
        output.read_to_string(&mut back).unwrap();
        assert!(back == text, "{} of {} bytes", back.len(), text.len());
    }

    /// Every character that ends a quoted string in PowerShell, and an attempt to use each one.
    #[test]
    fn data_never_becomes_a_command() {
        let dir = tempfile::tempdir().unwrap();
        let mark = dir.path().join("ran");
        let mut text = String::from("It’s “fine” åäö 🎉 $env:PATH `n \\ \"x\"\r\nline two\t%PATH%");
        for quote in ['\'', '’', '‘', '‚', '‛'] {
            text.push_str(&format!(" {quote}; Set-Content -LiteralPath \"{}\" 1; {quote}", mark.display()));
        }
        let back = powershell("[Console]::Out.Write($d.text)", &json!({"text": text}), LIMIT).unwrap();
        assert_eq!(back, text);
        assert!(!mark.exists(), "text from outside ran as a command");
    }

    #[test]
    fn windows_helpers_load_their_own_powershell_modules() {
        let home = powershell(
            concat!(
                "Import-Module Microsoft.PowerShell.Security; ",
                "(Get-Module Microsoft.PowerShell.Security).Path -eq ",
                r"(Join-Path $PSHOME 'Modules\Microsoft.PowerShell.Security\Microsoft.PowerShell.Security.psd1')",
            ),
            &Value::Null,
            LIMIT,
        ).unwrap();
        assert_eq!(home, "True", "Windows PowerShell selected another runtime's module");
    }

    #[test]
    fn a_failing_script_reports_its_reason() {
        let error = powershell("throw $d.why", &json!({"why": "nej, det går inte"}), LIMIT).unwrap_err().to_string();
        assert!(error.contains("nej, det går inte"), "{error}");
    }

    #[test]
    fn a_program_that_hangs_is_stopped_and_keeps_what_it_wrote() {
        let start = Instant::now();
        let out = run(&mut cmd("echo first& ping -n 30 127.0.0.1 >nul"), b"", Duration::from_millis(800)).unwrap();
        assert!(out.timed_out() && !out.ok());
        assert_eq!(out.text().trim(), "first");
        assert!(start.elapsed() < Duration::from_secs(15), "{:?}", start.elapsed());
    }

    #[test]
    fn half_an_answer_is_an_error_when_the_whole_one_counts() {
        assert_eq!(finished(&mut cmd("echo all"), LIMIT).unwrap().text().trim(), "all");
        let error = finished(&mut cmd("echo first& ping -n 30 127.0.0.1 >nul"), Duration::from_millis(800)).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        // The program has ended here, but not what it says.
        let start = Instant::now();
        assert!(finished(&mut cmd("start /b ping -n 61 127.0.0.1& echo first"), Duration::from_secs(3)).is_err());
        assert!(start.elapsed() < Duration::from_secs(40), "{:?}", start.elapsed());
    }

    #[test]
    fn output_that_is_not_utf8_stays_readable() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("latin.txt");
        std::fs::write(&file, b"before \xe5 after").unwrap();
        let out = run(cmd("type latin.txt").current_dir(dir.path()), b"", LIMIT).unwrap();
        assert!(out.ok());
        assert_eq!(out.text(), "before \u{fffd} after");
    }

    #[test]
    fn a_missing_program_is_an_error_and_unread_input_is_not() {
        assert!(run(&mut Command::new("finns-inte-alls-123"), b"", LIMIT).is_err());
        assert!(run(&mut cmd("exit 0"), &vec![b'x'; 1 << 20], LIMIT).unwrap().ok());
    }
}
