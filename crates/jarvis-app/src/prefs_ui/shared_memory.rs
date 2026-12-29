//! Shared owner actions run against the exact row the owner saw. Reads and
//! the existing shared search stay separate from the direct conversation.
use crate::{app::JarvisApp, language::Words, theme::*};
use jarvis_core::{
    memory::{self, owner, Memory},
    store::Store,
};
use std::collections::HashMap;
use std::sync::{mpsc, Arc, Mutex};

#[derive(PartialEq, Eq)]
pub(super) struct List {
    pub(super) items: Vec<Memory>,
    pub(super) team_names: HashMap<String, String>,
    pub(super) excerpt: Option<String>,
}

struct CachedList {
    version: i64,
    query: String,
    expanded: String,
    // None is a failed read, distinct from a successful empty result.
    rows: Option<Arc<List>>,
}

enum Change {
    Pin(bool),
    Forget,
    Correct(String),
}

struct Draft {
    original: Memory,
    text: String,
}

struct Pending {
    id: String,
    result: mpsc::Receiver<anyhow::Result<bool>>,
    success: &'static str,
}

#[derive(Default)]
struct CardLayout {
    width: f32,
    // Prefix offsets, including one trailing boundary for the full scroll extent.
    offsets: Vec<f32>,
    reset_scroll: bool,
}

#[derive(Default)]
pub(super) struct State {
    layout: CardLayout,
    reader: Option<Store>,
    cached: Option<CachedList>,
    draft: Option<Draft>,
    pending: Option<Pending>,
    revision: u64,
}

pub(super) fn state(ui: &mut egui::Ui, scope: egui::Id) -> Arc<Mutex<State>> {
    ui.data_mut(|d| {
        d.get_temp_mut_or_default::<Arc<Mutex<State>>>(scope)
            .clone()
    })
}

impl State {
    pub(super) fn list(
        &mut self,
        app: &JarvisApp,
        ui: &mut egui::Ui,
        query: &str,
        expanded: &str,
    ) -> Option<Arc<List>> {
        if let Some(rows) = self.cached_rows(&app.store, query.trim(), expanded) {
            return Some(rows);
        }

        // Do not display stale facts or cache a database error as an empty list.
        let words = Words::new(&app.prefs.ui_language);
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(
                pal().red,
                format!("{} · {}", words.text("Shared memory"), words.text("Error")),
            );
            if ui.add(secondary(words.text("Try again"))).clicked() {
                self.reader = None;
                self.cached = None;
                ui.ctx().request_repaint();
            }
        });
        None
    }

    fn submit(&mut self, app: &JarvisApp, ui: &egui::Ui, shown: Memory, change: Change) {
        if self.pending.is_some() {
            return;
        }
        let success = match change {
            Change::Pin(true) => "Minnet är fäst",
            Change::Pin(false) => "Minnet är lösgjort",
            Change::Forget => "Minnet är glömt",
            Change::Correct(_) => "Minnet är rättat",
        };
        let (sender, result) = mpsc::channel();
        self.pending = Some(Pending {
            id: shown.id.clone(),
            result,
            success,
        });
        let path = app.store.path().to_owned();
        let ctx = ui.ctx().clone();
        // Keep the worker away from the editor lock while SQLite waits for a writer.
        app.sup.spawn_worker(move || {
            let result = Store::open_delivery(&path, Arc::default()).and_then(|db| match change {
                Change::Pin(on) => owner::pin(&db, &shown, on),
                Change::Forget => owner::forget(&db, &shown),
                Change::Correct(text) => owner::correct(&db, &shown, &text),
            });
            if sender.send(result).is_ok() {
                ctx.request_repaint();
            }
        });
    }

    pub(super) fn poll(&mut self, app: &mut JarvisApp) {
        let Some(pending) = &self.pending else { return };
        let failed = Words::new(&app.prefs.ui_language)
            .text("Could not save this change. Check the latest note and try again.");
        let result = match pending.result.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!("{failed}")),
            Ok(result) => result,
        };
        if let Some(changed) = app.act(result) {
            if changed {
                app.toast(pending.success);
                if self.editing(&pending.id) {
                    self.draft = None;
                }
            } else {
                app.toast_err(failed);
            }
        }
        self.cached = None;
        self.pending = None;
    }

    pub(super) fn editing(&self, id: &str) -> bool {
        self.draft
            .as_ref()
            .is_some_and(|draft| draft.original.id == id)
    }

    pub(super) fn buttons(&mut self, app: &JarvisApp, ui: &mut egui::Ui, note: &Memory) {
        let ready = self.pending.is_none();
        if ui
            .add_enabled(ready && self.draft.is_none(), quiet("Rätta"))
            .clicked()
        {
            self.revision += 1;
            self.draft = Some(Draft {
                original: note.clone(),
                text: note.text.clone(),
            });
        }
        // Never retire the note under an open editor. Other rows remain usable.
        let enabled = ready && !self.editing(&note.id);
        let pin = if note.pinned { "Lös upp" } else { "Fäst" };
        if ui.add_enabled(enabled, quiet(pin)).clicked() {
            self.submit(app, ui, note.clone(), Change::Pin(!note.pinned));
        }
        if ui.add_enabled(enabled, quiet("Glöm")).clicked() {
            self.submit(app, ui, note.clone(), Change::Forget);
        }
        // Its place is always there, so the buttons never move when a change is saved.
        let (place, _) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.id == note.id)
        {
            egui::Spinner::new().size(16.0).paint_at(ui, place);
        }
    }

    pub(super) fn keep_unlisted_draft(
        &mut self,
        app: &JarvisApp,
        ui: &mut egui::Ui,
        rows: &[Memory],
    ) {
        let Some(draft) = &self.draft else { return };
        if !rows.iter().any(|row| row.id == draft.original.id) {
            // Search and concurrent removal can both hide the source card.
            // Keep the draft available for copying or cancellation.
            ui.label(small(&draft.original.text));
            self.editor(app, ui);
        }
    }

    pub(super) fn editor(&mut self, app: &JarvisApp, ui: &mut egui::Ui) {
        let Some(draft) = &mut self.draft else { return };
        let ready = self.pending.is_none();
        let field = egui::TextEdit::singleline(&mut draft.text)
            .id(ui
                .scope_id()
                .with((app.store.path(), &draft.original.id, self.revision)))
            .desired_width(ui.available_width())
            .hint_text(crate::language::tr("Skriv den rättade texten"));
        let response = ui.add_enabled(ready, field);
        if ready {
            crate::text_menu::attach(response, &mut draft.text);
        }
        let (save, cancel) = ui
            .horizontal(|ui| {
                let save = ui.add_enabled(ready, primary("Spara")).clicked();
                let cancel = ui.add_enabled(ready, secondary("Avbryt")).clicked();
                (save, cancel)
            })
            .inner;
        if save {
            let shown = draft.original.clone();
            let text = draft.text.clone();
            self.submit(app, ui, shown, Change::Correct(text));
        } else if cancel {
            self.draft = None;
        }
    }

    pub(super) fn scroll(&mut self, scope: egui::Id) -> egui::ScrollArea {
        let area = egui::ScrollArea::vertical()
            .id_salt(scope)
            .auto_shrink([false, false]);
        if std::mem::take(&mut self.layout.reset_scroll) {
            area.vertical_scroll_offset(0.)
        } else {
            area
        }
    }

    pub(super) fn visible_cards(
        &mut self,
        ui: &mut egui::Ui,
        viewport: egui::Rect,
        items: &[Memory],
        mut draw: impl FnMut(&mut egui::Ui, &Memory, &mut Self),
    ) {
        // A single-line note at normal scale. Replace estimates with measured
        // heights as wrapping, source details and editors become visible.
        const ESTIMATE: f32 = 92.;
        let width = ui.available_width();
        if self.layout.offsets.len() != items.len() + 1 || (self.layout.width - width).abs() > 0.5 {
            self.layout.width = width;
            let offsets = &mut self.layout.offsets;
            offsets.clear();
            offsets.push(0.);
            for i in 0..items.len() {
                offsets.push(offsets[i] + ESTIMATE);
            }
        }

        // Keep one spare row at either end and preserve widget identity as
        // the first visible card changes or a pin reorders the list.
        let first = self
            .layout
            .offsets
            .partition_point(|&y| y < viewport.top())
            .saturating_sub(2);
        let origin = ui.cursor().top();
        ui.add_space(self.layout.offsets[first]);
        ui.skip_ahead_auto_ids(first);
        let mut last = first;
        let mut old_end = self.layout.offsets[first];
        for (index, note) in items.iter().enumerate().skip(first) {
            if ui.cursor().top() - origin > viewport.bottom() + ESTIMATE {
                break;
            }
            ui.push_id(&note.id, |ui| draw(ui, note, self));
            last = index + 1;
            old_end = self.layout.offsets[last];
            self.layout.offsets[last] = ui.cursor().top() - origin;
        }
        let offset = self.layout.offsets[last] - old_end;
        if offset.abs() > 0.01 {
            for y in &mut self.layout.offsets[last + 1..] {
                *y += offset;
            }
        }
        let height = self.layout.offsets[items.len()] - ui.spacing().item_spacing.y;
        ui.expand_to_include_y(origin + height.max(0.));
    }

    fn cached_rows(&mut self, profile: &Store, query: &str, expanded: &str) -> Option<Arc<List>> {
        // Keep a read-only observer per profile. Its data_version includes
        // changes by both the UI and workers. A locked profile must never
        // inherit the main connection's ten-second busy timeout.
        if self.reader.is_none() && self.cached.is_none() {
            self.reader = Store::open_reader(profile.path(), std::time::Duration::ZERO).ok();
        }
        let version = self.reader.as_ref().map_or(0, |db| {
            #[cfg(test)]
            count_read(|r| r.probes += 1);
            db.data_version()
        });
        if self.cached.as_ref().is_none_or(|old| {
            old.version != version || old.query != query || old.expanded != expanded
        }) {
            // Zero means the version was unavailable. Never reuse the previous
            // rows when SQLite cannot confirm that they still exist.
            let rows = self
                .reader
                .as_ref()
                .filter(|_| version != 0)
                .and_then(|db| db.read_snapshot(|db| List::load(db, query, expanded)).ok())
                .map(Arc::new);
            if self.cached.as_ref().is_some_and(|old| old.query != query) {
                self.layout.reset_scroll = true;
            }
            if self.cached.as_ref().and_then(|old| old.rows.as_ref()) != rows.as_ref() {
                self.layout.offsets.clear();
            }
            self.cached = Some(CachedList {
                version,
                query: query.to_owned(),
                expanded: expanded.to_owned(),
                rows,
            });
        }
        self.cached.as_ref()?.rows.clone()
    }
}

impl List {
    fn load(db: &Store, query: &str, expanded: &str) -> anyhow::Result<Self> {
        #[cfg(test)]
        count_read(|r| r.lists += 1);
        let items = memory::search(db, query)?;
        let team_names = if items.iter().any(|note| note.source_team_id.is_some()) {
            #[cfg(test)]
            count_read(|r| r.teams += 1);
            db.teams()?.into_iter().map(|t| (t.id, t.name)).collect()
        } else {
            HashMap::new()
        };
        // Only one Why panel can be open. Never read every source message
        // just to draw the collapsed list.
        let source = items
            .iter()
            .find(|note| note.id == expanded)
            .and_then(|note| note.source_message_id.as_deref());
        let excerpt = if let Some(id) = source {
            #[cfg(test)]
            count_read(|r| r.excerpts += 1);
            db.message(id)?.as_ref().map(super::memory_message_excerpt)
        } else {
            None
        };
        Ok(Self {
            items,
            team_names,
            excerpt,
        })
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static CARD_DRAWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
#[derive(Clone, Copy, Default, Debug)]
struct Reads {
    lists: usize,
    teams: usize,
    excerpts: usize,
    probes: usize,
}

#[cfg(test)]
thread_local! {
    static READS: std::cell::Cell<Reads> = std::cell::Cell::new(Reads::default());
}

#[cfg(test)]
fn count_read(record: impl FnOnce(&mut Reads)) {
    READS.with(|cell| {
        let mut reads = cell.get();
        record(&mut reads);
        cell.set(reads);
    });
}

#[cfg(test)]
mod tests {
    use crate::app::{JarvisApp, ToastKind};
    use egui::accesskit::Role;
    use egui_kittest::{kittest::Queryable, Harness};
    use jarvis_core::{memory, supervisor::Supervisor};
    use rusqlite::Connection;
    use std::{
        path::Path,
        sync::{mpsc, Arc},
        thread,
        time::{Duration, Instant},
    };

    type Page = Harness<'static, JarvisApp>;

    fn open(dir: &Path, notes: &[&str]) -> Page {
        let sup = Supervisor::new(
            dir.join("jarvis.db"),
            dir.to_owned(),
            "fixture".into(),
            Arc::new(|_| None),
        );
        let mut app = JarvisApp::headless(&egui::Context::default(), dir.to_owned(), sup).unwrap();
        app.prefs.ui_language = "en".into();
        for note in notes {
            assert!(memory::remember(&app.store, note, "lead").unwrap());
        }
        let mut page = Harness::builder()
            .with_size(egui::vec2(830., 850.))
            .with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app| super::super::memory(app, ui), app);
        page.run_steps(3);
        page
    }

    fn click(page: &mut Page, label: &str) {
        page.get_by_label(label).click();
        page.run_steps(3);
    }

    fn feedback(page: &mut Page, expected: ToastKind) {
        let deadline = Instant::now() + Duration::from_secs(8);
        while page.state().toasts.is_empty() {
            assert!(Instant::now() < deadline, "Missing shared memory feedback");
            page.step();
            thread::yield_now();
        }
        let feedback = std::mem::take(&mut page.state_mut().toasts);
        assert_eq!(feedback.len(), 1);
        assert!(
            feedback[0].kind == expected,
            "Unexpected shared memory feedback: {}",
            feedback[0].text
        );
        if expected == ToastKind::Error {
            assert_eq!(
                feedback[0].text,
                "Could not save this change. Check the latest note and try again."
            );
        }
        page.run_steps(3);
    }

    fn edit_first(page: &mut Page, original: &str) -> String {
        page.get_all_by_label("Rätta").next().unwrap().click();
        page.run_steps(3);
        page.get_all_by_role(Role::TextInput)
            .find(|node| node.value().as_deref() == Some(original))
            .unwrap()
            .focus();
        page.run_steps(2);
        page.input_mut().events.push(egui::Event::Text("!".into()));
        page.run_steps(3);
        page.get_all_by_role(Role::TextInput)
            .filter_map(|node| node.value())
            .find(|value| value.contains(original) && value.contains('!'))
            .unwrap()
    }

    fn click_with_writer(page: &mut Page, label: &str) {
        let db = Connection::open(page.state().store.path()).unwrap();
        db.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (release, held) = mpsc::channel();
        let writer = thread::spawn(move || {
            // Release early only after the UI has handled the click. The timeout
            // lets a blocking implementation return so the test can explain why.
            let responsive = held.recv_timeout(Duration::from_secs(2)).is_ok();
            db.execute_batch("COMMIT").unwrap();
            responsive
        });
        let start = Instant::now();
        click(page, label);
        let elapsed = start.elapsed();
        let sent = release.send(()).is_ok();
        let responsive = writer.join().unwrap();
        eprintln!("Shared memory, {label} and three UI steps with a writer: {elapsed:?}");
        assert!(
            sent && responsive,
            "{label} blocked on the profile writer for {elapsed:?}"
        );
        assert!(
            page.state().toasts.is_empty(),
            "Reported success before the transaction could commit"
        );
        feedback(page, ToastKind::Ok);
    }

    fn take_reads() -> super::Reads {
        super::READS.with(|reads| reads.take())
    }

    fn thousand_notes(dir: &Path) -> (Page, Connection) {
        let page = open(dir, &[]);
        let db = Connection::open(page.state().store.path()).unwrap();
        db.execute_batch(
            "BEGIN;
             INSERT INTO teams(id,name,description,project_path,permission_mode,isolate_plugins,created_at)
             VALUES('fixture-team','Fixture team','','.','ask',0,1);
             WITH RECURSIVE sequence(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM sequence WHERE n<1000)
             INSERT INTO messages(id,team_id,sender,recipient,text,created_at)
             SELECT 'source-'||n,'fixture-team','lead','user','Evidence '||n,n FROM sequence;
             INSERT INTO memories(id,text,source_who,source_kind,source_team_id,source_message_id,created_at,updated_at)
             SELECT 'fact-'||created_at,'Fixture rule '||created_at,sender,'agent',team_id,id,created_at,created_at
             FROM messages WHERE team_id='fixture-team';
             COMMIT;"
        ).unwrap();
        assert_eq!(memory::all(&page.state().store).unwrap().len(), 1_000);
        (page, db)
    }

    #[test]
    fn shared_list_idle_avoids_rereading_a_thousand_notes_and_sources() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut page, db) = thousand_notes(tmp.path());
        take_reads();
        page.run_steps(2);
        let warmup = take_reads();
        assert!(page.query_by_label("Fixture rule 1000").is_some());
        let start = Instant::now();
        page.run_steps(4);
        let elapsed = start.elapsed();
        let idle = take_reads();
        eprintln!("1,000 shared notes with sources, two warmup frames {warmup:?}, four idle frames {idle:?} in {elapsed:?}");
        assert!(
            warmup.lists > 0 && warmup.teams > 0,
            "The fixture must exercise the actual page reads"
        );
        assert_eq!((idle.lists, idle.teams, idle.excerpts), (0, 0, 0));
        assert!(idle.probes <= 8);
        assert_eq!(warmup.excerpts, 0, "Closed cards must not load messages");

        page.get_all_by_label("Varför?").next().unwrap().click();
        page.run_steps(3);
        assert_eq!(take_reads().excerpts, 1);
        assert!(page
            .query_by_label("Meddelande: lead: Evidence 1000")
            .is_some());
        db.execute_batch("DELETE FROM messages WHERE id='source-1000'")
            .unwrap();
        page.run_steps(2);
        assert!(page
            .query_by_label("Meddelande: lead: Evidence 1000")
            .is_none());
        assert!(page.query_by_label("Fixture rule 1000").is_some());
    }

    #[test]
    fn shared_list_tracks_search_local_changes_external_edits_and_deletions() {
        let tmp = tempfile::tempdir().unwrap();
        let mut page = open(tmp.path(), &["Original rule"]);
        let external =
            jarvis_core::store::Store::open_delivery(page.state().store.path(), Arc::default())
                .unwrap();
        let id = memory::all(&external).unwrap().remove(0).id;
        assert!(memory::correct(&external, &id, "Current rule", "user").unwrap());
        page.run_steps(3);
        assert!(page.query_by_label("Current rule").is_some());
        assert!(page.query_by_label("Original rule").is_none());
        page.get_by_role(Role::TextInput).focus();
        page.run_steps(2);
        page.input_mut()
            .events
            .push(egui::Event::Text("specific".into()));
        page.run_steps(3);
        assert!(page.query_by_label("Current rule").is_none());
        assert!(memory::remember(&page.state().store, "Specific input", "user").unwrap());
        page.run_steps(3);
        assert!(page.query_by_label("Specific input").is_some());
        let id = memory::search(&external, "specific").unwrap().remove(0).id;
        assert!(memory::forget_id(&external, &id).unwrap());
        page.run_steps(3);
        assert!(page.query_by_label("Specific input").is_none());
        assert!(page
            .query_by_label_contains("Inga minnen matchar")
            .is_some());
    }

    #[test]
    fn shared_list_shows_retry_instead_of_stale_or_empty_rows_after_read_error() {
        let tmp = tempfile::tempdir().unwrap();
        let mut page = open(tmp.path(), &["Known fact"]);
        let db = Connection::open(page.state().store.path()).unwrap();
        assert!(page.query_by_label("Known fact").is_some());
        db.execute_batch("ALTER TABLE memories RENAME TO fixture_unavailable")
            .unwrap();
        page.run_steps(3);
        assert!(page.query_by_label("Known fact").is_none());
        assert!(page.query_by_label("Try again").is_some());
        assert!(page.query_by_label_contains("Inget sparat minne").is_none());
        take_reads();
        page.run_steps(3);
        assert_eq!(
            take_reads().lists,
            0,
            "A failed read must not retry on every frame"
        );
        db.execute_batch("ALTER TABLE fixture_unavailable RENAME TO memories")
            .unwrap();
        click(&mut page, "Try again");
        assert!(page.query_by_label("Known fact").is_some());
        assert!(page.query_by_label("Try again").is_none());
    }

    #[test]
    fn shared_list_survives_exclusive_lock_and_hides_forgotten_rows_across_profiles() {
        use jarvis_core::store::Store;
        let tmp = tempfile::tempdir().unwrap();
        let mut page = open(tmp.path(), &["First profile"]);
        let first = page.state().store.path().to_owned();
        assert!(page.query_by_label("First profile").is_some());

        // Switch the same window to a different profile, using a rollback
        // journal so an exclusive writer really can block ordinary readers.
        let second = tmp.path().join("second.db");
        let seed = Store::open(&second).unwrap();
        assert!(memory::remember(&seed, "Second profile", "user").unwrap());
        memory::private::add(&seed, "Personal note").unwrap();
        drop(seed);
        let db = Connection::open(&second).unwrap();
        let journal: String = db
            .query_row("PRAGMA journal_mode=DELETE", [], |row| row.get(0))
            .unwrap();
        assert_eq!(journal, "delete");
        page.state_mut().store = Store::open_reader(&second, Duration::from_secs(10)).unwrap();
        page.run_steps(3);
        assert!(page.query_by_label("First profile").is_none());
        assert!(page.query_by_label("Second profile").is_some());

        assert!(page.query_by_label("Personal note").is_none());
        db.execute_batch("BEGIN EXCLUSIVE").unwrap();
        assert_eq!(
            db.execute(
                "UPDATE memories SET active=0 WHERE text='Second profile'",
                []
            )
            .unwrap(),
            1
        );
        let (release, held) = mpsc::channel();
        let writer = thread::spawn(move || {
            // The UI must report unavailable without waiting for the writer.
            let responsive = held.recv_timeout(Duration::from_secs(2)).is_ok();
            db.execute_batch("COMMIT").unwrap();
            responsive
        });
        let start = Instant::now();
        page.run_steps(2);
        let elapsed = start.elapsed();
        let responsive = release.send(()).is_ok();
        let before_commit = writer.join().unwrap();
        eprintln!("Two shared memory frames while exclusively locked: {elapsed:?}");
        assert!(
            responsive && before_commit,
            "UI waited for the exclusive writer"
        );
        assert!(page.query_by_label("Try again").is_some());
        assert!(page.query_by_label("Second profile").is_none());

        // Unlocking recovers automatically. The old row must never flash back,
        // even after visiting a private view and switching profiles again.
        page.run_steps(3);
        assert!(page.query_by_label("Try again").is_none());
        assert!(page.query_by_label_contains("Inget sparat minne").is_some());
        assert!(page.query_by_label("Second profile").is_none());
        click(&mut page, "Private notes");
        let deadline = Instant::now() + Duration::from_secs(8);
        while page.query_by_label("Personal note").is_none() {
            assert!(Instant::now() < deadline, "Missing private note");
            page.step();
            thread::yield_now();
        }
        assert!(page.query_by_label("First profile").is_none());
        assert!(page.query_by_label("Second profile").is_none());
        click(&mut page, "Shared memory");
        assert!(page.query_by_label("Personal note").is_none());
        assert!(page.query_by_label("Second profile").is_none());
        page.state_mut().store = Store::open_reader(&first, Duration::from_secs(10)).unwrap();
        page.run_steps(3);
        assert!(page.query_by_label("First profile").is_some());
        assert!(page.query_by_label("Second profile").is_none());
    }

    #[test]
    fn shared_viewport_limits_idle_layout_to_visible_cards() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut page, _db) = thousand_notes(tmp.path());
        page.run_steps(3);
        let stride = page.get_by_label("Fixture rule 999").rect().top()
            - page.get_by_label("Fixture rule 1000").rect().top();
        let mut times = Vec::new();
        let mut drawn = 0;
        for _ in 0..5 {
            super::CARD_DRAWS.set(0);
            let start = Instant::now();
            page.step();
            times.push(start.elapsed().as_micros());
            drawn = drawn.max(super::CARD_DRAWS.get());
        }
        times.sort_unstable();
        eprintln!("Desktop shared memory, 1,000 rows, {stride} pt stride, up to {drawn} cards, median {} us", times[2]);
        assert!(
            drawn > 0 && drawn < 32,
            "Unbounded shared memory layout: {drawn} cards"
        );
        assert_eq!(memory::all(&page.state().store).unwrap().len(), 1_000);
    }

    #[test]
    fn shared_viewport_tracks_source_height_scroll_filter_resize_and_pin() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut page, db) = thousand_notes(tmp.path());
        let long = format!("Fixture rule 999 {}", "wrapping ".repeat(30));
        db.execute("UPDATE memories SET text=?1 WHERE id='fact-999'", [&long])
            .unwrap();
        page.run_steps(3);
        let top = page.get_by_label(&long).rect().top();
        page.get_all_by_label("Varför?").next().unwrap().click();
        page.run_steps(3);
        assert!(page
            .query_by_label("Meddelande: lead: Evidence 1000")
            .is_some());
        assert!(page.get_by_label(&long).rect().top() > top + 20.);
        let height = page.get_by_label(&long).rect().height();
        page.set_size(egui::vec2(540., 980.));
        page.run_steps(4);
        assert!(page.get_by_label(&long).rect().height() > height);
        let start = page.get_by_label("Fixture rule 1000").rect().center();
        page.hover_at(start);
        page.step();
        page.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0., -300_000.),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: egui::Modifiers::NONE,
        });
        page.run_steps(36);
        let pin = page.get_all_by_label("Fäst").last().unwrap();
        assert!(
            page.ctx.content_rect().contains(pin.rect().center()),
            "Last pin outside the viewport: {:?}",
            pin.rect()
        );
        pin.click();
        page.run_steps(3);
        feedback(&mut page, ToastKind::Ok);
        let pinned = memory::all(&page.state().store).unwrap().remove(0);
        assert_eq!(pinned.id, "fact-1");
        assert!(pinned.pinned);

        // A new search must start at its matching first card, even when
        // the previous scroll offset was at the very end of a long list.
        page.get_by_role(Role::TextInput).focus();
        page.run_steps(2);
        page.input_mut()
            .events
            .push(egui::Event::Text("rule 9".into()));
        page.run_steps(4);
        let first = memory::search(&page.state().store, "rule 9")
            .unwrap()
            .remove(0);
        let first_card = page.get_by_label(&first.text);
        assert!(
            page.ctx.content_rect().contains(first_card.rect().center()),
            "Filtered list stayed scrolled down"
        );
        let draft = edit_first(&mut page, &first.text);
        assert!(draft.contains(&first.text));
        click(&mut page, "Avbryt");
        assert!(page.query_by_label("Spara").is_none());
    }

    #[test]
    fn shared_owner_writes_do_not_wait_for_profile_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let mut page = open(tmp.path(), &["Original rule"]);
        click_with_writer(&mut page, "Fäst");
        assert!(memory::all(&page.state().store).unwrap()[0].pinned);
        click_with_writer(&mut page, "Lös upp");
        assert!(!memory::all(&page.state().store).unwrap()[0].pinned);
        let draft = edit_first(&mut page, "Original rule");
        click_with_writer(&mut page, "Spara");
        assert_eq!(memory::all(&page.state().store).unwrap()[0].text, draft);
        click_with_writer(&mut page, "Glöm");
        assert!(memory::all(&page.state().store).unwrap().is_empty());
    }

    #[test]
    fn shared_stale_correction_keeps_newer_text_and_owner_draft() {
        let tmp = tempfile::tempdir().unwrap();
        let mut page = open(tmp.path(), &["Earlier guidance"]);
        let original = memory::all(&page.state().store).unwrap().remove(0);
        let draft = edit_first(&mut page, &original.text);
        assert!(memory::correct(
            &page.state().store,
            &original.id,
            "Current guidance",
            "user"
        )
        .unwrap());
        page.run_steps(3);
        click(&mut page, "Spara");
        feedback(&mut page, ToastKind::Error);
        assert_eq!(
            memory::all(&page.state().store).unwrap()[0].text,
            "Current guidance"
        );
        assert!(page
            .get_all_by_role(Role::TextInput)
            .any(|node| node.value().as_deref() == Some(draft.as_str())));
        assert!(memory::forget_id(&page.state().store, &original.id).unwrap());
        page.run_steps(3);
        assert!(page
            .get_all_by_role(Role::TextInput)
            .any(|node| node.value().as_deref() == Some(draft.as_str())));
        click(&mut page, "Avbryt");
        assert!(page.query_by_label("Spara").is_none());
        assert!(memory::all(&page.state().store).unwrap().is_empty());
    }

    #[test]
    fn shared_ignored_pin_and_forget_are_not_reported_as_success() {
        let tmp = tempfile::tempdir().unwrap();
        let mut page = open(tmp.path(), &["This row stays"]);
        let db = Connection::open(page.state().store.path()).unwrap();
        db.execute_batch("CREATE TRIGGER ignore_change BEFORE UPDATE ON memories BEGIN SELECT RAISE(IGNORE); END;").unwrap();
        for label in ["Fäst", "Glöm"] {
            click(&mut page, label);
            feedback(&mut page, ToastKind::Error);
            assert!(!memory::all(&page.state().store).unwrap()[0].pinned);
        }
    }

    #[test]
    fn shared_forget_preserves_another_open_draft() {
        let tmp = tempfile::tempdir().unwrap();
        let mut page = open(tmp.path(), &["Remove this fact", "Keep this rule"]);
        let draft = edit_first(&mut page, "Keep this rule");
        page.get_all_by_label("Glöm").nth(1).unwrap().click();
        page.run_steps(3);
        feedback(&mut page, ToastKind::Ok);
        let rows = memory::all(&page.state().store).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].text, "Keep this rule");
        assert!(page
            .get_all_by_role(Role::TextInput)
            .any(|node| node.value().as_deref() == Some(draft.as_str())));
    }
}
