//! Which names are one file. Windows takes Ö and ö for the same, as it does with nearly every letter,
//! Git only A and a, and Rust has a rule of its own. So the disk is asked.
use super::*;
use std::collections::HashMap;

/// Names that some disk can take for one. It says so too often: only `Disk::name` knows.
pub(super) fn loose(name: &str) -> String {
    name.to_uppercase()
}

/// "a/b/c", "a/b" and "a".
pub(super) fn upwards(path: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(path), |p| p.rsplit_once('/').map(|p| p.0))
}

pub(super) fn alike(one: &str, other: &str) -> anyhow::Error {
    anyhow!("{} är olika namn i git men samma på den här datorn. Byt namn på det ena, eller be tråden använda samma stora och små bokstäver. Ingenting har ändrats.", names([&one.to_owned(), &other.to_owned()]))
}

/// A folder on disk.
pub(super) struct Disk(PathBuf);

impl Disk {
    pub fn new(root: &Path) -> Result<Self> {
        Ok(Disk(fs::canonicalize(root)?))
    }

    /// What the disk itself calls the file or folder that it finds under this name. None when there
    /// is none, or when a link leads somewhere else.
    pub fn name(&self, path: &str) -> Option<String> {
        let found = fs::canonicalize(self.0.join(path)).ok()?;
        let parts: Option<Vec<&str>> = found.strip_prefix(&self.0).ok()?.iter().map(|part| part.to_str()).collect();
        Some(parts?.join("/")).filter(|name| loose(name) == loose(path))
    }

    /// The files that these steps take away.
    pub fn going(&self, steps: &[Step]) -> HashSet<String> {
        steps.iter().filter(|s| s.what == 'D').filter_map(|s| self.name(&s.path)).collect()
    }
}

/// A file in the index whose name the disk writes in other letters.
pub(super) struct Respelled {
    pub old: String,
    pub now: String,
    /// Its mode, object and stage, as `ls-files -s` shows them.
    pub entry: String,
    /// The index has the new name as well.
    pub both: bool,
}

impl Git {
    /// Git for Windows does not notice that Ö was renamed to ö. It still finds the file under the old
    /// name, and takes the new name for one more file. Returns the files that were renamed like that,
    /// and the names in `new` that are no new files at all. `base` is where the work began: what was
    /// spelled in two ways already there is left as it is.
    pub(super) fn respelled(&self, new: &[String], base: &str) -> Result<(Vec<Respelled>, HashSet<String>)> {
        let listed = self.listed(&["ls-files", "-s", "-z"])?;
        let index: Vec<(&str, &str)> = listed.iter().filter_map(|line| line.split_once('\t')).collect();
        let mut first: HashMap<String, &str> = Default::default();
        let mut odd: Vec<&str> = Vec::new();
        for path in index.iter().map(|f| f.1).chain(new.iter().map(String::as_str)) {
            for name in upwards(path) {
                let key = loose(name);
                match first.get(&key) {
                    None => { first.insert(key, name); }
                    // Then the folders above it are there too.
                    Some(known) if *known == name => break,
                    Some(known) => odd.extend([*known, name]),
                }
            }
        }
        if odd.is_empty() { return Ok(Default::default()); }
        odd.sort_unstable();
        odd.dedup();
        // One line for each name, and at the end of it whether the start had it.
        let said = self.run(&["cat-file", "--batch-check"], odd.iter().map(|name| format!("{base}:{name}\n")).collect::<String>().as_bytes())?;
        let said = String::from_utf8_lossy(&said);
        let was: HashSet<&str> = odd.iter().zip(said.lines()).filter(|(_, line)| !line.ends_with(" missing")).map(|(name, _)| *name).collect();
        let mut spelled: HashMap<String, usize> = Default::default();
        for name in &was { *spelled.entry(loose(name)).or_default() += 1; }
        let odd: HashSet<&str> = odd.into_iter().filter(|name| spelled.get(&loose(name)).is_none_or(|n| *n < 2)).collect();
        let (disk, known) = (Disk::new(&self.dir)?, index.iter().map(|f| f.1).collect::<HashSet<_>>());
        let (mut renamed, mut same) = (Vec::new(), HashSet::new());
        for (entry, path) in &index {
            if !upwards(path).any(|name| odd.contains(name)) { continue; }
            let Some(now) = disk.name(path).filter(|now| now != path) else { continue };
            // Where the two names part.
            let parts = upwards(path).zip(upwards(&now)).filter(|(old, now)| old != now).last();
            if !parts.is_some_and(|(old, now)| was.contains(old) && was.contains(now)) {
                renamed.push(Respelled { old: (*path).to_owned(), entry: (*entry).to_owned(), both: known.contains(now.as_str()), now: now.clone() });
            }
            same.insert(now);
        }
        Ok((renamed, same))
    }

    /// Folders that these steps give other letters, as they are now and as they will be. Git would
    /// take everything in them for new otherwise. Refuses two names in Git that are one here.
    pub(super) fn letters(&self, steps: &[Step]) -> Result<Vec<(String, String)>> {
        let coming: Vec<&str> = steps.iter().filter(|s| s.what == 'A').map(|s| s.path.as_str()).collect();
        let stays: Vec<&str> = steps.iter().filter(|s| !matches!(s.what, 'A' | 'D')).map(|s| s.path.as_str()).collect();
        if coming.is_empty() && stays.is_empty() { return Ok(Vec::new()); }
        let before = self.listed(&["ls-files", "-z"])?;
        let known: HashSet<&str> = before.iter().flat_map(|path| upwards(path)).collect();
        let going: HashSet<&str> = steps.iter().filter(|s| s.what == 'D').map(|s| s.path.as_str()).collect();
        let mut after: HashMap<String, HashSet<&str>> = Default::default();
        for path in before.iter().map(String::as_str).filter(|path| !going.contains(path)).chain(coming.iter().copied()) {
            for name in upwards(path) {
                if !after.entry(loose(name)).or_default().insert(name) { break; }
            }
        }
        let disk = Disk::new(&self.dir)?;
        // A project from Linux can have both Öl.txt and öl.txt. Here one file is both, and nobody can tell whose it is.
        for name in stays {
            let twin = after.get(&loose(name)).into_iter().flatten()
                .find(|other| **other != name && disk.name(other).is_some_and(|now| disk.name(name) == Some(now)));
            if let Some(other) = twin { return Err(alike(other, name)); }
        }
        let (mut out, mut seen) = (Vec::new(), HashSet::new());
        for path in coming {
            for name in upwards(path) {
                if known.contains(name) || !seen.insert(name) { continue; }
                let Some(now) = disk.name(name) else { continue };
                let others: Vec<&str> = after[&loose(name)].iter().copied().filter(|other| *other != name && disk.name(other).as_ref() == Some(&now)).collect();
                // Git knows that a folder A can be called a.
                if let Some(other) = others.iter().find(|other| name == path || !other.eq_ignore_ascii_case(name)) { return Err(alike(other, name)); }
                if others.is_empty() && name != path && now != name { out.push((now, name.to_owned())); }
            }
        }
        // From the top.
        out.sort_by_key(|(_, name)| name.len());
        Ok(out)
    }
}
