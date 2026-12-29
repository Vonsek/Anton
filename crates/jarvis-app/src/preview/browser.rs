//! A browser without a window, whose page is drawn in Anton's. It is the computer's own Edge or
//! Chrome with an empty profile that is removed afterwards, so it knows no passwords and no visits.
//! Everything ends when the other end is dropped, also if Anton is cut off.
use anyhow::{anyhow, bail, ensure, Context, Result};
use egui::ColorImage;
use serde_json::{json, Value};
use std::io::ErrorKind;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket};

pub enum Say {
    /// The last picture is drawn. No new one is made before this, so a hidden window costs nothing.
    Seen,
    Size { width: u32, height: u32, phone: bool },
    Go(String),
    Reload,
    Back,
    Mouse { kind: &'static str, x: f32, y: f32, button: &'static str, clicks: u32 },
    Wheel { x: f32, y: f32, dx: f32, dy: f32 },
    Text(String),
    Key { down: bool, name: &'static str, code: u32 },
}

pub enum Heard {
    Picture(ColorImage),
    /// The address of the page.
    At(String),
    /// Something in the page went wrong, in the page's own words.
    Fault(String),
    /// The browser is gone, and why.
    Gone(String),
}

pub struct Browser {
    pub say: Sender<Say>,
    pub heard: Receiver<Heard>,
}

/// Where the computer has a browser that can do this.
pub fn installed() -> Option<PathBuf> {
    let roots = ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"].into_iter().filter_map(std::env::var_os).map(PathBuf::from);
    let windows = roots.flat_map(|r| [r.join("Microsoft/Edge/Application/msedge.exe"), r.join("Google/Chrome/Application/chrome.exe")]);
    let others = ["/usr/bin/google-chrome", "/usr/bin/chromium", "/usr/bin/microsoft-edge", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"].map(PathBuf::from);
    windows.chain(others).find(|p| p.is_file())
}

impl Browser {
    /// `spawn` runs the browser's own thread. `wake` is called when there is something to take in.
    pub fn open(size: Say, spawn: impl FnOnce(Box<dyn FnOnce() + Send>), wake: impl Fn() + Send + 'static) -> Self {
        let (say, said) = channel();
        let (tell, heard) = channel();
        say.send(size).ok();
        spawn(Box::new(move || {
            if let Err(why) = live(&said, &tell, &wake) { tell.send(Heard::Gone(format!("{why:#}"))).ok(); }
            wake();
        }));
        Browser { say, heard }
    }
}

/// Ends a program with everything it started, whatever happens to Anton.
pub(super) struct Running {
    pub child: Child,
    #[cfg(windows)]
    job: windows_sys::Win32::Foundation::HANDLE,
}

impl Running {
    pub fn start(c: &mut Command) -> std::io::Result<Self> {
        jarvis_core::providers::hide_window(c);
        let child = c.stdin(Stdio::null()).spawn()?;
        #[cfg(windows)]
        let job = kill_with_us(&child);
        Ok(Running { child, #[cfg(windows)] job })
    }
}

fn browse(program: &Path, profile: &Path) -> Result<Running> {
        let mut c = Command::new(program);
        c.args(["--headless=new", "--remote-debugging-port=0", "--no-first-run", "--no-default-browser-check", "--disable-extensions", "--disable-sync",
            "--disable-background-networking", "--disable-component-update", "--mute-audio", "--hide-scrollbars", "--force-color-profile=srgb"])
            .arg(format!("--user-data-dir={}", profile.display())).arg("about:blank")
            .stdout(Stdio::null()).stderr(Stdio::null());
        Running::start(&mut c).with_context(|| program.display().to_string())
}

impl Drop for Running {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) { jarvis_core::supervisor::kill_tree(self.child.id()); }
        self.child.wait().ok();
        // SAFETY: the handle is ours, or null, and is not used after this.
        #[cfg(windows)]
        unsafe { if !self.job.is_null() { windows_sys::Win32::Foundation::CloseHandle(self.job); } }
    }
}

/// Windows ends the programs in a job when its last handle closes, which a crash does too.
#[cfg(windows)]
fn kill_with_us(child: &Child) -> windows_sys::Win32::Foundation::HANDLE {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::JobObjects::*;
    // SAFETY: the structure is plain data and lives through the call, and both handles are open.
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() { return job; }
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&raw const limits).cast(), std::mem::size_of_val(&limits) as u32);
        AssignProcessToJobObject(job, child.as_raw_handle());
        job
    }
}

struct Page {
    socket: WebSocket<TcpStream>,
    next: u64,
    /// The picture that waits to be drawn.
    shown: Option<Value>,
}

impl Page {
    fn send(&mut self, method: &str, params: Value) -> Result<()> {
        self.next += 1;
        self.socket.send(Message::Text(json!({"id": self.next, "method": method, "params": params}).to_string()))?;
        Ok(())
    }

    /// The next event, or none when nothing has come for a moment.
    fn hear(&mut self) -> Result<Option<Value>> {
        match self.socket.read() {
            Ok(Message::Text(text)) => Ok(serde_json::from_str(&text).ok()),
            Ok(Message::Close(_)) => bail!("closed"),
            Ok(_) => Ok(None),
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
}

fn connect(running: &mut Running, profile: &Path, wanted: impl Fn() -> bool) -> Result<Page> {
    let until = Instant::now() + Duration::from_secs(30);
    let port = loop {
        if let Some(port) = std::fs::read_to_string(profile.join("DevToolsActivePort")).ok()
            .and_then(|t| t.lines().next()?.trim().parse::<u16>().ok()) { break port; }
        ensure!(wanted(), "closed");
        ensure!(running.child.try_wait()?.is_none() && Instant::now() < until, "Webbläsaren startade inte");
        std::thread::sleep(Duration::from_millis(40));
    };
    let list = loop {
        let list: Option<Value> = ureq::get(&format!("http://127.0.0.1:{port}/json/list")).timeout(Duration::from_secs(5)).call().ok().and_then(|r| r.into_json().ok());
        if let Some(page) = list.as_ref().and_then(|l| l.as_array()?.iter().find(|t| t["type"] == "page")).cloned() { break page; }
        ensure!(wanted(), "closed");
        ensure!(Instant::now() < until, "Webbläsaren startade inte");
        std::thread::sleep(Duration::from_millis(40));
    };
    let address = list["webSocketDebuggerUrl"].as_str().ok_or_else(|| anyhow!("Webbläsaren startade inte"))?;
    let stream = TcpStream::connect(("127.0.0.1", port))?;
    stream.set_nodelay(true)?;
    let (socket, _) = tungstenite::client(address, stream).map_err(|e| anyhow!("{e}"))?;
    socket.get_ref().set_read_timeout(Some(Duration::from_millis(12)))?;
    Ok(Page { socket, next: 0, shown: None })
}

fn live(said: &Receiver<Say>, tell: &Sender<Heard>, wake: &impl Fn()) -> Result<()> {
    let program = installed().ok_or_else(|| anyhow!("Edge eller Chrome behövs för att visa sidan"))?;
    let profile = tempfile::Builder::new().prefix("anton-preview-").tempdir()?;
    let mut running = browse(&program, profile.path())?;
    // What is said meanwhile waits in the channel. Only a dropped window ends the wait.
    let mut early = Vec::new();
    let open = std::cell::RefCell::new(&mut early);
    let result = connect(&mut running, profile.path(), || loop {
        match said.try_recv() {
            Ok(say) => open.borrow_mut().push(say),
            Err(TryRecvError::Empty) => return true,
            Err(TryRecvError::Disconnected) => return false,
        }
    });
    let mut page = match result { Err(_) if matches!(said.try_recv(), Err(TryRecvError::Disconnected)) => return Ok(()), other => other? };
    page.send("Page.enable", json!({}))?;
    page.send("Runtime.enable", json!({}))?;
    page.send("Browser.setDownloadBehavior", json!({"behavior": "deny"}))?;
    page.send("Emulation.setFocusEmulationEnabled", json!({"enabled": true}))?;
    let result = (|| {
        for say in early { act(&mut page, say)?; }
        loop {
            loop {
                match said.try_recv() {
                    Ok(say) => act(&mut page, say)?,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return Ok(()),
                }
            }
            let Some(event) = page.hear()? else { continue };
            if let Some(heard) = take(&mut page, &event)? {
                if tell.send(heard).is_err() { return Ok(()); }
                wake();
            }
        }
    })();
    // It writes to its profile while it closes. Without this the folder could not be removed.
    page.send("Browser.close", json!({})).ok();
    let until = Instant::now() + Duration::from_millis(500);
    while Instant::now() < until && matches!(running.child.try_wait(), Ok(None)) { std::thread::sleep(Duration::from_millis(20)); }
    drop(running);
    result
}

fn act(page: &mut Page, say: Say) -> Result<()> {
    match say {
        Say::Seen => match page.shown.take() {
            Some(frame) => page.send("Page.screencastFrameAck", json!({"sessionId": frame})),
            None => Ok(()),
        },
        Say::Size { width, height, phone } => {
            page.send("Page.stopScreencast", json!({}))?;
            page.send("Emulation.setDeviceMetricsOverride", json!({"width": width, "height": height, "deviceScaleFactor": if phone { 2 } else { 1 }, "mobile": phone}))?;
            page.send("Emulation.setTouchEmulationEnabled", json!({"enabled": false}))?;
            page.send("Page.startScreencast", json!({"format": "png", "maxWidth": 2 * width, "maxHeight": 2 * height, "everyNthFrame": 1}))
        }
        Say::Go(address) => page.send("Page.navigate", json!({"url": address})),
        Say::Reload => page.send("Page.reload", json!({"ignoreCache": true})),
        Say::Back => page.send("Runtime.evaluate", json!({"expression": "history.back()"})),
        Say::Mouse { kind, x, y, button, clicks } => page.send("Input.dispatchMouseEvent", json!({"type": kind, "x": x, "y": y, "button": button,
            "buttons": if button == "left" && kind != "mouseReleased" { 1 } else { 0 }, "clickCount": clicks})),
        Say::Wheel { x, y, dx, dy } => page.send("Input.dispatchMouseEvent", json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": dx, "deltaY": dy})),
        Say::Text(text) => page.send("Input.insertText", json!({"text": text})),
        Say::Key { down, name, code } => page.send("Input.dispatchKeyEvent", {
            let mut key = json!({"type": if down { "keyDown" } else { "keyUp" }, "key": name, "code": name, "windowsVirtualKeyCode": code});
            // Without its character a form does not notice Enter.
            if down && name == "Enter" { key["text"] = "\r".into(); }
            key
        }),
    }
}

fn take(page: &mut Page, event: &Value) -> Result<Option<Heard>> {
    let p = &event["params"];
    Ok(match event["method"].as_str() {
        Some("Page.screencastFrame") => {
            match p["data"].as_str().and_then(picture) {
                Some(picture) => { page.shown = Some(p["sessionId"].clone()); Some(Heard::Picture(picture)) }
                None => { page.send("Page.screencastFrameAck", json!({"sessionId": p["sessionId"]}))?; None }
            }
        }
        Some("Page.frameNavigated") if p["frame"]["parentId"].is_null() => p["frame"]["url"].as_str().map(|a| Heard::At(a.into())),
        Some("Page.navigatedWithinDocument") => p["url"].as_str().map(|a| Heard::At(a.into())),
        // Nobody can answer a question in a page that is only shown. A notice is read as a fault would be.
        Some("Page.javascriptDialogOpening") => {
            page.send("Page.handleJavaScriptDialog", json!({"accept": matches!(p["type"].as_str(), Some("alert" | "beforeunload"))}))?;
            None
        }
        Some("Runtime.exceptionThrown") => {
            let d = &p["exceptionDetails"];
            let text = d["exception"]["description"].as_str().or(d["text"].as_str()).unwrap_or("").lines().next().unwrap_or("").to_owned();
            Some(Heard::Fault(text))
        }
        _ => None,
    })
}

fn picture(data: &str) -> Option<ColorImage> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD.decode(data).ok()?;
    let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).ok()?.into_rgb8();
    Some(ColorImage::from_rgb([image.width() as usize, image.height() as usize], image.as_raw()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real browser of this computer, with a page that is clicked and written in.
    #[test]
    fn a_page_is_shown_and_can_be_used() {
        if installed().is_none() { eprintln!("skipped: no Edge or Chrome here"); return; }
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("index.html"), "<body style='margin:0;background:#f00' onclick=\"document.body.style.background='#0f0'\">\
            <input autofocus oninput=\"if(this.value=='åäö')document.body.style.background='#00f'\"><script>setTimeout(()=>{throw new Error('trasig')},50)</script>").unwrap();
        let site = super::super::site::Site::open(dir.path(), || {}).unwrap();
        let b = Browser::open(Say::Size { width: 300, height: 200, phone: false }, |job| { std::thread::spawn(job); }, || {});
        b.say.send(Say::Go(site.address.clone())).unwrap();
        let (mut fault, mut at) = (String::new(), String::new());
        let mut until = |color: [u8; 3], fault: &mut String| {
            let end = Instant::now() + Duration::from_secs(60);
            loop {
                match b.heard.recv_timeout(end.saturating_duration_since(Instant::now())).unwrap_or_else(|_| panic!("never became {color:?}")) {
                    Heard::Picture(p) => {
                        b.say.send(Say::Seen).unwrap();
                        let last = p.pixels().last().unwrap();
                        if [last.r(), last.g(), last.b()] == color { return; }
                    }
                    Heard::At(a) => at = a,
                    Heard::Fault(f) => *fault = f,
                    Heard::Gone(why) => panic!("{why}"),
                }
            }
        };
        until([255, 0, 0], &mut fault);
        for kind in ["mousePressed", "mouseReleased"] { b.say.send(Say::Mouse { kind, x: 150.0, y: 150.0, button: "left", clicks: 1 }).unwrap(); }
        until([0, 255, 0], &mut fault);
        for kind in ["mousePressed", "mouseReleased"] { b.say.send(Say::Mouse { kind, x: 20.0, y: 10.0, button: "left", clicks: 1 }).unwrap(); }
        b.say.send(Say::Text("åäö".into())).unwrap();
        until([0, 0, 255], &mut fault);
        assert_eq!((at.as_str(), fault.as_str()), (site.address.as_str(), "Error: trasig"));
    }
}
