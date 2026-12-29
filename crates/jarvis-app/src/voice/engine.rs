//! Swedish speech to text inside Anton: Klang Pianissimo (CC BY 4.0) on ONNX Runtime, on the
//! processor only. It stays loaded while the owner talks, so text can follow the voice.

use super::boost::Boost;
use ort::{environment::Environment, inputs, session::Session, value::TensorRef};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const RATE: usize = 16_000;
/// More threads barely help a short sentence, and builds and games run beside it.
const THREADS: usize = 4;
/// The model takes over a gigabyte of memory. Give it back when nobody has talked for a while.
const IDLE: Duration = Duration::from_secs(10 * 60);
/// The same when the computer is short of memory.
const IDLE_SHORT: Duration = Duration::from_secs(90);
/// Less than this share of the memory is free.
const SHORT_OF_MEMORY: u64 = 20;
const STATE: usize = 2 * 640;
const MOST_TOKENS_PER_STEP: usize = 10;

pub struct Files {
    pub runtime: PathBuf,
    pub dir: PathBuf,
}

struct Engine {
    dir: PathBuf,
    sound: Session,
    encoder: Session,
    decoder: Session,
    pieces: Vec<String>,
    words: Vec<String>,
    boost: Boost,
}

struct Loaded {
    engine: Option<Engine>,
    used: Instant,
}

fn loaded() -> &'static Mutex<Loaded> {
    static LOADED: OnceLock<Mutex<Loaded>> = OnceLock::new();
    LOADED.get_or_init(|| {
        std::thread::spawn(|| loop {
            std::thread::sleep(Duration::from_secs(30));
            let short = jarvis_core::resources::memory_mb().is_some_and(|(free, all)| free * 100 < all * SHORT_OF_MEMORY);
            let mut now = loaded().lock().unwrap_or_else(|e| e.into_inner());
            let most = if short { IDLE_SHORT } else { IDLE };
            if now.used.elapsed() > most {
                now.engine = None;
            }
        });
        Mutex::new(Loaded { engine: None, used: Instant::now() })
    })
}

/// One runtime for the whole program. It cannot be loaded twice.
fn runtime(dll: &Path) -> Result<&'static Environment, String> {
    static RUNTIME: Mutex<Option<&'static Environment>> = Mutex::new(None);
    let mut runtime = RUNTIME.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(ready) = *runtime {
        return Ok(ready);
    }
    let started = ort::init_from(dll).map_err(told)?.with_name("anton").with_telemetry(false).build().map_err(told)?;
    let ready: &'static Environment = Box::leak(Box::new(started));
    *runtime = Some(ready);
    Ok(ready)
}

pub(super) fn told(error: impl std::fmt::Display) -> String {
    format!("Lokal taligenkänning misslyckades: {}", jarvis_core::supervisor::one_line(&error.to_string(), 160))
}

/// Loads the model unless it is there already. An error means that it cannot be used at all.
pub fn load(files: &Files) -> Result<(), String> {
    loaded().lock().unwrap_or_else(|e| e.into_inner()).ready(files).map(|_| ())
}

impl Loaded {
    fn ready(&mut self, files: &Files) -> Result<&mut Engine, String> {
        if self.engine.as_ref().is_none_or(|e| e.dir != files.dir) {
            self.engine = Some(Engine::load(files)?);
        }
        self.used = Instant::now();
        Ok(self.engine.as_mut().expect("just loaded"))
    }
}

/// The sound in a 16-bit mono WAV file, and its rate.
pub fn samples(wav: &[u8]) -> Result<(Vec<f32>, u32), String> {
    let bad = || told("WAV");
    let number = |at: usize, size: usize| wav.get(at..at + size).map(|b| b.iter().rev().fold(0usize, |n, b| n << 8 | *b as usize));
    if wav.get(..4) != Some(b"RIFF") || wav.get(8..12) != Some(b"WAVE") {
        return Err(bad());
    }
    let (mut at, mut rate) = (12, None);
    loop {
        let (name, size) = (wav.get(at..at + 4).ok_or_else(bad)?, number(at + 4, 4).ok_or_else(bad)?);
        let body = at + 8;
        if name == b"fmt " {
            let (channels, bits) = (number(body + 2, 2), number(body + 14, 2));
            rate = number(body + 4, 4).filter(|r| (8_000..=192_000).contains(r) && channels == Some(1) && bits == Some(16));
        } else if name == b"data" {
            // A recorder that was cut off can promise more than it wrote.
            let data = &wav[body..(body + size).min(wav.len())];
            let sound = data.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
            return Ok((sound, rate.ok_or_else(bad)? as u32));
        }
        at = body + size + size % 2;
    }
}

/// 16 kHz mono samples to text. `words` are names and terms to prefer. Empty when nobody spoke.
pub fn read(files: &Files, words: &[String], samples: &[f32]) -> Result<String, String> {
    if samples.len() < RATE / 10 {
        return Ok(String::new());
    }
    let mut now = loaded().lock().unwrap_or_else(|e| e.into_inner());
    let engine = now.ready(files)?;
    if engine.words != words {
        engine.boost = Boost::new(words, &engine.pieces);
        engine.words = words.to_vec();
    }
    let text = engine.read(samples);
    if text.is_err() {
        now.engine = None;
    }
    now.used = Instant::now();
    text
}

impl Engine {
    fn load(files: &Files) -> Result<Self, String> {
        let environment = runtime(&files.runtime)?;
        let open = |name: &str, threads: usize| -> Result<Session, String> {
            Session::builder(environment).map_err(told)?
                .with_intra_threads(threads).map_err(told)?
                // Waiting threads must not keep the processor busy between two readings.
                .with_intra_op_spinning(false).map_err(told)?
                .commit_from_file(files.dir.join(name)).map_err(told)
        };
        let list = std::fs::read_to_string(files.dir.join("vocab.txt")).map_err(told)?;
        let pieces: Vec<String> = list.lines().filter_map(|l| l.rsplit_once(' ')).map(|(piece, _)| piece.to_owned()).collect();
        if pieces.last().map(String::as_str) != Some("<blk>") {
            return Err(told("vocab.txt"));
        }
        Ok(Engine {
            dir: files.dir.clone(),
            sound: open("nemo128.onnx", 1)?,
            encoder: open("encoder-model.int8.onnx", THREADS)?,
            decoder: open("decoder_joint-model.int8.onnx", 1)?,
            boost: Boost::new(&[], &pieces),
            pieces,
            words: Vec::new(),
        })
    }

    fn read(&mut self, samples: &[f32]) -> Result<String, String> {
        let length = [samples.len() as i64];
        let heard = self.sound.run(inputs![
            "waveforms" => TensorRef::from_array_view(([1, samples.len()], samples)).map_err(told)?,
            "waveforms_lens" => TensorRef::from_array_view(([1usize], &length[..])).map_err(told)?,
        ]).map_err(told)?;
        let encoded = self.encoder.run(inputs!["audio_signal" => &heard["features"], "length" => &heard["features_lens"]]).map_err(told)?;
        let (shape, frames) = encoded["outputs"].try_extract_tensor::<f32>().map_err(told)?;
        let (width, stride) = (shape[1] as usize, shape[2] as usize);
        let (_, steps) = encoded["encoded_lengths"].try_extract_tensor::<i64>().map_err(told)?;
        let steps = (steps[0].max(0) as usize).min(stride);

        let blank = self.pieces.len() - 1;
        let (mut first, mut second) = (vec![0f32; STATE], vec![0f32; STATE]);
        let mut tokens: Vec<usize> = Vec::new();
        let (mut at, mut emitted, mut place) = (0, 0, 0);
        let mut frame = vec![0f32; width];
        while at < steps {
            for (i, value) in frame.iter_mut().enumerate() {
                *value = frames[i * stride + at];
            }
            let last = [tokens.last().copied().unwrap_or(blank) as i32];
            let said = self.decoder.run(inputs![
                "encoder_outputs" => TensorRef::from_array_view(([1, width, 1], &frame[..])).map_err(told)?,
                "targets" => TensorRef::from_array_view(([1usize, 1], &last[..])).map_err(told)?,
                "target_length" => TensorRef::from_array_view(([1usize], &[1i32][..])).map_err(told)?,
                "input_states_1" => TensorRef::from_array_view(([2usize, 1, 640], &first[..])).map_err(told)?,
                "input_states_2" => TensorRef::from_array_view(([2usize, 1, 640], &second[..])).map_err(told)?,
            ]).map_err(told)?;
            let (_, scores) = said["outputs"].try_extract_tensor::<f32>().map_err(told)?;
            if scores.len() <= blank + 1 {
                return Err(told("decoder"));
            }
            // The scores of the tokens come first, then how many frames to move on.
            let (scores, skips) = scores.split_at(blank + 1);
            let mut token = highest(scores);
            let skip = highest(skips);
            if token != blank {
                (token, place) = self.boost.choose(place, &scores[..blank]);
                tokens.push(token);
                emitted += 1;
                first.copy_from_slice(said["output_states_1"].try_extract_tensor::<f32>().map_err(told)?.1);
                second.copy_from_slice(said["output_states_2"].try_extract_tensor::<f32>().map_err(told)?.1);
            }
            if skip > 0 {
                at += skip;
                emitted = 0;
            } else if token == blank || emitted == MOST_TOKENS_PER_STEP {
                at += 1;
                emitted = 0;
            }
        }
        let text: String = tokens.iter().map(|t| self.pieces[*t].as_str()).filter(|p| !p.starts_with('<')).collect();
        Ok(text.replace('▁', " ").trim().to_owned())
    }
}

pub(super) fn highest(scores: &[f32]) -> usize {
    scores.iter().enumerate().fold((0, f32::NEG_INFINITY), |best, (i, s)| if *s > best.1 { (i, *s) } else { best }).0
}

/// Any rate to 16 kHz. Tones that 16 kHz cannot hold are filtered away first; without that they
/// fold down into the speech and blur s, t and k.
pub fn resample(samples: &[f32], rate: u32) -> Vec<f32> {
    if rate as usize == RATE || samples.is_empty() {
        return samples.to_vec();
    }
    const ZEROS: f64 = 12.0;
    let step = rate as f64 / RATE as f64;
    let cutoff = (1.0 / step).min(1.0) * 0.94;
    let reach = (ZEROS / cutoff).ceil() as isize;
    // Few start offsets repeat (one at 48 kHz, 160 at 44.1), so each filter is made once.
    let turn = RATE / gcd(rate as usize, RATE);
    let filters: Vec<Vec<f32>> = (0..turn).map(|n| {
        let part = (n as f64 * step).fract();
        let raw: Vec<f64> = (-reach..=reach).map(|i| {
            let x = i as f64 - part;
            let window = 0.5 + 0.5 * (std::f64::consts::PI * (x / (reach as f64 + 1.0)).clamp(-1.0, 1.0)).cos();
            let y = std::f64::consts::PI * x * cutoff;
            window * if y.abs() < 1e-9 { 1.0 } else { y.sin() / y }
        }).collect();
        let sum: f64 = raw.iter().sum();
        raw.iter().map(|v| (v / sum) as f32).collect()
    }).collect();
    (0..(samples.len() as f64 / step) as usize).map(|n| {
        let middle = (n as f64 * step) as isize;
        filters[n % turn].iter().zip(middle - reach..).map(|(f, i)| {
            f * usize::try_from(i).ok().and_then(|i| samples.get(i)).copied().unwrap_or(0.0)
        }).sum()
    }).collect()
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 { a } else { gcd(b, a % b) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f64, rate: u32) -> Vec<f32> {
        (0..rate).map(|i| (std::f64::consts::TAU * hz * i as f64 / rate as f64).sin() as f32 * 0.5).collect()
    }
    fn loudness(samples: &[f32]) -> f32 {
        crate::voice::frame_rms(&samples[1000..samples.len() - 1000])
    }

    #[test]
    fn speech_passes_and_tones_above_the_new_range_do_not_fold_down() {
        for rate in [44_100, 48_000] {
            let speech = resample(&tone(1_000.0, rate), rate);
            assert!((speech.len() as i64 - 16_000).abs() <= 1);
            assert!((loudness(&speech) - 0.3535).abs() < 0.01, "{rate}: {}", loudness(&speech));
            assert!(loudness(&resample(&tone(11_000.0, rate), rate)) < 0.005, "{rate}: a high tone was left in the speech");
        }
        assert_eq!(resample(&[0.1, 0.2], 16_000), [0.1, 0.2]);
    }

    #[test]
    fn a_recording_is_read_back_and_other_bytes_are_refused() {
        let wav = crate::voice::wav_16k(&[0.5, -0.25, 0.0], 16_000);
        let (sound, rate) = samples(&wav).unwrap();
        assert_eq!((sound.len(), rate), (3, 16_000));
        assert!((sound[0] - 0.5).abs() < 0.001 && (sound[1] + 0.25).abs() < 0.001);
        assert_eq!(samples(&wav[..wav.len() - 2]).unwrap().0.len(), 2, "a cut recording gives what there is");
        for bad in [&b""[..], b"RIFF", b"not a recording", &wav[..30]] {
            assert!(samples(bad).is_err());
        }
    }
}
