//! What a thread's folder has that can be shown, and a small server for plain web pages.
//! The server only answers this computer, only reads, and never gives out hidden files.
use anyhow::{anyhow, Result};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// A folder of plain pages, and the page to begin with.
    Pages { root: PathBuf, first: String },
    /// The project's own way to start. It runs the project's code, so only a click starts it.
    Start { dir: PathBuf, command: String },
}

const FOLDERS: [&str; 8] = ["", "public", "dist", "build", "docs", "www", "site", "web"];
const SKIP: [&str; 4] = ["node_modules", "target", "vendor", "__pycache__"];

/// What can be shown, the best first.
pub fn find(folder: &Path) -> Vec<Source> {
    let mut out = Vec::new();
    let mut dirs = vec![folder.to_owned()];
    dirs.extend(folders(folder));
    for dir in &dirs {
        if let Some(command) = start_command(dir) { out.push(Source::Start { dir: dir.clone(), command }); }
    }
    for name in FOLDERS {
        let root = if name.is_empty() { folder.to_owned() } else { folder.join(name) };
        if let Some(first) = first_page(&root) { out.push(Source::Pages { root, first }); }
    }
    out.truncate(6);
    out
}

fn folders(folder: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(folder).into_iter().flatten().flatten().take(500)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && !skipped(&e.file_name().to_string_lossy())).map(|e| e.path()).collect();
    out.sort();
    out
}

fn skipped(name: &str) -> bool {
    name.starts_with('.') || SKIP.contains(&name)
}

fn first_page(root: &Path) -> Option<String> {
    let mut pages: Vec<String> = std::fs::read_dir(root).ok()?.flatten().take(2_000)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file())).map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.') && (n.to_lowercase().ends_with(".html") || n.to_lowercase().ends_with(".htm"))).collect();
    pages.sort();
    pages.iter().find(|n| n.eq_ignore_ascii_case("index.html")).or(pages.first()).cloned()
}

fn start_command(dir: &Path) -> Option<String> {
    let file = dir.join("package.json");
    if std::fs::metadata(&file).ok()?.len() > 1024 * 1024 { return None; }
    let package: serde_json::Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    let script = ["dev", "start", "serve"].into_iter().find(|s| package["scripts"][s].is_string())?;
    let tool = [("pnpm-lock.yaml", "pnpm"), ("yarn.lock", "yarn"), ("bun.lock", "bun"), ("bun.lockb", "bun")]
        .into_iter().find(|(lock, _)| dir.join(lock).is_file()).map_or("npm", |t| t.1);
    let needs = ["dependencies", "devDependencies"].iter().any(|d| package[d].as_object().is_some_and(|d| !d.is_empty()));
    let install = if needs && !dir.join("node_modules").is_dir() { format!("{tool} install && ") } else { String::new() };
    Some(format!("{install}{tool} run {script}"))
}

/// Serves a folder until it is dropped.
pub struct Site {
    pub address: String,
    /// Counts up when a file changes.
    pub version: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
}

impl Drop for Site {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Site {
    pub fn open(root: &Path, changed: impl Fn() + Send + 'static) -> Result<Self> {
        let root = root.canonicalize()?;
        let server = tiny_http::Server::http("127.0.0.1:0").map_err(|e| anyhow!("{e}"))?;
        let port = server.server_addr().to_ip().ok_or_else(|| anyhow!("no address"))?.port();
        let (stop, version) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)));
        let (ended, folder) = (stop.clone(), root.clone());
        jarvis_core::background::run(move || {
            let hosts = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
            while !ended.load(Ordering::Relaxed) {
                if let Ok(Some(request)) = server.recv_timeout(Duration::from_millis(200)) { answer(request, &folder, &hosts); }
            }
        })?;
        let (ended, count) = (stop.clone(), version.clone());
        jarvis_core::background::run(move || {
            let mut last = stamp(&root);
            while !ended.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(600));
                let now = stamp(&root);
                if now != last {
                    last = now;
                    count.fetch_add(1, Ordering::Relaxed);
                    changed();
                }
            }
        })?;
        Ok(Site { address: format!("http://127.0.0.1:{port}/"), version, stop })
    }
}

/// How many files there are and when one last changed. Folders of downloaded code are passed over.
fn stamp(root: &Path) -> (usize, Option<SystemTime>) {
    let (mut count, mut last, mut left) = (0, None, vec![root.to_owned()]);
    while let Some(dir) = left.pop() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if count > 5_000 { return (count, last); }
            let Ok(kind) = entry.file_type() else { continue };
            if skipped(&entry.file_name().to_string_lossy()) { continue; }
            if kind.is_dir() { left.push(entry.path()); } else if kind.is_file() {
                count += 1;
                last = last.max(entry.metadata().ok().and_then(|m| m.modified().ok()));
            }
        }
    }
    (count, last)
}

fn answer(request: tiny_http::Request, root: &Path, hosts: &[String]) {
    // A web page elsewhere can point its own name at this computer. It then says that name here.
    let known = request.headers().iter().any(|h| h.field.equiv("Host") && hosts.iter().any(|host| h.value.as_str().eq_ignore_ascii_case(host)));
    let reads = matches!(request.method(), tiny_http::Method::Get | tiny_http::Method::Head);
    let found = if known && reads { file(root, request.url()) } else { None };
    let reply = |code: u16, kind: &str| {
        [("Content-Type", kind), ("Cache-Control", "no-store"), ("X-Content-Type-Options", "nosniff")].iter()
            .filter_map(|(k, v)| tiny_http::Header::from_bytes(k.as_bytes(), v.as_bytes()).ok())
            .fold(tiny_http::Response::empty(code), |r, h| r.with_header(h))
    };
    let _ = match found.and_then(|path| Some((mime(&path), std::fs::File::open(path).ok()?))) {
        Some((kind, file)) => {
            let size = file.metadata().ok().and_then(|m| usize::try_from(m.len()).ok());
            request.respond(reply(200, kind).with_data(file, size))
        }
        None => request.respond(reply(404, "text/plain; charset=utf-8")),
    };
}

/// The file an address means, if it lies in the folder and is not hidden.
fn file(root: &Path, address: &str) -> Option<PathBuf> {
    let path = decode(address.split(['?', '#']).next()?)?;
    let mut at = root.to_owned();
    for part in Path::new(path.trim_start_matches('/')).components() {
        let Component::Normal(name) = part else { return None };
        let name = name.to_str()?;
        // A colon names a second stream of a file, or another disk.
        if name.starts_with('.') || name.contains([':', '\\']) { return None; }
        at.push(name);
    }
    if at.is_dir() { at.push("index.html"); }
    if !at.is_file() && at.extension().is_none() {
        // "/about" is either about.html or something that the first page draws itself.
        at = Some(at.with_extension("html")).filter(|p| p.is_file()).unwrap_or_else(|| root.join("index.html"));
    }
    let real = at.canonicalize().ok()?;
    let inside = real.strip_prefix(root).ok()?;
    (real.is_file() && !inside.components().any(|c| c.as_os_str().to_string_lossy().starts_with('.'))).then_some(real)
}

fn decode(text: &str) -> Option<String> {
    let (mut out, bytes, mut i) = (Vec::new(), text.as_bytes(), 0);
    while i < bytes.len() {
        if bytes[i] == b'%' {
            out.push(u8::from_str_radix(text.get(i + 1..i + 3)?, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok().filter(|t| !t.contains('\0'))
}

fn mime(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "wasm" => "application/wasm",
        "mp4" => "video/mp4",
        "mp3" => "audio/mpeg",
        "txt" | "md" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(dir: &Path, path: &str, text: &str) {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn finds_the_projects_own_start_and_its_plain_pages() {
        let dir = tempfile::tempdir().unwrap();
        assert!(find(dir.path()).is_empty());
        put(dir.path(), "om.html", "om");
        assert_eq!(find(dir.path()), [Source::Pages { root: dir.path().into(), first: "om.html".into() }]);
        put(dir.path(), "Index.html", "start");
        put(dir.path(), "app/package.json", r#"{"scripts":{"start":"x","dev":"vite"},"devDependencies":{"vite":"1"}}"#);
        put(dir.path(), "node_modules/a/package.json", r#"{"scripts":{"dev":"x"}}"#);
        let pages = Source::Pages { root: dir.path().into(), first: "Index.html".into() };
        assert_eq!(find(dir.path()), [Source::Start { dir: dir.path().join("app"), command: "npm install && npm run dev".into() }, pages.clone()]);
        put(dir.path(), "app/pnpm-lock.yaml", "");
        std::fs::create_dir(dir.path().join("app/node_modules")).unwrap();
        assert_eq!(find(dir.path())[0], Source::Start { dir: dir.path().join("app"), command: "pnpm run dev".into() });
    }

    #[test]
    fn gives_out_pages_but_nothing_hidden_or_outside() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("sida åäö");
        put(&root, "index.html", "start");
        put(&root, "om oss.html", "om");
        put(&root, ".env", "secret");
        put(&root, ".git/config", "secret");
        put(dir.path(), "utanför.html", "secret");
        let root = root.canonicalize().unwrap();
        let read = |address: &str| file(&root, address).map(|p| std::fs::read_to_string(p).unwrap());
        assert_eq!(read("/").as_deref(), Some("start"));
        assert_eq!(read("/om%20oss.html?x=1").as_deref(), Some("om"));
        assert_eq!(read("/om%20oss").as_deref(), Some("om"));
        assert_eq!(read("/profil/7").as_deref(), Some("start"));
        for bad in ["/.env", "/.git/config", "/%2egit/config", "/../utanf%C3%B6r.html", "/%2e%2e/utanf%C3%B6r.html", "/..%5cutanf%C3%B6r.html", "/index.html::$DATA", "/C:/Windows/win.ini", "/saknas.css", "/%zz", "/%00"] {
            assert_eq!(read(bad), None, "{bad}");
        }
        let (sent, changed) = std::sync::mpsc::channel();
        let site = Site::open(&root, move || { sent.send(()).ok(); }).unwrap();
        assert_eq!(ureq::get(&site.address).call().unwrap().into_string().unwrap(), "start");
        assert_eq!(ureq::get(&site.address).set("Host", "evil.example").call().unwrap_err().into_response().unwrap().status(), 404);
        assert_eq!(ureq::post(&site.address).send_string("x").unwrap_err().into_response().unwrap().status(), 404);
        put(&root, "ny.css", "x");
        changed.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(site.version.load(Ordering::Relaxed) > 0);
    }
}
