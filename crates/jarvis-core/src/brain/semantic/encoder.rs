//! CPU-only sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2.
//! The caller supplies three pinned, local files. No tokenizer downloads or network calls.
mod unigram;
use anyhow::{anyhow, ensure, Context, Result};
use ort::{inputs, session::Session, value::TensorRef};
use sentencepiece_rs::SentencePieceProcessor;
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;

const WIDTH: usize = 384;
const MAX_TOKENS: usize = 128;
pub(super) type Embedding = [f32; WIDTH];

#[derive(Debug)]
pub(super) struct OutsideWindow;

impl std::fmt::Display for OutsideWindow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("text outside encoder window")
    }
}

impl std::error::Error for OutsideWindow {}

struct Pinned {
    name: &'static str,
    size: u64,
    hash: &'static str,
}

const RUNTIME: Pinned = Pinned {
    name: "onnxruntime.dll", size: 20_602_168,
    hash: "348c3d29d6995eee37e3451825eaddb7ea7400be3afda6ca2286b12bc775f042",
};
const VOCAB: Pinned = Pinned {
    name: "sentencepiece.bpe.model", size: 5_069_051,
    hash: "cfc8146abe2a0488e9e2a0c56de7952f7c11ab059eca145a0a727afce0db2865",
};
const MODEL: Pinned = Pinned {
    name: "minilm.onnx", size: 118_412_398,
    hash: "783fea82d71a58179b830a4dbd2d58447e640609e98eedf9ffa12622d375a672",
};
const FILES: [Pinned; 3] = [RUNTIME, VOCAB, MODEL];

/// Syntax only. Do not query a drive from the settings screen.
pub(crate) fn local_model_path(folder: &Path) -> bool {
    let Some(path) = folder.to_str() else { return false };
    let [drive, b':', b'\\' | b'/', ..] = path.as_bytes() else { return false };
    drive.is_ascii_alphabetic() && path[2..].split(['\\', '/']).all(|part|
        !part.contains([':', '\0']) && !part.ends_with(['.', ' ']))
}

/// Metadata only, for a background presence check. Never authorizes loading bytes.
pub fn semantic_files_present(folder: &Path) -> bool {
    use crate::storage::is_link_like;
    use std::fs::symlink_metadata;
    if !crate::brain::local_model_path(folder) { return false; }
    let drive = folder.as_os_str().as_encoded_bytes()[0];
    let root = [u16::from(drive), b':'.into(), b'\\'.into(), 0];
    // SAFETY: root is a nul-terminated drive root, live for the duration of this call.
    let kind = unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(root.as_ptr()) };
    if !matches!(kind, 2 | 3 | 5 | 6) { return false; } // removable, fixed, optical or RAM
    // Walk from the root to avoid following an ancestor junction to another drive.
    let ancestors: Vec<_> = folder.ancestors().collect();
    ancestors.iter().rev().all(|dir| symlink_metadata(dir).is_ok_and(|m| m.is_dir() && !is_link_like(&m)))
        && FILES.iter().all(|pin| symlink_metadata(folder.join(pin.name))
            .is_ok_and(|m| m.is_file() && m.len() == pin.size && !is_link_like(&m)))
}

/// Explicit opt-in only. Read one file at a time off the UI thread, without starting
/// the runtime. Opening the encoder later checks the bytes again before using them.
pub fn verify_semantic_model(folder: &Path) -> bool {
    semantic_files_present(folder)
        && FILES.iter().all(|pin| checked(&folder.join(pin.name), pin.size, pin.hash).is_ok())
}

pub(super) struct Encoder {
    tokenizer: SentencePieceProcessor,
    vocabulary: unigram::Unigram,
    session: Session,
}

// Keep the file open without write or delete sharing while the runtime loads.
// The model and tokenizer are constructed directly from the checked bytes.
fn checked(path: &Path, size: u64, hash: &str) -> Result<(File, Vec<u8>)> {
    let file = OpenOptions::new().read(true).share_mode(1).open(path)?;
    ensure!(file.metadata()?.len() == size, "unexpected file size");
    let mut bytes = Vec::with_capacity(usize::try_from(size)?);
    (&file).take(size + 1).read_to_end(&mut bytes)?;
    ensure!(format!("{:x}", Sha256::digest(&bytes)) == hash, "unexpected file contents");
    Ok((file, bytes))
}

// No padding: average the contextual token states and normalize to unit length.
fn pooled(frames: &[f32], count: usize) -> Result<Embedding> {
    ensure!((1..=MAX_TOKENS).contains(&count) && frames.len() == count * WIDTH, "invalid embedding shape");
    let mut v = [0.0; WIDTH];
    for frame in frames.as_chunks::<WIDTH>().0 {
        for (sum, &x) in v.iter_mut().zip(frame) { *sum += x; }
    }
    // Normalizing the sum cancels the division by the number of tokens.
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    ensure!(norm.is_finite() && norm > f32::EPSILON, "invalid embedding");
    for x in &mut v { *x /= norm; }
    Ok(v)
}

fn reported(error: impl std::fmt::Display) -> anyhow::Error { anyhow!("{error}") }

// ONNX Runtime allows a single environment per process. Keep that small
// handle alive when an idle worker drops its model, weights and tokenizer.
fn runtime(dll: &Path) -> Result<ort::environment::Environment> {
    use std::sync::Mutex;
    static HOST: Mutex<Option<ort::environment::Environment>> = Mutex::new(None);
    let mut slot = HOST.lock().map_err(|_| anyhow!("runtime initialization interrupted"))?;
    if let Some(env) = slot.as_ref() { return Ok(env.clone()); }
    let env = ort::init_from(dll).map_err(reported)?
        .with_name("anton").with_telemetry(false).build().map_err(reported)?;
    *slot = Some(env.clone());
    Ok(env)
}

impl Encoder {
    pub(super) fn open(folder: &Path) -> Result<Self> {
        ensure!(semantic_files_present(folder), "expected local model files");
        let dll = folder.join(RUNTIME.name);
        let (_guard, _) = checked(&dll, RUNTIME.size, RUNTIME.hash).context("runtime")?;
        let (_, vocab) = checked(&folder.join(VOCAB.name), VOCAB.size, VOCAB.hash).context("vocabulary")?;
        let tokenizer = SentencePieceProcessor::from_serialized_model(&vocab).map_err(reported)?;
        let vocabulary = unigram::Unigram::new(&tokenizer)?;
        let (_, model) = checked(&folder.join(MODEL.name), MODEL.size, MODEL.hash).context("encoder")?;
        let session = Session::builder(&runtime(&dll)?).map_err(reported)?
            .with_intra_threads(2).map_err(reported)?
            .with_intra_op_spinning(false).map_err(reported)?
            .commit_from_memory(&model).map_err(reported)?;
        Ok(Self { tokenizer, vocabulary, session })
    }

    fn tokens(&self, text: &str) -> Result<Vec<i64>> {
        ensure!(!text.trim().is_empty() && text.len() <= 2048, "expected a short message");
        let pieces = self.vocabulary.ids(&self.tokenizer, text)?;
        ensure!(!pieces.is_empty(), "tokenizer returned no pieces");
        if pieces.len() > MAX_TOKENS - 2 { return Err(OutsideWindow.into()); }
        // XLM-R reserves 0,1,2,3 for start, padding, end and unknown.
        // SentencePiece's ordinary pieces start at 3 and its unknown is 0.
        let mut ids = Vec::with_capacity(pieces.len() + 2);
        ids.push(0);
        for id in pieces { ids.push(if id == 0 { 3 } else { i64::try_from(id)? + 1 }); }
        ids.push(2);
        Ok(ids)
    }

    pub(super) fn encode(&mut self, text: &str) -> Result<Embedding> {
        let ids = self.tokens(text)?;
        let mask = vec![1_i64; ids.len()];
        let types = vec![0_i64; ids.len()];
        let shape = [1, ids.len()];
        let outputs = self.session.run(inputs![
            "input_ids" => TensorRef::from_array_view((shape, &ids[..])).map_err(reported)?,
            "attention_mask" => TensorRef::from_array_view((shape, &mask[..])).map_err(reported)?,
            "token_type_ids" => TensorRef::from_array_view((shape, &types[..])).map_err(reported)?,
        ]).map_err(reported)?;
        let (actual, values) = outputs.get("last_hidden_state").context("missing token states")?
            .try_extract_tensor::<f32>().map_err(reported)?;
        ensure!(actual.len() == 3 && actual[0] == 1 && actual[1] == i64::try_from(ids.len())?
            && actual[2] == i64::try_from(WIDTH)?, "unexpected output dimensions");
        pooled(values, ids.len())
    }
}

#[cfg(test)]
mod tests;
