//! The power goes during a change. A small change is run once, and everything that Anton and Git do to
//! files is written down. For each cut the folders are put back to before the change, and what had
//! reached the disk by then is done again. Then the real repair runs, and the end must be all or nothing.
//!
//! The rules are those of NTFS. Names reach the disk in the order they were changed. When one file is
//! flushed, all names from before that are on the same disk too, but only the bytes of that file. A file
//! whose bytes never came is as long as it should be, with nothing but zeros in it.
use super::*;
use std::collections::HashSet;

const KINDS: [What; 3] = [What::Merge, What::Discard, What::Undo];

/// Runs `job` and returns what it did to files.
fn record<T>(job: impl FnOnce() -> T) -> (T, Vec<Did>) {
    TAPE.set(Some(Vec::new()));
    let result = job();
    (result, TAPE.take().unwrap())
}

impl Did {
    fn path(&self) -> &Path {
        match self {
            Did::Folder(p) | Did::NoFolder(p) | Did::Wrote(p, _) | Did::Moved(_, p) | Did::Removed(p) | Did::Flushed(_, p) => p,
        }
    }
}

/// How much more than what was flushed had reached the disk.
#[derive(Clone, Copy, Debug)]
enum Late {
    Nothing,
    /// All names, and no bytes.
    Names,
    /// Everything on one of the two disks, and nothing on the other.
    OneDisk(usize),
    Mixed(u64),
}

/// The same numbers every time for the same seed, which must not be 0.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// Whether the file that was written at `i` was flushed later, under the name it had by then, or is gone.
fn bytes_are_safe(tape: &[Did], i: usize, off: Option<&str>) -> bool {
    let mut at = tape[i].path().to_owned();
    for did in &tape[i + 1..] {
        match did {
            Did::Flushed(name, file) if *file == at && Some(*name) != off => return true,
            Did::Removed(gone) if *gone == at => return true,
            Did::Moved(from, to) => {
                if at == *from {
                    at = to.clone();
                } else if let Ok(rest) = at.strip_prefix(from) {
                    at = to.join(rest);
                } else if *to == at {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// What had reached the disks when the power went at the end of `tape`: which entries, and whether the
/// bytes of a file are missing. The flush called `off` is not made.
fn reached(tape: &[Did], disk: &dyn Fn(&Path) -> usize, late: Late, off: Option<&str>) -> Vec<(usize, bool)> {
    let mut safe = [0, 0];
    for (i, did) in tape.iter().enumerate() {
        if matches!(did, Did::Flushed(name, _) if Some(*name) != off) { safe[disk(did.path())] = i; }
    }
    let mut dice = Dice(if let Late::Mixed(seed) = late { seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) } else { 1 });
    let until = [0, 1].map(|d| match late {
        Late::Nothing => safe[d],
        Late::Names => tape.len(),
        Late::OneDisk(one) => if d == one { tape.len() } else { safe[d] },
        Late::Mixed(_) => safe[d] + dice.below(tape.len() - safe[d] + 1),
    });
    tape.iter().enumerate().filter(|(i, did)| *i < until[disk(did.path())] && !matches!(did, Did::Flushed(..))).map(|(i, did)| {
        let missing = matches!(did, Did::Wrote(..)) && !bytes_are_safe(tape, i, off) && match late {
            Late::OneDisk(one) => disk(did.path()) != one,
            Late::Mixed(_) => dice.below(2) == 0,
            _ => true,
        };
        (i, missing)
    }).collect()
}

fn play(tape: &[Did], entries: &[(usize, bool)]) {
    let above = |path: &Path| fs::create_dir_all(path.parent().unwrap());
    for &(i, missing) in entries {
        let done = match &tape[i] {
            Did::Folder(path) => fs::create_dir_all(path),
            Did::NoFolder(path) => fs::remove_dir(path),
            Did::Removed(path) => fs::remove_file(path),
            Did::Moved(from, to) => above(to).and_then(|()| fs::rename(from, to)),
            Did::Wrote(path, bytes) => above(path).and_then(|()| fs::write(path, if missing { vec![0; bytes.len()] } else { bytes.clone() })),
            Did::Flushed(..) => Ok(()),
        };
        if let Err(why) = done { panic!("entry {i}, {}: {why}", tape[i].path().display()); }
    }
}

impl Small {
    fn run(&self, what: What) -> Result<()> {
        self.ready(what).run(|swap| {
            if what != What::Discard { return Ok(()); }
            let i = swap.j.moves.len();
            let file = swap.j.room.join("old").join(i.to_string());
            swap.j.moves.push(Move { path: "node_modules".to_owned(), oid: String::new(), put: None, keep: Some(Held { file, sha: String::new() }) });
            swap.save()?;
            swap.take(i)
        }).map(drop)
    }
}

/// A change that has been run once, with how it was before and after.
struct Power {
    small: Small,
    what: What,
    tape: Vec<Did>,
    heads: [String; 2],
    sides: [BTreeMap<String, Vec<u8>>; 2],
}

impl Power {
    fn new(what: What, texts: &[Texts]) -> Power {
        let small = Small::new(texts);
        small.back_to("start");
        if what != What::Merge {
            git(&small.repo, &["reset", "-q", "--hard", &small.new]);
            put(&small.repo, "node_modules/a.js", "1\n");
        }
        if what == What::Undo { small.run(What::Discard).unwrap(); }
        small.keep_as("before");
        let look = || (git(&small.repo, &["rev-parse", "HEAD"]), files(&small.repo));
        let first = look();
        let (result, tape) = record(|| small.run(what));
        result.unwrap();
        let last = look();
        assert!(first.0 != last.0 && first.1 != last.1, "the change did nothing");
        Power { small, what, tape, heads: [first.0, last.0], sides: [first.1, last.1] }
    }

    /// A merge has its journal on Anton's disk and all the rest in the project. A discard and an undo
    /// have only Git's folder there.
    fn disk(&self, two: bool) -> impl Fn(&Path) -> usize {
        let other = if self.what == What::Merge { self.small.group.clone() } else { self.small.repo.join(".git") };
        move |path| usize::from(two && path.starts_with(&other))
    }

    /// Repairs, and says what is wrong when it is neither done nor undone.
    fn repaired(&self) -> std::result::Result<(), String> {
        let (repo, group) = (&self.small.repo, &self.small.group);
        let said = settle(group, &swap::answered).map_err(|why| format!("the repair stopped: {why:#}"))?;
        if !said.is_empty() { return Err(format!("the owner has to help: {said:?}")); }
        let head = fs::read_to_string(repo.join(".git/refs/heads/main")).map_err(|why| format!("the branch: {why}"))?;
        let side = self.heads.iter().position(|h| h == head.trim_end()).ok_or_else(|| format!("the branch is on {head:?}"))?;
        // Git trusts size and time, so to Git a file of zeros can look right.
        let (there, wanted) = (files(repo), &self.sides[side]);
        let wrong: Vec<&String> = there.keys().chain(wanted.keys()).filter(|path| there.get(*path) != wanted.get(*path)).collect();
        if !wrong.is_empty() { return Err(format!("side {side}, but these differ: {wrong:?}")); }
        let status = try_git(repo, &["status", "--porcelain"]);
        if !status.status.success() || !status.stdout.is_empty() { return Err(format!("side {side}, but the index is wrong: {status:?}")); }
        // One in a folder of ours locks nothing of Git's.
        if let Some((lock, _)) = tree(&repo.join(".git")).into_iter().find(|(path, _)| path.extension().is_some_and(|e| e == "lock") && !path.to_string_lossy().contains(ID)) {
            return Err(format!("Git is locked: {}", lock.display()));
        }
        if is_unfinished(group) { return Err("it is still not finished".to_owned()); }
        let left: Vec<PathBuf> = tree(repo).into_iter().chain(tree(group)).map(|(path, _)| path).filter(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            name.starts_with(ID) || name.contains("anton-") || name.contains(".anton") || name.starts_with(".change-")
        }).collect();
        let discarded = self.what == What::Discard && side == 1 || self.what == What::Undo && side == 0;
        let saved = saved_under("liten") + "1";
        if try_git(repo, &["rev-parse", "--verify", "--quiet", &saved]).status.success() != discarded { return Err(format!("side {side}, but {saved} is wrong")); }
        if !discarded { return if left.is_empty() { Ok(()) } else { Err(format!("left behind: {left:?}")) }; }
        let kept = Swap::of_undo(&group.join(".change-1")).ok_or("nothing to undo it with")?;
        let whole = |held: &Held| if held.sha.is_empty() { held.file.join("a.js").is_file() } else { crate::archive::hash_file(&held.file).is_ok_and(|sha| sha == held.sha) };
        if left.len() != 1 || !kept.iter().filter_map(|m| m.keep.as_ref()).all(whole) { return Err(format!("undo has lost files: {left:?}")); }
        Ok(())
    }

    /// Every end that is wrong after these cuts, or only the first one.
    fn failures(&self, cuts: impl Iterator<Item = usize>, off: Option<&str>, only_one: bool) -> Vec<String> {
        let (mut seen, mut wrong) = (HashSet::new(), Vec::new());
        for k in cuts {
            for two in [false, true] {
                for late in [Late::Nothing, Late::Names, Late::OneDisk(0), Late::OneDisk(1), Late::Mixed(k as u64 + 1)] {
                    let entries = reached(&self.tape[..k], &self.disk(two), late, off);
                    if !seen.insert(entries.clone()) { continue; }
                    self.small.back_to("before");
                    play(&self.tape, &entries);
                    let Err(why) = self.repaired() else { continue };
                    wrong.push(format!("two disks: {two}, cut {k} of {}, {late:?}: {why}", self.tape.len()));
                    if only_one { return wrong; }
                }
            }
        }
        wrong
    }
}

/// If a change to a file is not written down, the other tests here show nothing.
#[test]
fn the_tape_holds_everything_a_change_does() {
    std::thread::scope(|s| for what in KINDS { s.spawn(move || {
        let p = Power::new(what, FOUR);
        // The commits were there before, and the logs do not matter.
        let all = || -> Snapshot {
            tree(&p.small.root.join("nu")).into_iter().filter(|(path, folder)| !folder && !path.components().any(|c| c.as_os_str() == "logs" || c.as_os_str() == "objects"))
                .map(|(path, _)| (path.clone(), fs::read(path).unwrap())).collect()
        };
        let real = all();
        p.small.back_to("before");
        play(&p.tape, &(0..p.tape.len()).map(|i| (i, false)).collect::<Vec<_>>());
        let played = all();
        let wrong: Vec<_> = real.keys().chain(played.keys()).filter(|path| real.get(*path) != played.get(*path)).collect();
        assert!(wrong.is_empty(), "{what:?}: not on the tape: {wrong:?}");
    }); });
}

fn survives_a_power_cut(what: What) {
    const PARTS: usize = 6;
    std::thread::scope(|s| for part in 0..PARTS { s.spawn(move || {
        let p = Power::new(what, FOUR);
        let cuts = p.tape.len() + 1;
        let wrong = p.failures(cuts * part / PARTS..cuts * (part + 1) / PARTS, None, false);
        assert!(wrong.is_empty(), "{} ends are wrong:\n{}", wrong.len(), wrong.join("\n"));
    }); });
}

#[test]
fn a_power_cut_during_a_merge_is_finished_or_reversed() {
    survives_a_power_cut(What::Merge);
}

#[test]
fn a_power_cut_during_a_discard_is_finished_or_reversed() {
    survives_a_power_cut(What::Discard);
}

#[test]
fn a_power_cut_during_an_undo_is_finished_or_reversed() {
    survives_a_power_cut(What::Undo);
}

#[test]
fn a_second_power_cut_during_the_repair_is_harmless() {
    std::thread::scope(|s| for what in KINDS { s.spawn(move || {
        let p = Power::new(what, FOUR);
        for k in (3..=p.tape.len()).step_by(p.tape.len() / 6) {
            for two in [false, true] {
                p.small.back_to("before");
                play(&p.tape, &reached(&p.tape[..k], &p.disk(two), Late::Mixed(k as u64 + 1), None));
                fs::remove_dir_all(p.small.root.join("between")).ok();
                p.small.keep_as("between");
                let (result, repair) = record(|| settle(&p.small.group, &swap::answered));
                result.unwrap();
                let mut seen = HashSet::new();
                for n in (0..repair.len()).step_by(5) {
                    for late in [Late::Nothing, Late::Names] {
                        let entries = reached(&repair[..n], &p.disk(two), late, None);
                        if !seen.insert(entries.clone()) { continue; }
                        p.small.back_to("between");
                        play(&repair, &entries);
                        if let Err(why) = p.repaired() { panic!("{what:?}, two disks: {two}, cut {k}, and again {n} of {}, {late:?}: {why}", repair.len()); }
                    }
                }
            }
        }
    }); });
}

/// Without any one of them something is lost. If not, either it can go or these tests are too kind.
#[test]
fn each_flush_is_needed() {
    // With no file to put in place, Git writes nothing on that disk in between.
    const LESS: &[Texts] = &[("kvar.txt", Some(OLD), Some(OLD)), ("ny.txt", None, Some(NEW))];
    let all: [(&str, What, &[Texts]); 9] = [
        ("git", What::Merge, FOUR), ("lock", What::Merge, FOUR), ("journal", What::Merge, FOUR), ("journal name", What::Merge, FOUR),
        ("files", What::Merge, FOUR), ("moved", What::Discard, LESS), ("index", What::Merge, FOUR), ("branch", What::Merge, FOUR), ("tidy", What::Merge, FOUR),
    ];
    std::thread::scope(|s| for (off, what, texts) in all { s.spawn(move || {
        let p = Power::new(what, texts);
        assert!(p.tape.iter().any(|did| matches!(did, Did::Flushed(name, _) if *name == off)), "{off} is never made");
        assert!(!p.failures((0..=p.tape.len()).rev(), Some(off), true).is_empty(), "nothing goes wrong without {off}");
    }); });
}

/// They take most of the time that a change takes.
#[test]
fn a_change_flushes_a_bounded_number_of_times() {
    let names: Vec<&'static str> = (0..20).map(|i| &*Box::leak(format!("ny {i}.txt").into_boxed_str())).collect();
    let texts: Vec<Texts> = std::iter::once(("egen.txt", Some(OLD), Some(NEW))).chain(names.into_iter().map(|name| (name, None, Some(NEW)))).collect();
    let p = Power::new(What::Merge, &texts);
    let flushes = p.tape.iter().filter(|did| matches!(did, Did::Flushed(..))).count();
    assert!((21..=21 + 20).contains(&flushes), "{flushes} flushes for 21 files");
}
