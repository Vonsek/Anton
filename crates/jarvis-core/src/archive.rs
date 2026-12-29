//! Safe archive and restore for folders (task #39 step 2d).
//!
//! `archive_folder` copies a folder into a new archive folder (payload plus a SHA-256 manifest)
//! and verifies the copy. `verify_archive` re-hashes every payload file and the manifest.
//! `restore_archive` refuses a damaged archive or a non-empty destination, then copies the
//! payload out and verifies each restored file against the manifest.
//!
//! The source is only read, never modified or deleted. Symlinks and junctions are recorded in
//! the manifest as skipped and never followed. Entries in the manifest must be plain relative
//! paths inside `payload`; `..`, absolute paths and Windows device names are refused.

use crate::paths::{Category, Paths};
use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Component, Path, PathBuf};

pub const ARCHIVE_VERSION: u32 = 1;
pub const PAYLOAD_DIR: &str = "payload";
pub const MANIFEST_FILE: &str = "manifest.json";
pub const MANIFEST_HASH_FILE: &str = "manifest.sha256";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ArchiveEntry {
    /// Relative path inside the folder, `/` separated.
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Manifest {
    pub version: u32,
    pub source_name: String,
    pub created_ms: i64,
    pub entries: Vec<ArchiveEntry>,
    pub empty_dirs: Vec<String>,
    pub skipped_links: Vec<String>,
    pub total_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct ArchiveReport {
    pub archive_dir: PathBuf,
    pub manifest: Manifest,
    pub files: usize,
    pub bytes: u64,
    pub empty_dirs: usize,
    pub skipped_links: usize,
    pub verified: bool,
}

#[derive(Debug, Clone)]
pub struct VerifyReport {
    pub manifest: Manifest,
    pub files: usize,
    pub bytes: u64,
    pub ok: bool,
    pub problems: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct RestoreReport {
    pub restore_dir: PathBuf,
    pub manifest: Manifest,
    pub files: usize,
    pub bytes: u64,
    pub verified: bool,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex(&hasher.finalize())
}

/// True when two normalized path keys are equal or one contains the other. Works on component
/// lists, so a drive root key with or without a trailing separator compares correctly.
pub fn paths_overlap(a: &str, b: &str) -> bool {
    fn parts(s: &str) -> Vec<String> {
        s.replace('/', "\\")
            .to_lowercase()
            .split('\\')
            .filter(|p| !p.is_empty())
            .map(str::to_string)
            .collect()
    }
    let (a, b) = (parts(a), parts(b));
    if a.is_empty() || b.is_empty() {
        return true;
    }
    let (short, long) = if a.len() <= b.len() { (&a, &b) } else { (&b, &a) };
    long[..short.len()] == short[..]
}

/// True for a filesystem root such as `R:\` or `/` (no folder components).
pub fn is_filesystem_root(path: &Path) -> bool {
    !path
        .components()
        .any(|c| matches!(c, Component::Normal(_)))
}

/// The archive destination for a safe name under `<storage>/Archives/<name>`.
pub fn archive_dir_for(paths: &Paths, name: &str) -> Result<PathBuf> {
    if !safe_archive_name(name) {
        bail!("Ogiltigt arkivnamn: {name:?}");
    }
    let dir = paths.category_dir(Category::Archives).join(name);
    paths.ensure_within(Category::Archives, &dir)?;
    Ok(dir)
}

/// Copies `source` into a new `archive_dir` (payload + manifest), verifies it and only then
/// publishes the final folder name. The source is never changed.
/// A separate snapshot profile for restoring editable source into a fresh folder.
pub fn snapshot_source(source: &Path, archive_dir: &Path) -> Result<ArchiveReport> {
    archive_impl(source,archive_dir,true)
}

pub fn archive_folder(source: &Path, archive_dir: &Path) -> Result<ArchiveReport> {
    archive_impl(source,archive_dir,false)
}

fn archive_impl(source: &Path, archive_dir: &Path, source_only: bool) -> Result<ArchiveReport> {
    if !source.is_absolute() || !archive_dir.is_absolute() {
        bail!("Källmappen och arkivmappen måste vara absoluta sökvägar");
    }
    if is_filesystem_root(source) {
        bail!("Källmappen får inte vara en diskrot");
    }
    if is_filesystem_root(archive_dir) {
        bail!("Arkivmappen får inte vara en diskrot");
    }
    let smeta = std::fs::symlink_metadata(source).map_err(|e| anyhow!("Källmappen saknas: {e}"))?;
    if is_link_like(&smeta) {
        bail!("Källmappen är en länk, inte en vanlig mapp");
    }
    if !smeta.is_dir() {
        bail!("Källmappen är inte en mapp");
    }
    match std::fs::symlink_metadata(archive_dir) {
        Ok(_) => bail!("Arkivmappen finns redan: {}", archive_dir.display()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    // Validate both paths and containment BEFORE creating any folder, so a refused archive
    // never changes the source or leaves empty folders behind.
    let src_key = safe_path_key(source)?;
    let dest_key = safe_path_key(archive_dir)?;
    if paths_overlap(&src_key, &dest_key) {
        bail!("Arkivet och källmappen får inte ligga inuti varandra");
    }
    let parent = archive_dir.parent().ok_or_else(|| anyhow!("Arkivmappen saknar föräldermapp"))?;
    if !parent.exists() {
        std::fs::create_dir_all(parent)?;
    }
    if !plain_dir(parent) {
        bail!("Arkivets föräldermapp är inte en vanlig mapp");
    }
    // Re-check after the mkdir in case anything changed meanwhile.
    if safe_path_key(archive_dir)? != dest_key {
        bail!("Arkivets sökväg förändrades under skapandet");
    }
    let file_name = archive_dir
        .file_name()
        .ok_or_else(|| anyhow!("Arkivmappen saknar namn"))?
        .to_string_lossy()
        .to_string();
    let staging = parent.join(format!(".{file_name}.partial-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir(&staging)?;
    let result = (|| -> Result<ArchiveReport> {
        let payload = staging.join(PAYLOAD_DIR);
        std::fs::create_dir(&payload)?;
        let mut entries = Vec::new();
        let mut empty_dirs = Vec::new();
        let mut skipped_links = Vec::new();
        walk_collect(source, Some(&payload), Path::new(""), &mut entries, &mut empty_dirs, &mut skipped_links, source_only)?;
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        empty_dirs.sort();
        skipped_links.sort();
        let total_bytes = entries.iter().map(|e| e.bytes).sum::<u64>();
        let manifest = Manifest {
            version: ARCHIVE_VERSION,
            source_name: source
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "folder".into()),
            created_ms: crate::model::now_ms(),
            entries,
            empty_dirs,
            skipped_links,
            total_bytes,
        };
        let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;
        std::fs::write(staging.join(MANIFEST_FILE), &manifest_bytes)?;
        std::fs::write(
            staging.join(MANIFEST_HASH_FILE),
            format!("{}  {MANIFEST_FILE}\n", sha256_hex(&manifest_bytes)),
        )?;
        let verify = verify_archive(&staging)?;
        if !verify.ok {
            bail!("Arkivet verifierades inte: {}", verify.problems.join("; "));
        }
        std::fs::rename(&staging, archive_dir)?;
        let files = manifest.entries.len();
        let bytes = manifest.total_bytes;
        let empty = manifest.empty_dirs.len();
        let skipped = manifest.skipped_links.len();
        Ok(ArchiveReport {
            archive_dir: archive_dir.to_path_buf(),
            manifest,
            files,
            bytes,
            empty_dirs: empty,
            skipped_links: skipped,
            verified: true,
        })
    })();
    if result.is_err() && plain_dir(&staging) {
        let _ = std::fs::remove_dir_all(&staging);
    }
    result
}

/// Re-hashes the payload and manifest. Mismatches are returned in `problems`, not as errors.
pub fn verify_archive(archive_dir: &Path) -> Result<VerifyReport> {
    // Every existing component above the archive must be a plain folder (no links/junctions)
    // before anything is read or hashed.
    let _archive_key = safe_path_key(archive_dir)?;
    if !plain_dir(archive_dir) {
        bail!("Arkivmappen finns inte eller är en länk: {}", archive_dir.display());
    }
    let manifest_bytes = read_plain(&archive_dir.join(MANIFEST_FILE))
        .map_err(|e| anyhow!("manifest.json saknas eller är en länk: {e}"))?;
    let manifest: Manifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| anyhow!("manifest.json är ogiltig: {e}"))?;
    let mut problems: Vec<String> = Vec::new();
    let expected_hash = sha256_hex(&manifest_bytes);
    let hash_text = read_plain(&archive_dir.join(MANIFEST_HASH_FILE))
        .map(|b| String::from_utf8_lossy(&b).to_string())
        .unwrap_or_default();
    let stored_hash = hash_text.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
    if stored_hash != expected_hash {
        problems.push("manifest.sha256 matchar inte manifest.json".into());
    }
    if manifest.version != ARCHIVE_VERSION {
        problems.push(format!("okänd arkivversion {}", manifest.version));
    }
    let payload = archive_dir.join(PAYLOAD_DIR);
    let payload_plain = plain_dir(&payload);
    if !payload_plain {
        problems.push("payload-mappen saknas eller är en länk".into());
    }
    let mut seen = std::collections::HashSet::new();
    let mut accounted = std::collections::HashSet::new();
    let mut files = 0usize;
    let mut bytes_total = 0u64;
    let mut sum_entries = 0u64;
    let mut sum_ok = true;
    for entry in &manifest.entries {
        match sum_entries.checked_add(entry.bytes) {
            Some(v) => sum_entries = v,
            None => sum_ok = false,
        }
        let rel = match entry_rel(&entry.path) {
            Ok(r) => r,
            Err(msg) => {
                problems.push(format!("{}: {msg}", entry.path));
                continue;
            }
        };
        let key = rel_string(&rel).to_ascii_lowercase();
        if !seen.insert(key.clone()) {
            problems.push(format!("{}: dubblett i manifestet", entry.path));
            continue;
        }
        if entry.sha256.len() != 64 || !entry.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            problems.push(format!("{}: ogiltig sha256", entry.path));
        }
        accounted.insert(key);
        if !payload_plain {
            continue;
        }
        // Check every component (junction/symlink) before reading or hashing the file.
        let file = match checked_payload_file(&payload, &rel) {
            Ok(p) => p,
            Err(msg) => {
                problems.push(format!("{}: {msg}", entry.path));
                continue;
            }
        };
        match std::fs::symlink_metadata(&file) {
            Ok(meta) if !meta.is_file() => problems.push(format!("{}: är inte en fil", entry.path)),
            Ok(meta) => {
                if meta.len() != entry.bytes {
                    problems.push(format!("{}: storlek {} != {}", entry.path, meta.len(), entry.bytes));
                }
                match hash_file(&file) {
                    Ok(hash) => {
                        if hash != entry.sha256.to_ascii_lowercase() {
                            problems.push(format!("{}: sha256 stämmer inte", entry.path));
                        } else {
                            files += 1;
                            bytes_total = bytes_total.saturating_add(meta.len());
                        }
                    }
                    Err(e) => problems.push(format!("{}: kunde inte läsas: {e}", entry.path)),
                }
            }
            Err(_) => problems.push(format!("{}: saknas i payload", entry.path)),
        }
    }
    if !sum_ok || sum_entries != manifest.total_bytes {
        problems.push(format!(
            "total_bytes stämmer inte: manifest {} != summan {}",
            manifest.total_bytes, sum_entries
        ));
    }
    if payload_plain {
        let mut extras = Vec::new();
        if let Err(e) = collect_payload_files(&payload, Path::new(""), &mut extras) {
            problems.push(format!("payload kunde inte läsas: {e}"));
        }
        for rel in extras {
            if !accounted.contains(&rel.to_ascii_lowercase()) {
                problems.push(format!("{rel}: finns i payload men inte i manifestet"));
            }
        }
    }
    let mut seen_dirs = std::collections::HashSet::new();
    for dir in &manifest.empty_dirs {
        let rel = match entry_rel(dir) {
            Ok(r) => r,
            Err(msg) => {
                problems.push(format!("{dir}: {msg}"));
                continue;
            }
        };
        let key = rel_string(&rel).to_ascii_lowercase();
        if !seen_dirs.insert(key.clone()) {
            problems.push(format!("{dir}: dubblett bland tomma mappar"));
            continue;
        }
        if accounted.contains(&key) {
            problems.push(format!("{dir}: både fil och tom mapp"));
            continue;
        }
        if !payload_plain {
            continue;
        }
        match checked_payload_dir(&payload, &rel) {
            Ok(()) => {}
            Err(msg) => {
                problems.push(format!("{dir}: {msg}"));
                continue;
            }
        }
        match std::fs::read_dir(payload.join(&rel)) {
            Ok(mut rd) => {
                if rd.next().is_some() {
                    problems.push(format!("{dir}: mappen är inte tom"));
                }
            }
            Err(e) => problems.push(format!("{dir}: kunde inte läsas: {e}")),
        }
    }
    Ok(VerifyReport {
        manifest,
        files,
        bytes: bytes_total,
        ok: problems.is_empty(),
        problems,
    })
}

/// Restores a verified archive into a new or empty folder, verifying each copied file.
pub fn restore_archive(archive_dir: &Path, restore_dir: &Path) -> Result<RestoreReport> {
    if !restore_dir.is_absolute() {
        bail!("Återställningsmappen måste vara en absolut sökväg");
    }
    if is_filesystem_root(restore_dir) {
        bail!("Återställningsmappen får inte vara en diskrot");
    }
    let verify = verify_archive(archive_dir)?;
    if !verify.ok {
        bail!("Arkivet är skadat eller ogiltigt: {}", verify.problems.join("; "));
    }
    // Always enforce containment, including when restore parents do not exist yet.
    let archive_key = safe_path_key(archive_dir)?;
    let dest_key = safe_path_key(restore_dir)?;
    if paths_overlap(&archive_key, &dest_key) {
        bail!("Återställningsmappen får inte ligga i eller ovanför arkivet");
    }
    match std::fs::symlink_metadata(restore_dir) {
        Ok(meta) => {
            if is_link_like(&meta) || !meta.is_dir() {
                bail!("Återställningsmålet är inte en vanlig mapp");
            }
            if std::fs::read_dir(restore_dir)?.next().is_some() {
                bail!("Återställningsmappen är inte tom: {}", restore_dir.display());
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = restore_dir.parent() {
                if !parent.exists() {
                    std::fs::create_dir_all(parent)?;
                }
            }
            std::fs::create_dir(restore_dir)?;
        }
        Err(e) => return Err(e.into()),
    }
    if !plain_dir(restore_dir) || safe_path_key(restore_dir)? != dest_key {
        bail!("Återställningsmappen blev inte en vanlig mapp");
    }
    let payload = archive_dir.join(PAYLOAD_DIR);
    let mut files = 0usize;
    let mut bytes = 0u64;
    for entry in &verify.manifest.entries {
        let rel = entry_rel(&entry.path).map_err(|e| anyhow!("{}: {e}", entry.path))?;
        let src = payload.join(&rel);
        let dst = restore_dir.join(&rel);
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        copy_and_hash(&src, &dst)?;
        // Re-open the written file and hash it again so only persisted output counts.
        let meta = std::fs::symlink_metadata(&dst)?;
        if is_link_like(&meta) || !meta.is_file() {
            bail!("Återställd fil {} är inte en vanlig fil", entry.path);
        }
        if meta.len() != entry.bytes {
            bail!("Återställd fil {} har fel storlek", entry.path);
        }
        let written_hash = hash_file(&dst)?;
        if written_hash != entry.sha256.to_ascii_lowercase() {
            bail!("Återställd fil {} stämmer inte med manifestet", entry.path);
        }
        files += 1;
        bytes = bytes.saturating_add(meta.len());
    }
    for dir in &verify.manifest.empty_dirs {
        let rel = entry_rel(dir).map_err(|e| anyhow!("{dir}: {e}"))?;
        std::fs::create_dir_all(restore_dir.join(rel))?;
    }
    Ok(RestoreReport {
        restore_dir: restore_dir.to_path_buf(),
        manifest: verify.manifest,
        files,
        bytes,
        verified: true,
    })
}

pub(crate) fn source_digest(source:&Path)->Result<String> {
    let meta=std::fs::symlink_metadata(source)?;
    if !source.is_absolute() || is_filesystem_root(source) || is_link_like(&meta) || !meta.is_dir(){
        bail!("Testkällan måste vara en vanlig projektmapp");
    }
    let mut entries=Vec::new();
    walk_collect(source,None,Path::new(""),&mut entries,&mut vec![],&mut vec![],true)?;
    entries.sort_by(|a,b|a.path.cmp(&b.path));
    Ok(sha256_hex(&serde_json::to_vec(&entries)?))
}

fn walk_collect(
    src_dir: &Path,
    payload_dir: Option<&Path>,
    rel: &Path,
    entries: &mut Vec<ArchiveEntry>,
    empty_dirs: &mut Vec<String>,
    skipped_links: &mut Vec<String>,
    source_only: bool,
) -> Result<()> {
    let mut items: Vec<std::fs::DirEntry> = std::fs::read_dir(src_dir)?.collect::<Result<Vec<_>, _>>()?;
    items.sort_by_key(|e| e.file_name());
    if items.is_empty() {
        if !rel.as_os_str().is_empty() {
            let rel_text = rel_string(rel);
            if let Some(dir)=payload_dir { std::fs::create_dir_all(dir.join(rel))?; }
            empty_dirs.push(rel_text);
        }
        return Ok(());
    }
    for item in items {
        let name = item.file_name();
        if source_only {
            let key = name.to_string_lossy().to_ascii_lowercase();
            if matches!(key.as_str(), ".git" | "target" | "node_modules" | ".venv" | ".ssh" | ".aws" | ".gnupg")
                || key.starts_with(".env") || key.ends_with(".pem") || key.ends_with(".key") {
                continue;
            }
        }
        let rel_child = if rel.as_os_str().is_empty() {
            PathBuf::from(&name)
        } else {
            rel.join(&name)
        };
        let src_path = item.path();
        let meta = std::fs::symlink_metadata(&src_path)?;
        if is_link_like(&meta) {
            skipped_links.push(rel_string(&rel_child));
            continue;
        }
        if meta.is_dir() {
            walk_collect(&src_path, payload_dir, &rel_child, entries, empty_dirs, skipped_links, source_only)?;
        } else if meta.is_file() {
            let (bytes, sha256) = if let Some(dir)=payload_dir {
                let dst=dir.join(&rel_child);
                if let Some(parent)=dst.parent(){std::fs::create_dir_all(parent)?;}
                copy_and_hash(&src_path,&dst)?
            } else {
                (meta.len(),hash_file(&src_path)?)
            };
            entries.push(ArchiveEntry { path: rel_string(&rel_child), bytes, sha256 });
        }
    }
    Ok(())
}

fn collect_payload_files(dir: &Path, rel: &Path, out: &mut Vec<String>) -> Result<()> {
    let mut items: Vec<std::fs::DirEntry> = std::fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
    items.sort_by_key(|e| e.file_name());
    for item in items {
        let child = if rel.as_os_str().is_empty() {
            PathBuf::from(item.file_name())
        } else {
            rel.join(item.file_name())
        };
        let meta = std::fs::symlink_metadata(item.path())?;
        if is_link_like(&meta) {
            out.push(rel_string(&child));
        } else if meta.is_dir() {
            collect_payload_files(&item.path(), &child, out)?;
        } else if meta.is_file() {
            out.push(rel_string(&child));
        }
    }
    Ok(())
}

fn copy_and_hash(src: &Path, dst: &Path) -> Result<(u64, String)> {
    use std::io::{Read, Write};
    let mut input = std::fs::File::open(src)?;
    let mut output = std::fs::OpenOptions::new().write(true).create_new(true).open(dst)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        output.write_all(&buf[..n])?;
        total = total.saturating_add(n as u64);
    }
    output.flush()?;
    Ok((total, hex(&hasher.finalize())))
}

pub(crate) fn hash_file(path: &Path) -> Result<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex(&hasher.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn rel_string(rel: &Path) -> String {
    rel.to_string_lossy().replace('\\', "/")
}

fn entry_rel(rel: &str) -> std::result::Result<PathBuf, String> {
    if rel.is_empty() || rel.starts_with('/') || rel.contains('\\') || rel.contains(':') {
        return Err("otillåten sökväg".into());
    }
    let mut out = PathBuf::new();
    for part in rel.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err("otillåten sökvägsdel".into());
        }
        if !safe_component(part) {
            return Err("otillåtet filnamn".into());
        }
        out.push(part);
    }
    Ok(out)
}

fn safe_component(name: &str) -> bool {
    if name.is_empty()
        || name.len() > 255
        || name != name.trim()
        || name.ends_with('.')
        || name == "."
        || name == ".."
        || is_reserved_device(name)
    {
        return false;
    }
    !name
        .chars()
        .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
}

fn safe_archive_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !is_reserved_device(name)
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn is_reserved_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && matches!(stem.as_bytes()[3], b'1'..=b'9'))
}

/// Absolute path key: rejects `.`/`..`, checks every existing ancestor (and the path itself
/// when it exists) is not a link/junction, then canonicalizes the nearest existing ancestor
/// and appends the remaining lower-case components. Works before any folder is created.
fn safe_path_key(path: &Path) -> Result<String> {
    if !path.is_absolute() {
        bail!("Sökvägen måste vara absolut: {}", path.display());
    }
    for comp in path.components() {
        if matches!(comp, Component::CurDir | Component::ParentDir) {
            bail!("Sökvägen får inte innehålla . eller ..: {}", path.display());
        }
    }
    let mut cur = path.to_path_buf();
    let mut tail: Vec<String> = Vec::new();
    loop {
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if is_link_like(&meta) {
                    bail!("{} är en länk, inte en vanlig mapp", cur.display());
                }
                if !tail.is_empty() && !meta.is_dir() {
                    bail!("{} är inte en mapp i sökvägen", cur.display());
                }
                // Check every existing ancestor above `cur` too; metadata errors are real errors.
                for ancestor in cur.ancestors().skip(1) {
                    if ancestor.as_os_str().is_empty() {
                        continue;
                    }
                    let m = std::fs::symlink_metadata(ancestor)
                        .map_err(|e| anyhow!("Kunde inte läsa {}: {e}", ancestor.display()))?;
                    if is_link_like(&m) {
                        bail!("{} är en länk i sökvägen", ancestor.display());
                    }
                }
                let base = path_key(&cur).ok_or_else(|| anyhow!("Kunde inte läsa {}", cur.display()))?;
                let mut key = base;
                for part in tail.iter().rev() {
                    key = format!("{}\\{}", key.trim_end_matches('\\'), part.to_lowercase());
                }
                return Ok(key);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let name = cur
                    .file_name()
                    .ok_or_else(|| anyhow!("Sökvägen saknar namn: {}", cur.display()))?
                    .to_string_lossy()
                    .to_string();
                if name.is_empty() || name == "." || name == ".." {
                    bail!("Otillåten sökvägsdel i {}", path.display());
                }
                tail.push(name);
                cur = cur
                    .parent()
                    .ok_or_else(|| anyhow!("Sökvägen saknar förälder: {}", path.display()))?
                    .to_path_buf();
            }
            Err(e) => return Err(e.into()),
        }
    }
}

fn read_plain(path: &Path) -> Result<Vec<u8>> {
    let meta = std::fs::symlink_metadata(path)?;
    if is_link_like(&meta) || !meta.is_file() {
        bail!("inte en vanlig fil");
    }
    Ok(std::fs::read(path)?)
}

/// Walks each component below `payload`, refusing links/junctions and non-file finals.
fn checked_payload_file(payload: &Path, rel: &Path) -> std::result::Result<PathBuf, String> {
    let mut cur = payload.to_path_buf();
    let comps: Vec<Component> = rel.components().collect();
    for (i, comp) in comps.iter().enumerate() {
        let Component::Normal(name) = comp else {
            return Err("otillåten sökväg".into());
        };
        cur.push(name);
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if is_link_like(&meta) {
                    return Err("är en länk".into());
                }
                let last = i + 1 == comps.len();
                if last {
                    if !meta.is_file() {
                        return Err("är inte en fil".into());
                    }
                } else if !meta.is_dir() {
                    return Err("mellanled är inte en mapp".into());
                }
            }
            Err(_) => return Err("saknas i payload".into()),
        }
    }
    Ok(cur)
}

/// Same component walk for a directory that must exist as a real, non-linked folder.
fn checked_payload_dir(payload: &Path, rel: &Path) -> std::result::Result<(), String> {
    let mut cur = payload.to_path_buf();
    for comp in rel.components() {
        let Component::Normal(name) = comp else {
            return Err("otillåten sökväg".into());
        };
        cur.push(name);
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if is_link_like(&meta) {
                    return Err("är en länk".into());
                }
                if !meta.is_dir() {
                    return Err("är inte en mapp".into());
                }
            }
            Err(_) => return Err("saknas i payload".into()),
        }
    }
    Ok(())
}

fn path_key(path: &Path) -> Option<String> {
    let canon = std::fs::canonicalize(path).ok()?;
    let mut s = canon.to_string_lossy().replace('/', "\\").to_lowercase();
    if let Some(stripped) = s.strip_prefix("\\\\?\\") {
        s = stripped.to_string();
    }
    Some(s)
}

fn plain_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .map(|m| !is_link_like(&m) && m.is_dir())
        .unwrap_or(false)
}

fn is_link_like(meta: &std::fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}
