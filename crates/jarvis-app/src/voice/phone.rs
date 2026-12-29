//! Text that follows the voice on the phone: the page sends each new piece of sound and gets the
//! text so far. If anything goes wrong it sends the whole recording to `/api/voice` instead.

use super::{engine, live, NOTHING_HEARD};
use jarvis_core::prefs::Prefs;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const MOST: usize = 4;
/// A phone that went away does not come back to the same recording after this.
const FORGET: Duration = Duration::from_secs(120);

struct Talk {
    live: live::Live,
    reader: live::OwnReader,
    /// The sound that is not settled, and where it begins.
    sound: Vec<f32>,
    from: usize,
}

type Talks = HashMap<String, (Instant, Arc<Mutex<Talk>>)>;

fn talks() -> &'static Mutex<Talks> {
    static TALKS: OnceLock<Mutex<Talks>> = OnceLock::new();
    TALKS.get_or_init(Mutex::default)
}

/// `at` is how many 16 kHz samples came before this piece. The error is a status and a text.
pub fn piece(prefs: &Prefs, key: Option<String>, data_dir: &Path, id: &str, at: usize, wav: &[u8], last: bool) -> Result<String, (u16, String)> {
    piece_with(id, at, wav, last, || super::live_reader(prefs, key, data_dir))
}

fn piece_with(id: &str, at: usize, wav: &[u8], last: bool, reader: impl FnOnce() -> Option<live::OwnReader>) -> Result<String, (u16, String)> {
    let gone = || (409, "Rösten laddas ner, försök igen om en stund".to_owned());
    let (sound, rate) = engine::samples(wav).map_err(|e| (400, e))?;
    if id.is_empty() || id.len() > 64 || rate as usize != engine::RATE {
        return Err(gone());
    }
    let talk = {
        let mut all = talks().lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|_, (used, _)| used.elapsed() < FORGET);
        if at == 0 && !all.contains_key(id) {
            let reader = reader().ok_or_else(gone)?;
            if all.len() >= MOST {
                let oldest = all.iter().min_by_key(|(_, (used, _))| *used).map(|(id, _)| id.clone());
                oldest.and_then(|id| all.remove(&id));
            }
            let talk = Talk { live: live::Live::default(), reader, sound: Vec::new(), from: 0 };
            all.insert(id.to_owned(), (Instant::now(), Arc::new(Mutex::new(talk))));
        }
        if last {
            all.remove(id).ok_or_else(gone)?.1
        } else {
            let (used, talk) = all.get_mut(id).ok_or_else(gone)?;
            *used = Instant::now();
            talk.clone()
        }
    };
    let mut talk = talk.lock().unwrap_or_else(|e| e.into_inner());
    let Talk { live, reader, sound: kept, from } = &mut *talk;
    // A lost or doubled piece would garble the text without anyone seeing why.
    if at != *from + kept.len() {
        return Err(gone());
    }
    kept.extend(sound);
    live.read(kept, rate, &mut **reader).map_err(|e| (400, e))?;
    kept.drain(..live.from() - *from);
    *from = live.from();
    let text = live.text();
    if last && text.is_empty() { Err((422, NOTHING_HEARD.into())) } else { Ok(text) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(seconds: f32) -> Vec<u8> {
        crate::voice::wav_16k(&vec![0.2; (16_000.0 * seconds) as usize], 16_000)
    }
    fn count() -> Option<live::OwnReader> {
        Some(Box::new(|part| Ok(format!("{}", part.len()))))
    }

    #[test]
    fn pieces_become_one_text_and_a_lost_piece_is_refused() {
        assert_eq!(piece_with("one", 0, &wav(1.0), false, count).unwrap(), "16000");
        assert_eq!(piece_with("one", 32_000, &wav(1.0), false, count).unwrap_err().0, 409, "a piece is missing");
        assert_eq!(piece_with("one", 0, &wav(1.0), false, count).unwrap_err().0, 409, "a piece came twice");
        assert_eq!(piece_with("one", 16_000, &wav(1.0), true, count).unwrap(), "32000");
        assert_eq!(piece_with("one", 32_000, &wav(1.0), true, count).unwrap_err().0, 409, "it is over");
    }

    #[test]
    fn a_long_talk_keeps_only_what_is_not_settled() {
        let mut at = 0;
        for _ in 0..40 {
            piece_with("long", at, &wav(1.0), false, count).unwrap();
            at += 16_000;
        }
        let talk = talks().lock().unwrap()["long"].1.clone();
        let kept = talk.lock().unwrap().sound.len();
        assert!(kept <= 26 * 16_000, "{} s are kept", kept / 16_000);
        let text = piece_with("long", at, &wav(1.0), true, count).unwrap();
        let read: usize = text.split(' ').map(|n| n.parse::<usize>().unwrap()).sum();
        assert_eq!(read, at + 16_000, "a part was lost or read twice");
    }

    #[test]
    fn without_the_swedish_model_the_page_is_told_to_send_the_whole_recording() {
        assert_eq!(piece_with("none", 0, &wav(1.0), false, || None).unwrap_err().0, 409);
        assert_eq!(piece_with("bad", 0, b"not a recording", false, count).unwrap_err().0, 400);
    }
}
