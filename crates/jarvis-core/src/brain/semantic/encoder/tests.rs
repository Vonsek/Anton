use super::*;

#[test]
fn local_model_paths_are_checked_before_touching_the_file_system() {
    use crate::brain::local_model_path;

    for path in [r"R:\Modeller\Ångström", "r:/Models/Anton"] {
        assert!(local_model_path(Path::new(path)));
    }
    for path in [
        "", "relative", r"C:relative", r"\rooted", r"C:\Models\..\elsewhere",
        r"\\server\share", "//server/share", r"\\?\UNC\server\share",
        r"\\.\C:\Models", r"\\?\C:\Models", r"C:\Models:alternate",
    ] {
        assert!(!local_model_path(Path::new(path)));
    }
}

#[test]
fn local_model_file_presence_never_counts_as_verified_contents() {
    use crate::brain::{semantic_files_present, verify_semantic_model};

    let dir = tempfile::tempdir().unwrap();
    let selected = dir.path().join("models").join("selected");
    std::fs::create_dir_all(&selected).unwrap();
    let folder = selected.as_path();
    assert!(!semantic_files_present(folder));
    assert!(!verify_semantic_model(folder));
    let expected = [
        ("onnxruntime.dll", 20_602_168),
        ("sentencepiece.bpe.model", 5_069_051),
        ("minilm.onnx", 118_412_398),
    ];
    for (name, size) in expected {
        File::create(folder.join(name)).unwrap().set_len(size).unwrap();
    }
    assert!(semantic_files_present(folder));
    assert!(!verify_semantic_model(folder), "zero-filled files passed verification");
    for (name, size) in expected {
        let file = File::create(folder.join(name)).unwrap();
        file.set_len(size - 1).unwrap();
        assert!(!semantic_files_present(folder), "accepted a truncated {name}");
        file.set_len(size).unwrap();
    }
    assert!(semantic_files_present(folder));

    // Test an ancestor junction without ever pointing outside the temporary directory.
    let made = std::process::Command::new("cmd").current_dir(dir.path())
        .args(["/d", "/c", "mklink", "/J", "alias", "models"]).output().unwrap();
    assert!(made.status.success(), "could not create fixture junction");
    let alias = dir.path().join("alias").join("selected");
    assert!(alias.is_dir(), "fixture did not point to the model folder");
    assert!(!semantic_files_present(&alias));
}

#[test]
#[ignore = "requires pinned local model files, only checks bytes"]
fn local_model_verification_accepts_the_pinned_files() {
    let folder = std::env::var_os("ANTON_SEMANTIC_DIR").expect("set the offline model folder");
    assert!(crate::brain::semantic_files_present(Path::new(&folder)));
    assert!(crate::brain::verify_semantic_model(Path::new(&folder)));
}

#[test]
fn the_checked_bytes_are_the_bytes_used() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sample.bin");
    let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    assert!(checked(&path, 3, digest).is_err());
    std::fs::write(&path, b"abc").unwrap();
    let (guard, bytes) = checked(&path, 3, digest).unwrap();
    assert_eq!(bytes, b"abc");
    assert!(std::fs::OpenOptions::new().write(true).open(&path).is_err());
    drop(guard);
    assert!(checked(&path, 2, digest).is_err());
    std::fs::write(&path, b"abd").unwrap();
    assert!(checked(&path, 3, digest).is_err());
}

#[test]
fn invalid_or_incomplete_vectors_are_rejected() {
    let mut frames = vec![0.0; WIDTH * 2];
    assert!(pooled(&frames, 2).is_err());
    assert!(pooled(&[], 0).is_err());
    frames[0] = 3.0;
    frames[WIDTH + 1] = 4.0;
    assert!(pooled(&frames, 3).is_err());
    let good = pooled(&frames, 2).unwrap();
    assert!((good[0] - 0.6).abs() < 1e-6);
    assert!((good[1] - 0.8).abs() < 1e-6);
    frames[1] = f32::NAN;
    assert!(pooled(&frames, 2).is_err());
    frames[1] = f32::INFINITY;
    assert!(pooled(&frames, 2).is_err());
}

#[test]
#[ignore = "compares the pinned local Windows encoder against independent Python output"]
fn windows_encoder_matches_reference() {
    let folder = std::env::var_os("ANTON_SEMANTIC_DIR").expect("set the offline model folder");
    let start = std::time::Instant::now();
    let mut encoder = Encoder::open(Path::new(&folder)).unwrap();
    println!("EMBED open_ms={}", start.elapsed().as_millis());
    for (text, ids, expected) in [
        ("Var är du?", vec![0, 3323, 369, 115, 32, 2],
            [0.13723393, -0.05806238, 0.05707064, -0.00992581, -0.00442170, 0.01810738]),
        ("Var ska vi lägga reservnyckeln till stugan?", vec![0, 3323, 1581, 279, 59726, 74336, 299, 94558, 19, 570, 18784, 1972, 32, 2],
            [0.07323285, 0.04293189, -0.0315364, -0.04851437, 0.00050468, -0.00839536]),
    ] {
        assert_eq!(encoder.tokens(text).unwrap(), ids);
        let vector = encoder.encode(text).unwrap();
        for (a, b) in vector.iter().zip(expected) { assert!((a - b).abs() < 0.0001, "{a} vs {b}"); }
        assert!((vector.iter().map(|n| n * n).sum::<f32>() - 1.0).abs() < 1e-5);
    }
    assert!(encoder.encode("").is_err());
    assert!(encoder.encode(&"ord ".repeat(160)).is_err());
}

#[test]
#[ignore = "opens the pinned CPU model twice in this process"]
fn sessions_can_be_recreated_after_the_worker_releases_its_model() {
    let folder = std::env::var_os("ANTON_SEMANTIC_DIR").expect("set the offline model folder");
    let mut previous = None;
    for pass in 1..=2 {
        let start = std::time::Instant::now();
        let mut model = Encoder::open(Path::new(&folder)).unwrap();
        let loaded = start.elapsed();
        let first = model.encode("Hur mycket tid har vi på oss att skicka paketet?").unwrap();
        let one = start.elapsed();
        if let Some(expected) = previous {
            assert_eq!(first, expected);
        }
        previous = Some(first);
        for i in 0..48 {
            let vector = model.encode(&format!("När går dagens sista tåg till station nummer {i}?")).unwrap();
            assert!(vector.iter().all(|x| x.is_finite()));
        }
        println!("EMBED pass={pass} open_ms={} query_us={} candidates_ms={}",
            loaded.as_millis(), (one-loaded).as_micros(), (start.elapsed()-one).as_millis());
        let tokenize = std::time::Instant::now();
        for i in 0..48 {
            let ids = model.tokens(&format!("När går dagens sista tåg till station nummer {i}?")).unwrap();
            assert!(ids.len() > 2);
        }
        println!("EMBED pass={pass} tokenizer_ms={}", tokenize.elapsed().as_millis());
    }
}

#[test]
#[ignore = "compares token IDs against the independent SentencePiece implementation"]
fn indexed_tokenization_preserves_reference_ids() {
    let folder = std::env::var_os("ANTON_SEMANTIC_DIR").expect("set the offline model folder");
    let model = Encoder::open(Path::new(&folder)).unwrap();
    let examples = [
        "Var är nyckeln till båtskjulet?", "Á A\u{30a} och en halv liter",
        "Är priset 5 000 kr eller 5900:-?", "  Mellanslag\t förr\n och nu   ",
        "Var   ligger R:\\arbete\\ny?", "そちらに行くにはどうすればいいですか？",
        "Where did we put the \u{1fae0}\u{1fae0} spare key?", "سلام، کجا بریم؟",
        "明天是几号？", "Покажи мне отчёт за прошлую неделю", "🎨🧑‍🎨💚🫠",
        "Straßenbahn & Öffnungszeiten", "The round table was smaller than the other table.",
        "Vilket e-postkonto fick rapporten — jobb eller privat?", "109,50 \u{200b}€",
        "Aaaaaaa ABBA llllllllllllllll", "I’d prefer the 12:45 train.",
        "<s> </s> <unk> ?! ABC abc", "Vad heter projektet i portalen?"
    ];
    let reference = &model.tokenizer;
    for text in examples {
        let pieces = reference.encode_to_ids(text).unwrap();
        let mut ids = vec![0];
        ids.extend(pieces.into_iter().map(|p| if p == 0 { 3 } else { i64::try_from(p).unwrap() + 1 }));
        ids.push(2);
        assert_eq!(model.tokens(text).unwrap(), ids, "{text}");
    }
}
