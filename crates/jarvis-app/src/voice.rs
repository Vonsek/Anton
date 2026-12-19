//! Talk to Anton: hold the voice key, speak, let go. The recording is turned into text by
//! local whisper.cpp by default (free, no key needed) or the cloud service picked in settings,
//! and sent to Anton. Anton answers aloud with a Windows voice when "Läs upp svar" is on.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use jarvis_core::prefs::Prefs;
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Idle,
    Listening(Instant),
    Transcribing,
}

/// Energy VAD tuning for conversation mode. Frames are 20 ms; speech starts after 120 ms of
/// loudness, an utterance ends after 700 ms of quiet (or 30 s of speech).
pub const VAD_FRAME_MS: u32 = 20;
pub const VAD_THRESHOLD: f32 = 0.02;
pub const VAD_SPEECH_MS: u32 = 120;
pub const VAD_PAUSE_MS: u32 = 700;
pub const VAD_MAX_MS: u32 = 30_000;
/// While Anton is reading a reply, only louder, sustained speech (the owner cutting in) stops it.
pub const INTERRUPT_THRESHOLD: f32 = 0.08;
pub const INTERRUPT_SPEECH_MS: u32 = 250;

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
}

impl EnergyVad {
    pub fn new(threshold: f32, speech_ms: u32, pause_ms: u32, max_ms: u32) -> Self {
        EnergyVad { threshold, speech_ms, pause_ms, max_ms, in_speech: false, speech_run: 0, silence_run: 0, total_ms: 0 }
    }

    pub fn in_speech(&self) -> bool {
        self.in_speech
    }

    /// Feeds one frame's RMS level and length; returns SpeechStart/SpeechEnd when they happen.
    pub fn feed(&mut self, rms: f32, frame_ms: u32) -> Vec<VadEvent> {
        let mut events = Vec::new();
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

    pub fn reset(&mut self) {
        let (t, s, p, m) = (self.vad.threshold, self.vad.speech_ms, self.vad.pause_ms, self.vad.max_ms);
        *self = Self::new(t, s, p, m);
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
    jobs: VecDeque<Vec<u8>>,
}

impl ConvQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn enqueue(&mut self, wav: Vec<u8>) {
        if self.jobs.len() >= MAX_CONV_QUEUE {
            self.jobs.pop_front();
        }
        self.jobs.push_back(wav);
    }

    pub fn queued(&self) -> usize {
        self.jobs.len()
    }

    /// Hands out the next job only when none is running, with the session generation it
    /// belongs to.
    pub fn next_job(&mut self) -> Option<(u64, Vec<u8>)> {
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

pub struct Voice {
    pub phase: Phase,
    samples: Arc<Mutex<Vec<f32>>>,
    rate: u32,
    stream: Option<cpal::Stream>,
    /// Finished transcriptions (or errors) waiting for the UI.
    pub results: Arc<Mutex<Vec<Result<String, String>>>>,
    speaker: Option<std::process::Child>,
    /// Loudness of the last chunk, 0..1, for the listening ring.
    pub level: Arc<Mutex<f32>>,
    conversation: bool,
    conv_pending: Vec<f32>,
    chunker: ConversationChunker,
    interrupt_run_ms: u32,
    conv_jobs: ConvQueue,
    conv_in_flight: Option<(u64, Arc<Mutex<Option<Result<String, String>>>>)>,
}

impl Default for Voice {
    fn default() -> Self {
        Voice {
            phase: Phase::Idle,
            samples: Arc::default(),
            rate: 16_000,
            stream: None,
            results: Arc::default(),
            speaker: None,
            level: Arc::default(),
            conversation: false,
            conv_pending: Vec::new(),
            chunker: ConversationChunker::new(VAD_THRESHOLD, VAD_SPEECH_MS, VAD_PAUSE_MS, VAD_MAX_MS),
            interrupt_run_ms: 0,
            conv_jobs: ConvQueue::new(),
            conv_in_flight: None,
        }
    }
}

impl Voice {
    pub fn start(&mut self) -> Result<(), String> {
        if self.phase != Phase::Idle {
            return Ok(());
        }
        self.stop_speaking();
        self.samples.lock().unwrap().clear();
        self.open_mic()?;
        self.phase = Phase::Listening(Instant::now());
        Ok(())
    }

    fn open_mic(&mut self) -> Result<(), String> {
        let host = cpal::default_host();
        let dev = host.default_input_device().ok_or("Ingen mikrofon hittades")?;
        let cfg = dev.default_input_config().map_err(|e| format!("Mikrofonen: {e}"))?;
        self.rate = cfg.sample_rate().0;
        let channels = cfg.channels() as usize;
        self.samples.lock().unwrap().clear();
        let buf = self.samples.clone();
        let level = self.level.clone();
        let err = |e| eprintln!("mic: {e}");
        let push = move |data: &[f32]| {
            let mut b = buf.lock().unwrap();
            let mut peak = 0f32;
            for frame in data.chunks(channels.max(1)) {
                let v = frame.iter().sum::<f32>() / frame.len() as f32;
                peak = peak.max(v.abs());
                b.push(v);
            }
            *level.lock().unwrap() = peak.min(1.0);
        };
        let stream = match cfg.sample_format() {
            cpal::SampleFormat::F32 => dev.build_input_stream(&cfg.into(), move |d: &[f32], _: &_| push(d), err, None),
            cpal::SampleFormat::I16 => {
                let push = push;
                dev.build_input_stream(&cfg.into(), move |d: &[i16], _: &_| push(&d.iter().map(|s| *s as f32 / 32768.0).collect::<Vec<_>>()), err, None)
            }
            cpal::SampleFormat::U16 => {
                let push = push;
                dev.build_input_stream(&cfg.into(), move |d: &[u16], _: &_| push(&d.iter().map(|s| (*s as f32 - 32768.0) / 32768.0).collect::<Vec<_>>()), err, None)
            }
            other => return Err(format!("Mikrofonformatet {other:?} stöds inte")),
        }
        .map_err(|e| format!("Mikrofonen: {e}"))?;
        stream.play().map_err(|e| format!("Mikrofonen: {e}"))?;
        self.stream = Some(stream);
        Ok(())
    }

    pub fn is_conversation(&self) -> bool {
        self.conversation
    }

    /// Hands-free mode: keep the microphone open and let the VAD find utterances.
    pub fn start_conversation(&mut self) -> Result<(), String> {
        if self.conversation {
            return Ok(());
        }
        if self.phase != Phase::Idle {
            return Err("Prata med Anton pågår redan.".into());
        }
        self.stop_speaking();
        self.samples.lock().unwrap().clear();
        self.conv_pending.clear();
        self.chunker.reset();
        self.interrupt_run_ms = 0;
        self.conv_jobs.cancel_all();
        self.open_mic()?;
        self.conversation = true;
        self.phase = Phase::Listening(Instant::now());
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
        if !self.conversation && self.phase == Phase::Idle {
            return;
        }
        self.stream = None;
        self.samples = Arc::default();
        self.results = Arc::default();
        *self.level.lock().unwrap() = 0.0;
        self.phase = Phase::Idle;
        if self.conversation {
            self.conversation = false;
            self.conv_jobs.cancel_all();
            self.conv_pending.clear();
            self.chunker.reset();
            self.interrupt_run_ms = 0;
            self.stop_speaking();
        }
    }

    /// Collects the single finished conversation transcription, if any. Results from a
    /// stopped or restarted session are dropped.
    fn poll_conv_results(&mut self) {
        let ready = self
            .conv_in_flight
            .as_ref()
            .and_then(|(_, slot)| slot.lock().ok().and_then(|mut g| g.take()));
        if let Some(result) = ready {
            let gen = self.conv_in_flight.take().map(|(g, _)| g).unwrap_or(0);
            let wanted = self.conv_jobs.finish(gen) && self.conversation;
            if wanted {
                self.results.lock().unwrap().push(result);
            }
        }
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
        let Some((gen, wav)) = self.conv_jobs.next_job() else { return };
        let slot: Arc<Mutex<Option<Result<String, String>>>> = Arc::new(Mutex::new(None));
        let out = slot.clone();
        let prefs = prefs.clone();
        let data_dir = data_dir.to_path_buf();
        std::thread::spawn(move || {
            // Conversation mode always transcribes locally under a JobClass::Whisper lease.
            let r = transcribe_conversation_local_with_sup(sup.as_ref(), &data_dir, &prefs, &wav);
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
        let fresh = std::mem::take(&mut *self.samples.lock().unwrap());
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
                        self.interrupt_run_ms = 0;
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
            self.conv_jobs.enqueue(wav_16k(&utt, self.rate));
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
        }
        false
    }

    /// Stops recording and transcribes in the background. Short taps (< 0.4 s) are dropped.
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
        let Phase::Listening(started) = self.phase else { return };
        if started.elapsed().as_secs_f32() < 0.4 {
            self.cancel_input();
            return;
        }
        self.stream = None;
        *self.level.lock().unwrap() = 0.0;
        self.phase = Phase::Transcribing;
        let samples = std::mem::take(&mut *self.samples.lock().unwrap());
        let wav = wav_16k(&samples, self.rate);
        let out = self.results.clone();
        std::thread::spawn(move || {
            let r = transcribe_with_dir_and_sup(sup.as_ref(), &data_dir, &prefs, key, &wav);
            out.lock().unwrap().push(r);
        });
    }

    pub fn take_result(&mut self) -> Option<Result<String, String>> {
        self.poll_conv_results();
        let r = self.results.lock().unwrap().pop();
        if r.is_some() && !self.conversation {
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
        let clean: String = text.chars().filter(|c| !matches!(c, '`' | '*' | '#' | '_')).take(1200).collect();
        let q = |s: &str| format!("'{}'", s.replace('\'', "''"));
        let pick = if voice.trim().is_empty() {
            "$v = $s.GetInstalledVoices() | Where-Object { $_.VoiceInfo.Culture.Name -like 'sv*' } | Select-Object -First 1; if ($v) { $s.SelectVoice($v.VoiceInfo.Name) }".to_string()
        } else {
            format!("try {{ $s.SelectVoice({}) }} catch {{}}", q(voice))
        };
        let script = format!(
            "Add-Type -AssemblyName System.Speech; $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; {pick}; $s.Rate = {}; $s.Speak({})",
            rate.clamp(-10, 10),
            q(&clean)
        );
        let mut c = std::process::Command::new("powershell");
        c.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
        jarvis_core::providers::hide_window(&mut c);
        self.speaker = c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().ok();
    }

    pub fn stop_speaking(&mut self) {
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
    let mut c = std::process::Command::new("powershell");
    c.args(["-NoProfile", "-NonInteractive", "-Command", "Add-Type -AssemblyName System.Speech; (New-Object System.Speech.Synthesis.SpeechSynthesizer).GetInstalledVoices() | ForEach-Object { $_.VoiceInfo.Name + ' (' + $_.VoiceInfo.Culture.Name + ')' }"]);
    jarvis_core::providers::hide_window(&mut c);
    let output = c.output().map_err(|e| format!("Kunde inte läsa Windows-röster. {e}"))?;
    if !output.status.success() {
        return Err(format!("Windows kunde inte lista röster ({})", output.status));
    }
    Ok(String::from_utf8_lossy(&output.stdout).lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
}

/// Mono samples at `rate` → 16 kHz 16-bit PCM WAV (what speech services like best).
pub fn wav_16k(samples: &[f32], rate: u32) -> Vec<u8> {
    let step = rate as f64 / 16_000.0;
    let n = (samples.len() as f64 / step) as usize;
    let pcm: Vec<i16> = (0..n).map(|i| (samples[((i as f64 * step) as usize).min(samples.len() - 1)].clamp(-1.0, 1.0) * 32767.0) as i16).collect();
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalModel {
    Base,
    Small,
}

impl LocalModel {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "base" => Self::Base,
            _ => Self::Small,
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Base => "Snabb",
            Self::Small => "Bättre",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Base => "Snabb (base-q5_1, ~60 MB)",
            Self::Small => "Bättre (small-q5_1, ~190 MB)",
        }
    }

    pub fn filename(self) -> &'static str {
        match self {
            Self::Base => "ggml-base-q5_1.bin",
            Self::Small => "ggml-small-q5_1.bin",
        }
    }

    pub fn url(self) -> String {
        format!("{HF_MODEL_BASE}/{}", self.filename())
    }

    pub fn sha256(self) -> &'static str {
        match self {
            Self::Base => "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898",
            Self::Small => "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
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
        _ => SttChoice::Local { model: LocalModel::parse(&prefs.voice_model) },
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
    whisper_dir(data_dir).join(model.filename())
}

pub fn local_ready(data_dir: &Path, model: LocalModel) -> bool {
    whisper_exe(data_dir).is_file() && model_path(data_dir, model).is_file()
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

/// Cleans `whisper-cli` stdout into one trimmed string, dropping empty lines and `[BLANK_AUDIO]`.
pub fn parse_whisper_output(stdout: &str) -> Result<String, String> {
    let text = stdout
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.eq_ignore_ascii_case("[BLANK_AUDIO]"))
        .collect::<Vec<_>>()
        .join(" ");
    if text.is_empty() {
        Err("Hörde inget. Håll tangenten och prata lite närmare mikrofonen.".into())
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
    {
        let mut st = lock_state();
        if matches!(*st, DownloadState::Running { .. }) {
            return;
        }
        *st = DownloadState::Running { model, step: "Förbereder nedladdning…".into(), done_bytes: 0, total_bytes: None };
    }
    std::thread::spawn(move || {
        run_download_guarded(std::panic::AssertUnwindSafe(|| {
            let _ = ensure_local_installed(&data_dir, model);
        }));
    });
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
        let extracted = extract_zip(&zip_path, &bin_new);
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
    let resp = agent
        .get(url)
        .set("User-Agent", "Jarvis")
        .call()
        .map_err(|e| format!("Kunde inte ladda ner {what}: {}", jarvis_core::supervisor::one_line(&e.to_string(), 100)))?;
    let total = resp.header("Content-Length").and_then(|v| v.parse::<u64>().ok());
    set_download(DownloadState::Running { model, step: step.into(), done_bytes: 0, total_bytes: total });
    let part = part_path(dest);
    let mut file = std::fs::File::create(&part).map_err(|e| format!("Kunde inte skriva fil för {what}: {e}"))?;
    let mut reader = resp.into_reader();
    let mut buf = [0u8; 64 * 1024];
    let mut done = 0u64;
    loop {
        let n = reader.read(&mut buf).map_err(|e| {
            let _ = std::fs::remove_file(&part);
            format!("Nedladdningen av {what} avbröts: {e}")
        })?;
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
    verify_and_install_part(&part, dest, expected_sha256, what)
}

fn extract_zip(zip: &Path, dest: &Path) -> Result<(), String> {
    if dest.exists() {
        let _ = std::fs::remove_dir_all(dest);
    }
    std::fs::create_dir_all(dest).map_err(|e| format!("Kunde inte skapa mapp för Whisper: {e}"))?;
    let q = |p: &Path| format!("'{}'", p.to_string_lossy().replace('\'', "''"));
    let script = format!(
        "Add-Type -AssemblyName System.IO.Compression.FileSystem; [System.IO.Compression.ZipFile]::ExtractToDirectory({}, {})",
        q(zip),
        q(dest)
    );
    let mut c = std::process::Command::new("powershell");
    c.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
    jarvis_core::providers::hide_window(&mut c);
    let out = c.stdin(Stdio::null()).output().map_err(|e| format!("Kunde inte packa upp Whisper: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("Kunde inte packa upp Whisper: {}", jarvis_core::supervisor::one_line(&err, 120)));
    }
    Ok(())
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
    std::fs::create_dir_all(&dir).map_err(|e| format!("Kunde inte skapa mapp f�r ljudfil: {e}"))?;
    let wav_file = TempFile(dir.join(format!("rec-{}.wav", jarvis_core::model::new_id())));
    std::fs::write(&wav_file.0, wav).map_err(|e| format!("Kunde inte spara tillf�llig ljudfil: {e}"))?;
    run_whisper(&exe, &model_file, language, prompt, &wav_file.0, WHISPER_TIMEOUT)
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

/// Acquires a `JobClass::Whisper` lease from the central resource queue before running local
/// Whisper so heavy builds/tests and "Pausa allt tungt" coordinate with voice transcription.
fn with_whisper_lease<T>(
    sup: Option<&jarvis_core::supervisor::Supervisor>,
    run: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let _guard = if let Some(sup) = sup {
        match sup.request_resource(
            "jarvis",
            "whisper",
            jarvis_core::resources::JobClass::Whisper,
            "Lokal rösttranskribering",
        ) {
            jarvis_core::resources::AcquireOutcome::Granted(lease) => {
                Some(WhisperLeaseGuard { sup, id: lease.id })
            }
            jarvis_core::resources::AcquireOutcome::Queued { id, reason, .. } => {
                sup.release_resource(&id);
                return Err(format!("Rösten väntar i resurskö ({reason}). Försök igen om en stund."));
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
        SttChoice::Local { model } => {
            if !local_ready(data_dir, model) {
                kick_download(data_dir.to_path_buf(), model);
                return Err("Rösten laddas ner, försök igen om en stund".into());
            }
            with_whisper_lease(sup, || {
                transcribe_local(data_dir, model, &prefs.voice_language, &glossary_prompt(prefs), wav)
            })
        }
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
        SttChoice::Local { model } => with_whisper_lease(sup, || {
            transcribe_local(data_dir, model, &prefs.voice_language, &glossary_prompt(prefs), wav)
        }),
        SttChoice::Cloud { service, key } => transcribe_cloud(&service, &key, wav, &prefs.voice_language),
    }
}

/// Conversation mode on the desktop always uses the local Whisper model, with the local
/// glossary prompt; it never talks to a cloud speech service.
pub fn transcribe_conversation_local_with_sup(
    sup: Option<&jarvis_core::supervisor::Supervisor>,
    data_dir: &Path,
    prefs: &Prefs,
    wav: &[u8],
) -> Result<String, String> {
    let model = LocalModel::parse(&prefs.voice_model);
    with_whisper_lease(sup, || {
        transcribe_local(data_dir, model, &prefs.voice_language, &glossary_prompt(prefs), wav)
    })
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
    let model = LocalModel::parse(&prefs.voice_model);
    if !local_ready(data_dir, model) {
        kick_download(data_dir.to_path_buf(), model);
        return Err("Rösten laddas ner, försök igen om en stund".into());
    }
    transcribe_conversation_local_with_sup(sup, data_dir, prefs, wav)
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
        .timeout(Duration::from_secs(60))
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

    #[test]
    fn makes_a_16k_wav() {
        let w = wav_16k(&vec![0.5; 48_000], 48_000);
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(w.len(), 44 + 16_000 * 2, "one second at 16 kHz");
    }

    #[test]
    fn chooses_local_by_default_and_falls_back_without_key() {
        let p = Prefs::default();
        assert_eq!(choose_stt(&p, None), SttChoice::Local { model: LocalModel::Small });
        assert_eq!(choose_stt(&p, Some("sk-unused".into())), SttChoice::Local { model: LocalModel::Small });

        let mut fast = p.clone();
        fast.voice_model = "base".into();
        assert_eq!(choose_stt(&fast, None), SttChoice::Local { model: LocalModel::Base });

        let mut openai = p.clone();
        openai.stt_service = "openai".into();
        assert_eq!(choose_stt(&openai, Some("sk-123".into())), SttChoice::Cloud { service: "openai".into(), key: "sk-123".into() });
        assert_eq!(choose_stt(&openai, None), SttChoice::Local { model: LocalModel::Small }, "missing key falls back to local");
        assert_eq!(choose_stt(&openai, Some("   ".into())), SttChoice::Local { model: LocalModel::Small }, "blank key falls back to local");

        let mut groq = fast.clone();
        groq.stt_service = "groq".into();
        assert_eq!(choose_stt(&groq, Some("gsk-456".into())), SttChoice::Cloud { service: "groq".into(), key: "gsk-456".into() });
        assert_eq!(choose_stt(&groq, None), SttChoice::Local { model: LocalModel::Base }, "missing groq key falls back to chosen local model");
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
        own.voice_glossary = vec!["Anton".into(), "  anton ".into(), "Example".into(), "".into()];
        assert_eq!(glossary_prompt(&own), "Ordlista: Anton, Example.");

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
        assert_eq!(job1, b"first");
        assert!(q.next_job().is_none(), "no second Whisper while the first is running");
        assert!(q.finish(gen1), "result of the current generation is accepted");
        let (gen2, job2) = q.next_job().expect("second job starts after the first finishes");
        assert_eq!(job2, b"second");
        assert_eq!(gen1, gen2);
        assert!(q.finish(gen2));

        for i in 0..10 {
            q.enqueue(format!("job-{i}").into_bytes());
        }
        assert_eq!(q.queued(), MAX_CONV_QUEUE, "the queue keeps only the newest jobs");
        let (gen, job) = q.next_job().unwrap();
        assert_eq!(job, b"job-6", "oldest queued utterances were dropped");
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
        assert_eq!(job, b"fresh", "utterances queued before stop were discarded");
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
        app.prefs.save(&app.store).unwrap();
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
    fn phone_voice_starts_background_download_instead_of_blocking() {
        let tmp = tempfile::tempdir().unwrap();
        let prefs = Prefs::default();
        let mut kicked: Option<(PathBuf, LocalModel)> = None;
        let err = transcribe_phone_with(None, tmp.path(), &prefs, None, b"RIFF", |dir, model| {
            kicked = Some((dir, model));
        })
        .unwrap_err();
        assert_eq!(err, "Rösten laddas ner, försök igen om en stund");
        assert_eq!(kicked, Some((tmp.path().to_path_buf(), LocalModel::Small)));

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
        assert_eq!(kicked, Some((tmp.path().to_path_buf(), LocalModel::Small)));
        // The same holds for groq too.
        prefs.stt_service = "groq".into();
        let mut kicked2 = None;
        let err2 = transcribe_conversation_phone_with(None, tmp.path(), &prefs, b"RIFF", |dir, model| {
            kicked2 = Some((dir, model));
        })
        .unwrap_err();
        assert_eq!(err2, "Rösten laddas ner, försök igen om en stund");
        assert_eq!(kicked2, Some((tmp.path().to_path_buf(), LocalModel::Small)));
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
    fn whisper_respects_resource_queue_pause_heavy() {
        let tmp = tempfile::tempdir().unwrap();
        let sup = jarvis_core::supervisor::Supervisor::new(
            tmp.path().join("jarvis.db"),
            tmp.path().to_path_buf(),
            tmp.path().join("jarvis-mcp.exe"),
            jarvis_core::supervisor::default_resolver(),
        );
        sup.pause_heavy();
        let prefs = Prefs::default();
        let err = transcribe_with_dir_and_sup(Some(&sup), tmp.path(), &prefs, None, b"RIFF")
            .unwrap_err();
        assert!(
            err.contains("Rösten väntar i resurskö"),
            "paused heavy queue must hold local Whisper, got: {err}"
        );
        // Transient Whisper queue request must not leak into queued/active after returning.
        let st = sup.resource_status();
        assert!(st.active.is_empty() && st.queued.is_empty());
    }
}
