//! What a change moved aside, for whoever finds the folder: under its own name and with a note.
use super::*;

/// The note is in Swedish only: nothing in here knows the language that the owner has chosen.
pub(super) const NOTE: &str = "LÄS MIG.txt";
pub(super) const DISCARDED: &str = "Du tog bort ändringarna i tråden. Det som då flyttades undan ligger i mappen old. Välj Ångra i tråden, så lägger Anton tillbaka det. Filer som git inte sparar, till exempel lokala inställningar, finns bara här. Efter 30 dagar tar Anton bort sådant som går att få tillbaka ändå: filer som git har, och mappar som node_modules. Resten ligger kvar.";
pub(super) const LEFT: &str = "Anton kunde inte lägga tillbaka allt, eftersom någon har arbetat i mappen under tiden. De tidigare versionerna ligger i mappen old. Jämför dem med filerna i mappen och kopiera tillbaka det du saknar. Anton tar inte bort något här.";
pub(super) const KEPT: &str = "Det här blev kvar när Anton var klar med en ändring i mappen. I mappen old ligger versioner av filer som git inte kan ge tillbaka på byten när. Behöver du dem inte kan du ta bort alltihop.";

/// How long a discard keeps everything.
pub(super) const MONTH_MS: i64 = 30 * 24 * 60 * 60 * 1000;

/// Discards that are a month old and not tidied yet. What was cut off or left to the owner has no done.json.
pub(in crate::threads::changes) fn aged(group: &Path) -> Vec<Swap> {
    let is_old = |name: &str| name.strip_prefix(".change-").and_then(|stamp| stamp.parse::<i64>().ok()).is_some_and(|at| at < now_ms() - MONTH_MS);
    fs::read_dir(group).into_iter().flatten().flatten().filter(|e| is_old(&e.file_name().to_string_lossy())).filter_map(|e| {
        let j: Journal = serde_json::from_slice(&fs::read(e.path().join("done.json")).ok()?).ok()?;
        (!j.tidied).then(|| Swap { folder: e.path(), git: None, held: Vec::new(), moving: false, j })
    }).collect()
}

/// Makes old discards small, for whoever has the thread's lock. Undo still works, and names what is gone.
pub(in crate::threads::changes) fn tidy(group: &Path) {
    for swap in aged(group) {
        let folder = swap.folder.clone();
        if let Err(why) = shrink(swap) { eprintln!("Could not tidy {} yet: {why:#}", folder.display()); }
    }
}

fn shrink(mut swap: Swap) -> Result<()> {
    // Without its reference Git may let go of the files, and then these are the only ones.
    let git = swap.git()?;
    let Some((name, to)) = &swap.j.saved else { return Ok(()) };
    if !git.text(&["rev-parse", "--verify", "--quiet", name]).is_ok_and(|now| now == *to) { return Ok(()); }
    let gone = swap.folder.join("gone");
    for (i, m) in swap.j.moves.iter().enumerate() {
        let Some(keep) = m.keep.as_ref().filter(|k| k.sha.is_empty() && is_folder(&k.file)) else { continue };
        if !is_made_again(&m.path, &keep.file) { continue; }
        disk::create_dir_all(&gone)?;
        // All of it at once. Undo must never put back half a folder.
        disk::rename(&keep.file, gone.join(i.to_string()))?;
    }
    if exists(&gone) { disk::remove_dir_all(&gone)?; }
    swap.drop_copies()?;
    disk::remove_dir_all(swap.folder.join("was")).ok();
    disk::remove_file(swap.folder.join("was.index")).ok();
    remove_empty(&swap.folder.join("old"));
    swap.j.tidied = true;
    write_whole(&swap.folder.join("done.json"), &serde_json::to_vec(&swap.j)?)
}

/// Whether programs make this folder again from what Git has.
fn is_made_again(path: &str, folder: &Path) -> bool {
    match path.rsplit('/').next().unwrap_or(path) {
        "node_modules" | "__pycache__" | ".gradle" | ".next" => true,
        // Somebody can have a folder of their own with these names. The programs leave a mark in theirs.
        "target" => folder.join("CACHEDIR.TAG").is_file(),
        ".venv" | "venv" => folder.join("pyvenv.cfg").is_file(),
        _ => false,
    }
}

/// Leaves a note beside `old`. `room` ends with the time of the change.
pub(super) fn explain(room: &Path, j: &Journal, why: &str) {
    let mut lines = vec![why.to_owned(), String::new()];
    // A journal from an older version has no title.
    if !j.title.is_empty() { lines.push(format!("Tråd: {}", j.title)); }
    let stamp = room.to_string_lossy().rsplit('-').next().and_then(|stamp| stamp.parse().ok());
    if let Some(at) = stamp.and_then(chrono::DateTime::from_timestamp_millis) {
        lines.push(format!("Tid: {}", at.with_timezone(&chrono::Local).format("%Y-%m-%d kl. %H.%M")));
    }
    lines.push(format!("Mapp: {}\n", j.root.display()));
    // It only helps whoever reads it. The change itself is done without it.
    disk::write(room.join(NOTE), lines.join("\n")).ok();
}

/// The names that are taken in `old`: true for what was moved there, false for a folder made for it.
#[derive(Default)]
pub(in crate::threads::changes) struct Shelf(HashMap<String, bool>);

impl Shelf {
    pub fn of(j: &Journal) -> Self {
        let (mut shelf, old) = (Shelf::default(), j.room.join("old"));
        for file in j.moves.iter().filter_map(|m| m.keep.as_ref()?.file.strip_prefix(&old).ok()) {
            shelf.take(&file.to_string_lossy().replace('\\', "/"));
        }
        shelf
    }

    /// A name for this path: its own, or one with a number. The new files in a folder go one by one,
    /// and then what is left of the folder needs a name beside them.
    pub fn place(&mut self, path: &str) -> String {
        // Git reads one name on each line when it compares them.
        let path = path.replace(['\n', '\r'], " ");
        let (first, rest) = path.split_at(path.find('/').unwrap_or(path.len()));
        let (mut name, mut n) = (path.clone(), 1);
        while !self.is_free(&name) {
            n += 1;
            name = format!("{first} ({n}){rest}");
        }
        self.take(&name);
        name
    }

    fn is_free(&self, name: &str) -> bool {
        // On its way back a change puts files in `old` as back-0, back-1 and so on. Those names are its own.
        let first = loose(name.split('/').next().unwrap_or(name));
        if first.strip_prefix("BACK-").is_some_and(|n| n.parse::<usize>().is_ok()) { return false; }
        !self.0.contains_key(&loose(name)) && upwards(name).all(|above| self.0.get(&loose(above)) != Some(&true))
    }

    fn take(&mut self, name: &str) {
        for above in upwards(name) { self.0.entry(loose(above)).or_insert(false); }
        self.0.insert(loose(name), true);
    }
}
