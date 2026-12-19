//! Files the owner attaches to a message for a team's lead.
//!
//! Every attachment is copied into `<data_dir>/uploads/<team>/<timestamp>-<name>` and the
//! message the lead receives gets one `Bifogad fil: <absolute path>` line per file, so any
//! agent can read it straight from disk.

use anyhow::{bail, Context, Result};
use std::path::{Component, Path, PathBuf};

/// The largest file the phone app (and the desktop) accepts.
pub const MAX_UPLOAD_BYTES: u64 = 50 * 1024 * 1024;

/// Copies bigger than this show a short "Kopierar…" toast while they run on the UI thread.
pub const LARGE_COPY_TOAST_BYTES: u64 = 10 * 1024 * 1024;

/// Adds paths that are not already in the list, keeping the first pick/drop order.
pub fn push_unique(dst: &mut Vec<PathBuf>, files: impl IntoIterator<Item = PathBuf>) {
    for f in files {
        if !dst.contains(&f) {
            dst.push(f);
        }
    }
}

/// The folder where one team's attached files live.
pub fn uploads_dir(data_dir: &Path, team_id: &str) -> PathBuf {
    data_dir.join("uploads").join(sanitize_component(team_id))
}

/// A file name that is safe on Windows and cannot climb out of the uploads folder.
pub fn safe_file_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("").trim();
    let cleaned: String = base
        .chars()
        .map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim_matches(|c: char| c == '.' || c == ' ');
    if cleaned.is_empty() {
        return "fil".into();
    }
    let chars: Vec<char> = cleaned.chars().collect();
    if chars.len() > 120 {
        chars[chars.len() - 120..].iter().collect()
    } else {
        cleaned.to_string()
    }
}

fn sanitize_component(s: &str) -> String {
    let cleaned: String = s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    if cleaned.is_empty() {
        "team".into()
    } else {
        cleaned
    }
}

fn unique_path(dir: &Path, name: &str, ts: i64) -> PathBuf {
    let mut candidate = dir.join(format!("{ts}-{name}"));
    let mut n = 2;
    while candidate.exists() {
        candidate = dir.join(format!("{ts}-{n}-{name}"));
        n += 1;
    }
    candidate
}

fn absolute(p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir().map(|d| d.join(p)).unwrap_or_else(|_| p.to_path_buf())
    }
}

/// Copies one file the owner picked into the team's uploads folder and returns its
/// absolute path.
pub fn copy_file(data_dir: &Path, team_id: &str, source: &Path) -> Result<PathBuf> {
    let meta = std::fs::metadata(source).with_context(|| format!("Filen finns inte: {}", source.display()))?;
    if !meta.is_file() {
        bail!("{} är inte en fil", source.display());
    }
    if meta.len() > MAX_UPLOAD_BYTES {
        bail!("Filen är för stor (max 50 MB)");
    }
    let name = safe_file_name(&source.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
    let dir = uploads_dir(data_dir, team_id);
    std::fs::create_dir_all(&dir).with_context(|| format!("Kunde inte skapa mappen {}", dir.display()))?;
    let dest = unique_path(&dir, &name, crate::model::now_ms());
    std::fs::copy(source, &dest).with_context(|| format!("Kunde inte kopiera {}", source.display()))?;
    Ok(absolute(&dest))
}

/// Saves bytes uploaded from the phone into the team's uploads folder and returns its
/// absolute path.
pub fn save_bytes(data_dir: &Path, team_id: &str, file_name: &str, bytes: &[u8]) -> Result<PathBuf> {
    if bytes.len() as u64 > MAX_UPLOAD_BYTES {
        bail!("Filen är för stor (max 50 MB)");
    }
    let name = safe_file_name(file_name);
    let dir = uploads_dir(data_dir, team_id);
    std::fs::create_dir_all(&dir).with_context(|| format!("Kunde inte skapa mappen {}", dir.display()))?;
    let dest = unique_path(&dir, &name, crate::model::now_ms());
    std::fs::write(&dest, bytes).with_context(|| format!("Kunde inte spara {}", dest.display()))?;
    Ok(absolute(&dest))
}

/// True when `path` points at a stored upload under `<data_dir>/uploads`.
pub fn is_stored_upload(data_dir: &Path, path: &Path) -> bool {
    let root = absolute(&uploads_root(data_dir));
    let mut clean = PathBuf::new();
    for c in absolute(path).components() {
        match c {
            Component::ParentDir => {
                clean.pop();
            }
            Component::CurDir => {}
            other => clean.push(other.as_os_str()),
        }
    }
    clean.starts_with(root)
}

/// The phone attaches the absolute path returned by this conversation's upload.
pub fn check_attachment(data_dir: &Path, team: &str, path: &Path) -> Result<()> {
    let dir = absolute(&uploads_dir(data_dir, team));
    if !path.is_absolute() || path.parent() != Some(&dir) || !is_stored_upload(data_dir, path) {
        bail!("Filen hör inte till det här samtalet.");
    }
    let file = std::fs::symlink_metadata(path).context("Filen finns inte")?;
    if !file.is_file() || file.len() > MAX_UPLOAD_BYTES {
        bail!("Ogiltig bilaga.");
    }
    let folder = dir.canonicalize()?;
    let root = uploads_root(data_dir).canonicalize()?;
    if folder.parent() != Some(&root) || path.canonicalize()?.parent() != Some(&folder) {
        bail!("Filen hör inte till det här samtalet.");
    }
    Ok(())
}

fn uploads_root(data_dir: &Path) -> PathBuf {
    data_dir.join("uploads")
}

/// The message text the lead gets: the owner's text plus one `Bifogad fil:` line per file.
pub fn with_attachments(text: &str, files: &[PathBuf]) -> String {
    let mut out = text.trim_end().to_string();
    for f in files {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&format!("Bifogad fil: {}", absolute(f).display()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copied_file_lands_in_the_team_folder_with_timestamp_and_name() {
        let data = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        let file = src.path().join("mina anteckningar.txt");
        std::fs::write(&file, b"hej").unwrap();
        let stored = copy_file(data.path(), "team-1", &file).unwrap();
        assert!(stored.is_absolute());
        assert_eq!(stored.parent().unwrap(), uploads_dir(data.path(), "team-1"));
        let name = stored.file_name().unwrap().to_string_lossy().to_string();
        assert!(name.ends_with("-mina anteckningar.txt"), "{name}");
        let ts: i64 = name.split('-').next().unwrap().parse().unwrap();
        assert!(ts > 0);
        assert_eq!(std::fs::read(&stored).unwrap(), b"hej");
    }

    #[test]
    fn file_names_cannot_escape_the_uploads_folder() {
        assert_eq!(safe_file_name("../../secret.txt"), "secret.txt");
        assert_eq!(safe_file_name(r"C:\Windows\system.ini"), "system.ini");
        assert_eq!(safe_file_name(".."), "fil");
        assert_eq!(safe_file_name("a<b>c:d.txt"), "a_b_c_d.txt");
        // A crook in the team id cannot climb out either.
        let data = tempfile::tempdir().unwrap();
        let stored = save_bytes(data.path(), "../x", "a.txt", b"ok").unwrap();
        assert!(stored.starts_with(data.path().join("uploads")));
        assert!(is_stored_upload(data.path(), &stored));
        assert!(!is_stored_upload(data.path(), Path::new(r"C:\Windows\win.ini")));
        assert!(!is_stored_upload(data.path(), &data.path().join("uploads").join("..").join("jarvis.db")));
    }

    #[test]
    fn message_gets_one_absolute_bifogad_fil_line_per_file() {
        let data = tempfile::tempdir().unwrap();
        let a = save_bytes(data.path(), "t", "a.txt", b"a").unwrap();
        let b = save_bytes(data.path(), "t", "b.txt", b"b").unwrap();
        let msg = with_attachments("Läs de här", &[a.clone(), b.clone()]);
        let lines: Vec<&str> = msg.lines().collect();
        assert_eq!(lines[0], "Läs de här");
        assert_eq!(lines[1], format!("Bifogad fil: {}", a.display()));
        assert_eq!(lines[2], format!("Bifogad fil: {}", b.display()));
        assert!(Path::new(&a).is_absolute() && Path::new(&b).is_absolute());
        // Only files: no leading blank line.
        let only = with_attachments("", &[a.clone()]);
        assert_eq!(only, format!("Bifogad fil: {}", a.display()));
    }

    #[test]
    fn too_large_file_is_refused() {
        let data = tempfile::tempdir().unwrap();
        assert!(save_bytes(data.path(), "t", "big.bin", &vec![0u8; MAX_UPLOAD_BYTES as usize + 1]).is_err());
        let src = tempfile::tempdir().unwrap();
        let big = src.path().join("big.bin");
        std::fs::File::create(&big).unwrap().set_len(MAX_UPLOAD_BYTES + 1).unwrap();
        assert!(copy_file(data.path(), "t", &big).is_err());
    }
}
