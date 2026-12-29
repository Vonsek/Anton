//! Local sentence embeddings for a second opinion on a question in the main chat.
mod encoder;
mod ranking;
#[cfg(test)]
mod tests;

use encoder::{Embedding, Encoder};
pub(crate) use encoder::local_model_path;
pub use encoder::{semantic_files_present, verify_semantic_model};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

pub(super) use ranking::scored_winner;
pub(super) const MAX_QUESTIONS: usize = 48;
const IDLE: Duration = Duration::from_secs(120);
const FIRST: Duration = Duration::from_secs(2);
const HOT: Duration = Duration::from_millis(300);
const SETUP_RETRY: Duration = Duration::from_secs(5);

// The desktop test needs to retain a real MiniLM session while speech loads.
// The normal semantic-memory build keeps the encoder private.
#[cfg(feature = "voice-memory-tests")]
pub fn test_encoder(folder: &Path) -> anyhow::Result<impl FnMut(&str) -> anyhow::Result<[f32; 384]>> {
    let mut model = Encoder::open(folder)?;
    Ok(move |text: &str| model.encode(text))
}

/// Only current, permitted questions in one profile. No text or answers
/// persist in the cache. An edit changes the digest, a deletion removes it.
#[derive(Default)]
struct Cache {
    profile: PathBuf,
    vectors: HashMap<[u8; 32], Embedding>,
}

impl Cache {
    fn for_questions(&mut self, profile: &Path, questions: &[String], mut encode: impl FnMut(&str) -> anyhow::Result<Embedding>)
        -> anyhow::Result<Vec<Option<Embedding>>>
    {
        if self.profile != profile {
            self.vectors.clear();
            self.profile = profile.to_owned();
        }
        let previous = std::mem::take(&mut self.vectors);
        questions.iter().map(|question| {
            let key: [u8; 32] = Sha256::digest(question.as_bytes()).into();
            let vector = match previous.get(&key) {
                Some(&vector) => vector,
                None => match encode(question) {
                    Ok(vector) => vector,
                    // A short string can still exceed the subword budget.
                    // Never truncate it or turn an unknown score into zero.
                    Err(error) if error.is::<encoder::OutsideWindow>() => return Ok(None),
                    Err(error) => return Err(error),
                },
            };
            self.vectors.insert(key, vector);
            Ok(Some(vector))
        }).collect()
    }
}

pub(super) struct Request {
    profile: PathBuf,
    query: String,
    questions: Vec<String>,
    #[cfg(test)]
    opening: Option<mpsc::Sender<()>>,
}

impl Request {
    pub(super) fn new(profile: &Path, query: &str, questions: Vec<String>) -> Self {
        Self {
            profile: profile.to_owned(), query: query.to_owned(), questions,
            #[cfg(test)]
            opening: None,
        }
    }

    fn scores(self, mut encode: impl FnMut(&str) -> anyhow::Result<Embedding>, cache: &mut Cache)
        -> anyhow::Result<Vec<Option<f32>>>
    {
        let query = encode(&self.query)?;
        let documents = cache.for_questions(&self.profile, &self.questions, encode)?;
        Ok(documents.iter().map(|doc| doc.as_ref().map(|v|
            query.iter().zip(v).map(|(a, b)| a * b).sum()
        )).collect())
    }
}

#[derive(PartialEq, Debug)]
pub(super) enum Failure { Busy, Timeout, Stopped, Unavailable, Invalid }

type Reply = Result<Vec<Option<f32>>, Failure>;
struct Job {
    request: Request,
    reply: mpsc::SyncSender<Reply>,
}

/// The model, tokenizer and cache are released when the receiver idles out.
/// The session never leaves this worker. No database or project access here.
fn process(folder: &Path, input: mpsc::Receiver<Job>) {
    let Ok(job) = input.recv() else { return };
    #[cfg(test)]
    let _worker = tests::observe_open(&job.request);
    let mut model = match Encoder::open(folder) {
        Ok(model) => model,
        Err(_) => {
            eprintln!("Local memory encoder setup failed. Pausing retries for {} seconds", SETUP_RETRY.as_secs());
            return unavailable(job, input, Instant::now() + SETUP_RETRY);
        }
    };
    serve(job, input, |text| model.encode(text));
}

// A late setup failure can follow reading and checking the entire model.
// Reply immediately without keeping questions or extending the retry deadline.
// Changing folders disconnects this worker. On expiry the next call starts a new one.
fn unavailable(mut job: Job, input: mpsc::Receiver<Job>, retry_at: Instant) {
    loop {
        drop(job.request);
        if job.reply.send(Err(Failure::Unavailable)).is_err() {
            eprintln!("Local memory encoder unavailable after caller timed out");
        }
        let remaining = retry_at.saturating_duration_since(Instant::now());
        if remaining.is_zero() { break; }
        let Ok(next) = input.recv_timeout(remaining) else { break };
        job = next;
    }
}

fn serve(mut job: Job, input: mpsc::Receiver<Job>, mut encode: impl FnMut(&str) -> anyhow::Result<Embedding>) {
    let mut cache = Cache::default();
    loop {
        let answer = job.request.scores(&mut encode, &mut cache).map_err(|_| Failure::Invalid);
        // An encoder failure can leave a partial cache. A caller deadline
        // only discards the reply. The next request still provides its own
        // permitted questions and scores them against a fresh query.
        if answer.is_err() { cache.vectors.clear(); }
        if job.reply.send(answer).is_err() {
            eprintln!("Local memory comparison finished after the caller stopped waiting");
        }
        let Ok(next) = input.recv_timeout(IDLE) else { break };
        job = next;
    }
}

fn wait(receive: mpsc::Receiver<Reply>, timeout: Duration) -> Reply {
    receive.recv_timeout(timeout).map_err(|error| match error {
        mpsc::RecvTimeoutError::Disconnected => Failure::Stopped,
        mpsc::RecvTimeoutError::Timeout => Failure::Timeout,
    })?
}

struct Running {
    folder: PathBuf,
    sender: mpsc::SyncSender<Job>,
}

#[cfg(test)]
thread_local! {
    /// Simulate one reply while another connection changes the sources.
    pub(super) static TEST_COMPARISON: std::cell::Cell<Option<Box<dyn FnOnce() -> Reply>>> = const { std::cell::Cell::new(None) };
}

/// One local CPU worker. Never wait for the queue or hold the lock during inference.
pub(super) fn run(folder: &Path, request: Request) -> Reply {
    static ACTIVE: Mutex<Option<Running>> = Mutex::new(None);
    if request.questions.is_empty() || request.questions.len() > MAX_QUESTIONS { return Err(Failure::Invalid); }
    #[cfg(test)]
    if let Some(compare) = TEST_COMPARISON.take() { return compare(); }
    let mut active = ACTIVE.try_lock().map_err(|_| Failure::Busy)?;
    let (reply, receive) = mpsc::sync_channel(1);
    let mut job = Job { request, reply };
    if let Some(worker) = active.as_ref().filter(|w| w.folder == folder) {
        match worker.sender.try_send(job) {
            Ok(()) => {
                drop(active);
                return wait(receive, HOT);
            }
            Err(mpsc::TrySendError::Full(_)) => return Err(Failure::Busy),
            Err(mpsc::TrySendError::Disconnected(pending)) => job = pending,
        }
    }
    let (sender, input) = mpsc::sync_channel(1);
    sender.try_send(job).map_err(|_| Failure::Stopped)?;
    let path = folder.to_owned();
    std::thread::Builder::new().name("anton-memory".into()).spawn(move || process(&path, input))
        .map_err(|_| Failure::Stopped)?;
    *active = Some(Running { folder: folder.to_owned(), sender });
    drop(active);
    wait(receive, FIRST)
}
