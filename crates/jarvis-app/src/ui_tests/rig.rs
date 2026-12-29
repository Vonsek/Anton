//! A separate copy of Anton that a person or a script can use through a local port, without a
//! window. It runs the real start and the real frame, on a profile of its own.
//! `scripts/rig/rig.py` prepares the folders and starts it. Nothing runs it by itself.

use crate::app::{ConfirmAction, Dialog, JarvisApp};
use egui::accesskit::Role;
use egui_kittest::kittest::NodeT;
use egui_kittest::Harness;
use jarvis_core::paths;
use jarvis_core::supervisor::{default_resolver, Supervisor};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const HOME: &str = r"R:\Jarvis-cache\anton\flow";
/// The clean-up of the real computer.
const REFUSED: &[&str] = &["Städa", "Clean up"];

type Rig = Harness<'static, JarvisApp>;

/// The copy's folder. Everything it uses must lie inside, and its own programs come first.
fn root() -> PathBuf {
    let root = PathBuf::from(std::env::var_os("ANTON_RIG").expect("start it with scripts/rig/rig.py"));
    assert!(root.parent() == Some(Path::new(HOME)), "a copy lives directly in {HOME}");
    for name in ["JARVIS_HOME", "JARVIS_STORAGE_ROOT", "CODEX_HOME", "CLAUDE_CONFIG_DIR", "TEMP", "TMP", "USERPROFILE", "LOCALAPPDATA", "APPDATA"] {
        let path = PathBuf::from(std::env::var_os(name).unwrap_or_default());
        assert!(path.starts_with(&root), "{name} points outside the copy: {}", path.display());
    }
    let bin = root.join("bin");
    assert_eq!(std::env::split_paths(&std::env::var_os("PATH").unwrap()).next().as_deref(), Some(&*bin));
    for name in ["claude", "codex", "opencode", "agy"] {
        let found = jarvis_core::providers::resolve_cli(name).map(|cli| cli.program);
        assert_eq!(found, Some(bin.join(format!("{name}.exe"))), "{name} is not the copy's own");
    }
    assert!(paths::mcp_exe().starts_with(&bin));
    root
}

fn start(root: &Path) -> Rig {
    let data = paths::data_dir();
    if let Ok(accounts) = jarvis_core::store::Store::open(&paths::db_path()).and_then(|s| s.accounts()) {
        jarvis_core::providers::forget_inherited_account(&accounts);
    }
    // Anton's defaults name two of the owner's folders. Nothing else is chosen before a first start.
    let store = jarvis_core::store::Store::open(&paths::db_path()).unwrap();
    jarvis_core::prefs::Prefs::change(&store, |p| {
        (p.handover_on, p.voice_input, p.pc_watch, p.speak_replies, p.desktop_notifications) = (false, false, false, false, false);
        p.handover_dir = root.join("handover").display().to_string();
        p.game_lock_file = root.join("GAME_LOCK.json").display().to_string();
    }).unwrap();
    drop(store);
    let sup = Supervisor::new(paths::db_path(), data.clone(), paths::mcp_exe(), default_resolver());
    let _ = jarvis_core::supervisor::recover::TRANSLATE.set(|lang, text| crate::language::Words::new(lang).message(text));
    if let Err(e) = sup.recover() { eprintln!("recover: {e:#}"); }
    let ticker = sup.clone();
    let work = ticker.subscribe_work();
    let rig = Harness::builder().with_size(egui::vec2(1500.0, 920.0)).with_step_dt(0.05).allow_missing_glyphs().build_eframe(|cc| {
        let mut app = JarvisApp::new(cc, data, sup).expect("Anton did not start");
        app.quiet_prefs();
        let pulse = std::sync::Arc::new(crate::engine::Pulse::default());
        app.engine = Some(pulse.clone());
        let mut limits = jarvis_core::resets::Watcher::new(paths::db_path());
        let checkouts = ticker.clone();
        std::thread::spawn(move || if let Err(e) = checkouts.recover_checkouts() { eprintln!("Checkouts: {e:#}"); });
        std::thread::spawn(move || loop {
            let wait = pulse.step(|| {
                let ticked = ticker.tick();
                if let Err(e) = limits.poll(&ticker.launched_teams()) { eprintln!("Limits: {e:#}"); }
                ticked
            });
            std::thread::sleep(wait);
            if matches!(work.recv_timeout(Duration::from_millis(300)), Err(std::sync::mpsc::RecvTimeoutError::Disconnected)) { break; }
        });
        app
    });
    eprintln!("copy in {}", root.display());
    rig
}

/// What a person can see or point at, from the same tree that screen readers use.
fn widgets(h: &Rig) -> Vec<Value> {
    let mut found = vec![];
    for (i, n) in h.root().children_recursive().enumerate() {
        let a = n.accesskit_node();
        let (label, value) = (a.label(), a.value());
        if a.is_hidden() || a.bounding_box().is_none() { continue; }
        let field = matches!(a.role(), Role::TextInput | Role::MultilineTextInput | Role::ComboBox | Role::CheckBox | Role::Slider | Role::SpinButton);
        if label.as_deref().unwrap_or("").is_empty() && value.as_deref().unwrap_or("").is_empty() && !field { continue; }
        let r = n.rect();
        found.push(json!({
            "i": i, "role": format!("{:?}", a.role()), "label": label, "value": value,
            "rect": [r.min.x.round(), r.min.y.round(), r.width().round(), r.height().round()],
            "disabled": a.is_disabled(), "focused": a.is_focused(), "on": a.toggled().map(|t| format!("{t:?}")),
            "hint": a.placeholder(),
        }));
    }
    found
}

/// `label` is a part of what stands on it, `exact` the whole text, `role` its kind, `nth` which one.
fn find(h: &Rig, ask: &Value) -> Result<Value, String> {
    let all = widgets(h);
    let same = |w: &&Value| {
        let texts = [w["label"].as_str(), w["value"].as_str(), w["hint"].as_str()];
        let part = ask["label"].as_str().is_none_or(|t| texts.iter().flatten().any(|x| x.contains(t)));
        let whole = ask["exact"].as_str().is_none_or(|t| texts.contains(&Some(t)));
        let role = ask["role"].as_str().is_none_or(|r| w["role"] == r);
        let place = ask["i"].as_u64().is_none_or(|i| w["i"] == i);
        part && whole && role && place
    };
    let hits: Vec<&Value> = all.iter().filter(same).collect();
    let nth = ask["nth"].as_u64().unwrap_or(0) as usize;
    hits.get(nth).map(|w| (*w).clone()).ok_or_else(|| format!("{} widgets match {ask}", hits.len()))
}

fn centre(w: &Value) -> egui::Pos2 {
    let n = |i: usize| w["rect"][i].as_f64().unwrap() as f32;
    egui::pos2(n(0) + n(2) / 2.0, n(1) + n(3) / 2.0)
}

/// Brings the widget into view and points at it. Then it is where it says it is.
fn aim(h: &mut Rig, ask: &Value) -> Result<(Value, egui::Pos2), String> {
    if let (Some(x), Some(y)) = (ask["x"].as_f64(), ask["y"].as_f64()) {
        return Ok((json!({"x": x, "y": y}), egui::pos2(x as f32, y as f32)));
    }
    let w = find(h, ask)?;
    let node = h.root().children_recursive().nth(w["i"].as_u64().unwrap() as usize).ok_or("it went away")?;
    node.scroll_to_me();
    h.run_steps(6);
    let w = find(h, ask)?;
    let at = centre(&w);
    if !h.ctx.content_rect().contains(at) { return Err(format!("it is outside the window: {w}")); }
    h.hover_at(at);
    h.run_steps(2);
    Ok((w, at))
}

/// These would reach the computer itself: its recycle bin, its updates and its programs.
fn allowed(h: &Rig, at: Option<egui::Pos2>) -> Result<(), String> {
    let under: Vec<String> = widgets(h).iter().filter(|w| at.is_some_and(|p| {
        let n = |i: usize| w["rect"][i].as_f64().unwrap() as f32;
        egui::Rect::from_min_size(egui::pos2(n(0), n(1)), egui::vec2(n(2), n(3))).contains(p)
    })).filter_map(|w| w["label"].as_str().map(str::to_owned)).collect();
    let real = matches!(&h.state().dialog, Some(Dialog::Confirm { action: ConfirmAction::CleanUp(_) | ConfirmAction::CloseProgram(..), .. }));
    if under.iter().any(|l| REFUSED.contains(&l.as_str())) || real && !under.iter().any(|l| l == "Avbryt" || l == "Cancel") {
        return Err("refused in the copy, because it changes the computer itself".into());
    }
    Ok(())
}

fn click(h: &mut Rig, ask: &Value) -> Result<Value, String> {
    let (w, pos) = aim(h, ask)?;
    allowed(h, Some(pos))?;
    if w["disabled"] == true { return Err(format!("it is switched off: {w}")); }
    let button = if ask["right"] == true { egui::PointerButton::Secondary } else { egui::PointerButton::Primary };
    for _ in 0..if ask["double"] == true { 2 } else { 1 } {
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton { pos, button, pressed, modifiers: Default::default() });
        }
    }
    h.run_steps(4);
    Ok(w)
}

#[derive(Debug)]
struct Dropped(PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &Path { &self.0 }
    fn bytes(&self) -> Result<Vec<u8>, String> { std::fs::read(&self.0).map_err(|e| e.to_string()) }
}

fn act(h: &mut Rig, root: &Path, ask: &Value) -> Result<Value, String> {
    let targeted = ["label", "exact", "role", "i", "x"].iter().any(|k| !ask[*k].is_null());
    match ask["do"].as_str().unwrap_or("") {
        "tree" => Ok(json!(widgets(h))),
        "click" => click(h, ask),
        "hover" => { let (w, _) = aim(h, ask)?; h.run_steps(20); Ok(w) }
        "type" => {
            let w = if targeted { click(h, ask)? } else { Value::Null };
            // Long text is pasted, the way a person would.
            let text = ask["text"].as_str().ok_or("no text")?.to_owned();
            h.event(if ask["keys"] == true { egui::Event::Text(text) } else { egui::Event::Paste(text) });
            h.run_steps(3);
            Ok(w)
        }
        "key" => {
            let mut modifiers = egui::Modifiers::NONE;
            let text = ask["key"].as_str().ok_or("no key")?;
            let mut key = None;
            for part in text.split('+') {
                match part.to_ascii_lowercase().as_str() {
                    "ctrl" => { modifiers.ctrl = true; modifiers.command = true; }
                    "shift" => modifiers.shift = true,
                    "alt" => modifiers.alt = true,
                    _ => key = Some(egui::Key::from_name(part).ok_or_else(|| format!("no key {part}"))?),
                }
            }
            let key = key.ok_or("no key")?;
            if key != egui::Key::Escape { allowed(h, None)?; }
            if key == egui::Key::F9 { return Err("the microphone stays off in the copy".into()); }
            h.key_press_modifiers(modifiers, key);
            h.run_steps(4);
            Ok(Value::Null)
        }
        "scroll" => {
            let at = if targeted { aim(h, ask)?.1 } else { h.ctx.content_rect().center() };
            h.hover_at(at);
            h.event(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, -ask["down"].as_f64().unwrap_or(400.0) as f32), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: Default::default() });
            h.run_steps(8);
            Ok(Value::Null)
        }
        "drop" => {
            let path = PathBuf::from(ask["path"].as_str().ok_or("no path")?);
            if !path.starts_with(root) { return Err("only files in the copy".into()); }
            h.input_mut().dropped_files.push(std::sync::Arc::new(Dropped(path)));
            h.run_steps(6);
            Ok(Value::Null)
        }
        "size" => {
            let n = |k: &str| ask[k].as_f64().unwrap_or(900.0) as f32;
            h.set_size(egui::vec2(n("w"), n("h")));
            h.run_steps(6);
            Ok(Value::Null)
        }
        "shot" => {
            let file = root.join("shots").join(format!("{}.png", ask["name"].as_str().unwrap_or("shot")));
            h.render()?.save(&file).map_err(|e| e.to_string())?;
            Ok(json!(file))
        }
        other => Err(format!("unknown: {other}")),
    }
}

#[test]
#[ignore]
fn flow_rig() {
    let root = root();
    let _owner = std::fs::File::options().write(true).create(true).truncate(false).open(paths::data_dir().join("anton.lock")).unwrap();
    _owner.try_lock().expect("this copy is already running");
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let mut h = start(&root);
    let port = server.server_addr().to_ip().unwrap().port();
    std::fs::write(root.join("port"), port.to_string()).unwrap();
    loop {
        let from = Instant::now();
        if let Ok(Some(mut request)) = server.recv_timeout(Duration::from_millis(5)) {
            let mut body = String::new();
            let _ = request.as_reader().read_to_string(&mut body);
            let ask: Value = serde_json::from_str(&body).unwrap_or_default();
            if ask["do"] == "quit" {
                let mut app = h.into_state();
                eframe::App::on_exit(&mut app, None);
                let _ = request.respond(tiny_http::Response::from_string("{\"ok\":null}"));
                return;
            }
            let answer = match act(&mut h, &root, &ask) { Ok(v) => json!({"ok": v}), Err(e) => json!({"error": e}) };
            let _ = request.respond(tiny_http::Response::from_string(answer.to_string()));
        }
        h.step();
        std::thread::sleep(Duration::from_millis(50).saturating_sub(from.elapsed()));
    }
}
