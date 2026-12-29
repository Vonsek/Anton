//! Runs a project's own way to start, and waits for the address that it says.
use super::browser::Running;
use anyhow::{bail, Result};
use std::io::{BufRead, BufReader, Read};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::time::{Duration, Instant};

pub enum Told {
    Line(String),
    Ready(String),
    Ended(String),
}

/// The project runs until this is dropped.
pub struct Serve {
    pub told: Receiver<Told>,
    _keep: Sender<()>,
}

impl Serve {
    pub fn start(dir: &Path, command: &str, spawn: impl FnOnce(Box<dyn FnOnce() + Send>), wake: impl Fn() + Send + 'static) -> Self {
        let (tell, told) = channel();
        let (keep, wanted) = channel();
        let (dir, command) = (dir.to_owned(), command.to_owned());
        spawn(Box::new(move || {
            if let Err(why) = run(&dir, &command, &tell, &wanted, &wake) { tell.send(Told::Ended(format!("{why:#}"))).ok(); }
            wake();
        }));
        Serve { told, _keep: keep }
    }
}

fn run(dir: &Path, command: &str, tell: &Sender<Told>, wanted: &Receiver<()>, wake: &impl Fn()) -> Result<()> {
    let mut c = if cfg!(windows) { Command::new("cmd") } else { Command::new("sh") };
    c.arg(if cfg!(windows) { "/C" } else { "-c" });
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; c.raw_arg(command); }
    #[cfg(not(windows))]
    c.arg(command);
    // The page is shown here, so the project need not open a browser as well.
    c.current_dir(dir).env("BROWSER", "none").env("NO_COLOR", "1").stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut running = Running::start(&mut c)?;
    let (line, lines) = channel();
    for pipe in [running.child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>), running.child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>)].into_iter().flatten() {
        let line = line.clone();
        jarvis_core::background::run(move || {
            let mut pipe = BufReader::new(pipe);
            let mut bytes = Vec::new();
            // A line without an end must not fill the memory.
            while matches!(pipe.by_ref().take(16 * 1024).read_until(b'\n', &mut bytes), Ok(n) if n > 0) {
                if line.send(plain(&String::from_utf8_lossy(&bytes))).is_err() { break; }
                bytes.clear();
            }
        })?;
    }
    drop(line);
    let (mut found, mut ready, mut last) = (None, false, String::new());
    loop {
        if matches!(wanted.try_recv(), Err(TryRecvError::Disconnected)) { return Ok(()); }
        match lines.recv_timeout(Duration::from_millis(100)) {
            Ok(text) if text.is_empty() => {}
            Ok(text) => {
                if found.is_none() { found = address(&text).map(|a| (a, Instant::now())); }
                last.clone_from(&text);
                if tell.send(Told::Line(text)).is_err() { return Ok(()); }
                wake();
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => std::thread::sleep(Duration::from_millis(100)),
        }
        if running.child.try_wait()?.is_some() { bail!("{last}"); }
        // Some say their address before they answer on it.
        if let Some((at, since)) = found.as_ref().filter(|_| !ready) {
            if answers(at) || since.elapsed() > Duration::from_secs(60) {
                ready = true;
                tell.send(Told::Ready(at.clone())).ok();
                wake();
            }
        }
    }
}

fn answers(address: &str) -> bool {
    let Some(url) = url::Url::parse(address).ok() else { return false };
    let Some(port) = url.port_or_known_default() else { return false };
    (url.host_str().unwrap_or("localhost"), port).to_socket_addrs()
        .is_ok_and(|mut all| all.any(|a| TcpStream::connect_timeout(&a, Duration::from_millis(300)).is_ok()))
}

/// Without the codes that color text in a terminal.
fn plain(text: &str) -> String {
    let (mut out, mut chars) = (String::new(), text.chars());
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.next() == Some('[') { chars.by_ref().find(|c| c.is_ascii_alphabetic()); }
        } else if !c.is_control() { out.push(c); }
    }
    out.trim().to_owned()
}

/// The first address on this computer in a line.
fn address(line: &str) -> Option<String> {
    let start = line.find("http://").or_else(|| line.find("https://"))?;
    let text = line[start..].split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | '>' | ',')).next()?;
    local(&text.replace("0.0.0.0", "localhost").replace("[::]", "localhost"))
}

/// The address if it is on this computer. Only those are shown, whatever is written.
pub fn local(text: &str) -> Option<String> {
    let text = text.trim();
    let full = if text.contains("://") { text.to_owned() } else if text.parse::<u16>().is_ok() { format!("http://localhost:{text}") } else { format!("http://{text}") };
    let url = url::Url::parse(&full).ok()?;
    let here = matches!(url.host_str()?, "localhost" | "127.0.0.1" | "[::1]") || url.host_str()?.ends_with(".localhost");
    (here && matches!(url.scheme(), "http" | "https") && url.username().is_empty()).then(|| url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_address_out_of_what_projects_say() {
        let read = |line: &str| address(&plain(line));
        assert_eq!(read("  \u{1b}[32m➜\u{1b}[39m  Local:   \u{1b}[36mhttp://localhost:\u{1b}[1m5173\u{1b}[22m/\u{1b}[39m\r\n").as_deref(), Some("http://localhost:5173/"));
        assert_eq!(read("Serving on http://0.0.0.0:8000, press Ctrl+C").as_deref(), Some("http://localhost:8000/"));
        assert_eq!(read("see https://vite.dev/config"), None);
        for (typed, wanted) in [("3000", Some("http://localhost:3000/")), (" localhost:80/a ", Some("http://localhost/a")), ("https://127.0.0.1:1/", Some("https://127.0.0.1:1/")),
            ("example.com", None), ("http://localhost@example.com", None), ("http://localhost.example.com", None), ("file:///C:/x", None), ("", None)] {
            assert_eq!(local(typed).as_deref(), wanted, "{typed}");
        }
    }

    #[test]
    fn a_project_that_cannot_start_says_its_last_words() {
        let dir = tempfile::tempdir().unwrap();
        let serve = Serve::start(dir.path(), "echo fel port&& exit 3", |job| { std::thread::spawn(job); }, || {});
        let until = Instant::now() + Duration::from_secs(30);
        let end = std::iter::from_fn(|| serve.told.recv_timeout(until.saturating_duration_since(Instant::now())).ok())
            .find_map(|t| match t { Told::Ended(why) => Some(why), _ => None });
        assert_eq!(end.as_deref(), Some("fel port"));
    }

    /// The program is gone when nobody wants it, with the ones it started.
    #[test]
    fn a_project_ends_when_the_panel_closes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tick");
        let command = if cfg!(windows) { "for /L %i in (1,1,60) do @(echo x>>tick& ping -n 2 127.0.0.1 >nul)" } else { "while true; do echo x >> tick; sleep 1; done" };
        let (ended, end) = channel();
        let serve = Serve::start(dir.path(), command, |job| { std::thread::spawn(move || { job(); ended.send(()).ok(); }); }, || {});
        let until = Instant::now() + Duration::from_secs(30);
        while !file.exists() { assert!(Instant::now() < until); std::thread::sleep(Duration::from_millis(20)); }
        drop(serve);
        end.recv_timeout(Duration::from_secs(30)).unwrap();
        let size = std::fs::metadata(&file).unwrap().len();
        std::thread::sleep(Duration::from_millis(1_500));
        assert_eq!(std::fs::metadata(&file).unwrap().len(), size);
    }
}
