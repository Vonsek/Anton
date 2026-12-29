//! A program has a file open during a change. What it writes must end up where the owner finds it.
//! Only Windows can tell that somebody writes to a file.
#![cfg(windows)]
use super::orphans::cut_when;
use super::power::{Small, FOUR, NEW, OLD};
use super::safety::pc;
use super::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const LATE: &str = "sent\n";

/// Open for writing in the way that lets others rename and remove the file meanwhile.
fn writer(path: &Path) -> std::io::Result<File> {
    File::options().append(true).open(path)
}

#[test]
fn a_program_that_has_a_file_open_stops_the_change_and_is_named() {
    let e = pc();
    e.work();
    let stops = |dir: &Path, what: &str, job: &dyn Fn() -> Result<()>| {
        let at = dir.join("bild.bin");
        let was = fs::read(&at).unwrap();
        let before = (state(&e.repo), state(&e.dir));
        let mut program = writer(&at).unwrap();
        let why = format!("{:#}", job().expect_err(what));
        assert!(why.contains("bild.bin"), "{what}: {why}");
        assert!((state(&e.repo), state(&e.dir)) == before, "{what}: a refusal changed something");
        program.write_all(LATE.as_bytes()).unwrap();
        assert_eq!(fs::read(&at).unwrap(), [&was[..], LATE.as_bytes()].concat(), "{what}: the write is gone");
        drop(program);
        fs::write(&at, was).unwrap();
        job().unwrap();
    };
    stops(&e.dir, "discard", &|| e.discard().map(drop));
    let saved = e.load().undo.unwrap();
    stops(&e.dir, "undo", &|| e.undo(&saved));
    stops(&e.repo, "merge", &|| e.merge().map(drop));
}

/// A virus scanner has a new file open for a while, and on a busy computer that is not a short one.
#[test]
fn a_file_that_is_let_go_after_a_second_stops_nothing() {
    let small = Small::new(&[("ändrad.txt", Some(OLD), Some(NEW))]);
    let (ready, at) = (small.swap(), small.repo.join("ändrad.txt"));
    let lock = small.repo.join(".git/index.lock");
    let held = writer(&at).unwrap();
    let (begin, begun) = std::sync::mpsc::channel();
    let mut begin = Some(begin);
    // With Git's lock taken, the files are next.
    swap::STEP.set(Some(Box::new(move || if lock.exists() {
        if let Some(begin) = begin.take() { begin.send(()).unwrap(); }
    })));
    let scanner = std::thread::spawn(move || {
        begun.recv().unwrap();
        std::thread::sleep(Duration::from_secs(1));
        drop(held);
    });
    let result = ready.run(|_| Ok(()));
    swap::STEP.set(None);
    scanner.join().unwrap();
    result.unwrap();
    assert_eq!(text(&at), NEW);
}

/// Such as a log. It is moved aside when everything else has gone already.
#[test]
fn an_ignored_file_that_a_program_writes_to_stops_a_discard_and_is_named() {
    let e = pc();
    put(&e.dir, ".gitignore", "*.log\n");
    put(&e.dir, "server.log", "ett\n");
    put(&e.dir, "app/räkna.txt", "trådens\n");
    let before = state(&e.dir);
    let mut program = writer(&e.dir.join("server.log")).unwrap();
    let why = format!("{:#}", e.discard().unwrap_err());
    assert!(why.contains("server.log"), "{why}");
    assert!(state(&e.dir) == before, "a refusal changed something");
    program.write_all(LATE.as_bytes()).unwrap();
    drop(program);
    assert_eq!(text(&e.dir.join("server.log")), format!("ett\n{LATE}"));
    e.discard().unwrap();
}

/// A program writes at each step in turn. It has had the file open all along, or opens it right then.
fn write_at_every_step(open_before: bool) {
    let small = Small::new(&[("ändrad.txt", Some(OLD), Some(NEW))]);
    let at = small.repo.join("ändrad.txt");
    for n in 1.. {
        let ready = small.swap();
        let program = Rc::new(RefCell::new(open_before.then(|| writer(&at).unwrap())));
        let wrote = Rc::new(Cell::new(None));
        let (file, told, path, mut now) = (program.clone(), wrote.clone(), at.clone(), 0);
        swap::STEP.set(Some(Box::new(move || {
            now += 1;
            if now != n { return; }
            let mut file = file.borrow_mut();
            if file.is_none() { *file = writer(&path).ok(); }
            told.set(Some(file.as_mut().is_some_and(|f| f.write_all(LATE.as_bytes()).is_ok())));
        })));
        let result = ready.run(|_| Ok(()));
        swap::STEP.set(None);
        let Some(wrote) = wrote.get() else {
            assert!(n > 2, "only {n} steps");
            return;
        };
        let there = text(&at);
        assert!(there.starts_with(if result.is_ok() { NEW } else { OLD }), "step {n}: {there:?} after {result:?}");
        assert!(!wrote || there.ends_with(LATE), "step {n}: the write is gone, {there:?} after {result:?}");
        // It still has the file open when the change is over.
        let program = program.take();
        if let Some(mut file) = program {
            file.write_all(b"senare\n").unwrap();
            assert!(text(&at).ends_with("senare\n"), "step {n}: a write after the change is gone");
        }
    }
}

#[test]
fn a_late_write_is_never_lost() {
    write_at_every_step(true);
}

#[test]
fn what_is_written_to_a_file_opened_during_a_change_is_never_lost() {
    write_at_every_step(false);
}

/// Many programs save by putting a new file in place. The owner saves twice in a row, at any moment.
#[test]
fn two_saves_during_a_change_are_both_found() {
    std::thread::scope(|s| for path in ["ny.txt", "ändrad.txt"] { s.spawn(move || {
        let (small, mut aside) = (Small::new(FOUR), 0);
        let at = small.repo.join(path);
        for n in 1.. {
            let ready = small.swap();
            small.stop_at_the_end();
            // Whether Anton had moved the first one when the second came.
            let (steps, moved) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(false)));
            let (now, first, to, part) = (steps.clone(), moved.clone(), at.clone(), small.repo.join(".git/sparas"));
            swap::STEP.set(Some(Box::new(move || {
                now.set(now.get() + 1);
                if now.get() != n && now.get() != n + 1 { return; }
                if now.get() == n + 1 { first.set(!fs::read_to_string(&to).is_ok_and(|text| text == "första\n")); }
                fs::write(&part, if now.get() == n { "första\n" } else { "andra\n" }).unwrap();
                fs::rename(&part, &to).unwrap();
            })));
            let why = format!("{:#}", ready.run(|_| Ok(())).unwrap_err());
            swap::STEP.set(None);
            if steps.get() <= n { break; }
            assert_eq!(text(&at), "andra\n", "{path}, step {n}: {why}");
            if !moved.get() { continue; }
            aside += 1;
            let folder = PathBuf::from(why.rsplit(" finns i ").next().unwrap());
            assert!(folder.is_dir() && files(&folder).values().any(|bytes| bytes == "första\n".as_bytes()), "{path}, step {n}: {why}");
        }
        assert!(aside > 0, "{path}: never in the middle of a move");
    }); });
}

/// A program can close a file and still write to it through memory.
#[test]
fn a_writable_view_counts_as_open() {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Memory::{CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_WRITE, PAGE_READWRITE};
    let small = Small::new(&[("ändrad.txt", Some(OLD), Some(NEW))]);
    let (ready, at) = (small.swap(), small.repo.join("ändrad.txt"));
    let was = fs::read(&at).unwrap();
    let file = File::options().read(true).write(true).open(&at).unwrap();
    // SAFETY: the file is open for the whole call, and the view keeps what it needs when both handles are closed.
    let view = unsafe {
        let map = CreateFileMappingW(file.as_raw_handle(), std::ptr::null(), PAGE_READWRITE, 0, 0, std::ptr::null());
        let view = MapViewOfFile(map, FILE_MAP_WRITE, 0, 0, 0);
        CloseHandle(map);
        view
    };
    drop(file);
    assert!(!view.Value.is_null(), "{}", std::io::Error::last_os_error());
    let result = ready.run(|_| Ok(()));
    // SAFETY: the view is as long as the file, which is not empty, and is mapped until the second call.
    unsafe {
        view.Value.cast::<u8>().write_volatile(b'X');
        UnmapViewOfFile(view);
    }
    let why = format!("{:#}", result.expect_err("the change went over a file that a program writes to"));
    assert!(why.contains("ändrad.txt"), "{why}");
    assert_eq!(fs::read(&at).unwrap(), [&b"X"[..], &was[1..]].concat());
}

/// The merge was done and Anton stopped before it had tidied up. A program has the old version open.
#[test]
fn a_repair_keeps_a_copy_that_somebody_has_open() {
    let e = pc();
    let (at, meta) = (e.repo.join("app/räkna.txt"), e.repo.join(".git"));
    let was = fs::read(&at).unwrap();
    put(&e.dir, "app/räkna.txt", NEW);
    let branch = meta.join("refs/heads/main");
    let first = fs::read(&branch).unwrap();
    cut_when(move || fs::read(&branch).unwrap() != first, || e.merge().map(drop));
    let copy = files(&meta).into_iter().find(|(name, bytes)| name.starts_with("anton-") && name.contains("/old/") && *bytes == was).unwrap().0;
    let mut program = writer(&meta.join(&copy)).unwrap();
    recover(&e.store, &e.data, || false);
    program.write_all(LATE.as_bytes()).unwrap();
    drop(program);
    assert_eq!(fs::read(meta.join(&copy)).unwrap_or_default(), [&was[..], LATE.as_bytes()].concat(), "the write is gone");
    let said = note(&e.store, &e.id).expect("the owner is not told");
    assert!(said.contains("app/räkna.txt"), "{said}");
    assert_eq!(text(&at), NEW);
    // It is not tried again and again.
    assert!(!is_unfinished(&e.data.join("worktrees").join(&e.id)));
}

/// A program opens the thread's version, and then the merge has to go back.
#[test]
fn a_file_opened_before_we_go_back_is_left() {
    let small = Small::new(FOUR);
    let ready = small.swap();
    small.stop_at_the_end();
    let (at, ours, aside) = (small.repo.join("ändrad.txt"), ready.j.room.join("new/ändrad.txt"), ready.j.room.join("old"));
    let was = fs::read(&at).unwrap();
    let program = Rc::new(RefCell::new(None));
    let (file, path) = (program.clone(), at.clone());
    swap::STEP.set(Some(Box::new(move || {
        let mut file = file.borrow_mut();
        // Ours is in the project now, and has no second name any more.
        if file.is_none() && !exists(&ours) { *file = Some(writer(&path).unwrap()); }
    })));
    let result = ready.run(|_| Ok(()));
    swap::STEP.set(None);
    let why = format!("{:#}", result.unwrap_err());
    let mut program = program.take().expect("it was never in its new place");
    program.write_all(LATE.as_bytes()).unwrap();
    assert_eq!(text(&at), format!("{NEW}{LATE}"), "the write is gone: {why}");
    assert!(why.contains("ändrad.txt"), "{why}");
    assert!(files(&aside).values().any(|bytes| *bytes == was), "the version from before is gone: {why}");
    for (other, old, _) in FOUR.iter().filter(|f| f.0 != "ändrad.txt") {
        assert_eq!(small.repo.join(other).exists().then(|| text(&small.repo.join(other))).as_deref(), *old, "{other}");
    }
}
