//! Talk to Anton: hold the voice key, speak, let go. The recording is turned into text on this
//! computer by default (free, no key needed) or by the cloud service picked in settings, and sent
//! to Anton. Swedish has a model of its own that writes while the owner talks; other languages
//! use whisper.cpp. Anton answers aloud with a Windows voice when "Läs upp svar" is on.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use jarvis_core::prefs::Prefs;
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

mod boost;
mod engine;
mod live;
pub mod phone;
pub mod words;

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Idle,
    Listening(Instant),
    Transcribing,
}

/// Energy VAD tuning for conversation mode. Frames are 20 ms; speech starts after 120 ms of
/// loudness, an utterance ends after 1.2 s of quiet (or a minute of speech). A shorter pause cuts off
/// someone who only takes a breath or looks for a word.
pub const VAD_FRAME_MS: u32 = 20;
pub const VAD_THRESHOLD: f32 = 0.02;
pub const VAD_SPEECH_MS: u32 = 120;
pub const VAD_PAUSE_MS: u32 = 1_200;
pub const VAD_MAX_MS: u32 = 60_000;
/// While Anton is reading a reply, only louder, sustained speech (the owner cutting in) stops it.
pub const INTERRUPT_THRESHOLD: f32 = 0.08;
pub const INTERRUPT_SPEECH_MS: u32 = 250;

/// A forgotten recording ends here and is turned into text. More sound than this is never kept.
const MAX_RECORDING_SECS: usize = 600;
/// Hands-free opens a lost microphone again this often and this many times.
const MIC_RETRY: Duration = Duration::from_secs(5);
const MIC_TRIES: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VadEvent {
    SpeechStart,
    SpeechEnd,
}

/// Pure energy-based voice activity detector with pause detection.
pub struct EnergyVad {
    threshold: f32,
    speech_ms: u32,
    pause_ms: u32,
    max_ms: u32,
    in_speech: bool,
    speech_run: u32,
    silence_run: u32,
    total_ms: u32,
    /// The last seconds of loudness, when the threshold follows the room.
    room: Option<VecDeque<f32>>,
}

impl EnergyVad {
    pub fn new(threshold: f32, speech_ms: u32, pause_ms: u32, max_ms: u32) -> Self {
        EnergyVad { threshold, speech_ms, pause_ms, max_ms, in_speech: false, speech_run: 0, silence_run: 0, total_ms: 0, room: None }
    }

    pub fn in_speech(&self) -> bool {
        self.in_speech
    }

    /// Lets the threshold follow the quietest moment of the last three seconds, so that a low voice
    /// is heard in a quiet room and a fan is not taken for speech.
    pub fn following_the_room(mut self) -> Self {
        self.room = Some(VecDeque::new());
        self
    }

    /// Feeds one frame's RMS level and length; returns SpeechStart/SpeechEnd when they happen.
    pub fn feed(&mut self, rms: f32, frame_ms: u32) -> Vec<VadEvent> {
        let mut events = Vec::new();
        if let Some(room) = &mut self.room {
            if room.len() == 150 {
                room.pop_front();
            }
            room.push_back(rms);
            let quietest = room.iter().copied().fold(f32::INFINITY, f32::min);
            self.threshold = (quietest * 3.5).clamp(0.008, 0.06);
        }
        let loud = rms >= self.threshold;
        if !self.in_speech {
            if loud {
                self.speech_run += frame_ms;
                if self.speech_run >= self.speech_ms {
                    self.in_speech = true;
                    self.silence_run = 0;
                    self.total_ms = self.speech_run;
                    events.push(VadEvent::SpeechStart);
                }
            } else {
                self.speech_run = 0;
            }
        } else {
            self.total_ms += frame_ms;
            if loud {
                self.silence_run = 0;
            } else {
                self.silence_run += frame_ms;
            }
            if self.silence_run >= self.pause_ms || self.total_ms >= self.max_ms {
                self.in_speech = false;
                self.speech_run = 0;
                self.silence_run = 0;
                self.total_ms = 0;
                events.push(VadEvent::SpeechEnd);
            }
        }
        events
    }
}

pub fn frame_rms(frame: &[f32]) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    (frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32).sqrt()
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChunkEvent {
    pub utterance: Option<Vec<f32>>,
}

/// Turns frames into complete utterances: keeps a short pre-roll so the first syllable is
/// included, then collects until the VAD hears a pause.
pub struct ConversationChunker {
    vad: EnergyVad,
    preroll: Vec<Vec<f32>>,
    preroll_max: usize,
    active: bool,
    utterance: Vec<f32>,
}

impl ConversationChunker {
    pub fn new(threshold: f32, speech_ms: u32, pause_ms: u32, max_ms: u32) -> Self {
        ConversationChunker {
            vad: EnergyVad::new(threshold, speech_ms, pause_ms, max_ms),
            preroll: Vec::new(),
            preroll_max: 10,
            active: false,
            utterance: Vec::new(),
        }
    }

    pub fn following_the_room(mut self) -> Self {
        self.vad = self.vad.following_the_room();
        self
    }

    pub fn reset(&mut self) {
        let (t, s, p, m) = (self.vad.threshold, self.vad.speech_ms, self.vad.pause_ms, self.vad.max_ms);
        let room = self.vad.room.take();
        *self = Self::new(t, s, p, m);
        self.vad.room = room;
    }

    /// Ends the utterance under way, if there is one, and starts over.
    fn cut(&mut self) -> Option<Vec<f32>> {
        let said = self.active.then(|| std::mem::take(&mut self.utterance));
        self.reset();
        said
    }

    pub fn push_frame(&mut self, frame: &[f32], frame_ms: u32) -> ChunkEvent {
        let events = self.vad.feed(frame_rms(frame), frame_ms);
        let started = events.contains(&VadEvent::SpeechStart);
        let ended = events.contains(&VadEvent::SpeechEnd);
        if started {
            self.active = true;
            self.utterance.clear();
            for f in self.preroll.drain(..) {
                self.utterance.extend_from_slice(&f);
            }
        }
        if self.active {
            self.utterance.extend_from_slice(frame);
        }
        let mut utterance = None;
        if ended {
            self.active = false;
            utterance = Some(std::mem::take(&mut self.utterance));
        }
        if !self.active && !started && utterance.is_none() {
            if self.preroll.len() == self.preroll_max {
                self.preroll.remove(0);
            }
            self.preroll.push(frame.to_vec());
        }
        ChunkEvent { utterance }
    }
}

/// Longest queue of conversation utterances waiting for the single local Whisper job.
pub const MAX_CONV_QUEUE: usize = 4;

/// Serializes conversation transcriptions: one Whisper job at a time, a bounded queue, and
/// a generation counter so results from a stopped or restarted session are marked stale.
#[derive(Default)]
pub struct ConvQueue {
    generation: u64,
    active: Option<u64>,
    jobs: VecDeque<Job>,
}

/// A recording for voice mode to read.
#[derive(Debug, PartialEq)]
pub struct Job {
    wav: Vec<u8>,
    /// The text waits in the writing field of this chat and is never sent by itself.
    keep: Option<String>,
}

impl ConvQueue {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub fn enqueue(&mut self, wav: Vec<u8>) {
        self.add(Job { wav, keep: None });
    }

    /// Gives the job that had to leave a full queue. Speech goes before what the owner asked to read again.
    fn add(&mut self, job: Job) -> Option<Job> {
        let full = self.jobs.len() >= MAX_CONV_QUEUE;
        let oldest = self.jobs.iter().position(|job| job.keep.is_none()).unwrap_or(0);
        let left = if full { self.jobs.remove(oldest) } else { None };
        self.jobs.push_back(job);
        left
    }

    pub fn queued(&self) -> usize {
        self.jobs.len()
    }

    /// Hands out the next job only when none is running, with the session generation it
    /// belongs to.
    pub fn next_job(&mut self) -> Option<(u64, Job)> {
        if self.active.is_some() {
            return None;
        }
        let job = self.jobs.pop_front()?;
        self.active = Some(self.generation);
        Some((self.generation, job))
    }

    /// Marks the active job finished. Returns false when its result belongs to a session
    /// that was stopped or replaced and must be dropped.
    pub fn finish(&mut self, generation: u64) -> bool {
        if self.active == Some(generation) {
            self.active = None;
        }
        generation == self.generation
    }

    /// Stops accepting old work: queued jobs are dropped, the generation changes and any
    /// running job's result becomes stale (but still keeps the single worker slot busy
    /// until it finishes, so two Whispers never run at once).
    pub fn cancel_all(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.jobs.clear();
    }
}

/// A clicked recording also ends after this long without a sound. A forgotten microphone would
/// otherwise hold back updates.
const QUIET: Duration = Duration::from_secs(2 * 60);

type Failed = Arc<Mutex<Option<Arc<Vec<u8>>>>>;

/// An empty recording gives the same answer every time, so it is not kept.
fn keep_failed(failed: &Failed, result: &Result<String, String>, wav: Vec<u8>) {
    if result.as_ref().is_err_and(|e| e != NOTHING_HEARD) {
        *failed.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(wav));
    }
}

/// Reads a recording. When that fails, also with a panic, it is kept for another try.
fn read_recording(failed: &Failed, wav: Vec<u8>, read: impl FnOnce(&[u8]) -> Result<String, String>) -> Result<String, String> {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read(&wav)))
        .unwrap_or_else(|_| Err("Försöket avbröts oväntat.".into()));
    keep_failed(failed, &result, wav);
    result
}

/// Where an open microphone puts what it hears. Each opening gets a new one, so an earlier
/// microphone that is still being closed adds nothing.
#[derive(Default)]
struct Sound {
    samples: Arc<Mutex<Vec<f32>>>,
    level: Arc<Mutex<f32>>,
    lost: Arc<Mutex<Option<String>>>,
    hands_free: bool,
}

/// Gives the sample rate. The stream has to stay on the thread that opened it.
type OpenMic = fn(Sound) -> Result<(u32, Option<cpal::Stream>), String>;

pub struct Voice {
    pub phase: Phase,
    samples: Arc<Mutex<Vec<f32>>>,
    rate: u32,
    /// The microphone closes when this is dropped.
    mic: Option<Sender<()>>,
    /// Windows opens the microphone, and the answer comes here.
    opening: Option<Receiver<Result<u32, String>>>,
    /// Why the open microphone stopped. Windows ends the recording for good after an error.
    lost: Arc<Mutex<Option<String>>>,
    open: OpenMic,
    /// Attempts to open a lost microphone since it last gave sound, and when the last one was.
    mic_tries: u32,
    mic_tried: Option<Instant>,
    /// Finished transcriptions (or errors) waiting for the UI.
    pub results: Arc<Mutex<Vec<Result<String, String>>>>,
    /// The recording behind the newest error, so the owner can try again without repeating it.
    failed: Failed,
    speaker: Option<std::process::Child>,
    /// Loudness of the last chunk, 0..1, for the listening ring.
    pub level: Arc<Mutex<f32>>,
    conversation: bool,
    conv_pending: Vec<f32>,
    chunker: ConversationChunker,
    /// Continuous loud input belongs to one spoken reply only.
    interrupt_run_ms: u32,
    conv_jobs: ConvQueue,
    conv_in_flight: Option<(u64, Arc<Mutex<Option<Result<String, String>>>>)>,
    /// What is being read now, when its text is for the writing field of this chat and never sent by itself.
    again: Option<(Arc<Vec<u8>>, String)>,
    /// That chat, for the result that comes next.
    kept_for: Option<String>,
    /// Such recordings that were not read before the owner turned to something else.
    unread: Vec<(Arc<Vec<u8>>, String)>,
    /// Writes while the owner talks, when the model can.
    follow: Option<live::Follow>,
    /// What starts to write once the microphone is open.
    reader: Option<live::OwnReader>,
    /// When something was last heard.
    loud: Instant,
    /// The text at the last look. New words are sound too, however low the voice is.
    read: String,
}

impl Default for Voice {
    fn default() -> Self {
        Voice {
            phase: Phase::Idle,
            samples: Arc::default(),
            rate: 16_000,
            mic: None,
            opening: None,
            lost: Arc::default(),
            open: open_microphone,
            mic_tries: 0,
            mic_tried: None,
            results: Arc::default(),
            failed: Arc::default(),
            speaker: None,
            level: Arc::default(),
            conversation: false,
            conv_pending: Vec::new(),
            chunker: ConversationChunker::new(VAD_THRESHOLD, VAD_SPEECH_MS, VAD_PAUSE_MS, VAD_MAX_MS).following_the_room(),
            interrupt_run_ms: 0,
            conv_jobs: ConvQueue::new(),
            conv_in_flight: None,
            again: None,
            kept_for: None,
            unread: Vec::new(),
            follow: None,
            reader: None,
            loud: Instant::now(),
            read: String::new(),
        }
    }
}

impl Voice {
    /// The phase says that Anton listens once he does, see `poll_mic`.
    /// `reader` from `live_reader` writes along while the owner talks.
    pub fn start(&mut self, reader: Option<live::OwnReader>) {
        if !self.is_idle() {
            return;
        }
        self.stop_speaking();
        self.reader = reader;
        self.open_mic();
    }

    fn listen(&mut self, reader: Option<live::OwnReader>) {
        let (results, failed, rate) = (self.results.clone(), self.failed.clone(), self.rate);
        self.follow = reader.map(|reader| live::Follow::start(self.samples.clone(), rate, reader, move |text, sound| {
            let text = text.and_then(|t| if t.is_empty() { Err(NOTHING_HEARD.into()) } else { Ok(t) });
            if text.is_err() {
                keep_failed(&failed, &text, wav_16k(&sound, rate));
            }
            results.lock().unwrap().push(text);
        }));
        self.loud = Instant::now();
        self.phase = Phase::Listening(self.loud);
    }

    /// A recording without a microphone. Every reading gives `said`.
    #[cfg(test)]
    pub fn pretend(&mut self, said: &'static str) {
        self.samples = Arc::new(Mutex::new(vec![0.2; 16_000]));
        self.lost = Arc::default();
        self.listen(Some(Box::new(move |_| Ok(said.into()))));
        self.phase = Phase::Listening(Instant::now() - Duration::from_secs(1));
    }

    /// Voice mode without a microphone, where `said` has just been read.
    #[cfg(test)]
    pub fn pretend_voice_mode(&mut self, said: &str) {
        self.samples = Arc::default();
        self.conversation = true;
        self.phase = Phase::Listening(Instant::now());
        self.results.lock().unwrap().push(Ok(said.into()));
    }

    #[cfg(test)]
    pub fn lose_the_microphone(&self) {
        *self.lost.lock().unwrap() = Some("Mikrofonen: borta".into());
    }

    /// Nothing has been said for so long that the owner must have forgotten the microphone.
    pub fn forgotten(&mut self) -> bool {
        if self.conversation || !matches!(self.phase, Phase::Listening(_)) {
            return false;
        }
        let heard = self.heard();
        if heard != self.read || *self.level.lock().unwrap() > 0.02 {
            self.read = heard;
            self.loud = Instant::now();
        }
        self.loud.elapsed() >= QUIET
    }

    /// What went wrong while the owner talks. Told once for each recording.
    pub fn trouble(&self) -> Option<String> {
        self.follow.as_ref().and_then(live::Follow::trouble)
    }

    /// The program closes: nothing more is recorded, and the last words are read while the rest
    /// closes. False when there are none to wait for.
    pub fn close_microphone(&mut self) -> bool {
        (self.mic, self.opening) = (None, None);
        if let Some(follow) = &self.follow {
            follow.finish();
            self.phase = Phase::Transcribing;
        }
        !self.conversation && self.phase == Phase::Transcribing
    }

    /// The whole text after `close_microphone`, once it has been read.
    pub fn last_words(&mut self) -> Option<Result<String, String>> {
        self.results.lock().unwrap_or_else(|e| e.into_inner()).pop()
    }

    /// What has been heard so far of the recording that is going on.
    pub fn heard(&self) -> String {
        self.follow.as_ref().map(live::Follow::text).unwrap_or_default()
    }

    /// Nothing is recorded or read, and no microphone is being opened.
    pub fn is_idle(&self) -> bool {
        self.phase == Phase::Idle && self.opening.is_none()
    }

    /// On a thread of its own, because Windows can need a second or more and the window would stand still.
    fn open_mic(&mut self) {
        let sound = Sound { hands_free: self.conversation, ..Sound::default() };
        (self.samples, self.level, self.lost) = (sound.samples.clone(), sound.level.clone(), sound.lost.clone());
        let ((opened, opening), (mic, closed)) = (channel(), channel::<()>());
        let open = self.open;
        let thread = std::thread::Builder::new().name("anton-microphone".into()).spawn(move || match open(sound) {
            Ok((rate, stream)) => {
                // Both ends are gone if the owner changed his mind before it was open.
                if opened.send(Ok(rate)).is_ok() { let _ = closed.recv(); }
                drop(stream);
            }
            Err(e) => { let _ = opened.send(Err(e)); }
        });
        if let Err(e) = thread { eprintln!("mic: {e}"); }
        (self.mic, self.opening) = (Some(mic), Some(opening));
    }

    /// Takes the answer from Windows when it comes. An error means that nothing was started. When
    /// hands-free only wanted its lost microphone back, it goes on trying instead.
    pub fn poll_mic(&mut self) -> Result<(), String> {
        let Some(opening) = &self.opening else { return Ok(()) };
        let answer = match opening.try_recv() {
            Err(TryRecvError::Empty) => return Ok(()),
            Err(TryRecvError::Disconnected) => Err("Försöket avbröts oväntat.".into()),
            Ok(answer) => answer,
        };
        self.opening = None;
        match answer {
            Ok(rate) => {
                self.rate = rate;
                if self.phase == Phase::Idle {
                    if self.conversation { self.phase = Phase::Listening(Instant::now()); } else {
                        // Its rate is only known now.
                        let reader = self.reader.take();
                        self.listen(reader);
                    }
                }
                Ok(())
            }
            Err(e) if self.phase == Phase::Idle => {
                // A recording to read again can already wait for voice mode.
                if self.conversation { self.cancel_input(); }
                (self.mic, self.reader) = (None, None);
                Err(e)
            }
            Err(e) => {
                *self.lost.lock().unwrap() = Some(e);
                Ok(())
            }
        }
    }

    /// Why the microphone stopped by itself, if it did.
    pub fn microphone_lost(&self) -> Option<String> {
        self.lost.lock().unwrap().clone()
    }

    /// A held recording that must end now: it is as long as it may be, or the microphone is gone.
    pub fn recording_over(&self) -> bool {
        // A shorter one than this is thrown away as a slip on the key.
        !self.conversation && matches!(self.phase, Phase::Listening(at) if at.elapsed().as_secs_f32() >= 0.4)
            && (self.microphone_lost().is_some() || self.samples.lock().unwrap().len() >= recording_limit(self.rate))
    }

    /// Why hands-free cannot go on. Everything that was said before is read first.
    pub fn microphone_gone(&self) -> Option<String> {
        let read = self.conv_in_flight.is_none() && self.conv_jobs.queued() == 0 && self.results.lock().unwrap().is_empty();
        if self.conversation && self.mic_tries >= MIC_TRIES && read { self.microphone_lost() } else { None }
    }

    /// Keeps what was being said when the microphone went away, and tries to open it again.
    fn reopen_mic(&mut self) {
        if self.mic_tries == 0 {
            self.mic = None;
            self.level = Arc::default();
            self.conv_pending.clear();
            if let Some(said) = self.chunker.cut() {
                // Half a sentence can mean something else, so the owner sees it first.
                self.queue(wav_16k(&said, self.rate), Some(jarvis_core::assistant::ID.into()));
            }
        }
        if self.opening.is_some() || self.mic_tries >= MIC_TRIES || self.mic_tried.is_some_and(|at| at.elapsed() < MIC_RETRY) {
            return;
        }
        self.mic_tries += 1;
        self.mic_tried = Some(Instant::now());
        self.open_mic();
    }

    pub fn is_conversation(&self) -> bool {
        self.conversation
    }

    /// Hands-free mode: keep the microphone open and let the VAD find utterances.
    pub fn start_conversation(&mut self) -> Result<(), String> {
        if self.conversation {
            return Ok(());
        }
        if !self.is_idle() {
            return Err("Prata med Anton pågår redan.".into());
        }
        self.stop_speaking();
        self.conv_pending.clear();
        self.chunker.reset();
        self.conv_jobs.cancel_all();
        // Set first, since it decides which sound is kept when there is too much of it.
        self.conversation = true;
        self.open_mic();
        self.mic_tries = 0;
        self.mic_tried = None;
        Ok(())
    }

    pub fn stop_conversation(&mut self) {
        if self.conversation {
            self.cancel_input();
        }
    }

    /// Discard audio without transcribing. A worker already in flight owns
    /// the old result queue and cannot publish into a later session.
    pub(crate) fn cancel_input(&mut self) {
        if !self.conversation && self.is_idle() {
            return;
        }
        (self.mic, self.opening) = (None, None);
        (self.reader, self.follow) = (None, None);
        self.kept_for = None;
        self.unread.extend(self.again.take());
        self.samples = Arc::default();
        self.results = Arc::default();
        self.failed = Arc::default();
        self.level = Arc::default();
        self.phase = Phase::Idle;
        if self.conversation {
            self.conversation = false;
            let waiting = self.conv_jobs.jobs.drain(..).filter_map(|job| Some((Arc::new(job.wav), job.keep?)));
            self.unread.extend(waiting);
            self.conv_jobs.cancel_all();
            self.conv_pending.clear();
            self.chunker.reset();
            self.stop_speaking();
        }
    }

    /// Collects the single finished conversation transcription, if any. Results from a
    /// stopped or restarted session are dropped. One at a time, so that `kept_for` is about the right one.
    fn poll_conv_results(&mut self) {
        if !self.results.lock().unwrap().is_empty() {
            return;
        }
        let ready = self
            .conv_in_flight
            .as_ref()
            .and_then(|(_, slot)| slot.lock().ok().and_then(|mut g| g.take()));
        if let Some(result) = ready {
            let gen = self.conv_in_flight.take().map(|(g, _)| g).unwrap_or(0);
            let wanted = self.conv_jobs.finish(gen) && self.conversation;
            if wanted {
                self.kept_for = self.again.take().map(|(_, chat)| chat);
                self.results.lock().unwrap().push(result);
            }
        }
    }

    fn queue(&mut self, wav: Vec<u8>, keep: Option<String>) {
        if let Some(Job { wav, keep: Some(chat) }) = self.conv_jobs.add(Job { wav, keep }) {
            self.unread.push((Arc::new(wav), chat));
        }
    }

    fn next_conv_job(&mut self) -> Option<(u64, Vec<u8>)> {
        let (gen, Job { wav, keep }) = self.conv_jobs.next_job()?;
        self.again = keep.map(|chat| (Arc::new(wav.clone()), chat));
        Some((gen, wav))
    }

    /// Starts the next queued utterance only when the previous Whisper job is done, so
    /// at most one local transcription runs at a time.
    fn pump_conv_queue(
        &mut self,
        prefs: &Prefs,
        data_dir: &Path,
        sup: Option<jarvis_core::supervisor::Supervisor>,
    ) {
        if self.conv_in_flight.is_some() {
            return;
        }
        let Some((gen, wav)) = self.next_conv_job() else { return };
        let slot: Arc<Mutex<Option<Result<String, String>>>> = Arc::new(Mutex::new(None));
        let out = slot.clone();
        let prefs = prefs.clone();
        let data_dir = data_dir.to_path_buf();
        let failed = self.failed.clone();
        std::thread::spawn(move || {
            // Conversation mode always transcribes locally under a JobClass::Whisper lease.
            let r = read_recording(&failed, wav, |wav| transcribe_conversation_local_with_sup(sup.as_ref(), &data_dir, &prefs, wav));
            if let Ok(mut g) = out.lock() {
                *g = Some(r);
            }
        });
        self.conv_in_flight = Some((gen, slot));
    }

    /// Called every frame in conversation mode. Drains the new microphone samples, feeds the
    /// VAD, queues each finished utterance for the single background Whisper worker and
    /// returns true when the owner spoke over Anton (the reply was stopped).
    pub fn tick_conversation_with_sup(
        &mut self,
        prefs: &Prefs,
        data_dir: &Path,
        sup: Option<jarvis_core::supervisor::Supervisor>,
    ) -> bool {
        if !self.conversation {
            return false;
        }
        self.poll_conv_results();
        // Asked first, so that the last sound before it is in the samples below.
        let lost = self.microphone_lost().is_some();
        // Its rate is not known before it is open.
        let fresh = if self.opening.is_some() { Vec::new() } else { std::mem::take(&mut *self.samples.lock().unwrap()) };
        if !fresh.is_empty() {
            self.mic_tries = 0;
        }
        self.conv_pending.extend_from_slice(&fresh);
        let frame_len = ((self.rate as usize) * (VAD_FRAME_MS as usize) / 1000).max(1);
        let mut interrupted = false;
        let mut finished: Vec<Vec<f32>> = Vec::new();
        let mut pos = 0;
        while pos + frame_len <= self.conv_pending.len() {
            let frame: Vec<f32> = self.conv_pending[pos..pos + frame_len].to_vec();
            pos += frame_len;
            if self.speaker_active() {
                // Ignore Anton's own voice unless the owner clearly and steadily speaks over it.
                if frame_rms(&frame) >= INTERRUPT_THRESHOLD {
                    self.interrupt_run_ms += VAD_FRAME_MS;
                    if self.interrupt_run_ms >= INTERRUPT_SPEECH_MS {
                        self.stop_speaking();
                        self.chunker.reset();
                        interrupted = true;
                    }
                } else {
                    self.interrupt_run_ms = 0;
                }
                continue;
            }
            let ev = self.chunker.push_frame(&frame, VAD_FRAME_MS);
            if let Some(utt) = ev.utterance {
                if utt.len() >= (self.rate as usize / 10).max(1) {
                    finished.push(utt);
                }
            }
        }
        if pos > 0 {
            self.conv_pending.drain(..pos);
        }
        for utt in finished {
            self.queue(wav_16k(&utt, self.rate), None);
        }
        if lost {
            self.reopen_mic();
        }
        self.poll_conv_results();
        self.pump_conv_queue(prefs, data_dir, sup);
        interrupted
    }

    pub(crate) fn speaker_active(&mut self) -> bool {
        if let Some(c) = self.speaker.as_mut() {
            if matches!(c.try_wait(), Ok(None)) {
                return true;
            }
            self.speaker = None;
            self.interrupt_run_ms = 0;
        }
        false
    }

    /// Stops recording and transcribes in the background. Short taps (< 0.4 s) are dropped, and so
    /// is one that ended before the microphone was open.
    pub fn finish_with_sup(
        &mut self,
        prefs: Prefs,
        key: Option<String>,
        data_dir: PathBuf,
        sup: Option<jarvis_core::supervisor::Supervisor>,
    ) {
        if self.conversation {
            return;
        }
        if self.opening.is_some() {
            self.cancel_input();
            return;
        }
        let Phase::Listening(started) = self.phase else { return };
        if started.elapsed().as_secs_f32() < 0.4 {
            self.cancel_input();
            return;
        }
        self.mic = None;
        self.level = Arc::default();
        self.phase = Phase::Transcribing;
        if let Some(follow) = &self.follow {
            follow.finish();
            return;
        }
        let samples = std::mem::take(&mut *self.samples.lock().unwrap());
        self.transcribe(wav_16k(&samples, self.rate), prefs, key, data_dir, sup);
    }

    fn transcribe(
        &mut self,
        wav: Vec<u8>,
        prefs: Prefs,
        key: Option<String>,
        data_dir: PathBuf,
        sup: Option<jarvis_core::supervisor::Supervisor>,
    ) {
        self.phase = Phase::Transcribing;
        let out = self.results.clone();
        let failed = self.failed.clone();
        std::thread::spawn(move || {
            let r = read_recording(&failed, wav, |wav| transcribe_with_dir_and_sup(sup.as_ref(), &data_dir, &prefs, key, wav));
            out.lock().unwrap().push(r);
        });
    }

    /// Tries a kept recording once more. False while something else is being recorded or read.
    /// With `keep` the text is for the writing field of that chat, see `take_kept_for`.
    pub fn transcribe_again(
        &mut self,
        wav: &Arc<Vec<u8>>,
        keep: Option<String>,
        prefs: Prefs,
        key: Option<String>,
        data_dir: PathBuf,
        sup: Option<jarvis_core::supervisor::Supervisor>,
    ) -> bool {
        if self.conversation {
            self.queue(wav.to_vec(), keep);
            return true;
        }
        if !self.is_idle() {
            return false;
        }
        self.again = keep.map(|chat| (wav.clone(), chat));
        self.transcribe(wav.to_vec(), prefs, key, data_dir, sup);
        true
    }

    /// The chat whose writing field gets the text that `take_result` just gave, when it must not be sent.
    pub fn take_kept_for(&mut self) -> Option<String> {
        self.kept_for.take()
    }

    /// Recordings that the owner asked to read again, or that were cut off, and that nobody has read.
    pub fn take_unread(&mut self) -> Vec<(Arc<Vec<u8>>, String)> {
        std::mem::take(&mut self.unread)
    }

    /// The recording behind the error that `take_result` just gave.
    pub fn take_failed(&mut self) -> Option<Arc<Vec<u8>>> {
        self.failed.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    pub fn take_result(&mut self) -> Option<Result<String, String>> {
        self.poll_conv_results();
        let r = {
            let mut results = self.results.lock().unwrap();
            (!results.is_empty()).then(|| results.remove(0))
        };
        if r.is_some() && !self.conversation {
            self.kept_for = self.again.take().map(|(_, chat)| chat);
            self.mic = None;
            self.follow = None;
            self.phase = Phase::Idle;
        }
        r
    }

    /// Reads `text` aloud with a Windows voice. A new line stops the one before.
    pub fn speak(&mut self, text: &str, voice: &str, rate: i32) {
        self.stop_speaking();
        if self.speaker.is_some() {
            return;
        }
        let clean: String = jarvis_core::threads::links::plain(text).chars().filter(|c| !matches!(c, '`' | '*' | '#' | '_')).take(1200).collect();
        self.speaker = jarvis_core::launch::powershell_start(SPEAK, &speech(&clean, voice, rate))
            .inspect_err(|e| eprintln!("Unable to start the Windows speaker: {e}")).ok();
    }

    pub fn stop_speaking(&mut self) {
        self.interrupt_run_ms = 0;
        let Some(mut child) = self.speaker.take() else { return };
        if let Err(error) = child.kill() {
            if !matches!(child.try_wait(), Ok(Some(_))) {
                eprintln!("Unable to stop the Windows speaker: {error}");
                self.speaker = Some(child);
            }
            return;
        }
        if let Err(error) = child.wait() {
            eprintln!("Unable to reap the Windows speaker: {error}");
        }
    }
}

impl Drop for Voice {
    fn drop(&mut self) {
        self.stop_speaking();
    }
}

/// `$d` holds the text, so nothing in it can become a command. An empty voice means Swedish.
const SPEAK: &str = "Add-Type -AssemblyName System.Speech; $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; \
    if ($d.voice) { try { $s.SelectVoice($d.voice) } catch {} } \
    else { $v = $s.GetInstalledVoices() | Where-Object { $_.VoiceInfo.Culture.Name -like 'sv*' } | Select-Object -First 1; if ($v) { try { $s.SelectVoice($v.VoiceInfo.Name) } catch {} } } \
    $s.Rate = $d.rate; $s.Speak($d.text)";

fn speech(text: &str, voice: &str, rate: i32) -> serde_json::Value {
    serde_json::json!({"text": text, "voice": voice.trim(), "rate": rate.clamp(-10, 10)})
}

/// Vault key name for cloud speech-to-text services; `None` for local Whisper.
pub fn key_name(service: &str) -> Option<&'static str> {
    match service {
        "openai" => Some("OPENAI_API_KEY"),
        "groq" => Some("GROQ_API_KEY"),
        _ => None,
    }
}

#[cfg(test)]
thread_local! { pub static VOICE_PROBES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) }; }

/// Installed Windows voices, for the picker in settings.
pub fn installed_voices() -> Result<Vec<String>, String> {
    #[cfg(test)]
    VOICE_PROBES.set(VOICE_PROBES.get() + 1);
    const LIST: &str = "Add-Type -AssemblyName System.Speech; (New-Object System.Speech.Synthesis.SpeechSynthesizer).GetInstalledVoices() | \
        ForEach-Object { $_.VoiceInfo.Name + ' (' + $_.VoiceInfo.Culture.Name + ')' }";
    let list = jarvis_core::launch::powershell(LIST, &serde_json::Value::Null, Duration::from_secs(30))
        .map_err(|e| format!("Kunde inte läsa Windows-röster. {e}"))?;
    Ok(list.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
}

fn open_microphone(sound: Sound) -> Result<(u32, Option<cpal::Stream>), String> {
    let host = cpal::default_host();
    let dev = host.default_input_device().ok_or("Ingen mikrofon hittades")?;
    let cfg = dev.default_input_config().map_err(|e| format!("Mikrofonen: {e}"))?;
    let rate = cfg.sample_rate().0;
    let channels = cfg.channels() as usize;
    let Sound { samples, level, lost, hands_free } = sound;
    let err = move |e: cpal::StreamError| {
        eprintln!("mic: {e}");
        *lost.lock().unwrap() = Some(format!("Mikrofonen: {e}"));
    };
    let limit = recording_limit(rate);
    let push = move |data: &[f32]| {
        let peak = record(&mut samples.lock().unwrap(), data, channels, limit, hands_free);
        *level.lock().unwrap() = peak.min(1.0);
    };
    let stream = match cfg.sample_format() {
        cpal::SampleFormat::F32 => dev.build_input_stream(&cfg.into(), move |d: &[f32], _: &_| push(d), err, None),
        cpal::SampleFormat::I16 => {
            dev.build_input_stream(&cfg.into(), move |d: &[i16], _: &_| push(&d.iter().map(|s| *s as f32 / 32768.0).collect::<Vec<_>>()), err, None)
        }
        cpal::SampleFormat::U16 => {
            dev.build_input_stream(&cfg.into(), move |d: &[u16], _: &_| push(&d.iter().map(|s| (*s as f32 - 32768.0) / 32768.0).collect::<Vec<_>>()), err, None)
        }
        other => return Err(format!("Mikrofonformatet {other:?} stöds inte")),
    }
    .map_err(|e| format!("Mikrofonen: {e}"))?;
    stream.play().map_err(|e| format!("Mikrofonen: {e}"))?;
    Ok((rate, Some(stream)))
}

fn recording_limit(rate: u32) -> usize {
    rate as usize * MAX_RECORDING_SECS
}

/// Adds sound as mono, never beyond `limit`, and returns the loudest sample. A held recording ends
/// there. Hands-free gives up its oldest sound, since the newest is what the owner waits for.
fn record(kept: &mut Vec<f32>, data: &[f32], channels: usize, limit: usize, hands_free: bool) -> f32 {
    let mut peak = 0f32;
    for frame in data.chunks(channels.max(1)) {
        let v = frame.iter().sum::<f32>() / frame.len() as f32;
        peak = peak.max(v.abs());
        if hands_free && kept.len() >= limit {
            kept.drain(..(limit / 10).max(1));
        }
        if kept.len() < limit {
            kept.push(v);
        }
    }
    peak
}

/// Mono samples at `rate` → 16 kHz 16-bit PCM WAV (what speech services like best).
pub fn wav_16k(samples: &[f32], rate: u32) -> Vec<u8> {
    let pcm: Vec<i16> = engine::resample(samples, rate).iter().map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16).collect();
    let data_len = (pcm.len() * 2) as u32;
    let mut w = Vec::with_capacity(44 + data_len as usize);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data_len).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&16_000u32.to_le_bytes());
    w.extend_from_slice(&32_000u32.to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data_len.to_le_bytes());
    for s in pcm {
        w.extend_from_slice(&s.to_le_bytes());
    }
    w
}

/// Verified whisper.cpp Windows x64 binary release `b5907` (contains `Release/whisper-cli.exe` + DLLs).
pub const WHISPER_ZIP_URL: &str = "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-x64.zip";
pub const WHISPER_ZIP_SHA256: &str = "ecca07b277d943e9b9f4712856a144b857271a6b333104e511e1988e80db582b";
/// Pinned commit on huggingface.co/ggerganov/whisper.cpp for deterministic model downloads.
const HF_MODEL_BASE: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1";
const WHISPER_TIMEOUT: Duration = Duration::from_secs(90);

/// A long recording may take twice its own length to read. `wav` has 32 000 bytes a second.
fn reading_time(least: Duration, wav: &[u8]) -> Duration {
    least.max(Duration::from_secs(wav.len() as u64 / 16_000))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalModel {
    Base,
    Small,
    /// Klang Pianissimo, for Swedish only.
    Swedish,
}

/// ONNX Runtime from Microsoft (MIT). Only the library is kept from the package.
const RUNTIME_URL: &str = "https://github.com/microsoft/onnxruntime/releases/download/v1.32.0/onnxruntime-win-x64-1.32.0.zip";
const RUNTIME_SHA256: &str = "aaa1d04fcf86bd31e84b90bc0cbde80e632bd0720dcc5d8ba05c4fe45c09d127";
/// The library in that package.
const LIBRARY_SHA256: &str = "348c3d29d6995eee37e3451825eaddb7ea7400be3afda6ca2286b12bc775f042";
/// Free space to leave when the Swedish model is there.
const SPARE_GB: f64 = 2.0;
const RUNTIME_FILES: &[&str] = &["onnxruntime.dll", "LICENSE", "ThirdPartyNotices.txt"];
/// Pinned commit of KlangAI/pianissimo-sv-onnx (CC BY 4.0, Klang AI, from NVIDIA Parakeet TDT 0.6B v3).
const SWEDISH_BASE: &str = "https://huggingface.co/KlangAI/pianissimo-sv-onnx/resolve/63730c6021234f26b9bbae9a07a04fec39e7a52e";
/// All of it, with the package of the library.
const SWEDISH_BYTES: u64 = 757_517_511;
/// The large file comes last, so that the progress bar says something for most of the wait.
const SWEDISH_FILES: [(&str, &str); 4] = [
    ("vocab.txt", "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d"),
    ("nemo128.onnx", "5b4a84c52eeaa615dc46d781cc7e4598f9b432184831d57493c48adcd01371a9"),
    ("decoder_joint-model.int8.onnx", "0f9213242acd8874f2717c5e3cdb888d4e7673ddf3abb9ee3a2fd2eaf0acdd03"),
    ("encoder-model.int8.onnx", "13288a5f4f009bf6bf8a3260044d098f6922e8caf1c564521d4962fa5749f66c"),
];

impl LocalModel {
    /// The better choice is the model that is best at the language the owner speaks.
    pub fn chosen(prefs: &Prefs) -> Self {
        if prefs.voice_model.trim().eq_ignore_ascii_case("base") { Self::Base } else { Self::best(prefs) }
    }

    pub fn best(prefs: &Prefs) -> Self {
        if cfg!(windows) && prefs.voice_language.trim().eq_ignore_ascii_case("sv") { Self::Swedish } else { Self::Small }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Base => "Snabb",
            Self::Small => "Bättre",
            Self::Swedish => "Klang Pianissimo",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Base => "Snabb (base-q5_1, ~60 MB)",
            Self::Small => "Bättre (small-q5_1, ~190 MB)",
            Self::Swedish => "Bättre (Klang Pianissimo, ~760 MB)",
        }
    }

    pub fn filename(self) -> &'static str {
        match self {
            Self::Base => "ggml-base-q5_1.bin",
            Self::Small => "ggml-small-q5_1.bin",
            Self::Swedish => "encoder-model.int8.onnx",
        }
    }

    pub fn url(self) -> String {
        let base = if self == Self::Swedish { SWEDISH_BASE } else { HF_MODEL_BASE };
        format!("{base}/{}", self.filename())
    }

    pub fn sha256(self) -> &'static str {
        match self {
            Self::Base => "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898",
            Self::Small => "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
            Self::Swedish => SWEDISH_FILES[3].1,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SttChoice {
    Local { model: LocalModel },
    Cloud { service: String, key: String },
}

/// Picks local whisper.cpp or a cloud API. Defaults to local, and falls back to local
/// when a cloud service is selected without a vault key.
pub fn choose_stt(prefs: &Prefs, key: Option<String>) -> SttChoice {
    let key = key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty());
    match (prefs.stt_service.as_str(), key) {
        ("openai", Some(k)) => SttChoice::Cloud { service: "openai".into(), key: k },
        ("groq", Some(k)) => SttChoice::Cloud { service: "groq".into(), key: k },
        _ => SttChoice::Local { model: LocalModel::chosen(prefs) },
    }
}

pub fn whisper_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("whisper")
}

/// Path to `whisper-cli.exe` under `data_dir/whisper`.
/// `whisper-bin-x64.zip` unpacks into `Release/whisper-cli.exe`; a flat `bin/whisper-cli.exe` is also accepted.
pub fn whisper_exe(data_dir: &Path) -> PathBuf {
    let bin = whisper_dir(data_dir).join("bin");
    let release = bin.join("Release").join("whisper-cli.exe");
    if release.is_file() {
        return release;
    }
    let flat = bin.join("whisper-cli.exe");
    if flat.is_file() {
        return flat;
    }
    release
}

pub fn model_path(data_dir: &Path, model: LocalModel) -> PathBuf {
    if model == LocalModel::Swedish { swedish_dir(data_dir) } else { whisper_dir(data_dir) }.join(model.filename())
}

fn swedish_dir(data_dir: &Path) -> PathBuf {
    whisper_dir(data_dir).join("pianissimo-sv")
}

fn swedish_files(data_dir: &Path) -> engine::Files {
    let dir = swedish_dir(data_dir);
    engine::Files { runtime: dir.join(RUNTIME_FILES[0]), dir }
}

/// Reads with the Swedish model. A model that cannot be loaded is checked and fetched again.
fn read_swedish(data_dir: &Path, terms: &[String], sound: &[f32]) -> Result<String, String> {
    let files = swedish_files(data_dir);
    engine::load(&files).map_err(|e| {
        if heal(data_dir) { "En fil i röstmodellen var skadad och hämtas igen.".to_owned() } else { e }
    })?;
    engine::read(&files, terms, sound)
}

/// Removes damaged files of the Swedish model and starts to fetch them again. True if there were any.
/// It reads the whole model, so it is not done for every try.
fn heal(data_dir: &Path) -> bool {
    static CHECKED: Mutex<Option<(PathBuf, Instant, bool)>> = Mutex::new(None);
    let mut checked = CHECKED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((dir, at, damaged)) = &*checked {
        if dir == data_dir && at.elapsed() < Duration::from_secs(300) {
            return *damaged;
        }
    }
    let damaged = remove_damaged(data_dir);
    *checked = Some((data_dir.to_path_buf(), Instant::now(), damaged));
    if damaged {
        start_download(data_dir.to_path_buf(), LocalModel::Swedish);
    }
    damaged
}

fn remove_damaged(data_dir: &Path) -> bool {
    let dir = swedish_dir(data_dir);
    let mut damaged = false;
    for (name, sha256) in SWEDISH_FILES.into_iter().chain([(RUNTIME_FILES[0], LIBRARY_SHA256)]) {
        let file = dir.join(name);
        // A file that is gone needs fetching too. One that cannot be read right now proves nothing.
        let bad = !file.exists() || sha256_file(&file, "röstmodellen").is_ok_and(|actual| actual != sha256);
        if bad && file.exists() {
            if let Err(e) = std::fs::remove_file(&file) {
                eprintln!("speech: {}: {e}", file.display());
                continue;
            }
        }
        damaged |= bad;
    }
    damaged
}

/// The Swedish model is on its way, and Whisper can read a recording until it is here.
pub fn spare_ready(prefs: &Prefs, key: Option<String>, data_dir: &Path) -> bool {
    choose_stt(prefs, key) == SttChoice::Local { model: LocalModel::Swedish }
        && !local_ready(data_dir, LocalModel::Swedish) && local_ready(data_dir, LocalModel::Small)
}

/// Recordings that were left behind when the program was stopped in the middle of a reading.
pub fn clear_leftovers(data_dir: &Path) {
    let Ok(files) = std::fs::read_dir(whisper_dir(data_dir)) else { return };
    for file in files.flatten() {
        let name = file.file_name();
        if name.to_str().is_some_and(|n| n.starts_with("rec-") && n.ends_with(".wav")) {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

pub fn local_ready(data_dir: &Path, model: LocalModel) -> bool {
    local_files(data_dir, model).iter().all(|file| file.is_file())
}

/// Everything `model` needs on the disk.
pub fn local_files(data_dir: &Path, model: LocalModel) -> Vec<PathBuf> {
    if model == LocalModel::Swedish {
        let dir = swedish_dir(data_dir);
        return SWEDISH_FILES.iter().map(|(name, _)| dir.join(name)).chain([dir.join(RUNTIME_FILES[0])]).collect();
    }
    vec![whisper_exe(data_dir), model_path(data_dir, model)]
}

/// The chosen model, or what can be used while it is fetched.
fn at_hand(data_dir: &Path, chosen: LocalModel, kick_download: impl FnOnce(PathBuf, LocalModel)) -> Option<LocalModel> {
    if local_ready(data_dir, chosen) {
        return Some(chosen);
    }
    kick_download(data_dir.to_path_buf(), chosen);
    (chosen == LocalModel::Swedish && local_ready(data_dir, LocalModel::Small)).then_some(LocalModel::Small)
}

/// Reads speech while it is spoken, or None when the choice in settings cannot. Fetches or loads
/// the model right away, so the first words do not wait for it.
pub fn live_reader(prefs: &Prefs, key: Option<String>, data_dir: &Path) -> Option<live::OwnReader> {
    let swedish = SttChoice::Local { model: LocalModel::Swedish };
    if choose_stt(prefs, key) != swedish || at_hand(data_dir, LocalModel::Swedish, start_download) != Some(LocalModel::Swedish) {
        return None;
    }
    let (dir, terms) = (data_dir.to_path_buf(), words::list(prefs));
    let (ahead, known) = (dir.clone(), terms.clone());
    std::thread::spawn(move || {
        if let Err(e) = read_swedish(&ahead, &known, &vec![0.0; engine::RATE / 2]) {
            eprintln!("speech: {e}");
        }
    });
    Some(Box::new(move |sound| read_swedish(&dir, &terms, sound).map(|text| words::tidy(&text))))
}

/// Longest glossary prompt sent to Whisper (its initial prompt window is ~224 tokens).
pub const MAX_GLOSSARY_CHARS: usize = 500;

/// Builds the initial prompt from the owner's glossary: deduplicated, comma separated and
/// capped to fit Whisper's prompt window. Never translated; Whisper gets `--prompt` only.
pub fn glossary_prompt(prefs: &Prefs) -> String {
    let mut seen = std::collections::HashSet::new();
    let mut words: Vec<String> = Vec::new();
    let mut len = 0usize;
    for raw in &prefs.voice_glossary {
        let w = raw.trim();
        if w.is_empty() || !seen.insert(w.to_lowercase()) {
            continue;
        }
        if len + w.len() + 2 > MAX_GLOSSARY_CHARS {
            break;
        }
        len += w.len() + 2;
        words.push(w.to_string());
    }
    if words.is_empty() {
        String::new()
    } else {
        format!("Ordlista: {}.", words.join(", "))
    }
}

/// Command-line arguments passed to `whisper-cli.exe`. Swedish stays Swedish: `-l sv`
/// and no translate flag; the glossary is passed with `--prompt`.
pub fn whisper_args(model: &Path, language: &str, prompt: &str, wav: &Path) -> Vec<OsString> {
    let lang = language.trim();
    let lang = if lang.is_empty() { "auto" } else { lang };
    let mut args = vec![
        OsString::from("-m"),
        model.as_os_str().to_os_string(),
        OsString::from("-l"),
        OsString::from(lang),
        OsString::from("-nt"),
        OsString::from("-np"),
    ];
    let prompt = prompt.trim();
    if !prompt.is_empty() {
        args.push(OsString::from("--prompt"));
        args.push(OsString::from(prompt));
    }
    args.push(OsString::from("-f"));
    args.push(wav.as_os_str().to_os_string());
    args
}

pub const NOTHING_HEARD: &str = "Hörde inget. Håll tangenten och prata lite närmare mikrofonen.";

/// Cleans `whisper-cli` stdout into one trimmed string, dropping empty lines and `[BLANK_AUDIO]`.
pub fn parse_whisper_output(stdout: &str) -> Result<String, String> {
    let text = stdout
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.eq_ignore_ascii_case("[BLANK_AUDIO]"))
        .collect::<Vec<_>>()
        .join(" ");
    if text.is_empty() {
        Err(NOTHING_HEARD.into())
    } else {
        Ok(text)
    }
}

/// Progress of the background whisper.cpp / model download shown on the Röst settings page.
#[derive(Clone, Debug, PartialEq)]
pub enum DownloadState {
    Idle,
    Running { model: LocalModel, step: String, done_bytes: u64, total_bytes: Option<u64> },
    Done(LocalModel),
    Failed(String),
}

fn dl_state() -> &'static Mutex<DownloadState> {
    static STATE: OnceLock<Mutex<DownloadState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(DownloadState::Idle))
}

fn dl_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn lock_state() -> std::sync::MutexGuard<'static, DownloadState> {
    dl_state().lock().unwrap_or_else(|e| e.into_inner())
}

fn lock_dl() -> std::sync::MutexGuard<'static, ()> {
    dl_lock().lock().unwrap_or_else(|e| e.into_inner())
}

pub fn download_status() -> DownloadState {
    lock_state().clone()
}

fn set_download(state: DownloadState) {
    *lock_state() = state;
}

fn run_download_guarded(work: impl FnOnce() + std::panic::UnwindSafe) {
    if std::panic::catch_unwind(work).is_err() {
        set_download(DownloadState::Failed("Nedladdningen avbröts av ett oväntat fel.".into()));
    } else if matches!(download_status(), DownloadState::Running { .. }) {
        set_download(DownloadState::Failed("Nedladdningen avslutades oväntat.".into()));
    }
}

/// Downloads `whisper-cli.exe` and `model` in a background thread without blocking the UI.
pub fn start_download(data_dir: PathBuf, model: LocalModel) {
    if cfg!(test) {
        return; // Tests fetch nothing.
    }
    {
        let mut st = lock_state();
        if matches!(*st, DownloadState::Running { .. }) {
            return;
        }
        *st = DownloadState::Running { model, step: "Förbereder nedladdning…".into(), done_bytes: 0, total_bytes: None };
    }
    std::thread::spawn(move || {
        run_download_guarded(std::panic::AssertUnwindSafe(|| {
            let _ = ensure_installed(&data_dir, model);
        }));
    });
}

fn ensure_installed(data_dir: &Path, model: LocalModel) -> Result<(), String> {
    if model != LocalModel::Swedish {
        return ensure_local_installed(data_dir, model).map(drop);
    }
    if local_ready(data_dir, model) {
        return Ok(());
    }
    let _guard = lock_dl();
    let done = install_swedish(data_dir);
    set_download(match &done {
        Ok(()) => DownloadState::Done(model),
        Err(e) => DownloadState::Failed(e.clone()),
    });
    done
}

/// What is left to fetch, and some to spare.
fn swedish_needs_gb(dir: &Path) -> f64 {
    let there: u64 = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|f| f.metadata().ok()).map(|m| m.len()).sum();
    SWEDISH_BYTES.saturating_sub(there) as f64 / 1_073_741_824.0 + SPARE_GB
}

fn install_swedish(data_dir: &Path) -> Result<(), String> {
    let model = LocalModel::Swedish;
    let dir = swedish_dir(data_dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Kunde inte skapa mappen för Whisper: {e}"))?;
    if let Some(free) = jarvis_core::resources::free_gb(&dir).filter(|free| *free < swedish_needs_gb(&dir)) {
        let need = swedish_needs_gb(&dir);
        return Err(format!("Röstmodellen behöver {need:.1} GB ledigt utrymme, men bara {free:.1} GB är ledigt."));
    }
    let step = format!("Laddar ner röstmodell ({})…", model.short_label());
    if !dir.join(RUNTIME_FILES[0]).is_file() {
        let zip = TempFile(dir.join("onnxruntime.zip"));
        download_file(RUNTIME_URL, &zip.0, RUNTIME_SHA256, model, &step, "röstmodellen")?;
        let new = dir.join("runtime-new");
        let unpacked = extract_zip(&zip.0, &new, RUNTIME_FILES);
        // The library comes last: it is what says that the rest is there.
        let moved = unpacked.and_then(|()| RUNTIME_FILES.iter().rev().try_for_each(|name| {
            std::fs::rename(new.join(name), dir.join(name)).map_err(|e| format!("Kunde inte installera Whisper: {e}"))
        }));
        let _ = std::fs::remove_dir_all(&new);
        moved?;
    }
    for (name, sha256) in SWEDISH_FILES {
        let file = dir.join(name);
        if !file.is_file() {
            download_file(&format!("{SWEDISH_BASE}/{name}"), &file, sha256, model, &step, "röstmodellen")?;
        }
    }
    Ok(())
}

fn ensure_local_installed(data_dir: &Path, model: LocalModel) -> Result<(PathBuf, PathBuf), String> {
    if local_ready(data_dir, model) {
        return Ok((whisper_exe(data_dir), model_path(data_dir, model)));
    }
    let _guard = lock_dl();
    if local_ready(data_dir, model) {
        set_download(DownloadState::Done(model));
        return Ok((whisper_exe(data_dir), model_path(data_dir, model)));
    }
    let dir = whisper_dir(data_dir);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        let msg = format!("Kunde inte skapa mappen för Whisper: {e}");
        set_download(DownloadState::Failed(msg.clone()));
        return Err(msg);
    }
    if !whisper_exe(data_dir).is_file() {
        let zip_path = dir.join("whisper-bin-x64.zip");
        if let Err(e) = download_file(WHISPER_ZIP_URL, &zip_path, WHISPER_ZIP_SHA256, model, "Laddar ner Whisper…", "Whisper") {
            set_download(DownloadState::Failed(e.clone()));
            return Err(e);
        }
        set_download(DownloadState::Running { model, step: "Packar upp Whisper…".into(), done_bytes: 0, total_bytes: None });
        let bin_new = dir.join("bin-new");
        let extracted = extract_zip(&zip_path, &bin_new, &[]);
        let _ = std::fs::remove_file(&zip_path);
        if let Err(e) = extracted {
            let _ = std::fs::remove_dir_all(&bin_new);
            set_download(DownloadState::Failed(e.clone()));
            return Err(e);
        }
        let has_cli = bin_new.join("Release").join("whisper-cli.exe").is_file() || bin_new.join("whisper-cli.exe").is_file();
        if !has_cli {
            let _ = std::fs::remove_dir_all(&bin_new);
            let msg = "Whisper-paketet saknade whisper-cli.exe.".to_string();
            set_download(DownloadState::Failed(msg.clone()));
            return Err(msg);
        }
        let bin = dir.join("bin");
        if bin.exists() {
            let _ = std::fs::remove_dir_all(&bin);
        }
        if let Err(e) = std::fs::rename(&bin_new, &bin) {
            let _ = std::fs::remove_dir_all(&bin_new);
            let msg = format!("Kunde inte installera Whisper: {e}");
            set_download(DownloadState::Failed(msg.clone()));
            return Err(msg);
        }
    }
    let target_model = model_path(data_dir, model);
    if !target_model.is_file() {
        let step = format!("Laddar ner röstmodell ({})…", model.short_label());
        if let Err(e) = download_file(&model.url(), &target_model, model.sha256(), model, &step, "röstmodellen") {
            set_download(DownloadState::Failed(e.clone()));
            return Err(e);
        }
    }
    set_download(DownloadState::Done(model));
    Ok((whisper_exe(data_dir), target_model))
}

fn part_path(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    dest.with_file_name(name)
}

fn sha256_file(path: &Path, what: &str) -> Result<String, String> {
    let mut file = std::fs::File::open(path).map_err(|e| format!("Kunde inte läsa {what} för kontroll: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| format!("Kunde inte läsa {what} för kontroll: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

/// Checks `part` against `expected_sha256` before renaming it into `dest`.
/// On mismatch, deletes `part` and returns a Swedish error without touching `dest`.
pub fn verify_and_install_part(part: &Path, dest: &Path, expected_sha256: &str, what: &str) -> Result<(), String> {
    let actual = match sha256_file(part, what) {
        Ok(h) => h,
        Err(e) => {
            let _ = std::fs::remove_file(part);
            return Err(e);
        }
    };
    if !actual.eq_ignore_ascii_case(expected_sha256) {
        let _ = std::fs::remove_file(part);
        return Err(format!("Kontrollsumman för {what} stämde inte. Filen togs bort av säkerhetsskäl."));
    }
    if dest.exists() {
        let _ = std::fs::remove_file(dest);
    }
    std::fs::rename(part, dest).map_err(|e| {
        let _ = std::fs::remove_file(part);
        format!("Kunde inte flytta nedladdad fil för {what}: {e}")
    })
}

fn download_file(url: &str, dest: &Path, expected_sha256: &str, model: LocalModel, step: &str, what: &str) -> Result<(), String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(60))
        .build();
    // A download that was cut off goes on where it stopped. The checksum covers all of it.
    let part = part_path(dest);
    let had = std::fs::metadata(&part).map_or(0, |m| m.len());
    let ask = |from: u64| {
        let request = agent.get(url).set("User-Agent", "Jarvis");
        let request = if from > 0 { request.set("Range", &format!("bytes={from}-")) } else { request };
        request.call()
    };
    let resp = match ask(had) {
        // Nothing is left to fetch, or the file is another one now. Start over.
        Err(ureq::Error::Status(416, _)) => ask(0),
        answer => answer,
    }
    .map_err(|e| format!("Kunde inte ladda ner {what}: {}", jarvis_core::supervisor::one_line(&e.to_string(), 100)))?;
    let goes_on = resp.status() == 206;
    let mut done = if goes_on { had } else { 0 };
    let total = resp.header("Content-Length").and_then(|v| v.parse::<u64>().ok()).map(|left| done + left);
    set_download(DownloadState::Running { model, step: step.into(), done_bytes: done, total_bytes: total });
    let mut file = std::fs::OpenOptions::new().create(true).write(true).append(goes_on).truncate(!goes_on).open(&part)
        .map_err(|e| format!("Kunde inte skriva fil för {what}: {e}"))?;
    let mut reader = resp.into_reader();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("Nedladdningen av {what} avbröts: {e}"))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(|e| {
            let _ = std::fs::remove_file(&part);
            format!("Kunde inte spara {what} på disk: {e}")
        })?;
        done += n as u64;
        set_download(DownloadState::Running { model, step: step.into(), done_bytes: done, total_bytes: total });
    }
    file.flush().map_err(|e| {
        let _ = std::fs::remove_file(&part);
        format!("Kunde inte spara {what} på disk: {e}")
    })?;
    drop(file);
    if done == 0 {
        let _ = std::fs::remove_file(&part);
        return Err(format!("Nedladdningen av {what} gav en tom fil."));
    }
    if let Some(total) = total.filter(|total| done < *total) {
        return Err(format!("Nedladdningen av {what} avbröts: {done}/{total}"));
    }
    verify_and_install_part(&part, dest, expected_sha256, what)
}

/// Unpacks everything, or only the files named in `only`, without their folders.
fn extract_zip(zip: &Path, dest: &Path, only: &[&str]) -> Result<(), String> {
    if dest.exists() {
        let _ = std::fs::remove_dir_all(dest);
    }
    std::fs::create_dir_all(dest).map_err(|e| format!("Kunde inte skapa mapp för Whisper: {e}"))?;
    const UNZIP: &str = "Add-Type -AssemblyName System.IO.Compression.FileSystem; \
        if ($d.only.Count -eq 0) { [System.IO.Compression.ZipFile]::ExtractToDirectory($d.zip, $d.dest) } else { \
        $z = [System.IO.Compression.ZipFile]::OpenRead($d.zip); \
        try { foreach ($e in $z.Entries) { if ($d.only -contains $e.Name) { [System.IO.Compression.ZipFileExtensions]::ExtractToFile($e, (Join-Path $d.dest $e.Name)) } } } finally { $z.Dispose() } }";
    jarvis_core::launch::powershell(UNZIP, &serde_json::json!({"zip": zip, "dest": dest, "only": only}), Duration::from_secs(300)).map(drop)
        .map_err(|e| format!("Kunde inte packa upp Whisper: {}", jarvis_core::supervisor::one_line(&e.to_string(), 120)))
}

struct TempFile(PathBuf);
impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn run_whisper(exe: &Path, model: &Path, language: &str, prompt: &str, wav: &Path, timeout: Duration) -> Result<String, String> {
    let mut c = std::process::Command::new(exe);
    c.args(whisper_args(model, language, prompt, wav)).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(dir) = exe.parent() {
        c.current_dir(dir);
    }
    jarvis_core::providers::hide_window(&mut c);
    let mut child = c.spawn().map_err(|e| format!("Kunde inte starta lokal Whisper: {e}"))?;
    let mut out = child.stdout.take().ok_or("Kunde inte läsa svar från Whisper.")?;
    let mut err = child.stderr.take().ok_or("Kunde inte läsa feltext från Whisper.")?;
    let t_out = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = out.read_to_end(&mut bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    });
    let t_err = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = err.read_to_end(&mut bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Ok(s),
            Ok(None) if start.elapsed() > timeout => {
                jarvis_core::supervisor::kill_tree(child.id());
                let _ = child.wait();
                break Err("Lokal taligenkänning tog för lång tid och avbröts.".to_string());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(40)),
            Err(e) => break Err(format!("Lokal taligenkänning avbröts: {e}")),
        }
    };
    let stdout = t_out.join().unwrap_or_default();
    let stderr = t_err.join().unwrap_or_default();
    let status = status?;
    if !status.success() {
        let detail = jarvis_core::supervisor::one_line(&stderr, 120);
        return Err(if detail.is_empty() {
            format!("Lokal taligenkänning misslyckades (kod {}).", status.code().unwrap_or(-1))
        } else {
            format!("Lokal taligenkänning misslyckades: {detail}")
        });
    }
    parse_whisper_output(&stdout)
}

fn transcribe_local(data_dir: &Path, model: LocalModel, language: &str, prompt: &str, wav: &[u8]) -> Result<String, String> {
    let (exe, model_file) = ensure_local_installed(data_dir, model)?;
    let dir = whisper_dir(data_dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Kunde inte skapa mapp för ljudfil: {e}"))?;
    let wav_file = TempFile(dir.join(format!("rec-{}.wav", jarvis_core::model::new_id())));
    std::fs::write(&wav_file.0, wav).map_err(|e| format!("Kunde inte spara tillfällig ljudfil: {e}"))?;
    run_whisper(&exe, &model_file, language, prompt, &wav_file.0, reading_time(WHISPER_TIMEOUT, wav))
}

/// Turns a WAV into text on this computer. The Swedish model lives in this program and takes one
/// recording at a time by itself; a Whisper program has to wait for its place.
fn read_locally(sup: Option<&jarvis_core::supervisor::Supervisor>, data_dir: &Path, model: LocalModel, prefs: &Prefs, wav: &[u8]) -> Result<String, String> {
    if model != LocalModel::Swedish {
        return with_whisper_lease(sup, || transcribe_local(data_dir, model, &prefs.voice_language, &glossary_prompt(prefs), wav));
    }
    let (sound, rate) = engine::samples(wav)?;
    ensure_installed(data_dir, model)?;
    let terms = words::list(prefs);
    let mut live = live::Live::default();
    live.read(&sound, rate, &mut |part| read_swedish(data_dir, &terms, part))?;
    let text = words::tidy(&live.text());
    if text.is_empty() { Err(NOTHING_HEARD.into()) } else { Ok(text) }
}

struct WhisperLeaseGuard<'a> {
    sup: &'a jarvis_core::supervisor::Supervisor,
    id: String,
}

impl Drop for WhisperLeaseGuard<'_> {
    fn drop(&mut self) {
        self.sup.release_resource(&self.id);
    }
}

/// Speech has its own place beside builds and games. Only another recording can hold it up,
/// so wait for that one instead of throwing away what the owner said.
fn with_whisper_lease<T>(
    sup: Option<&jarvis_core::supervisor::Supervisor>,
    run: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    with_whisper_lease_within(sup, Duration::from_secs(60), run)
}

fn with_whisper_lease_within<T>(
    sup: Option<&jarvis_core::supervisor::Supervisor>,
    patience: Duration,
    run: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let last = Instant::now() + patience;
    let _guard = if let Some(sup) = sup {
        loop {
            match sup.request_resource(
                "jarvis",
                "whisper",
                jarvis_core::resources::JobClass::Whisper,
                "Lokal rösttranskribering",
            ) {
                jarvis_core::resources::AcquireOutcome::Granted(lease) => {
                    break Some(WhisperLeaseGuard { sup, id: lease.id });
                }
                jarvis_core::resources::AcquireOutcome::Queued { id, reason, .. } => {
                    sup.release_resource(&id);
                    if Instant::now() >= last {
                        return Err(format!("Rösten väntar i resurskö ({reason}). Försök igen om en stund."));
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
            }
        }
    } else {
        None
    };
    run()
}

/// Turns a 16 kHz WAV into text for the phone app. On first local use, starts the download
/// in the background and replies right away instead of blocking the HTTP request.
pub fn transcribe_with_sup(
    sup: Option<&jarvis_core::supervisor::Supervisor>,
    data_dir: &Path,
    prefs: &Prefs,
    key: Option<String>,
    wav: &[u8],
) -> Result<String, String> {
    transcribe_phone_with(sup, data_dir, prefs, key, wav, start_download)
}

fn transcribe_phone_with(
    sup: Option<&jarvis_core::supervisor::Supervisor>,
    data_dir: &Path,
    prefs: &Prefs,
    key: Option<String>,
    wav: &[u8],
    kick_download: impl FnOnce(PathBuf, LocalModel),
) -> Result<String, String> {
    match choose_stt(prefs, key) {
        SttChoice::Local { .. } => transcribe_conversation_phone_with(sup, data_dir, prefs, wav, kick_download),
        // The glossary is private and stays local: cloud requests never include it.
        SttChoice::Cloud { service, key } => transcribe_cloud(&service, &key, wav, &prefs.voice_language),
    }
}

pub fn transcribe_with_dir_and_sup(
    sup: Option<&jarvis_core::supervisor::Supervisor>,
    data_dir: &Path,
    prefs: &Prefs,
    key: Option<String>,
    wav: &[u8],
) -> Result<String, String> {
    match choose_stt(prefs, key) {
        SttChoice::Local { .. } => transcribe_conversation_local_with_sup(sup, data_dir, prefs, wav),
        SttChoice::Cloud { service, key } => transcribe_cloud(&service, &key, wav, &prefs.voice_language),
    }
}

/// Conversation mode on the desktop always reads on this computer, with the owner's word list;
/// it never talks to a cloud speech service.
pub fn transcribe_conversation_local_with_sup(
    sup: Option<&jarvis_core::supervisor::Supervisor>,
    data_dir: &Path,
    prefs: &Prefs,
    wav: &[u8],
) -> Result<String, String> {
    let chosen = LocalModel::chosen(prefs);
    let model = at_hand(data_dir, chosen, start_download).unwrap_or(chosen);
    read_locally(sup, data_dir, model, prefs, wav)
}

/// Conversation mode from the phone: always local, and kicks a background download when
/// the local model is not ready yet instead of blocking the HTTP request.
pub fn transcribe_conversation_with_sup(
    sup: Option<&jarvis_core::supervisor::Supervisor>,
    data_dir: &Path,
    prefs: &Prefs,
    wav: &[u8],
) -> Result<String, String> {
    transcribe_conversation_phone_with(sup, data_dir, prefs, wav, start_download)
}

fn transcribe_conversation_phone_with(
    sup: Option<&jarvis_core::supervisor::Supervisor>,
    data_dir: &Path,
    prefs: &Prefs,
    wav: &[u8],
    kick_download: impl FnOnce(PathBuf, LocalModel),
) -> Result<String, String> {
    let model = at_hand(data_dir, LocalModel::chosen(prefs), kick_download).ok_or("Rösten laddas ner, försök igen om en stund")?;
    read_locally(sup, data_dir, model, prefs, wav)
}

fn cloud_url_model(service: &str) -> (&'static str, &'static str) {
    if service == "groq" {
        ("https://api.groq.com/openai/v1/audio/transcriptions", "whisper-large-v3-turbo")
    } else {
        ("https://api.openai.com/v1/audio/transcriptions", "gpt-4o-mini-transcribe")
    }
}

/// Multipart body for a cloud transcription request. Deliberately has no prompt/glossary
/// field: the owner's glossary must never leave the PC.
fn cloud_body(boundary: &str, service: &str, language: &str, wav: &[u8]) -> Vec<u8> {
    let (_, model) = cloud_url_model(service);
    let mut body: Vec<u8> = vec![];
    for (name, value) in [("model", model), ("language", language), ("response_format", "json")] {
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes());
    }
    body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"tal.wav\"\r\nContent-Type: audio/wav\r\n\r\n").as_bytes());
    body.extend_from_slice(wav);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

fn transcribe_cloud(service: &str, key: &str, wav: &[u8], language: &str) -> Result<String, String> {
    let (url, _) = cloud_url_model(service);
    let boundary = format!("----jarvis{}", jarvis_core::model::new_id());
    let body = cloud_body(&boundary, service, language, wav);
    let resp = ureq::post(url)
        .set("Authorization", &format!("Bearer {key}"))
        .set("Content-Type", &format!("multipart/form-data; boundary={boundary}"))
        .timeout(reading_time(Duration::from_secs(60), wav))
        .send_bytes(&body);
    match resp {
        Ok(r) => {
            let v: serde_json::Value = r.into_json().map_err(|e| e.to_string())?;
            let text = v["text"].as_str().unwrap_or("").trim().to_string();
            if text.is_empty() { Err("Hörde inget. Håll tangenten och prata lite närmare mikrofonen.".into()) } else { Ok(text) }
        }
        Err(ureq::Error::Status(401, _)) => Err(format!("{} gäller inte. Byt nyckeln under API-nycklar.", key_name(service).unwrap_or("API-nyckeln"))),
        Err(e) => Err(format!("Taltjänsten svarade inte: {}", jarvis_core::supervisor::one_line(&e.to_string(), 100))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real script with the last step replaced, so that nothing is heard.
    #[cfg(windows)]
    #[test]
    fn text_with_every_kind_of_quote_is_read_aloud_unchanged() {
        let quiet = SPEAK.replace("$s.Speak($d.text)", "[Console]::Out.Write($d.text)");
        assert_ne!(quiet, SPEAK);
        let text = "It’s ‘fine’ ‚here‛ 'now'; exit 1 åäö 🎉";
        for voice in ["", "Finns’ inte'; exit 1"] {
            let said = jarvis_core::launch::powershell(quiet.clone().leak(), &speech(text, voice, 99), Duration::from_secs(60)).unwrap();
            assert_eq!(said, text);
        }
    }

    #[test]
    fn makes_a_16k_wav() {
        let w = wav_16k(&vec![0.5; 48_000], 48_000);
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(w.len(), 44 + 16_000 * 2, "one second at 16 kHz");
    }

    #[test]
    fn chooses_local_by_default_and_falls_back_without_key() {
        let p = Prefs::default();
        assert_eq!(choose_stt(&p, None), SttChoice::Local { model: LocalModel::Swedish });
        assert_eq!(choose_stt(&p, Some("sk-unused".into())), SttChoice::Local { model: LocalModel::Swedish });

        let mut fast = p.clone();
        fast.voice_model = "base".into();
        assert_eq!(choose_stt(&fast, None), SttChoice::Local { model: LocalModel::Base });

        let mut openai = p.clone();
        openai.stt_service = "openai".into();
        assert_eq!(choose_stt(&openai, Some("sk-123".into())), SttChoice::Cloud { service: "openai".into(), key: "sk-123".into() });
        assert_eq!(choose_stt(&openai, None), SttChoice::Local { model: LocalModel::Swedish }, "missing key falls back to local");
        assert_eq!(choose_stt(&openai, Some("   ".into())), SttChoice::Local { model: LocalModel::Swedish }, "blank key falls back to local");

        let mut groq = fast.clone();
        groq.stt_service = "groq".into();
        assert_eq!(choose_stt(&groq, Some("gsk-456".into())), SttChoice::Cloud { service: "groq".into(), key: "gsk-456".into() });
        assert_eq!(choose_stt(&groq, None), SttChoice::Local { model: LocalModel::Base }, "missing groq key falls back to chosen local model");
    }

    #[test]
    fn swedish_has_its_own_model_and_whisper_helps_while_it_is_fetched() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let mut prefs = Prefs::default();
        assert_eq!(LocalModel::chosen(&prefs), LocalModel::Swedish);
        let mut fetched = Vec::new();
        assert_eq!(at_hand(data, LocalModel::Swedish, |_, m| fetched.push(m)), None);
        for file in [whisper_exe(data), model_path(data, LocalModel::Small)] {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "fixture").unwrap();
        }
        assert_eq!(at_hand(data, LocalModel::Swedish, |_, m| fetched.push(m)), Some(LocalModel::Small));
        assert_eq!(fetched, [LocalModel::Swedish; 2]);
        std::fs::create_dir_all(swedish_dir(data)).unwrap();
        for file in local_files(data, LocalModel::Swedish) {
            assert!(!local_ready(data, LocalModel::Swedish), "{} is missing", file.display());
            std::fs::write(file, "fixture").unwrap();
        }
        assert_eq!(at_hand(data, LocalModel::Swedish, |_, m| fetched.push(m)), Some(LocalModel::Swedish));
        assert_eq!(fetched.len(), 2, "nothing is fetched twice");
        prefs.voice_language = "en".into();
        assert_eq!(LocalModel::chosen(&prefs), LocalModel::Small, "the Swedish model knows no other language");
    }

    #[test]
    fn a_low_voice_is_heard_in_a_quiet_room_and_a_fan_is_not_speech() {
        let starts = |room: f32, voice: f32| {
            let mut vad = EnergyVad::new(VAD_THRESHOLD, VAD_SPEECH_MS, VAD_PAUSE_MS, VAD_MAX_MS).following_the_room();
            // The first frame of a real microphone is often empty.
            let mut events = vad.feed(0.0, 20);
            for _ in 0..200 { events.extend(vad.feed(room, 20)); }
            // A fan can be taken for speech until the first empty frame is forgotten.
            events.clear();
            for i in 0..50 { events.extend(vad.feed(if i % 10 == 9 { room } else { voice }, 20)); }
            events.contains(&VadEvent::SpeechStart) || vad.in_speech()
        };
        assert!(starts(0.001, 0.012), "a low voice was missed");
        assert!(!starts(0.03, 0.035), "a fan was taken for speech");
        assert!(starts(0.015, 0.09), "speech over a fan was missed");
    }

    #[test]
    fn what_is_said_shows_while_it_is_said() {
        let mut voice = Voice::default();
        voice.pretend("Kolla bygget.");
        let last = Instant::now() + Duration::from_secs(20);
        while voice.heard().is_empty() {
            assert!(Instant::now() < last, "nothing was written while the owner talked");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(matches!(voice.phase, Phase::Listening(_)) && voice.take_result().is_none());
        voice.finish_with_sup(Prefs::default(), None, PathBuf::new(), None);
        let said = loop {
            if let Some(said) = voice.take_result() { break said }
            assert!(Instant::now() < last);
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!((said, voice.phase.clone(), voice.heard()), (Ok("Kolla bygget.".into()), Phase::Idle, String::new()));
    }

    #[cfg(all(feature = "voice-memory-tests", windows, target_arch = "x86_64"))]
    fn read_synthetic_silence() {
        let data = std::env::var_os("ANTON_VOICE_DATA").expect("set the offline speech data folder");
        let files = swedish_files(Path::new(&data));
        engine::read(&files, &[], &vec![0.0; engine::RATE]).expect("Pianissimo inference");
        eprintln!("Pianissimo inference OK");
    }

    #[cfg(all(feature = "voice-memory-tests", windows, target_arch = "x86_64"))]
    fn minilm_session() -> impl FnMut() {
        let folder = std::env::var_os("ANTON_SEMANTIC_DIR").expect("set the offline MiniLM folder");
        let mut encode = jarvis_core::brain::test_encoder(Path::new(&folder)).expect("open MiniLM");
        move || {
            let vector = encode("Var är du?").expect("MiniLM inference");
            // Same independent reference as windows_encoder_matches_reference in jarvis-core.
            assert!((vector[0] - 0.13723393).abs() < 0.0001);
            assert!((vector.iter().map(|x| x * x).sum::<f32>() - 1.0).abs() < 1e-5);
            eprintln!("MiniLM inference OK");
        }
    }

    // Run each order in its own process with --ignored --exact so the runtime starts cold.
    #[cfg(all(feature = "voice-memory-tests", windows, target_arch = "x86_64"))]
    #[test]
    #[ignore = "requires both pinned local models"]
    fn speech_then_minilm() {
        read_synthetic_silence();
        let mut check = minilm_session();
        check();
        read_synthetic_silence();
        check();
    }

    #[cfg(all(feature = "voice-memory-tests", windows, target_arch = "x86_64"))]
    #[test]
    #[ignore = "requires both pinned local models"]
    fn minilm_then_speech() {
        let mut check = minilm_session();
        check();
        read_synthetic_silence();
        check();
        read_synthetic_silence();
    }

    /// Reads the recordings in ANTON_VOICE_SET (one path a line) with the model under ANTON_VOICE_DATA,
    /// whole and while they grow, and writes what it wrote to ANTON_VOICE_OUT.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn measure_swedish_speech() {
        let from = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("set {name}"));
        let data = PathBuf::from(from("ANTON_VOICE_DATA"));
        let (files, terms) = (swedish_files(&data), words::list(&Prefs::default()));
        let mut read = |sound: &[f32]| engine::read(&files, &terms, sound);
        let begun = Instant::now();
        read(&vec![0.0; 16_000]).unwrap();
        eprintln!("load {} ms", begun.elapsed().as_millis());
        let mut out = Vec::new();
        for path in std::fs::read_to_string(from("ANTON_VOICE_SET")).unwrap().lines() {
            let (sound, rate) = engine::samples(&std::fs::read(path).unwrap()).unwrap();
            let begun = Instant::now();
            let mut whole = live::Live::default();
            whole.read(&sound, rate, &mut read).unwrap();
            let ms = begun.elapsed().as_millis() as u64;
            let (mut live, mut end, mut longest) = (live::Live::default(), 0, 0);
            while end < sound.len() {
                end = (end + rate as usize).min(sound.len());
                let begun = Instant::now();
                live.read(&sound[live.from()..end], rate, &mut read).unwrap();
                longest = longest.max(begun.elapsed().as_millis() as u64);
            }
            out.push(serde_json::json!({"path": path, "whole": words::tidy(&whole.text()), "ms": ms, "live": words::tidy(&live.text()),
                "longest": longest, "seconds": sound.len() as f32 / rate as f32}));
        }
        std::fs::write(from("ANTON_VOICE_OUT"), serde_json::to_vec_pretty(&out).unwrap()).unwrap();
    }

    #[test]
    fn key_name_only_for_cloud_services() {
        assert_eq!(key_name("local"), None);
        assert_eq!(key_name("openai"), Some("OPENAI_API_KEY"));
        assert_eq!(key_name("groq"), Some("GROQ_API_KEY"));
    }

    #[test]
    fn builds_whisper_command_line() {
        let model = Path::new(r"R:\Apps\Anton\data\whisper\ggml-small-q5_1.bin");
        let wav = Path::new(r"R:\Apps\Anton\data\whisper\rec-1.wav");
        let args: Vec<String> = whisper_args(model, "sv", "", wav).into_iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, vec!["-m", r"R:\Apps\Anton\data\whisper\ggml-small-q5_1.bin", "-l", "sv", "-nt", "-np", "-f", r"R:\Apps\Anton\data\whisper\rec-1.wav"]);
        assert!(!args.iter().any(|a| a == "-tr" || a == "--translate"), "Swedish is never translated");

        let with_prompt: Vec<String> = whisper_args(model, "sv", "Ordlista: Anton, Codex.", wav).into_iter().map(|a| a.to_string_lossy().into_owned()).collect();
        let p = with_prompt.iter().position(|a| a == "--prompt").expect("glossary passed as --prompt");
        assert_eq!(with_prompt[p + 1], "Ordlista: Anton, Codex.");
        assert_eq!(with_prompt[p + 2], "-f");
        assert_eq!(with_prompt[p + 3], r"R:\Apps\Anton\data\whisper\rec-1.wav");
        assert!(!with_prompt.iter().any(|a| a == "-tr" || a == "--translate"));

        let auto_args: Vec<String> = whisper_args(model, "  ", "", wav).into_iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(auto_args[3], "auto");
    }

    #[test]
    fn glossary_prompt_uses_defaults_dedupes_and_caps() {
        let p = Prefs::default();
        let prompt = glossary_prompt(&p);
        for term in ["Anton", "Claude", "Codex", "GitHub", "Supabase", "Antigravity", "Blackmagic", "DaVinci Resolve", "Sony", "DJI", "RunPod", "Impeccable"] {
            assert!(prompt.contains(term), "default glossary includes {term}: {prompt}");
        }
        assert!(prompt.starts_with("Ordlista: ") && prompt.ends_with('.'));

        let mut own = p.clone();
        own.voice_glossary = vec!["Anton".into(), "  anton ".into(), "Atlas".into(), "".into()];
        assert_eq!(glossary_prompt(&own), "Ordlista: Anton, Atlas.");

        let mut many = p.clone();
        many.voice_glossary = (0..300).map(|i| format!("ord{i}")).collect();
        let prompt = glossary_prompt(&many);
        assert!(prompt.len() <= MAX_GLOSSARY_CHARS + 32, "prompt stays small: {}", prompt.len());
        assert!(prompt.ends_with('.'));
    }

    #[test]
    fn energy_vad_detects_speech_and_pause() {
        let mut vad = EnergyVad::new(0.02, 120, 700, 30_000);
        // Quiet frames do nothing.
        for _ in 0..20 {
            assert!(vad.feed(0.005, 20).is_empty());
        }
        // A short blip (less than 120 ms) is ignored.
        assert!(vad.feed(0.1, 20).is_empty());
        assert!(vad.feed(0.005, 20).is_empty());
        // Sustained speech emits SpeechStart after ~120 ms.
        let mut events = vec![];
        for i in 0..10 {
            events.extend(vad.feed(0.1, 20));
            if i < 5 {
                assert!(vad.in_speech() && events.contains(&VadEvent::SpeechStart) || !vad.in_speech());
            }
        }
        assert!(events.contains(&VadEvent::SpeechStart));
        assert!(vad.in_speech());
        // A pause shorter than 700 ms does not end the utterance.
        for _ in 0..30 {
            assert!(vad.feed(0.0, 20).is_empty());
        }
        assert!(vad.in_speech());
        // Once the pause passes 700 ms, SpeechEnd fires.
        let mut ended = false;
        for _ in 0..10 {
            ended |= vad.feed(0.0, 20).contains(&VadEvent::SpeechEnd);
        }
        assert!(ended && !vad.in_speech());
    }

    #[test]
    fn energy_vad_cuts_long_speech_at_max_length() {
        let mut vad = EnergyVad::new(0.02, 120, 700, 500);
        let mut starts = 0;
        let mut ends = 0;
        for _ in 0..60 {
            for e in vad.feed(0.2, 20) {
                match e {
                    VadEvent::SpeechStart => starts += 1,
                    VadEvent::SpeechEnd => ends += 1,
                }
            }
        }
        assert!(starts >= 2, "long speech is cut and a new utterance can start");
        assert!(ends >= 2);
    }

    #[test]
    fn conversation_chunker_collects_utterances_with_preroll() {
        let mut chunker = ConversationChunker::new(0.02, 120, 300, 30_000);
        let frame_len = 320usize; // 20 ms at 16 kHz
        let silent = vec![0.001f32; frame_len];
        let loud = vec![0.1f32; frame_len];
        let mut utterances = vec![];
        // 0.5 s silence, 0.4 s speech, 0.6 s silence (ends), then another 0.4 s speech + pause.
        for _ in 0..25 {
            let ev = chunker.push_frame(&silent, 20);
            assert!(ev.utterance.is_none());
        }
        for _ in 0..20 {
            let ev = chunker.push_frame(&loud, 20);
            assert!(ev.utterance.is_none());
        }
        for _ in 0..30 {
            if let Some(u) = chunker.push_frame(&silent, 20).utterance {
                utterances.push(u);
            }
        }
        assert_eq!(utterances.len(), 1);
        // Includes the 400 ms of speech plus some pre-roll and the trailing pause.
        assert!(utterances[0].len() > frame_len * 20, "utterance has all speech samples");
        assert!(utterances[0].len() < frame_len * 70, "not the whole silence");

        for _ in 0..20 {
            let ev = chunker.push_frame(&loud, 20);
            assert!(ev.utterance.is_none());
        }
        for _ in 0..30 {
            if let Some(u) = chunker.push_frame(&silent, 20).utterance {
                utterances.push(u);
            }
        }
        assert_eq!(utterances.len(), 2, "a second utterance after the pause is captured too");
    }

    #[test]
    fn conversation_queue_serializes_one_job_at_a_time_and_bounds_the_queue() {
        let mut q = ConvQueue::new();
        q.enqueue(b"first".to_vec());
        q.enqueue(b"second".to_vec());
        let (gen1, job1) = q.next_job().expect("first job starts");
        assert_eq!(job1.wav, b"first");
        assert!(q.next_job().is_none(), "no second Whisper while the first is running");
        assert!(q.finish(gen1), "result of the current generation is accepted");
        let (gen2, job2) = q.next_job().expect("second job starts after the first finishes");
        assert_eq!(job2.wav, b"second");
        assert_eq!(gen1, gen2);
        assert!(q.finish(gen2));

        for i in 0..10 {
            q.enqueue(format!("job-{i}").into_bytes());
        }
        assert_eq!(q.queued(), MAX_CONV_QUEUE, "the queue keeps only the newest jobs");
        let (gen, job) = q.next_job().unwrap();
        assert_eq!(job.wav, b"job-6", "oldest queued utterances were dropped");
        let _ = q.finish(gen);
    }

    #[test]
    fn conversation_queue_drops_queued_and_late_results_after_stop() {
        let mut q = ConvQueue::new();
        q.enqueue(b"stale".to_vec());
        let (old_gen, _) = q.next_job().unwrap();
        q.enqueue(b"queued".to_vec());
        q.cancel_all(); // stop_conversation: clears queue, bumps generation
        q.enqueue(b"fresh".to_vec());
        assert!(q.next_job().is_none(), "the old Whisper is still running, so a new session waits (no parallel Whisper)");
        assert!(!q.finish(old_gen), "a Whisper that finishes after stop is stale and must be dropped");
        let (new_gen, job) = q.next_job().expect("after the old worker has finished a new one can start");
        assert_eq!(job.wav, b"fresh", "utterances queued before stop were discarded");
        assert_ne!(new_gen, old_gen, "restarted sessions use a new generation");
        assert!(q.finish(new_gen));
    }

    fn headless_voice() -> (tempfile::TempDir, egui::Context, crate::app::JarvisApp) {
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let sup = jarvis_core::supervisor::Supervisor::new(
            dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), Arc::new(|_| None),
        );
        let mut app = crate::app::JarvisApp::headless(&ctx, dir.path().into(), sup).unwrap();
        app.prefs.voice_input = true;
        app.prefs.voice_conversation = false;
        (dir, ctx, app)
    }

    fn active_hands_free(app: &mut crate::app::JarvisApp) {
        app.prefs.voice_input = false;
        app.prefs.voice_conversation = true;
        app.prefs.speak_brief = false;
        app.prefs.morning_brief = false;
        app.prefs.reduce_motion = true;
        app.prefs.ui_language = "sv".into();
        assert!(app.save_prefs());
        app.services.voice.conversation = true;
        app.services.voice.phase = Phase::Listening(Instant::now());
        app.services.voice.samples.lock().unwrap().extend([0.3; 320]);
        app.services.voice.results.lock().unwrap().push(Ok("discard".into()));
    }

    #[test]
    fn hands_free_exit_button_stops_and_persists_without_sending() {
        let (_dir, _ctx, mut app) = headless_voice();
        active_hands_free(&mut app);
        crate::services::stop_listening(&mut app);
        assert!(!app.services.voice.is_conversation());
        assert_eq!(app.services.voice.phase, Phase::Idle);
        assert!(!app.prefs.voice_conversation);
        assert!(!Prefs::load(&app.store).voice_conversation);
        assert!(app.services.voice.samples.lock().unwrap().is_empty());
        assert!(app.services.voice.take_result().is_none());
    }

    #[test]
    fn hands_free_exit_button_keeps_mic_off_when_settings_are_locked() {
        let (dir, _ctx, mut app) = headless_voice();
        active_hands_free(&mut app);
        let writer = rusqlite::Connection::open(dir.path().join("jarvis.db")).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        crate::services::stop_listening(&mut app);
        writer.execute_batch("ROLLBACK").unwrap();
        assert!(!app.prefs.voice_conversation, "a failed save must not re-arm the microphone");
        assert!(!app.services.voice.is_conversation());
        assert!(Prefs::load(&app.store).voice_conversation, "the write was refused");
        assert!(!app.toasts.is_empty());
    }

    #[test]
    fn hands_free_exit_button_works_with_keyboard_and_reduced_motion() {
        use egui_kittest::kittest::Queryable;
        let (_dir, _ctx, mut app) = headless_voice();
        active_hands_free(&mut app);
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(880.0, 200.0))
            .with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app: &mut crate::app::JarvisApp| {
                let mut draft = String::new();
                let enabled = app.prefs.voice_input;
                assert!(crate::conv::composer(app, ui, "home", &mut draft, "", None, enabled, None).is_none());
            }, app);
        h.run_steps(3);
        h.get_by_label("Avsluta samtalsläge").focus();
        h.run_steps(3);
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert!(!h.state().prefs.voice_conversation);
        assert!(!h.state().services.voice.is_conversation());
        assert!(h.query_by_label("Avsluta samtalsläge").is_none());
    }

    #[test]
    fn hands_free_exit_button_on_welcome_matches_the_composer() {
        use egui_kittest::kittest::Queryable;
        let (_dir, _ctx, mut app) = headless_voice();
        active_hands_free(&mut app);
        let mut welcome = crate::welcome::WelcomeState::new(None);
        welcome.started = Instant::now() - Duration::from_secs(8);
        app.welcome = Some(welcome);
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1500.0, 920.0))
            .with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app| crate::welcome::welcome(app, ui, ""), app);
        h.run_steps(3);
        assert_eq!(h.query_all_by_label("Avsluta samtalsläge").count(), 2, "orb and composer");
        h.get_all_by_label("Avsluta samtalsläge").next().unwrap().click();
        h.run_steps(3);
        assert!(!h.state().prefs.voice_conversation);
        assert!(!h.state().services.voice.is_conversation());
        assert!(h.query_by_label("Avsluta samtalsläge").is_none());
    }

    #[test]
    fn voice_lifecycle_disabling_input_discards_a_live_capture() {
        let (_dir, ctx, mut app) = headless_voice();
        app.services.voice.phase = Phase::Listening(Instant::now());
        app.services.voice.samples.lock().unwrap().extend([0.3; 320]);
        *app.services.voice.level.lock().unwrap() = 0.3;
        app.services.voice_target = Some("original".into());
        app.prefs.voice_input = false;
        crate::services::voice(&mut app, &ctx);
        assert_eq!(app.services.voice.phase, Phase::Idle);
        assert!(app.services.voice.samples.lock().unwrap().is_empty());
        assert_eq!(*app.services.voice.level.lock().unwrap(), 0.0);
        assert!(app.services.voice_target.is_none());
    }

    #[test]
    fn voice_lifecycle_reenabling_input_cannot_deliver_a_late_transcript() {
        let (_dir, ctx, mut app) = headless_voice();
        app.services.voice.phase = Phase::Transcribing;
        let worker = app.services.voice.results.clone();
        app.prefs.voice_input = false;
        crate::services::voice(&mut app, &ctx);
        worker.lock().unwrap().push(Ok("discard".into()));
        app.prefs.voice_input = true;
        assert_eq!(app.services.voice.take_result(), None);
        assert_eq!(app.services.voice.phase, Phase::Idle);
    }

    #[test]
    fn voice_lifecycle_second_press_cannot_redirect_a_recording_or_transcript() {
        let (_dir, _ctx, mut app) = headless_voice();
        for phase in [Phase::Listening(Instant::now()), Phase::Transcribing] {
            app.services.voice.phase = phase.clone();
            app.services.voice_target = Some("original".into());
            crate::services::start_listening(&mut app, Some("other".into()));
            assert_eq!(app.services.voice_target.as_deref(), Some("original"));
            assert_eq!(app.services.voice.phase, phase);
        }
    }

    #[test]
    fn voice_lifecycle_hotkey_release_cannot_finish_a_click_started_recording() {
        let (_dir, ctx, mut app) = headless_voice();
        app.prefs.voice_key = "F9".into();
        let phase = Phase::Listening(Instant::now() + Duration::from_secs(3600));
        app.services.voice.phase = phase.clone();
        app.services.voice_target = Some("original".into());
        ctx.input_mut(|input| input.keys_down.insert(egui::Key::F9));
        crate::services::voice(&mut app, &ctx);
        ctx.input_mut(|input| input.keys_down.remove(&egui::Key::F9));
        crate::services::voice(&mut app, &ctx);
        assert_eq!(app.services.voice.phase, phase);
        assert_eq!(app.services.voice_target.as_deref(), Some("original"));
    }

    #[test]
    fn a_failed_recording_can_be_tried_again_and_goes_to_the_same_place() {
        use crate::app::UndoAction;
        let (_dir, ctx, mut app) = headless_voice();
        app.services.voice.phase = Phase::Transcribing;
        app.services.voice_target = Some("original".into());
        let failure = Err("The model is busy".to_owned());
        keep_failed(&app.services.voice.failed, &failure, vec![1, 2, 3]);
        app.services.voice.results.lock().unwrap().push(failure);
        crate::services::voice(&mut app, &ctx);
        let kept = app.toasts.iter().find_map(|t| t.undo.clone()).expect("no way to try again");
        let UndoAction::RetryVoice { wav, target } = kept else { panic!("another action") };
        assert_eq!((wav.as_slice(), target.as_deref()), ([1u8, 2, 3].as_slice(), Some("original")));

        // Silence gives the same answer every time.
        let silence = Err(NOTHING_HEARD.to_owned());
        keep_failed(&app.services.voice.failed, &silence, vec![1]);
        assert!(app.services.voice.take_failed().is_none());
    }

    /// Whisper is in place but cannot start, so that nothing is downloaded and the recording comes back.
    fn broken_whisper(app: &crate::app::JarvisApp) {
        let model = LocalModel::chosen(&app.prefs);
        std::fs::create_dir_all(whisper_dir(&app.data_dir).join("bin")).unwrap();
        std::fs::write(whisper_dir(&app.data_dir).join("bin").join("whisper-cli.exe"), "not a program").unwrap();
        std::fs::write(model_path(&app.data_dir, model), "not a model").unwrap();
        assert!(local_ready(&app.data_dir, model));
    }

    #[test]
    fn a_forgotten_recording_and_one_without_a_microphone_are_read_and_not_thrown_away() {
        use crate::app::UndoAction;
        let (_dir, ctx, mut app) = headless_voice();
        app.prefs.stt_service = "local".into();
        app.prefs.voice_language = "en".into(); // Whisper reads this one.
        broken_whisper(&app);
        for (seconds, lost) in [(MAX_RECORDING_SECS, None), (2, Some("Mikrofonen: borta"))] {
            app.toasts.clear();
            let voice = &mut app.services.voice;
            voice.rate = 100;
            voice.phase = Phase::Listening(Instant::now() - Duration::from_secs(1));
            *voice.samples.lock().unwrap() = vec![0.3; seconds * 100 - 1];
            crate::services::voice(&mut app, &ctx);
            assert!(matches!(app.services.voice.phase, Phase::Listening(_)), "the recording ended too early");

            record(&mut app.services.voice.samples.lock().unwrap(), &[0.3; 50], 1, recording_limit(100).min(seconds * 100), false);
            *app.services.voice.lost.lock().unwrap() = lost.map(str::to_owned);
            crate::services::voice(&mut app, &ctx);
            assert!(!matches!(app.services.voice.phase, Phase::Listening(_)), "the recording goes on for ever");
            assert_eq!(app.toasts.iter().any(|t| t.text.contains("borta")), lost.is_some());
            let start = Instant::now();
            let wav = loop {
                if let Some(UndoAction::RetryVoice { wav, .. }) = app.toasts.iter().find_map(|t| t.undo.clone()) {
                    break wav;
                }
                assert!(start.elapsed() < Duration::from_secs(60), "the recording is gone");
                std::thread::sleep(Duration::from_millis(10));
                crate::services::voice(&mut app, &ctx);
            };
            assert_eq!(wav.len(), 44 + seconds * 32_000);
            assert!(reading_time(WHISPER_TIMEOUT, &wav) >= Duration::from_secs(seconds as u64 * 2));
        }
    }

    #[test]
    fn hands_free_keeps_what_was_said_when_the_microphone_goes_and_opens_it_again() {
        let dir = tempfile::tempdir().unwrap();
        let prefs = Prefs::default();
        let mut voice = Voice::default();
        voice.conversation = true;
        voice.phase = Phase::Listening(Instant::now());
        voice.open = |_| Ok((48_000, None));
        // Another sentence is still being read, so nothing starts Whisper here.
        voice.conv_in_flight = Some((0, Arc::default()));
        voice.samples.lock().unwrap().extend([0.3; 8_000]);
        voice.tick_conversation_with_sup(&prefs, dir.path(), None);
        assert_eq!(voice.conv_jobs.queued(), 0, "still speaking");

        *voice.lost.lock().unwrap() = Some("gone".into());
        voice.tick_conversation_with_sup(&prefs, dir.path(), None);
        assert_eq!(voice.conv_jobs.jobs[0].wav.len(), 44 + 16_000, "half a second, at the rate it was recorded with");
        assert_eq!(voice.conv_jobs.jobs[0].keep.as_deref(), Some(jarvis_core::assistant::ID), "half a sentence is sent");
        answered(&mut voice).unwrap();
        assert_eq!((voice.rate, voice.mic_tries), (48_000, 1));
        assert!(voice.microphone_lost().is_none() && voice.microphone_gone().is_none());

        // Sound again. The next loss gets all its attempts.
        voice.samples.lock().unwrap().extend([0.0; 960]);
        voice.tick_conversation_with_sup(&prefs, dir.path(), None);
        assert_eq!(voice.mic_tries, 0);
    }

    /// Waits until Windows, or what stands in for it, has answered.
    fn answered(voice: &mut Voice) -> Result<(), String> {
        let start = Instant::now();
        while voice.opening.is_some() {
            assert!(start.elapsed() < Duration::from_secs(30), "the microphone never answered");
            voice.poll_mic()?;
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    }

    #[test]
    fn the_window_does_not_wait_for_the_microphone_and_a_key_that_is_let_go_closes_it() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        static READY: AtomicBool = AtomicBool::new(false);
        static OPENED: AtomicUsize = AtomicUsize::new(0);
        let (_dir, ctx, mut app) = headless_voice();
        app.prefs.voice_key = "F9".into();
        app.services.voice.open = |_| {
            let start = Instant::now();
            while !READY.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(60) { std::thread::sleep(Duration::from_millis(1)); }
            OPENED.fetch_add(1, Ordering::AcqRel);
            Ok((48_000, None))
        };
        ctx.input_mut(|input| input.keys_down.insert(egui::Key::F9));
        crate::services::voice(&mut app, &ctx);
        assert_eq!(OPENED.load(Ordering::Acquire), 0, "the window waited");
        assert_eq!(app.services.voice.phase, Phase::Idle, "he says that he listens before he does");
        assert!(!app.services.voice.is_idle());
        crate::services::start_listening(&mut app, Some("other".into()));
        assert!(app.services.voice_target.is_none(), "a second press changes who gets it");
        ctx.input_mut(|input| input.keys_down.remove(&egui::Key::F9));
        crate::services::voice(&mut app, &ctx);
        assert!(app.services.voice.is_idle() && app.services.voice.mic.is_none());

        crate::services::start_listening(&mut app, Some("team".into()));
        READY.store(true, Ordering::Release);
        answered(&mut app.services.voice).unwrap();
        assert!(matches!(app.services.voice.phase, Phase::Listening(_)));
        assert_eq!((app.services.voice.rate, app.services.voice_target.as_deref()), (48_000, Some("team")));
    }

    #[test]
    fn a_microphone_that_cannot_be_opened_is_told_once() {
        let (_dir, ctx, mut app) = headless_voice();
        app.services.voice.open = |_| Err("Ingen mikrofon hittades".into());
        let told = |app: &crate::app::JarvisApp| {
            let reason = crate::language::tr_text("Ingen mikrofon hittades");
            app.toasts.iter().filter(|t| t.text.contains(reason.as_str())).count()
        };
        for hands_free in [false, true] {
            app.toasts.clear();
            app.prefs.voice_conversation = hands_free;
            if !hands_free { crate::services::start_listening(&mut app, Some("team".into())); }
            let start = Instant::now();
            while told(&app) == 0 {
                assert!(start.elapsed() < Duration::from_secs(30), "nothing happens and nobody says why");
                crate::services::voice(&mut app, &ctx);
                std::thread::sleep(Duration::from_millis(1));
            }
            crate::services::voice(&mut app, &ctx);
            assert_eq!(told(&app), 1);
            assert!(app.services.voice.is_idle() && !app.prefs.voice_conversation && app.services.voice_target.is_none());
        }
    }

    #[test]
    fn a_panic_while_a_recording_is_read_gives_an_error_and_keeps_it() {
        let failed = Failed::default();
        let result = read_recording(&failed, vec![1, 2, 3], |_| panic!("expected in this test"));
        assert!(result.is_err(), "the owner waits for an answer that never comes");
        assert_eq!(failed.lock().unwrap().as_deref(), Some(&vec![1, 2, 3]));
    }

    #[test]
    fn too_much_sound_costs_hands_free_the_oldest_and_a_held_recording_the_newest() {
        for (hands_free, last) in [(true, 0.3), (false, 0.0)] {
            let mut kept = vec![0.0; 1_000];
            assert_eq!(record(&mut kept, &[0.3; 250], 1, 1_000, hands_free), 0.3);
            assert!(kept.len() <= 1_000 && kept.len() > 900);
            assert_eq!(kept[kept.len() - 100..], [last; 100], "hands-free: {hands_free}");
        }
        let mut voice = Voice::default();
        voice.open = |sound| Err(if sound.hands_free { "no microphone" } else { "it must know what it is opened for" }.into());
        voice.start_conversation().unwrap();
        assert_eq!(answered(&mut voice), Err("no microphone".into()));
        assert!(!voice.conversation && voice.is_idle());
    }

    #[test]
    fn hands_free_goes_on_listening_while_the_window_is_minimized() {
        let (_dir, ctx, mut app) = headless_voice();
        app.prefs.global_anton = false;
        app.prefs.pc_watch = false;
        app.prefs.phone_push = false;
        app.prefs.desktop_notifications = false;
        app.prefs.voice_conversation = true;
        let voice = &mut app.services.voice;
        voice.conversation = true;
        voice.phase = Phase::Listening(Instant::now());
        // Another sentence is still being read, so nothing starts Whisper here.
        voice.conv_in_flight = Some((0, Arc::default()));
        voice.samples.lock().unwrap().extend([0.3; 8_000]);
        voice.samples.lock().unwrap().extend([0.0; 16_000]);
        // eframe leaves the drawing out for a minimized window, so only this part runs.
        let minimized_tick = |app: &mut crate::app::JarvisApp| {
            let mut input = egui::RawInput::default();
            input.viewports.get_mut(&input.viewport_id).unwrap().minimized = Some(true);
            let mut output = ctx.run_ui(input, |_| {
                eframe::App::logic(app, &ctx, &mut eframe::Frame::_new_kittest());
            });
            output.textures_delta.clear();
            assert!(app.services.voice.samples.lock().unwrap().is_empty(), "the sound piles up");
        };
        minimized_tick(&mut app);
        assert_eq!(app.services.voice.conv_jobs.queued(), 0, "a one-second breath cut the sentence short");
        // Another 200 ms at 16 kHz completes the 1.2 second pause across frames.
        app.services.voice.samples.lock().unwrap().extend([0.0; 3_200]);
        minimized_tick(&mut app);
        assert_eq!(app.services.voice.conv_jobs.queued(), 1, "nobody hears the owner");
        app.sup.stop_all_and_wait(Duration::from_secs(5));
    }

    #[test]
    fn hands_free_says_so_when_the_microphone_never_comes_back() {
        let (_dir, ctx, mut app) = headless_voice();
        app.prefs.voice_conversation = true;
        assert!(app.save_prefs());
        let said: Arc<Mutex<Option<Result<String, String>>>> = Arc::default();
        let voice = &mut app.services.voice;
        voice.conversation = true;
        voice.phase = Phase::Listening(Instant::now());
        voice.open = |_| Err("Ingen mikrofon hittades".into());
        voice.conv_in_flight = Some((0, said.clone()));
        *voice.lost.lock().unwrap() = Some("gone".into());
        for tries in 1..=MIC_TRIES {
            app.services.voice.mic_tried = None;
            crate::services::voice(&mut app, &ctx);
            // The last attempt was just now, also on a computer that is busy.
            app.services.voice.mic_tried = Some(Instant::now() + Duration::from_secs(3600));
            answered(&mut app.services.voice).unwrap();
            crate::services::voice(&mut app, &ctx);
            assert_eq!(app.services.voice.mic_tries, tries);
        }
        assert!(app.services.voice.is_conversation(), "the last sentence has not been read yet");
        *said.lock().unwrap() = Some(Err("fixture answer".into()));
        crate::services::voice(&mut app, &ctx);
        assert!(!app.services.voice.is_conversation() && !app.prefs.voice_conversation);
        assert!(!Prefs::load(&app.store).voice_conversation);
        let reason = crate::language::tr_text("Ingen mikrofon hittades");
        for text in ["fixture answer", reason.as_str()] {
            assert!(app.toasts.iter().any(|t| t.text.contains(text)), "{text}");
        }
    }

    #[test]
    fn spoken_text_that_cannot_be_sent_stays_in_the_writing_field() {
        let (_dir, _ctx, mut app) = headless_voice();
        app.ui_for("gone").draft = "Already here".into();
        crate::services::deliver_voice(&mut app, Some("gone"), "Order more paint");
        assert_eq!(app.ui_for("gone").draft, "Already here\nOrder more paint");
    }

    #[test]
    fn voice_lifecycle_short_tap_discards_samples_and_destination() {
        let (_dir, _ctx, mut app) = headless_voice();
        app.services.voice_target = Some("original".into());
        // Saturating elapsed time guarantees a short tap even on a suspended test host.
        app.services.voice.phase = Phase::Listening(Instant::now() + Duration::from_secs(3600));
        app.services.voice.samples.lock().unwrap().extend([0.3; 320]);
        crate::services::stop_listening(&mut app);
        assert_eq!(app.services.voice.phase, Phase::Idle);
        assert!(app.services.voice.samples.lock().unwrap().is_empty());
        assert!(app.services.voice_target.is_none());
    }

    #[test]
    fn voice_lifecycle_stopping_hands_free_discards_ready_text_and_partial_audio() {
        let mut voice = Voice::default();
        voice.conversation = true;
        voice.phase = Phase::Listening(Instant::now());
        for _ in 0..8 {
            voice.chunker.push_frame(&[0.3; 320], VAD_FRAME_MS);
        }
        assert!(!voice.chunker.utterance.is_empty());
        voice.conv_jobs.enqueue(vec![1]);
        let (generation, _) = voice.conv_jobs.next_job().unwrap();
        voice.conv_in_flight = Some((generation, Arc::new(Mutex::new(Some(Ok("discard".into()))))));
        voice.poll_conv_results();
        assert_eq!(voice.results.lock().unwrap().len(), 1);
        voice.stop_conversation();
        assert_eq!(voice.take_result(), None);
        assert!(voice.chunker.utterance.is_empty());
        assert!(voice.chunker.preroll.is_empty());
        assert!(!voice.chunker.vad.in_speech());
    }

    fn simulated_speaker() -> (std::process::Child, std::process::ChildStdin, std::process::ChildStderr) {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", "voice::tests::voice_lifecycle_speaker_ends_on_stop_and_exit", "--nocapture"])
            .env("ANTON_TEST_VOICE_PIPE", "1").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
        jarvis_core::providers::hide_window(&mut command);
        let mut child = command.spawn().unwrap();
        let input = child.stdin.take().unwrap();
        let mut output = child.stderr.take().unwrap();
        let mut ready = [0];
        output.read_exact(&mut ready).unwrap();
        assert_eq!(ready, [b'R']);
        (child, input, output)
    }

    #[test]
    fn voice_lifecycle_only_sustained_speech_interrupts_a_reply() {
        let dir = tempfile::tempdir().unwrap();
        let (child, _input, _output) = simulated_speaker();
        let mut voice = Voice::default();
        voice.conversation = true;
        voice.phase = Phase::Listening(Instant::now());
        voice.speaker = Some(child);
        let prefs = Prefs::default();
        let mut frame = |value| {
            voice.samples.lock().unwrap().extend([value; 320]);
            voice.tick_conversation_with_sup(&prefs, dir.path(), None)
        };
        for _ in 0..12 { assert!(!frame(0.3)); }
        assert!(!frame(0.0), "quiet resets the interruption timer");
        for _ in 0..12 { assert!(!frame(0.3)); }
        assert!(frame(0.3), "260 ms of speech should stop the speaker");
        assert!(!voice.speaker_active());
        assert_eq!(voice.conv_jobs.queued(), 0);
        assert!(voice.conv_in_flight.is_none());
    }

    fn check_interruption_across_replies(natural_end: bool) {
        let dir = tempfile::tempdir().unwrap();
        let prefs = Prefs::default();
        let mut voice = Voice::default();
        voice.conversation = true;
        voice.phase = Phase::Listening(Instant::now());
        let loud_frame = |voice: &mut Voice| {
            voice.samples.lock().unwrap().extend([0.3; 320]);
            voice.tick_conversation_with_sup(&prefs, dir.path(), None)
        };

        let (first, input, _output) = simulated_speaker();
        voice.speaker = Some(first);
        for _ in 0..12 { assert!(!loud_frame(&mut voice)); }
        assert!(voice.speaker_active());
        if natural_end {
            drop(input);
            assert!(voice.speaker.as_mut().unwrap().wait().unwrap().success());
        } else {
            voice.stop_speaking();
        }
        assert!(!voice.speaker_active());

        let (second, _input, _output) = simulated_speaker();
        voice.speaker = Some(second);
        assert!(!loud_frame(&mut voice), "20 ms must not combine with the previous reply's 240 ms");
        for _ in 0..11 { assert!(!loud_frame(&mut voice)); }
        assert!(voice.speaker_active());
        assert!(loud_frame(&mut voice), "260 ms within one reply must still interrupt");
        assert!(!voice.speaker_active());
    }

    #[test]
    fn interruption_budget_resets_when_a_reply_is_cancelled() {
        check_interruption_across_replies(false);
    }

    #[test]
    fn interruption_budget_resets_when_a_reply_ends() {
        check_interruption_across_replies(true);
    }

    // The test process stands in for speech synthesis. It announces readiness
    // and waits for a byte. An orphaned speaker can still reply after shutdown.
    #[test]
    fn voice_lifecycle_speaker_ends_on_stop_and_exit() {
        const CHILD: &str = "ANTON_TEST_VOICE_PIPE";
        if std::env::var_os(CHILD).is_some() {
            std::io::stderr().write_all(b"R").unwrap();
            let mut input = [0];
            if std::io::stdin().read(&mut input).unwrap() == 1 {
                std::io::stderr().write_all(b"S").unwrap();
            }
            return;
        }
        let mut responses = Vec::new();
        for stop in [true, false] {
            let (child, mut input, mut output) = simulated_speaker();
            let mut voice = Voice::default();
            voice.conversation = true;
            voice.speaker = Some(child);
            if stop { voice.stop_conversation(); }
            let retained = stop && voice.speaker.is_some();
            drop(voice);
            // The input may be closed as soon as the process exits.
            if let Err(error) = input.write_all(b"?") {
                assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
            }
            drop(input);
            let mut reply = Vec::new();
            output.read_to_end(&mut reply).unwrap();
            responses.push((retained, reply));
        }
        assert_eq!(responses, [(false, Vec::<u8>::new()), (false, Vec::<u8>::new())]);
    }

    #[test]
    fn late_conversation_result_is_not_delivered_after_stop() {
        let mut v = Voice::default();
        v.conversation = true;
        v.conv_jobs.enqueue(b"wav".to_vec());
        let (gen, _) = v.conv_jobs.next_job().unwrap();
        let slot: Arc<Mutex<Option<Result<String, String>>>> = Arc::new(Mutex::new(Some(Ok("stale words".into()))));
        v.conv_in_flight = Some((gen, slot));
        v.conversation = false;
        v.conv_jobs.cancel_all();
        v.poll_conv_results();
        assert!(v.results.lock().unwrap().is_empty(), "late result after stop must not reach the UI");
        assert!(v.conv_in_flight.is_none(), "the worker slot is released after the stale result is dropped");
    }

    #[test]
    fn parses_whisper_output() {
        assert_eq!(parse_whisper_output("\n  Öppna inställningar och ändra språk.  \r\n").unwrap(), "Öppna inställningar och ändra språk.");
        assert_eq!(parse_whisper_output("[BLANK_AUDIO]\n  Hej Anton \n hur går det? \n").unwrap(), "Hej Anton hur går det?");
        assert!(parse_whisper_output("  \n[BLANK_AUDIO]\n  ").is_err());
        assert!(parse_whisper_output("").is_err());
    }

    #[test]
    fn resolves_model_and_exe_paths_under_data_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        assert_eq!(whisper_dir(data), data.join("whisper"));
        assert_eq!(model_path(data, LocalModel::Small), data.join("whisper").join("ggml-small-q5_1.bin"));
        assert_eq!(model_path(data, LocalModel::Base), data.join("whisper").join("ggml-base-q5_1.bin"));
        assert!(!local_ready(data, LocalModel::Small));

        let release_exe = data.join("whisper").join("bin").join("Release").join("whisper-cli.exe");
        std::fs::create_dir_all(release_exe.parent().unwrap()).unwrap();
        std::fs::write(&release_exe, b"stub").unwrap();
        assert_eq!(whisper_exe(data), release_exe);
        assert!(!local_ready(data, LocalModel::Small), "still missing model");

        std::fs::write(model_path(data, LocalModel::Small), b"model").unwrap();
        assert!(local_ready(data, LocalModel::Small));
        assert!(!local_ready(data, LocalModel::Base));

        // Flat bin/whisper-cli.exe also works when Release/ is absent.
        std::fs::remove_file(&release_exe).unwrap();
        let flat_exe = data.join("whisper").join("bin").join("whisper-cli.exe");
        std::fs::write(&flat_exe, b"stub").unwrap();
        assert_eq!(whisper_exe(data), flat_exe);
        assert!(local_ready(data, LocalModel::Small));
    }

    #[test]
    fn run_whisper_reports_missing_exe_in_swedish() {
        let tmp = tempfile::tempdir().unwrap();
        let err = run_whisper(&tmp.path().join("no-such-whisper.exe"), &tmp.path().join("m.bin"), "sv", "", &tmp.path().join("a.wav"), Duration::from_secs(5)).unwrap_err();
        assert!(err.contains("Kunde inte starta lokal Whisper"), "unexpected error: {err}");
    }

    #[test]
    fn model_hashes_are_real_sha256_of_the_pinned_files() {
        // Hugging Face shows an xetHash next to the file; that is not SHA-256 and would fail
        // every download. These are the SHA-256 of ggml-base.bin and ggml-small.bin.
        assert_eq!(LocalModel::Base.sha256(), "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898");
        assert_eq!(LocalModel::Small.sha256(), "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb");
    }

    #[test]
    fn sha256_mismatch_deletes_part_and_reports_swedish_error() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("ggml-small-q5_1.bin");
        let part = part_path(&dest);
        std::fs::write(&part, b"corrupt model bytes").unwrap();

        let err = verify_and_install_part(&part, &dest, LocalModel::Small.sha256(), "röstmodellen").unwrap_err();
        assert!(err.contains("Kontrollsumman"), "expected Swedish checksum error: {err}");
        assert!(err.contains("röstmodellen"), "error should name the model, not Whisper: {err}");
        assert!(!err.contains("Whisper"), "model error must not blame Whisper: {err}");
        assert!(!part.exists(), "mismatched .part file must be deleted");
        assert!(!dest.exists(), "mismatched file must never be renamed into place");

        // Matching SHA-256 installs the file cleanly.
        std::fs::write(&part, b"hello").unwrap();
        let hello_sha256 = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        verify_and_install_part(&part, &dest, hello_sha256, "röstmodellen").unwrap();
        assert!(!part.exists());
        assert_eq!(std::fs::read(&dest).unwrap(), b"hello");
    }

    #[test]
    fn a_damaged_model_file_is_removed_so_that_it_is_fetched_again() {
        let tmp = tempfile::tempdir().unwrap();
        for file in local_files(tmp.path(), LocalModel::Swedish).into_iter().chain(local_files(tmp.path(), LocalModel::Small)) {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "damaged").unwrap();
        }
        let prefs = Prefs::default();
        assert!(!spare_ready(&prefs, None, tmp.path()));
        assert!(remove_damaged(tmp.path()));
        assert!(!local_ready(tmp.path(), LocalModel::Swedish));
        assert!(spare_ready(&prefs, None, tmp.path()), "Whisper reads the recording meanwhile");
    }

    #[test]
    fn recordings_left_by_a_stopped_program_are_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = whisper_dir(tmp.path());
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["rec-1.wav", "ggml-small-q5_1.bin", "record.wav"] {
            std::fs::write(dir.join(name), "x").unwrap();
        }
        clear_leftovers(tmp.path());
        assert!(!dir.join("rec-1.wav").exists());
        assert!(dir.join("ggml-small-q5_1.bin").exists() && dir.join("record.wav").exists());
    }

    #[test]
    fn new_words_keep_a_low_voice_from_being_taken_for_silence() {
        let mut voice = Voice::default();
        voice.pretend("Kolla ljudet.");
        let Some(long_ago) = Instant::now().checked_sub(QUIET * 2) else { return };
        while voice.heard().is_empty() {
            std::thread::sleep(Duration::from_millis(5));
        }
        voice.loud = long_ago;
        assert!(!voice.forgotten(), "words were read just now");
        voice.loud = long_ago;
        assert!(voice.forgotten(), "nothing new was said");
        voice.loud = long_ago;
        *voice.level.lock().unwrap() = 0.3;
        assert!(!voice.forgotten(), "the owner talks, and the words have not come yet");
        *voice.level.lock().unwrap() = 0.0;
        voice.loud = long_ago;
        voice.conversation = true;
        assert!(!voice.forgotten(), "voice mode listens until it is turned off");
    }

    #[test]
    fn a_recording_that_the_owner_did_not_end_is_never_sent_by_itself() {
        let (_dir, ctx, mut app) = headless_voice();
        app.route = crate::app::Route::Home;
        app.prefs.voice_key = "F9".into();
        app.services.voice.open = |_| Ok((16_000, None));
        for why in ["lost", "long", "forgotten"] {
            app.toasts.clear();
            app.idea.clear();
            // Release the key in the same frame as the interruption.
            ctx.input_mut(|input| input.keys_down.insert(egui::Key::F9));
            crate::services::voice(&mut app, &ctx);
            ctx.input_mut(|input| input.keys_down.remove(&egui::Key::F9));
            let voice = &mut app.services.voice;
            answered(voice).unwrap();
            assert!(matches!(voice.phase, Phase::Listening(_)));
            voice.pretend("Radera allt.");
            match why {
                "lost" => voice.lose_the_microphone(),
                "long" => {
                    // Only the limit goes by this rate, so that the test needs less sound.
                    voice.rate = 100;
                    *voice.samples.lock().unwrap() = vec![0.2; recording_limit(100)];
                }
                _ => {
                    let Some(long_ago) = Instant::now().checked_sub(QUIET * 2) else { continue };
                    while voice.heard().is_empty() { std::thread::sleep(Duration::from_millis(5)); }
                    (voice.read, voice.loud) = (voice.heard(), long_ago);
                }
            }
            let start = Instant::now();
            while app.idea.is_empty() {
                assert!(start.elapsed() < Duration::from_secs(30), "{why}: the words are gone");
                crate::services::voice(&mut app, &ctx);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(app.idea, "Radera allt.", "{why}");
            assert!(app.services.voice_submit.is_none(), "{why}: it sends itself");
            assert!(app.toasts.iter().any(|t| matches!(t.kind, crate::app::ToastKind::Error)), "{why}: nobody says why it stopped");
            assert!(app.store.messages(jarvis_core::assistant::ID, 50).unwrap().iter().all(|m| m.text != "Radera allt."), "{why}: it was sent");
        }
    }

    #[test]
    fn a_late_transcript_stays_separate_from_speech_restored_during_shutdown() {
        let (_dir, _ctx, mut app) = headless_voice();
        app.closing.store(true, std::sync::atomic::Ordering::Release);
        app.services.voice.phase = Phase::Transcribing;
        crate::services::deliver_voice(&mut app, None, "Andra texten.");

        // The first shutdown poll finds no partial or final text. An unsent message
        // returns to the empty draft before the last words arrive.
        let mut words = crate::services::keep_last_words(&mut app);
        crate::services::swap_last_words(&mut app, &mut words);
        crate::services::keep_unsent_speech(&mut app);
        assert_eq!(app.idea, "Andra texten.");
        app.services.voice.results.lock().unwrap().push(Ok("Första texten.".into()));
        crate::services::swap_last_words(&mut app, &mut words);
        crate::services::swap_last_words(&mut app, &mut words);

        assert_eq!(app.idea, "Första texten.\nAndra texten.");
        assert!(app.services.voice_submit.is_none());
        assert!(app.store.messages(jarvis_core::assistant::ID, 50).unwrap().iter()
            .all(|m| !m.text.contains("texten.")), "speech was sent during shutdown");
    }

    /// Voice mode, where the next recording in the queue has just been read as `said`.
    fn read_next(app: &mut crate::app::JarvisApp, ctx: &egui::Context, said: &str) {
        let voice = &mut app.services.voice;
        let (generation, _) = voice.next_conv_job().expect("nothing to read");
        voice.conv_in_flight = Some((generation, Arc::new(Mutex::new(Some(Ok(said.into()))))));
        crate::services::voice(app, ctx);
    }

    #[test]
    fn voice_mode_never_sends_what_is_read_again_or_was_cut_off() {
        let (_dir, ctx, mut app) = headless_voice();
        active_hands_free(&mut app);
        (app.services.voice.samples, app.services.voice.results) = (Arc::default(), Arc::default());
        crate::services::retry_voice(&mut app, Arc::new(vec![1]), Some("thread".into()));
        read_next(&mut app, &ctx, "Radera allt.");
        assert_eq!(app.ui_for("thread").draft, "Radera allt.");
        assert_eq!(app.idea, "", "it went to the wrong chat");

        // The microphone goes in the middle of a sentence.
        let voice = &mut app.services.voice;
        voice.open = |_| Ok((16_000, None));
        for _ in 0..8 { voice.chunker.push_frame(&[0.3; 320], VAD_FRAME_MS); }
        *voice.lost.lock().unwrap() = Some("gone".into());
        voice.reopen_mic();
        app.toasts.clear();
        read_next(&mut app, &ctx, "Ta bort");
        assert_eq!(app.idea, "Ta bort");
        assert!(!app.toasts.is_empty(), "nobody says where the words are");
        for chat in ["thread", jarvis_core::assistant::ID] {
            let sent = app.store.messages(chat, 50).unwrap();
            assert!(sent.iter().all(|m| !["Radera allt.", "Ta bort"].contains(&m.text.as_str())), "it was sent");
        }
    }

    #[test]
    fn a_recording_that_was_to_be_read_again_comes_back_when_the_owner_stops_it() {
        use crate::app::UndoAction;
        let (_dir, ctx, mut app) = headless_voice();
        let back = |app: &mut crate::app::JarvisApp, why: &str| {
            crate::services::voice(app, &ctx);
            let kept = app.toasts.iter().find_map(|t| t.undo.clone());
            let Some(UndoAction::RetryVoice { wav, target }) = kept else { panic!("{why}: the recording is gone") };
            assert_eq!((wav.as_slice(), target.as_deref()), ([1u8, 2].as_slice(), Some("thread")), "{why}");
            app.toasts.clear();
        };
        app.services.voice.phase = Phase::Transcribing;
        app.services.voice.again = Some((Arc::new(vec![1, 2]), "thread".into()));
        crate::services::forget_speech(&mut app);
        back(&mut app, "Esc");

        active_hands_free(&mut app);
        crate::services::retry_voice(&mut app, Arc::new(vec![1, 2]), Some("thread".into()));
        crate::services::stop_listening(&mut app);
        back(&mut app, "voice mode off");

        app.services.voice.open = |_| Err("Ingen mikrofon hittades".into());
        app.services.voice.start_conversation().unwrap();
        crate::services::retry_voice(&mut app, Arc::new(vec![1, 2]), Some("thread".into()));
        assert!(answered(&mut app.services.voice).is_err());
        assert!(app.services.voice.again.is_none() && app.services.voice.is_idle());
        back(&mut app, "no microphone");
    }

    #[test]
    fn a_full_queue_gives_up_speech_before_a_recording_to_read_again() {
        let mut voice = Voice::default();
        voice.queue(vec![9], Some("thread".into()));
        for n in 0..MAX_CONV_QUEUE { voice.queue(vec![n as u8], None); }
        assert_eq!(voice.conv_jobs.queued(), MAX_CONV_QUEUE);
        assert!(voice.unread.is_empty());
        for n in 0..MAX_CONV_QUEUE { voice.queue(vec![n as u8], Some("thread".into())); }
        assert_eq!(voice.conv_jobs.queued(), MAX_CONV_QUEUE);
        assert_eq!(voice.take_unread(), [(Arc::new(vec![9]), "thread".to_owned())], "it disappeared without a word");
    }

    #[test]
    fn a_recording_is_read_with_the_rate_of_the_microphone() {
        let mut voice = Voice::default();
        voice.open = |sound| {
            sound.samples.lock().unwrap().extend(vec![0.2; 48_000]);
            Ok((48_000, None))
        };
        voice.start(Some(Box::new(|sound| Ok(sound.len().to_string()))));
        assert!(voice.follow.is_none(), "it reads before the rate is known");
        answered(&mut voice).unwrap();
        assert!(voice.close_microphone());
        let start = Instant::now();
        let read = loop {
            if let Some(read) = voice.last_words() { break read.unwrap(); }
            assert!(start.elapsed() < Duration::from_secs(30), "the last words never came");
            std::thread::sleep(Duration::from_millis(5));
        };
        let length: i64 = read.parse().unwrap();
        assert!((length - 16_000).abs() < 100, "one second became {length} samples");
        assert!(!Voice::default().close_microphone(), "nothing was said");
    }

    #[test]
    fn phone_voice_starts_background_download_instead_of_blocking() {
        let tmp = tempfile::tempdir().unwrap();
        let prefs = Prefs::default();
        let mut kicked: Option<(PathBuf, LocalModel)> = None;
        let err = transcribe_phone_with(None, tmp.path(), &prefs, None, b"RIFF", |dir, model| {
            kicked = Some((dir, model));
        })
        .unwrap_err();
        assert_eq!(err, "Rösten laddas ner, försök igen om en stund");
        assert_eq!(kicked, Some((tmp.path().to_path_buf(), LocalModel::Swedish)));

        // Cloud service without key falls back to local and also kicks background download.
        let mut fallback = prefs.clone();
        fallback.stt_service = "openai".into();
        fallback.voice_model = "base".into();
        let mut kicked2 = None;
        let err2 = transcribe_phone_with(None, tmp.path(), &fallback, None, b"RIFF", |dir, model| {
            kicked2 = Some((dir, model));
        })
        .unwrap_err();
        assert_eq!(err2, "Rösten laddas ner, försök igen om en stund");
        assert_eq!(kicked2, Some((tmp.path().to_path_buf(), LocalModel::Base)));
    }

    #[test]
    fn cloud_requests_never_receive_the_glossary_or_a_prompt_field() {
        let mut prefs = Prefs::default();
        prefs.voice_glossary.push("HemligtOrd".into());
        let prompt = glossary_prompt(&prefs);
        assert!(prompt.contains("HemligtOrd") && prompt.contains("Ordlista"));
        for service in ["openai", "groq"] {
            let body = cloud_body("----probe", service, "sv", b"RIFF");
            let text = String::from_utf8_lossy(&body);
            assert!(text.contains("name=\"model\""), "{service}: model field present");
            assert!(text.contains("name=\"language\""), "{service}: language field present");
            assert!(text.contains("name=\"response_format\""), "{service}: response_format present");
            assert!(!text.contains("name=\"prompt\""), "{service}: cloud request must have no prompt field");
            assert!(!text.contains("Ordlista"), "{service}: glossary prompt leaked to cloud");
            assert!(!text.contains("HemligtOrd"), "{service}: owner glossary word leaked to cloud");
            assert!(!text.contains("Anton, Claude"), "{service}: default glossary leaked to cloud");
        }
    }

    #[test]
    fn conversation_mode_stays_local_even_with_a_cloud_service_and_key() {
        let tmp = tempfile::tempdir().unwrap();
        let mut prefs = Prefs::default();
        prefs.stt_service = "openai".into();
        prefs.voice_glossary.push("HemligtOrd".into());
        // With a cloud key configured, conversation still picks local Whisper (the local
        // download kick fires and no cloud request is made).
        let mut kicked: Option<(PathBuf, LocalModel)> = None;
        let err = transcribe_conversation_phone_with(None, tmp.path(), &prefs, b"RIFF", |dir, model| {
            kicked = Some((dir, model));
        })
        .unwrap_err();
        assert_eq!(err, "Rösten laddas ner, försök igen om en stund");
        assert_eq!(kicked, Some((tmp.path().to_path_buf(), LocalModel::Swedish)));
        // The same holds for groq too.
        prefs.stt_service = "groq".into();
        let mut kicked2 = None;
        let err2 = transcribe_conversation_phone_with(None, tmp.path(), &prefs, b"RIFF", |dir, model| {
            kicked2 = Some((dir, model));
        })
        .unwrap_err();
        assert_eq!(err2, "Rösten laddas ner, försök igen om en stund");
        assert_eq!(kicked2, Some((tmp.path().to_path_buf(), LocalModel::Swedish)));
    }

    #[test]
    fn panic_in_download_worker_sets_failed_and_does_not_poison() {
        let _hold = lock_dl();
        drop(_hold);
        set_download(DownloadState::Running { model: LocalModel::Small, step: "Test".into(), done_bytes: 0, total_bytes: None });
        run_download_guarded(std::panic::AssertUnwindSafe(|| {
            let _g = lock_dl();
            panic!("simulated download panic");
        }));
        assert!(matches!(download_status(), DownloadState::Failed(_)), "panic must not leave state Running");
        // Subsequent lock acquisition succeeds without poisoning.
        let _again = lock_dl();
        set_download(DownloadState::Idle);
    }

    #[test]
    fn whisper_runs_during_a_pause_and_waits_only_for_another_recording() {
        let tmp = tempfile::tempdir().unwrap();
        let sup = jarvis_core::supervisor::Supervisor::new(
            tmp.path().join("jarvis.db"),
            tmp.path().to_path_buf(),
            tmp.path().join("jarvis-mcp.exe"),
            jarvis_core::supervisor::default_resolver(),
        );
        sup.pause_heavy();
        assert_eq!(with_whisper_lease_within(Some(&sup), Duration::ZERO, || Ok(1)), Ok(1), "a pause held up speech");

        let recording = Arc::new(std::sync::Barrier::new(2));
        let other = std::thread::spawn({
            let (sup, recording) = (sup.clone(), recording.clone());
            move || with_whisper_lease(Some(&sup), || {
                recording.wait();
                std::thread::sleep(Duration::from_millis(400));
                Ok(())
            })
        });
        recording.wait();
        let refused = with_whisper_lease_within(Some(&sup), Duration::ZERO, || Ok(())).unwrap_err();
        assert!(refused.contains("Rösten väntar i resurskö"), "{refused}");
        assert_eq!(with_whisper_lease(Some(&sup), || Ok(2)), Ok(2), "the second recording was dropped");
        other.join().unwrap().unwrap();
        // Transient Whisper queue request must not leak into queued/active after returning.
        let st = sup.resource_status();
        assert!(st.active.is_empty() && st.queued.is_empty());
    }
}
