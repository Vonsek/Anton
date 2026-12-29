//! Text that follows the voice. What is not settled yet is read again and again, so words can
//! still change; at a pause the text before it is settled, so a long dictation stays quick.

use super::engine::{self, RATE};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const FRAME: usize = RATE / 50;
/// Settle at a clear pause after this long, and at the quietest place after `HARD`.
const SOFT: usize = 15 * RATE;
const HARD: usize = 25 * RATE;

#[derive(Default)]
pub struct Live {
    settled: String,
    /// The first sample, in the recording's own rate, that is not settled.
    from: usize,
    seen: usize,
    tail: String,
}

pub type Reader<'a> = dyn FnMut(&[f32]) -> Result<String, String> + 'a;

impl Live {
    pub fn text(&self) -> String {
        joined(&self.settled, &self.tail)
    }

    /// The first sample this session still needs.
    pub fn from(&self) -> usize {
        self.from
    }

    /// Reads the recording so far. `fresh` starts at `from()` and is in the recording's own rate.
    pub fn read(&mut self, fresh: &[f32], rate: u32, reader: &mut Reader) -> Result<(), String> {
        let end = self.from + fresh.len();
        if end == self.seen {
            return Ok(());
        }
        let mut sound = engine::resample(fresh, rate);
        while sound.len() > SOFT {
            let Some(cut) = pause(&sound) else { break };
            let text = reader(&sound[..cut])?;
            self.settled = joined(&self.settled, &text);
            // Words from before the cut must not show twice if the next reading fails.
            self.tail.clear();
            self.from = (self.from + (cut as f64 * rate as f64 / RATE as f64) as usize).min(end);
            sound.drain(..cut);
        }
        self.tail = if silent(&sound) { String::new() } else { reader(&sound)? };
        self.seen = end;
        Ok(())
    }
}

pub type OwnReader = Box<dyn FnMut(&[f32]) -> Result<String, String> + Send>;

const TALKING: u8 = 0;
const FINISHED: u8 = 1;
const DROPPED: u8 = 2;

/// Reads a recording in the background while it grows.
pub struct Follow {
    text: Arc<Mutex<String>>,
    state: Arc<AtomicU8>,
    /// The first thing that went wrong, until somebody has been told.
    trouble: Arc<Mutex<Option<String>>>,
}

/// Hands over the recording also when the reading stops with a panic, so nobody waits for ever.
struct Over<F: FnOnce(Result<String, String>, Vec<f32>)> {
    done: Option<F>,
    samples: Arc<Mutex<Vec<f32>>>,
    state: Arc<AtomicU8>,
}

impl<F: FnOnce(Result<String, String>, Vec<f32>)> Over<F> {
    fn hand_over(&mut self, text: Result<String, String>) {
        let Some(done) = self.done.take() else { return };
        if self.state.load(Ordering::Acquire) != DROPPED {
            let sound = std::mem::take(&mut *self.samples.lock().unwrap_or_else(|e| e.into_inner()));
            done(text, sound);
        }
    }
}

impl<F: FnOnce(Result<String, String>, Vec<f32>)> Drop for Over<F> {
    fn drop(&mut self) {
        self.hand_over(Err(engine::told("panic")));
    }
}

impl Follow {
    /// `done` gets the whole text and the recording after `finish`, and nothing if this is dropped before.
    pub fn start(
        samples: Arc<Mutex<Vec<f32>>>,
        rate: u32,
        mut reader: OwnReader,
        done: impl FnOnce(Result<String, String>, Vec<f32>) + Send + 'static,
    ) -> Self {
        let follow = Follow { text: Arc::default(), state: Arc::default(), trouble: Arc::default() };
        let (text, state, trouble) = (follow.text.clone(), follow.state.clone(), follow.trouble.clone());
        std::thread::spawn(move || {
            let mut over = Over { done: Some(done), samples: samples.clone(), state: state.clone() };
            let mut told = false;
            let mut live = Live::default();
            loop {
                let now = state.load(Ordering::Acquire);
                if now == DROPPED {
                    return;
                }
                let begun = Instant::now();
                let fresh = samples.lock().unwrap_or_else(|e| e.into_inner()).get(live.from()..).unwrap_or_default().to_vec();
                let result = live.read(&fresh, rate, &mut *reader);
                *text.lock().unwrap_or_else(|e| e.into_inner()) = live.text();
                if now == FINISHED {
                    return over.hand_over(result.map(|_| live.text()));
                }
                if let Err(e) = result {
                    eprintln!("speech: {e}");
                    if !std::mem::replace(&mut told, true) {
                        *trouble.lock().unwrap_or_else(|e| e.into_inner()) = Some(e);
                    }
                }
                // At most half the time goes to reading, so other work keeps its share.
                let next = Instant::now() + begun.elapsed().max(Duration::from_millis(400));
                while Instant::now() < next && state.load(Ordering::Acquire) == TALKING {
                    std::thread::sleep(Duration::from_millis(15));
                }
            }
        });
        follow
    }

    pub fn text(&self) -> String {
        self.text.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn trouble(&self) -> Option<String> {
        self.trouble.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// Nothing more is recorded: read the rest and hand over the text.
    pub fn finish(&self) {
        self.state.store(FINISHED, Ordering::Release);
    }
}

impl Drop for Follow {
    fn drop(&mut self) {
        self.state.store(DROPPED, Ordering::Release);
    }
}

fn joined(a: &str, b: &str) -> String {
    let (mut a, b) = (a.trim(), b.trim());
    // The model ends every part like a sentence. A small letter after it says that it was not one.
    if b.starts_with(char::is_lowercase) && !a.ends_with("...") {
        a = a.strip_suffix('.').unwrap_or(a);
    }
    if a.is_empty() || b.is_empty() { format!("{a}{b}") } else { format!("{a} {b}") }
}

/// Nothing louder than a quiet room. The model can write a word or two for noise.
fn silent(sound: &[f32]) -> bool {
    sound.chunks(FRAME).all(|f| super::frame_rms(f) < 0.0015)
}

/// The middle of the best pause: at least three seconds in, and two seconds before the end, so that no part
/// is only a word or two. Long pauses are mostly between sentences, and a late one leaves less to read again.
fn pause(sound: &[f32]) -> Option<usize> {
    const WIDTH: usize = 30;
    let levels: Vec<f32> = sound.chunks_exact(FRAME).map(super::frame_rms).collect();
    let last = levels.len().checked_sub(100 + WIDTH)?;
    let loud = super::frame_rms(sound);
    let early = |i: usize| 0.1 * loud * (1.0 - i as f32 / last as f32);
    let (at, quiet) = (150..last).map(|i| (i, levels[i..i + WIDTH].iter().sum::<f32>() / WIDTH as f32))
        .min_by(|a, b| (a.1 + early(a.0)).total_cmp(&(b.1 + early(b.0))))?;
    (quiet < 0.25 * loud || sound.len() > HARD).then_some((at + WIDTH / 2) * FRAME)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Speech is a tone whose height is the word; a pause is silence.
    fn say(word: u32, seconds: f32) -> Vec<f32> {
        (0..(RATE as f32 * seconds) as usize).map(|i| (i as f32 * word as f32 * 0.05).sin() * 0.2).collect()
    }

    #[test]
    fn a_long_dictation_settles_at_pauses_and_loses_nothing() {
        let mut sound = Vec::new();
        for word in 1..=12 {
            sound.extend(say(word, 2.5));
            sound.extend(vec![0.0; RATE / 2]);
        }
        let mut live = Live::default();
        let (mut longest, mut heard) = (0, 0);
        let mut end = RATE;
        while end < sound.len() + RATE {
            let until = end.min(sound.len());
            let fresh = sound[live.from()..until].to_vec();
            let start = live.from();
            live.read(&fresh, RATE as u32, &mut |part| {
                longest = longest.max(part.len());
                heard += 1;
                Ok(format!("{}", part.len()))
            }).unwrap();
            assert!(live.from() >= start);
            end += RATE;
        }
        let total: usize = live.text().split(' ').map(|n| n.parse::<usize>().unwrap()).sum();
        assert_eq!(total, sound.len(), "a part was lost or read twice in the final text");
        assert!(longest <= SOFT + 2 * RATE, "{} s was read at once", longest / RATE);
        assert!(live.from() > 15 * RATE);
        // Every cut is inside a pause.
        assert!(sound[live.from() - 100..live.from() + 100].iter().all(|s| *s == 0.0));
    }

    #[test]
    fn a_reading_that_breaks_still_hands_over_the_recording() {
        let (give, take) = std::sync::mpsc::channel();
        let sound = Arc::new(Mutex::new(vec![0.2; RATE]));
        let _follow = Follow::start(sound, RATE as u32, Box::new(|_| panic!("on purpose")), move |text, sound| {
            give.send((text, sound.len())).unwrap();
        });
        let (text, kept) = take.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(text.is_err());
        assert_eq!(kept, RATE);
    }

    #[test]
    fn a_sentence_that_goes_on_after_a_cut_has_no_full_stop_in_the_middle() {
        assert_eq!(joined("För honom själv.", "och andra."), "För honom själv och andra.");
        assert_eq!(joined("Kolla bygget.", "Sen kör du."), "Kolla bygget. Sen kör du.");
        assert_eq!(joined("Kolla...", "ja."), "Kolla... ja.");
        assert_eq!(joined("", "ja."), "ja.");
    }

    #[test]
    fn a_pause_keeps_the_text_and_silence_is_never_read() {
        let mut live = Live::default();
        let mut sound = say(3, 2.0);
        live.read(&sound, RATE as u32, &mut |_| Ok("Kolla bygget.".into())).unwrap();
        sound.extend(vec![0.0; 4 * RATE]);
        live.read(&sound, RATE as u32, &mut |_| Ok("Kolla bygget.".into())).unwrap();
        assert_eq!(live.text(), "Kolla bygget.");
        let mut quiet = Live::default();
        quiet.read(&vec![0.0; 3 * RATE], RATE as u32, &mut |_| panic!("silence was read")).unwrap();
        assert_eq!(quiet.text(), "");
    }

    #[test]
    fn text_follows_the_voice_and_a_dropped_recording_is_never_handed_over() {
        let samples = Arc::new(Mutex::new(say(3, 1.0)));
        let (tell, told) = std::sync::mpsc::channel();
        let count: OwnReader = Box::new(|part| Ok(format!("{}", part.len())));
        let follow = Follow::start(samples.clone(), RATE as u32, count, move |r, sound| tell.send((r, sound.len())).unwrap());
        let last = Instant::now() + Duration::from_secs(20);
        while follow.text() != "16000" {
            assert!(Instant::now() < last, "no text came while talking");
            std::thread::sleep(Duration::from_millis(10));
        }
        samples.lock().unwrap().extend(say(3, 1.0));
        follow.finish();
        assert_eq!(told.recv_timeout(Duration::from_secs(20)).unwrap(), (Ok("32000".into()), 32_000));

        let (tell, told) = std::sync::mpsc::channel();
        drop(Follow::start(samples, RATE as u32, Box::new(|_| Ok("x".into())), move |r, _| tell.send(r).unwrap()));
        assert!(told.recv_timeout(Duration::from_secs(20)).is_err(), "a cancelled recording was handed over");
    }

    #[test]
    fn a_failed_reading_can_be_done_again() {
        let mut live = Live::default();
        let sound = say(3, 2.0);
        assert!(live.read(&sound, RATE as u32, &mut |_| Err("busy".into())).is_err());
        live.read(&sound, RATE as u32, &mut |_| Ok("Hej".into())).unwrap();
        assert_eq!(live.text(), "Hej");
    }
}
