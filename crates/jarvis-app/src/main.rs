#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod board;
mod chat;
mod conv;
mod diagnostics;
mod desktop;
mod dialogs;
mod focus;
mod fx;
mod graph;
mod goal;
mod home;
mod horizon;
mod logs;
mod language;
mod lab;
mod subscriptions;
mod settings;
mod shell;
mod snapshot_reader;
mod state;
mod team;
mod motion;
mod theme;
mod text_menu;
mod welcome;
mod mobile;
#[cfg(test)]
mod iphone;
mod services;
mod voice;
mod prefs_ui;
#[cfg(test)]
mod ui_tests;

use jarvis_core::paths;
use jarvis_core::supervisor::{default_resolver, Supervisor};

fn main() -> eframe::Result<()> {
    motion::init();
    let data_dir = paths::data_dir();
    let _owner = match acquire_desktop(&data_dir) {
        Ok(Some(file)) => file,
        Ok(None) => return Ok(()),
        Err(error) => {
            eprintln!("Kan inte låsa Antons datamapp: {error}");
            std::process::exit(1);
        }
    };
    let activation = data_dir.join("anton.activate");
    let sup = Supervisor::new(paths::db_path(), data_dir.clone(), paths::mcp_exe(), default_resolver());
    sup.use_single_voice();
    if let Err(e) = sup.recover() {
        eprintln!("recover: {e:#}");
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Anton")
            .with_inner_size([1500.0, 920.0])
            .with_min_inner_size([980.0, 620.0])
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/jarvis-256.png")).unwrap_or_default()),
        persistence_path: Some(data_dir.join("ui.ron")),
        // Noise dither in the shader: smooth glows without visible steps on big screens.
        dithering: true,
        ..Default::default()
    };
    eframe::run_native(
        "Anton",
        options,
        Box::new(move |cc| {
            let ctx = cc.egui_ctx.clone();
            let ticker = sup.clone();
            let work = ticker.subscribe_work();
            std::thread::spawn(move || loop {
                if activation.exists() {
                    match std::fs::remove_file(&activation) {
                        Ok(()) => {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                        }
                        Err(e) => eprintln!("Aktivering: {e}"),
                    }
                }
                if let Err(e) = ticker.tick() {
                    eprintln!("tick: {e:#}");
                }
                ctx.request_repaint();
                if let Err(std::sync::mpsc::RecvTimeoutError::Disconnected) =
                    work.recv_timeout(std::time::Duration::from_millis(300))
                {
                    break;
                }
            });
            let app = app::JarvisApp::new(cc, data_dir, sup).map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { e.into() })?;
            Ok(Box::new(app))
        }),
    )
}

/// Hold an OS lock through shutdown. A crash releases it without stale PID checks.
fn acquire_desktop(dir: &std::path::Path) -> std::io::Result<Option<std::fs::File>> {
    use std::fs::{File, TryLockError};
    std::fs::create_dir_all(dir)?;
    let owner = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("anton.lock"))?;
    match owner.try_lock() {
        Ok(()) => Ok(Some(owner)),
        Err(TryLockError::WouldBlock) => {
            match File::create_new(dir.join("anton.activate")) {
                Ok(_) => Ok(None),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(None),
                Err(e) => Err(e),
            }
        }
        Err(TryLockError::Error(e)) => Err(e),
    }
}
