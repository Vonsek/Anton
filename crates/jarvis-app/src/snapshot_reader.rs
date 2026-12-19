//! The desktop owns the visible snapshot. A single background reader observes
//! committed changes on its own connection, including writes made by the UI.
//! At most one poll is outstanding; mouse and keyboard events never wait for it.
use crate::state::Snapshot;
use jarvis_core::{quota, selfbuild, store::Store, supervisor::Supervisor};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
    thread::JoinHandle,
    time::{Duration, Instant},
};

pub(crate) struct View {
    pub snapshot: Snapshot,
    pub quotas: HashMap<String, quota::AccountQuota>,
}

pub(crate) struct Update {
    pub view: Option<View>,
    pub release: Option<Release>,
}

#[derive(Default)]
pub(crate) struct Release {
    pub ready: bool,
    pub notes: Option<(Vec<String>, i64)>,
}

struct Request {
    force: bool,
    check_update: bool,
}

#[derive(PartialEq)]
struct Stamp {
    version: i64,
    launched: Vec<String>,
    quick: Vec<String>,
}

struct Observer {
    store: Store,
    previous: Option<Stamp>,
    last_view: Instant,
    last_update: Option<Instant>,
}

impl Observer {
    fn open(path: &std::path::Path) -> anyhow::Result<Self> {
        Ok(Self {
            store: Store::open_reader(path, Duration::from_millis(75))?,
            previous: None,
            last_view: Instant::now(),
            last_update: None,
        })
    }

    fn observe(&mut self, sup: &Supervisor, request: Request) -> anyhow::Result<Update> {
        let version = self.store.data_version();
        anyhow::ensure!(version != 0, "Databasen är tillfälligt upptagen.");
        let mut stamp = Stamp {
            version,
            launched: sup.launched_teams(),
            quick: sup.quick_answering_teams(),
        };
        stamp.launched.sort_unstable();
        stamp.quick.sort_unstable();
        let view = if request.force
            || self.previous.as_ref() != Some(&stamp)
            || self.last_view.elapsed() >= Duration::from_secs(30)
        {
            let view = self.store.read_snapshot(|s| {
                let snapshot = Snapshot::load(s, &stamp.launched, &stamp.quick)?;
                let quotas = quota::load_all(s, &snapshot.accounts);
                Ok(View { snapshot, quotas })
            })?;
            self.previous = Some(stamp);
            self.last_view = Instant::now();
            Some(view)
        } else {
            None
        };
        let release = if request.check_update
            && self
                .last_update
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(5))
        {
            self.last_update = Some(Instant::now());
            let source = selfbuild::find_source(&self.store);
            let ready = source.as_ref().zip(std::env::current_exe().ok())
                .is_some_and(|(source, exe)| {
                    selfbuild::update_ready(&exe, &selfbuild::release_dir(source))
                });
            let notes = source.and_then(|path| selfbuild::patch_notes(&path));
            Some(Release { ready, notes })
        } else {
            None
        };
        Ok(Update { view, release })
    }
}

pub(crate) struct SnapshotReader {
    request: Option<SyncSender<Request>>,
    response: Receiver<anyhow::Result<Update>>,
    thread: Option<JoinHandle<()>>,
    busy: bool,
    failed_since: Option<Instant>,
    reported: bool,
}

impl SnapshotReader {
    pub fn spawn(path: PathBuf, sup: Supervisor, ctx: egui::Context) -> anyhow::Result<Self> {
        let (send, requests) = mpsc::sync_channel::<Request>(1);
        let (results, receive) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("anton-snapshot".into())
            .spawn(move || {
                let mut observer = None;
                while let Ok(request) = requests.recv() {
                    let result = (|| {
                        if observer.is_none() {
                            observer = Some(Observer::open(&path)?);
                        }
                        observer
                            .as_mut()
                            .expect("opened observer")
                            .observe(&sup, request)
                    })();
                    let changed = match &result {
                        Ok(update) => update.release.is_some() || update.view.is_some(),
                        Err(_) => {
                            // A replaced profile or busy connection must not poison future polls.
                            observer = None;
                            true
                        }
                    };
                    if results.send(result).is_err() {
                        break;
                    }
                    if changed {
                        ctx.request_repaint();
                    }
                }
            })?;
        Ok(Self {
            request: Some(send),
            response: receive,
            thread: Some(thread),
            busy: false,
            failed_since: None,
            reported: false,
        })
    }

    pub fn schedule(&mut self, force: bool, check_update: bool) -> bool {
        if self.busy {
            return false;
        }
        let Some(sender) = self.request.as_ref() else {
            return false;
        };
        match sender.try_send(Request {
            force,
            check_update,
        }) {
            Ok(()) => {
                self.busy = true;
                true
            }
            Err(mpsc::TrySendError::Full(_)) => false,
            Err(mpsc::TrySendError::Disconnected(_)) => {
                self.request = None;
                false
            }
        }
    }

    pub fn receive(&mut self) -> Option<anyhow::Result<Update>> {
        let result = match self.response.try_recv() {
            Ok(value) => value,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) if self.reported => return None,
            Err(TryRecvError::Disconnected) => {
                self.reported = true;
                return Some(Err(anyhow::anyhow!("Bakgrundsläsningen har avslutats.")));
            }
        };
        self.busy = false;
        match &result {
            Ok(_) => {
                self.failed_since = None;
                self.reported = false;
            }
            Err(_) => {
                let since = self.failed_since.get_or_insert_with(Instant::now);
                if self.reported || since.elapsed() < Duration::from_secs(2) {
                    return None;
                }
                self.reported = true;
            }
        }
        Some(result)
    }
}

impl Drop for SnapshotReader {
    fn drop(&mut self) {
        self.request.take();
        if self.thread.take().is_some_and(|t| t.join().is_err()) {
            eprintln!("Snapshot reader stopped unexpectedly.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jarvis_core::model::{new_id, Member, PermissionMode, Team, USER};
    use jarvis_core::providers::CliCommand;
    use jarvis_core::supervisor::LaunchOptions;
    use std::sync::Arc;

    fn poll(reader: &mut SnapshotReader) -> Option<Snapshot> {
        assert!(reader.schedule(false, false));
        assert!(
            !reader.schedule(true, false),
            "only one request can be pending"
        );
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(result) = reader.receive() {
                return result.unwrap().view.map(|v| v.snapshot);
            }
            assert!(Instant::now() < until, "snapshot timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn background_view_skips_idle_reads_and_tracks_new_messages_and_launches() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("jarvis.db");
        let mut writer = Store::open(&db).unwrap();
        let team = Team {
            id: new_id(),
            name: "Test".into(),
            description: String::new(),
            project_path: tmp.path().to_string_lossy().to_string(),
            permission_mode: PermissionMode::Ask,
            isolate_plugins: true,
            created_at: 1,
        };
        let mut lead = Member::new(&team.id, "lead", true);
        lead.model = "fixture".into();
        writer.create_team(&team, &[lead]).unwrap();
        let sup = Supervisor::new(
            db.clone(),
            tmp.path().into(),
            "fixture".into(),
            Arc::new(|_| Some(CliCommand::plain("fake-cli"))),
        );
        let mut reader =
            SnapshotReader::spawn(db.clone(), sup.clone(), egui::Context::default()).unwrap();
        assert!(!poll(&mut reader).unwrap().team(&team.id).unwrap().launched);
        assert!(poll(&mut reader).is_none());
        writer
            .post_display_message(&team.id, "lead", USER, "first")
            .unwrap();
        let second_writer = Store::open(&db).unwrap();
        second_writer
            .post_display_message(&team.id, "lead", USER, "second")
            .unwrap();
        let view = poll(&mut reader).unwrap();
        let rows = &view.team(&team.id).unwrap().messages;
        assert_eq!(
            rows.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
            ["first", "second"]
        );
        assert!(poll(&mut reader).is_none());
        sup.launch(&team.id, LaunchOptions::default()).unwrap();
        assert!(poll(&mut reader).unwrap().team(&team.id).unwrap().launched);
        sup.stop_all();
        assert!(!poll(&mut reader).unwrap().team(&team.id).unwrap().launched);
        assert!(poll(&mut reader).is_none());
    }
}
