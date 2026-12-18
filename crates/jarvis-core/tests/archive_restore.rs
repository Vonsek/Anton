//! Integration tests for safe archive + restore on a small dummy folder (task #39 step 2d).
//! Only synthetic test data is created, archived and restored.

use jarvis_core::archive::*;
use jarvis_core::paths::Paths;
use std::path::Path;
use std::process::Command;

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn make_dummy(source: &Path) {
    std::fs::create_dir_all(source.join("empty-folder")).unwrap();
    write(&source.join("top.txt"), b"hello dummy archive\n");
    write(&source.join("sub").join("data.bin"), &vec![0xABu8; 4096]);
    write(&source.join("sub").join("deep").join("note.txt"), b"nested note");
    write(&source.join("sub").join("zero.bin"), b"");
}

#[test]
fn archive_folder_copies_a_dummy_folder_with_a_hash_manifest() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("dummy");
    let archive = tmp.path().join("Jarvis").join("Archives").join("dummy");
    make_dummy(&source);
    let before: Vec<(String, Vec<u8>)> = vec![
        ("top.txt".into(), std::fs::read(source.join("top.txt")).unwrap()),
        ("sub/data.bin".into(), std::fs::read(source.join("sub").join("data.bin")).unwrap()),
    ];

    let report = archive_folder(&source, &archive).unwrap();
    assert!(report.verified, "archive is verified after copy");
    assert_eq!(report.files, 4);
    assert_eq!(report.empty_dirs, 1);
    assert_eq!(report.skipped_links, 0);
    assert_eq!(report.bytes, b"hello dummy archive\n".len() as u64 + 4096 + b"nested note".len() as u64);
    assert!(archive.join("payload").is_dir());
    assert!(archive.join("manifest.json").is_file());
    assert!(archive.join("manifest.sha256").is_file());

    let manifest: Manifest = serde_json::from_slice(&std::fs::read(archive.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest.version, ARCHIVE_VERSION);
    let paths: Vec<&str> = manifest.entries.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, vec!["sub/data.bin", "sub/deep/note.txt", "sub/zero.bin", "top.txt"]);
    for e in &manifest.entries {
        let file = archive.join("payload").join(e.path.replace('/', std::path::MAIN_SEPARATOR_STR));
        let bytes = std::fs::read(&file).unwrap();
        assert_eq!(bytes.len() as u64, e.bytes);
        assert_eq!(sha256_hex(&bytes), e.sha256, "hash for {}", e.path);
    }
    assert_eq!(manifest.empty_dirs, vec!["empty-folder".to_string()]);
    assert!(manifest.skipped_links.is_empty());

    let verify = verify_archive(&archive).unwrap();
    assert!(verify.ok, "problems: {:?}", verify.problems);
    assert_eq!(verify.files, 4);

    // The source is never modified or deleted.
    for (rel, bytes) in before {
        assert_eq!(std::fs::read(source.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR))).unwrap(), bytes);
    }
    assert!(source.join("empty-folder").is_dir());
    assert_eq!(std::fs::read(source.join("sub").join("zero.bin")).unwrap(), b"");
}

#[test]
fn restore_round_trips_the_dummy_folder_and_never_overwrites() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("dummy");
    let archive = tmp.path().join("Archives").join("dummy");
    let restore = tmp.path().join("restore").join("dummy");
    make_dummy(&source);

    archive_folder(&source, &archive).unwrap();
    let restored = restore_archive(&archive, &restore).unwrap();
    assert!(restored.verified);
    assert_eq!(restored.files, 4);
    assert_eq!(std::fs::read(restore.join("top.txt")).unwrap(), b"hello dummy archive\n");
    assert_eq!(std::fs::read(restore.join("sub").join("data.bin")).unwrap(), vec![0xABu8; 4096]);
    assert_eq!(std::fs::read(restore.join("sub").join("deep").join("note.txt")).unwrap(), b"nested note");
    assert!(restore.join("empty-folder").is_dir());

    // Never overwrite existing data: a non-empty restore target is refused, untouched.
    let occupied = tmp.path().join("occupied");
    write(&occupied.join("keep.txt"), b"keep me");
    assert!(restore_archive(&archive, &occupied).is_err());
    assert_eq!(std::fs::read(occupied.join("keep.txt")).unwrap(), b"keep me");
    assert_eq!(std::fs::read_dir(&occupied).unwrap().count(), 1);

    // An existing archive folder is refused and left intact.
    assert!(archive_folder(&source, &archive).is_err());
    assert!(verify_archive(&archive).unwrap().ok);
    // A destination inside the source is refused, and the source stays as it was.
    assert!(archive_folder(&source, &source.join("sub").join("archive-here")).is_err());
    assert!(!source.join("sub").join("archive-here").exists());
}

#[test]
fn corrupted_payload_is_detected_and_restore_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("dummy");
    let archive = tmp.path().join("Archives").join("dummy");
    let restore = tmp.path().join("restore");
    make_dummy(&source);
    archive_folder(&source, &archive).unwrap();

    let payload_file = archive.join("payload").join("sub").join("data.bin");
    let mut data = std::fs::read(&payload_file).unwrap();
    data[10] ^= 0xFF;
    std::fs::write(&payload_file, &data).unwrap();

    let verify = verify_archive(&archive).unwrap();
    assert!(!verify.ok);
    assert!(verify.problems.iter().any(|p| p.contains("sub/data.bin")), "problems: {:?}", verify.problems);
    assert!(restore_archive(&archive, &restore).is_err());
    assert!(!restore.exists(), "a refused restore creates nothing");
    assert_eq!(std::fs::read(source.join("top.txt")).unwrap(), b"hello dummy archive\n", "source untouched");
}

#[test]
fn tampered_manifest_and_missing_payload_are_detected() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("dummy");
    let archive = tmp.path().join("Archives").join("dummy");
    make_dummy(&source);
    archive_folder(&source, &archive).unwrap();

    // Missing payload file is a problem.
    let missing = archive.join("payload").join("top.txt");
    let saved = std::fs::read(&missing).unwrap();
    std::fs::remove_file(&missing).unwrap();
    let v = verify_archive(&archive).unwrap();
    assert!(!v.ok);
    assert!(v.problems.iter().any(|p| p.contains("top.txt")));
    std::fs::write(&missing, saved).unwrap();

    // Changing manifest.json without updating manifest.sha256 is detected.
    let manifest_path = archive.join("manifest.json");
    let mut text = std::fs::read_to_string(&manifest_path).unwrap();
    text.push(' ');
    std::fs::write(&manifest_path, text).unwrap();
    let v = verify_archive(&archive).unwrap();
    assert!(!v.ok);
    assert!(v.problems.iter().any(|p| p.to_lowercase().contains("manifest")));
    assert!(restore_archive(&archive, &tmp.path().join("restore")).is_err());
}

#[test]
fn unsafe_manifest_paths_are_refused_even_with_a_valid_manifest_hash() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("dummy");
    let archive = tmp.path().join("Archives").join("dummy");
    make_dummy(&source);
    archive_folder(&source, &archive).unwrap();

    let manifest_path = archive.join("manifest.json");
    let mut manifest: Manifest = serde_json::from_slice(&std::fs::read(&manifest_path).unwrap()).unwrap();
    manifest.entries.push(ArchiveEntry { path: "../escape.txt".into(), bytes: 4, sha256: sha256_hex(b"evil") });
    let bytes = serde_json::to_vec_pretty(&manifest).unwrap();
    std::fs::write(&manifest_path, &bytes).unwrap();
    std::fs::write(archive.join("manifest.sha256"), format!("{}  manifest.json\n", sha256_hex(&bytes))).unwrap();

    let v = verify_archive(&archive).unwrap();
    assert!(!v.ok, "path traversal entry must be a problem");
    assert!(v.problems.iter().any(|p| p.contains("../escape.txt")), "problems: {:?}", v.problems);
    let restore = tmp.path().join("restore");
    assert!(restore_archive(&archive, &restore).is_err());
    assert!(!tmp.path().join("escape.txt").exists());
    assert!(!restore.exists());
}

#[test]
fn archive_names_stay_in_the_archives_category() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = Paths::with_root(tmp.path());
    let dir = archive_dir_for(&paths, "dummy-1").unwrap();
    assert_eq!(dir, tmp.path().join("Archives").join("dummy-1"));
    assert!(paths.ensure_within(jarvis_core::paths::Category::Archives, &dir).is_ok());
    for bad in ["", "../x", "a/b", r"a\b", "a b", "NUL", &"x".repeat(65), ".."] {
        assert!(archive_dir_for(&paths, bad).is_err(), "accepted name {bad:?}");
    }
    assert!(archive_folder(&tmp.path().join("missing"), &tmp.path().join("Archives/x")).is_err());
}

#[test]
fn containment_helper_normalizes_drive_roots_and_components() {
    // Synthetic strings only; no filesystem access.
    assert!(is_filesystem_root(Path::new(r"K:\")));
    assert!(is_filesystem_root(Path::new(r"k:/")));
    assert!(!is_filesystem_root(Path::new(r"K:\dest")));
    assert!(paths_overlap(r"k:\", r"k:\dest"), "drive root contains a destination on that drive");
    assert!(paths_overlap(r"K:\dest", r"k:\"));
    assert!(paths_overlap(r"K:\Jarvis", r"k:/jarvis/sub"));
    assert!(paths_overlap(r"K:\a\b", r"K:\a"));
    assert!(paths_overlap(r"K:\a", r"K:\a"));
    assert!(!paths_overlap(r"K:\a", r"K:\ab"), "prefix by characters is not containment");
    assert!(!paths_overlap(r"K:\a", r"L:\a"));
    assert!(!paths_overlap(r"K:\Jarvis\Temp", r"K:\Jarvis\Tempx"));
}

#[cfg(windows)]
#[test]
fn filesystem_roots_are_rejected_without_touching_disk() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("dummy");
    make_dummy(&source);
    let archive = tmp.path().join("archive-on-root-test");
    assert!(archive_folder(Path::new(r"K:\"), &archive).is_err());
    assert!(!archive.exists(), "a drive root source creates nothing");
    assert!(archive_folder(&source, Path::new(r"K:\")).is_err());
    let not_archive = tmp.path().join("missing-archive");
    assert!(restore_archive(&not_archive, Path::new(r"K:\")).is_err());
}

#[test]
fn file_ancestor_is_rejected_before_creating_anything() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("dummy");
    make_dummy(&source);
    let blocker = tmp.path().join("blocker");
    std::fs::write(&blocker, b"file, not a folder").unwrap();

    let dest = blocker.join("child");
    assert!(archive_folder(&source, &dest).is_err());
    assert_eq!(std::fs::read(&blocker).unwrap(), b"file, not a folder");

    let archive = tmp.path().join("Archives").join("dummy");
    archive_folder(&source, &archive).unwrap();
    assert!(restore_archive(&archive, &blocker.join("restore")).is_err());
    assert_eq!(std::fs::read(&blocker).unwrap(), b"file, not a folder");
}

fn rewrite_manifest(archive: &Path, manifest: &Manifest) {
    let bytes = serde_json::to_vec_pretty(manifest).unwrap();
    std::fs::write(archive.join("manifest.json"), &bytes).unwrap();
    std::fs::write(archive.join("manifest.sha256"), format!("{}  manifest.json\n", sha256_hex(&bytes))).unwrap();
}

#[test]
fn archive_refuses_nesting_and_linked_ancestors_before_creating_folders() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("dummy");
    make_dummy(&source);
    let listing = |dir: &Path| -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
        v.sort();
        v
    };
    let before = listing(&source);

    // Destination inside the source, with a missing parent: refused and nothing is created.
    let nested = source.join("new").join("archive");
    assert!(archive_folder(&source, &nested).is_err());
    assert!(!source.join("new").exists(), "refused archive modified the source");
    assert_eq!(listing(&source), before);

    #[cfg(windows)]
    {
        let outside = tmp.path().join("outside-parent");
        std::fs::create_dir_all(&outside).unwrap();
        let linked_parent = tmp.path().join("linked-parent");
        let ok = Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&linked_parent).arg(&outside).output().unwrap();
        assert!(ok.status.success());
        let dest = linked_parent.join("archive");
        assert!(archive_folder(&source, &dest).is_err(), "linked ancestor must be refused");
        assert!(!outside.join("archive").exists(), "nothing was created through the junction");
        let _ = std::fs::remove_dir(&linked_parent);
    }
    assert_eq!(listing(&source), before, "source is unchanged");
}

#[test]
fn restore_enforces_containment_before_creating_folders() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("dummy");
    let archive = tmp.path().join("Archives").join("dummy");
    make_dummy(&source);
    archive_folder(&source, &archive).unwrap();

    // Destination inside the archive with missing parents: refused before any mkdir.
    let inside = archive.join("new").join("restore");
    assert!(restore_archive(&archive, &inside).is_err());
    assert!(!archive.join("new").exists(), "refused restore modified the archive");

    // Destination through a junction with missing parent.
    #[cfg(windows)]
    {
        let outside = tmp.path().join("outside-restore");
        std::fs::create_dir_all(&outside).unwrap();
        let linked_parent = tmp.path().join("linked-restore");
        let ok = Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&linked_parent).arg(&outside).output().unwrap();
        assert!(ok.status.success());
        let dest = linked_parent.join("new").join("restore");
        assert!(restore_archive(&archive, &dest).is_err());
        assert!(!outside.join("new").exists(), "nothing was restored through the junction");
        let _ = std::fs::remove_dir(&linked_parent);
    }
    assert!(verify_archive(&archive).unwrap().ok);
}

#[cfg(windows)]
#[test]
fn verify_checks_payload_components_before_hashing_anything() {
    let tmp = tempfile::tempdir().unwrap();

    // Case 1: payload itself is a junction to a copy outside the archive.
    let source = tmp.path().join("dummy");
    let archive = tmp.path().join("Archives").join("dummy");
    make_dummy(&source);
    archive_folder(&source, &archive).unwrap();
    let moved = tmp.path().join("outside-payload");
    std::fs::rename(archive.join("payload"), &moved).unwrap();
    let link = archive.join("payload");
    let ok = Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&link).arg(&moved).output().unwrap();
    assert!(ok.status.success());
    let v = verify_archive(&archive).unwrap();
    assert!(!v.ok, "junctioned payload must be flagged");
    assert!(v.problems.iter().any(|p| p.contains("payload")), "problems: {:?}", v.problems);
    assert_eq!(v.files, 0, "nothing was hashed through the payload junction");
    assert!(restore_archive(&archive, &tmp.path().join("restore")).is_err());
    assert_eq!(std::fs::read(moved.join("top.txt")).unwrap(), b"hello dummy archive\n");
    let _ = std::fs::remove_dir(&link);
    std::fs::rename(&moved, archive.join("payload")).unwrap();

    // Case 2: a nested folder inside payload is a junction to outside files.
    let source2 = tmp.path().join("dummy2");
    let archive2 = tmp.path().join("Archives").join("dummy2");
    make_dummy(&source2);
    archive_folder(&source2, &archive2).unwrap();
    let moved_sub = tmp.path().join("outside-sub");
    std::fs::rename(archive2.join("payload").join("sub"), &moved_sub).unwrap();
    // Change the outside file: if verify followed the junction it would hash/read it.
    std::fs::write(moved_sub.join("data.bin"), vec![0x11u8; 4096]).unwrap();
    let sub_link = archive2.join("payload").join("sub");
    let ok = Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&sub_link).arg(&moved_sub).output().unwrap();
    assert!(ok.status.success());
    let v = verify_archive(&archive2).unwrap();
    assert!(!v.ok);
    assert!(v.problems.iter().any(|p| p.contains("sub/data.bin")), "problems: {:?}", v.problems);
    assert!(v.problems.iter().any(|p| p.contains("sub/deep/note.txt")), "problems: {:?}", v.problems);
    assert_eq!(v.files, 1, "only top.txt (not through the junction) is counted");
    assert_eq!(std::fs::read(moved_sub.join("data.bin")).unwrap(), vec![0x11u8; 4096]);
    let _ = std::fs::remove_dir(&sub_link);
}

#[test]
fn verify_checks_empty_dirs_total_bytes_and_duplicates() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("dummy");
    let archive = tmp.path().join("Archives").join("dummy");
    make_dummy(&source);
    archive_folder(&source, &archive).unwrap();
    let original: Manifest = serde_json::from_slice(&std::fs::read(archive.join("manifest.json")).unwrap()).unwrap();
    let check = |manifest: &Manifest, needle: &str| {
        rewrite_manifest(&archive, manifest);
        let v = verify_archive(&archive).unwrap();
        assert!(!v.ok, "must be rejected: {needle}");
        assert!(v.problems.iter().any(|p| p.contains(needle)), "expected {needle:?} in {:?}", v.problems);
        assert!(restore_archive(&archive, &tmp.path().join("restore")).is_err());
        assert!(!tmp.path().join("restore").exists());
    };
    let mut m = original.clone();
    m.total_bytes += 1;
    check(&m, "total_bytes");

    let mut m = original.clone();
    m.empty_dirs.push("missing-dir".into());
    check(&m, "missing-dir");

    let mut m = original.clone();
    m.empty_dirs.push("sub".into());
    check(&m, "inte tom");

    let mut m = original.clone();
    m.empty_dirs.push("top.txt".into());
    check(&m, "både fil och tom mapp");

    let mut m = original.clone();
    m.empty_dirs.push("empty-folder".into());
    check(&m, "dubblett");

    let mut m = original.clone();
    m.entries.push(m.entries[0].clone());
    check(&m, "dubblett i manifestet");

    // Restoring the intact original still works afterwards.
    rewrite_manifest(&archive, &original);
    let restored = restore_archive(&archive, &tmp.path().join("restore-ok")).unwrap();
    assert!(restored.verified);
    for e in &restored.manifest.entries {
        let file = tmp.path().join("restore-ok").join(e.path.replace('/', std::path::MAIN_SEPARATOR_STR));
        assert_eq!(sha256_hex(&std::fs::read(&file).unwrap()), e.sha256, "restored hash for {}", e.path);
    }
}

#[cfg(windows)]
#[test]
fn junction_in_source_is_recorded_and_not_followed() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("dummy");
    let outside = tmp.path().join("outside");
    let archive = tmp.path().join("Archives").join("dummy");
    write(&source.join("real.txt"), b"real");
    write(&outside.join("secret.txt"), b"must not be archived");
    let link = source.join("linked");
    let ok = Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&link).arg(&outside).output().unwrap();
    assert!(ok.status.success(), "mklink /J failed: {}", String::from_utf8_lossy(&ok.stderr));

    let report = archive_folder(&source, &archive).unwrap();
    assert_eq!(report.files, 1);
    assert_eq!(report.skipped_links, 1);
    assert!(report.manifest.skipped_links.iter().any(|p| p == "linked"));
    assert!(!archive.join("payload").join("linked").exists());
    assert!(!archive.join("payload").join("linked").join("secret.txt").exists());
    assert!(outside.join("secret.txt").exists(), "link target is untouched");
    assert!(verify_archive(&archive).unwrap().ok);

    let restore = tmp.path().join("restore");
    let restored = restore_archive(&archive, &restore).unwrap();
    assert_eq!(restored.files, 1);
    assert_eq!(std::fs::read(restore.join("real.txt")).unwrap(), b"real");
    let _ = std::fs::remove_dir(&link);
}
