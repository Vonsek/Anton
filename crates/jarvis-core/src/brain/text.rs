//! Word matching for Swedish and English, without a model or an index on disk.
//! It handles endings (fakturor, fakturan), compounds (fakturaexport), typing
//! mistakes, and common work words in the other language (invoice, faktura).
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

/// Words that say nothing about the subject, already folded.
const STOP: &str = "
och att det den de som en ett ar av for till med pa i om har hade ha inte ej men eller sa nu da dar har har hur vad vem
vilken vilket vilka varfor nar jag du han hon vi ni dig mig sig oss er dem min mitt mina din ditt dina sin sitt sina var vart
vara vore varit blir blev bli blivit kan kunde kunna ska skall skulle vill ville maste far fick bor borde gor gora gjorde gjort
gar gick ga ge ger gav ta tar tog kom kommer komma finns fanns alla allt nagon nagot nagra ingen inget inga mycket mer mest lite
bara ocksa redan an samma detta denna dessa har mot fran hos vid under over efter innan utan mellan genom sen sedan igen
ja nej jo ok okej tack snalla hej halla bra fint toppen helt sadan sadant sant anvand anvanda anvander anvands anvande behov behover behovs behovde
galler galla gallde alltid aldrig istallet hellre verkligen kanske typ liksom val sak saker satt just eftersom medan dock ju nog
the a an and or of to in on at for with by from is are was were be been being it its this that these those there here he she we you
they them his her our your my me us not no yes do does did done doing can could should would will shall may might must have has had
having if then else so as but than too very just also only more most some any all each what which who whom when where why how please
use uses used using need needs needed want wants wanted get gets got make makes made let lets go goes going thanks thank hi hello
always never instead really maybe again now still about into out up down over after before because while thing things one ones same
like don doesn didn isn aren won im ive ill id youre dont doesnt didnt isnt cant wont
fixa fix kolla check titta look hjalp hjalpa help dag dagar dagen day days";

/// Common work words that mean the same. Matching across a pair counts a little less.
const PAIRS: &str = "
invoice faktura|customer client kund|color colour farg|button knapp|image picture bild|photo foto|folder directory mapp|file fil
build compile bygga kompilera|delete remove radera|language sprak|swedish svenska|english engelska|german tyska|french franska
password losenord|mail email mejl epost|calendar kalender|meeting mote|report rapport|price pris|cost kostnad kosta|payment pay betala betalning
backup sakerhetskopia sakerhetskopiera|publish release publicera slappa|error bug fel bugg|setting installning|website site hemsida webbplats sajt|phone mobile telefon mobil
computer pc dator|font typsnitt|dark mork|light ljus|database databas|week vecka|month manad|year ar|order bestallning bestalla|deliver delivery leverera leverans
shipping frakt|question fraga|answer reply svar svara|message meddelande|user anvandare|account konto|login inloggning|search sok soka|screen skarm|window fonster
sound audio ljud|voice rost|title heading rubrik|logo logotyp|address adress|date datum|number nummer|currency valuta|tax vat skatt moms|discount rabatt|salary lon
contract agreement avtal|supplier vendor leverantor|stock inventory warehouse lager|purchase buy kopa inkop|sell sale salja forsaljning|project projekt|task uppgift
fast quick snabb|slow langsam seg|short kort|long lang|table tabell|chart graph diagram graf|list lista|menu meny|page sida|newsletter nyhetsbrev|car bil|house hus
trip travel resa resor|flight flyg|hotel hotell|food mat|restaurant restaurang|school skola|update uppdatera uppdatering|install installera|column kolumn|row rad
comma komma|semicolon semikolon|time tid|hour timme|branch gren|review granska granskning|friday fredag|monday mandag|tuesday tisdag|wednesday onsdag|thursday torsdag
saturday lordag|sunday sondag|print utskrift|key nyckel|template mall|draft utkast|summary sammanfattning sammanfatta|decision beslut|budget|drive disk|text|white vit|black svart
blue bla|green gron|red rod|yellow gul|birthday fodelsedag|allergic allergy allergisk allergi|send skicka|write skriva|show visa|hide dolja|sort sortera|round avrunda
test testa|dentist tandlakare|doctor lakare|gift present|recipe recept|subscription prenumeration abonnemang|reminder paminnelse|notification notis avisering";

/// Values that replace each other. "Answer in Swedish" and "answer in English" concern the same thing.
const CLASSES: &[(&str, &str)] = &[
    ("#language", "svenska engelska tyska franska spanska norska danska finska swedish english german french spanish norwegian danish finnish"),
    ("#color", "rod bla gron gul svart vit gra lila rosa orange brun red blue green yellow black white grey gray purple pink brown"),
    ("#day", "mandag tisdag onsdag torsdag fredag lordag sondag monday tuesday wednesday thursday friday saturday sunday"),
];

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Word {
    pub raw: String,
    pub stem: String,
}

pub(crate) fn fold(text: &str) -> String {
    text.chars().filter(|c| !('\u{300}'..='\u{36f}').contains(c)).flat_map(char::to_lowercase).map(|c| match c {
        'å' | 'ä' | 'á' | 'à' | 'â' | 'ã' | 'æ' => 'a',
        'ö' | 'ó' | 'ò' | 'ô' | 'ø' => 'o',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'ü' | 'ú' => 'u',
        c => c,
    }).collect()
}

/// Removes an ending when enough of the word is left to recognize.
fn cut<'a>(word: &'a str, ending: &str, keep: usize) -> Option<&'a str> {
    word.strip_suffix(ending).filter(|rest| rest.chars().count() >= keep)
}

fn inflected(word: &str) -> Option<&str> {
    const LONG: &[(&str, usize)] = &[
        ("erades", 4), ("erade", 4), ("erats", 4), ("eras", 4), ("erat", 4), ("erar", 4), ("era", 4),
        ("arnas", 3), ("ernas", 3), ("ornas", 3), ("arna", 3), ("erna", 3), ("orna", 3), ("ande", 4), ("ades", 3), ("aste", 3),
        ("aren", 4), ("arens", 4), ("are", 4), ("ade", 3), ("ats", 4), ("ens", 3), ("ets", 3), ("ans", 4), ("ies", 3),
        ("ar", 3), ("er", 3), ("or", 4), ("as", 3), ("es", 3), ("at", 4), ("ad", 4), ("en", 3), ("et", 3), ("an", 3), ("ed", 3), ("ly", 4),
        ("a", 3), ("e", 3), ("y", 4),
    ];
    // byggde, ringde
    if let Some(rest) = cut(word, "de", 4).filter(|rest| doubled(rest) || rest.ends_with(['g', 'l', 'm', 'v'])) {
        return Some(rest);
    }
    if let Some(rest) = LONG.iter().find_map(|(ending, keep)| cut(word, ending, *keep)) {
        return Some(rest);
    }
    if let Some(rest) = cut(word, "s", 3).filter(|rest| !rest.ends_with(['s', 'u', 'i'])) {
        return Some(rest);
    }
    if let Some(rest) = cut(word, "n", 4).filter(|rest| rest.ends_with(['r', 'l'])) {
        return Some(rest);
    }
    // byggt, but not text
    cut(word, "t", 4).filter(|rest| doubled(rest))
}

fn doubled(word: &str) -> bool {
    let mut last = word.chars().rev();
    matches!((last.next(), last.next()), (Some(a), Some(b)) if a == b && a.is_alphabetic())
}

fn stem(word: &str) -> String {
    if word.chars().any(|c| c.is_numeric()) || word.ends_with(':') {
        return word.to_owned();
    }
    let mut rest = word;
    for _ in 0..2 {
        rest = inflected(rest).unwrap_or(rest);
    }
    rest = ["ning", "ing", "ment", "ness", "het"].iter().find_map(|ending| cut(rest, ending, 3)).unwrap_or(rest);
    if doubled(rest) && rest.chars().count() > 3 {
        rest = &rest[..rest.char_indices().next_back().unwrap().0];
    }
    rest.to_owned()
}

fn stop() -> &'static HashSet<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| STOP.split_whitespace().collect())
}

/// Every group a stem belongs to.
fn meanings(stem_: &str) -> &'static [usize] {
    static MAP: OnceLock<HashMap<String, Vec<usize>>> = OnceLock::new();
    let map = MAP.get_or_init(|| {
        let mut map: HashMap<String, Vec<usize>> = HashMap::new();
        for (group, words) in PAIRS.split(['|', '\n']).filter(|w| !w.trim().is_empty()).enumerate() {
            for word in words.split_whitespace() {
                let groups = map.entry(stem(word)).or_default();
                if !groups.contains(&group) { groups.push(group); }
            }
        }
        map
    });
    map.get(stem_).map_or(&[], Vec::as_slice)
}

/// The words that carry the subject, in order.
pub(crate) fn words(text: &str) -> Vec<Word> {
    let folded = fold(text);
    let mut out = Vec::new();
    let mut start = None;
    for (at, c) in folded.char_indices().chain([(folded.len(), ' ')]) {
        match (c.is_alphanumeric(), start) {
            (true, None) => start = Some(at),
            (false, Some(from)) => {
                let raw = &folded[from..at];
                let count = raw.chars().count();
                // A drive letter is one of the few single characters that matter.
                let drive = count == 1 && c == ':' && raw.chars().all(char::is_alphabetic);
                let raw = if drive { format!("{raw}:") } else { raw.to_owned() };
                if (drive || (2..=40).contains(&count) || raw.chars().all(char::is_numeric)) && !stop().contains(raw.as_str()) {
                    out.push(Word { stem: stem(&raw), raw });
                }
                start = None;
            }
            _ => {}
        }
    }
    out
}

pub(crate) fn stems(text: &str) -> HashSet<String> {
    words(text).into_iter().map(|w| w.stem).collect()
}

/// Edits between two words, with swapped neighbours as one edit. Stops counting after `max`.
fn edits(a: &str, b: &str, max: usize) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > max { return false; }
    let mut rows = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in rows.iter_mut().enumerate() { row[0] = i; }
    for (j, cell) in rows[0].iter_mut().enumerate() { *cell = j; }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (rows[i - 1][j] + 1).min(rows[i][j - 1] + 1).min(rows[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(rows[i - 2][j - 2] + 1);
            }
            rows[i][j] = best;
        }
    }
    rows[a.len()][b.len()] <= max
}

/// How well a word in the request matches a word in a document, 0 to 1.
fn quality(q: &Word, d: &Word) -> f32 {
    quality_of(q, meanings(&q.stem), d, meanings(&d.stem))
}

fn quality_of(q: &Word, asked: &[usize], d: &Word, meant: &[usize]) -> f32 {
    if q.raw == d.raw { return 1.0; }
    if q.stem == d.stem { return 0.95; }
    if asked.iter().any(|g| meant.contains(g)) { return 0.8; }
    if q.stem.ends_with(':') || d.stem.ends_with(':') || q.stem.chars().chain(d.stem.chars()).any(char::is_numeric) { return 0.0; }
    let (short, long) = if q.stem.len() < d.stem.len() { (q, d) } else { (d, q) };
    // Part of a compound, not a chance beginning such as form in format.
    let rest = long.stem.len() - short.stem.len();
    if short.stem.len() >= 4 && (rest >= 3 || short.stem.len() >= 6) && long.stem.starts_with(&short.stem) || short.stem.len() >= 5 && long.stem.ends_with(&short.stem) {
        return 0.7;
    }
    0.0
}

/// How much of a statement's subject the request mentions, 0 to 1.
pub(crate) fn share(subject: &[Word], request: &[Word]) -> f32 {
    subject.iter().filter(|d| request.iter().any(|q| quality(q, d) >= 0.7)).count() as f32 / subject.len().max(1) as f32
}

fn typo(q: &Word, d: &Word) -> bool {
    let len = q.raw.chars().count().min(d.raw.chars().count());
    len >= 5 && !q.raw.chars().any(char::is_numeric)
        && q.raw.chars().next() == d.raw.chars().next()
        && (edits(&q.raw, &d.raw, if len >= 9 { 2 } else { 1 }) || q.stem.len() >= 5 && edits(&q.stem, &d.stem, 1))
}

/// One searchable text. `extra` counts less than `main`.
#[derive(Debug, Clone, Default)]
pub(crate) struct Doc {
    pub main: String,
    pub extra: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Hit {
    pub doc: usize,
    pub score: f32,
    /// Close enough to the request to be about the same thing.
    pub close: bool,
    /// The words of the request in it, one bit each, that only a few texts of very many have, such as a name.
    pub rare: u128,
}

/// Longer requests are cut here, so a pasted brief cannot stall a turn.
const MAX_QUERY_WORDS: usize = 80;

/// Every word seen so far, so that a text can be kept as a short list of numbers.
#[derive(Default)]
pub(crate) struct Vocab {
    ids: HashMap<Word, u32>,
    words: Vec<(Word, &'static [usize])>,
}

impl Vocab {
    pub fn read(&mut self, text: &str) -> Box<[u32]> {
        words(text).into_iter().map(|word| {
            if let Some(id) = self.ids.get(&word) { return *id; }
            let id = self.words.len() as u32;
            self.words.push((word.clone(), meanings(&word.stem)));
            self.ids.insert(word, id);
            id
        }).collect()
    }
}

/// A text as its words. `extra` counts less than `main`.
#[derive(Default)]
pub(crate) struct Ids<'a> {
    pub main: &'a [u32],
    pub extra: Vec<&'a [u32]>,
}

/// Documents about the same subject as the request, best first. Returns nothing rather than a weak guess.
pub(crate) fn rank(query: &str, docs: &[Doc]) -> Vec<Hit> {
    let mut vocab = Vocab::default();
    let read: Vec<_> = docs.iter().map(|d| (vocab.read(&d.main), vocab.read(&d.extra))).collect();
    let docs: Vec<Ids> = read.iter().map(|(main, extra)| Ids { main, extra: vec![extra] }).collect();
    let mut hits = rank_ids(query, &vocab, &docs, false);
    hits.retain(|hit| hit.close);
    hits
}

/// The same for texts that were read before, and also those that only share a rare word. `loose` is for a long request,
/// where a text about one part of it covers little of the whole.
pub(crate) fn rank_ids(query: &str, vocab: &Vocab, docs: &[Ids], loose: bool) -> Vec<Hit> {
    let mut asked: Vec<Word> = Vec::new();
    for word in words(query) {
        if !asked.iter().any(|w| w.stem == word.stem) { asked.push(word); }
    }
    asked.truncate(MAX_QUERY_WORDS);
    if asked.is_empty() || docs.is_empty() { return Vec::new(); }

    let each = |doc: &Ids| -> Vec<(u32, f32)> {
        doc.main.iter().map(|id| (*id, 1.0)).chain(doc.extra.iter().flat_map(|t| t.iter().map(|id| (*id, 0.6)))).collect()
    };
    // Only words in these documents count. The vocabulary may hold words from others.
    let mut used = vec![false; vocab.words.len()];
    let lengths: Vec<f32> = docs.iter().map(|doc| each(doc).into_iter().map(|(id, weight)| { used[id as usize] = true; weight }).sum()).collect();
    let average = (lengths.iter().sum::<f32>() / docs.len() as f32).max(8.0);

    // For each word in the documents, the words in the request it answers to.
    let mut answers: Vec<Vec<(usize, f32)>> = vec![Vec::new(); vocab.words.len()];
    for (at, q) in asked.iter().enumerate() {
        let meaning = meanings(&q.stem);
        let mut spelled = false;
        for (id, (d, meant)) in vocab.words.iter().enumerate().filter(|(id, _)| used[*id]) {
            let value = quality_of(q, meaning, d, meant);
            if value > 0.0 { answers[id].push((at, value)); }
            spelled |= value >= 0.75;
        }
        // A word that occurs somewhere is spelled right.
        if spelled { continue; }
        for (id, (d, _)) in vocab.words.iter().enumerate().filter(|(id, _)| used[*id]) {
            if typo(q, d) {
                answers[id].retain(|(other, _)| *other != at);
                answers[id].push((at, 0.75));
            }
        }
    }

    let mut matched: Vec<(usize, usize, f32)> = Vec::new();
    let mut found = vec![0usize; asked.len()];
    let mut best = vec![0f32; asked.len()];
    for (doc, ids) in docs.iter().enumerate() {
        for (id, weight) in each(ids) {
            for (at, value) in &answers[id as usize] { best[*at] = best[*at].max(value * weight); }
        }
        for (at, value) in best.iter_mut().enumerate().filter(|(_, value)| **value > 0.0) {
            matched.push((doc, at, *value));
            found[at] += 1;
            *value = 0.0;
        }
    }

    // Rare words decide. A few extra imagined documents keep small collections stable.
    let count = docs.len() as f32 + 50.0;
    let rarity = |found: f32| (1.0 + (count - found + 0.5) / (found + 0.5)).ln() / (1.0 + (count + 0.5) / 0.5).ln();
    let weights: Vec<f32> = found.iter().map(|n| rarity(*n as f32)).collect();
    let total: f32 = weights.iter().sum();
    let mut scores = vec![(0f32, 0usize, 0u128); docs.len()];
    for (doc, at, value) in matched {
        scores[doc].0 += weights[at] * value;
        scores[doc].1 += 1;
        let rare = value >= 0.95 && found[at] <= 5 && found[at] * 50 <= docs.len() && asked[at].raw.chars().count() >= 4 && !asked[at].raw.chars().any(char::is_numeric)
            && !super::instruct::orders(&asked[at].raw);
        if rare { scores[doc].2 |= 1 << at; }
    }
    let mut hits: Vec<Hit> = scores.iter().enumerate().filter_map(|(doc, (score, terms, rare))| {
        let covered = score / total;
        let enough = covered >= 0.28 && *score >= 0.4 || *terms >= 2 && covered >= 0.2 && *score >= 0.8 || *terms >= 3 && *score >= 1.6
            || loose && *terms >= 2 && *score >= 0.6;
        (enough || *rare != 0).then(|| Hit { doc, score: score * (0.5 + 0.5 * covered) / (0.8 + 0.2 * (lengths[doc] / average).min(4.0)), close: enough, rare: *rare })
    }).collect();
    hits.sort_by(|a, b| b.score.total_cmp(&a.score).then(b.doc.cmp(&a.doc)));
    let best = hits.iter().find(|hit| hit.close).map_or(0.0, |hit| hit.score);
    for hit in &mut hits { hit.close &= hit.score >= best * 0.45; }
    hits.retain(|hit| hit.close || hit.rare != 0);
    hits
}

pub(super) fn value_class(stemmed: &str) -> Option<&'static str> {
    static KINDS: OnceLock<HashMap<String, &'static str>> = OnceLock::new();
    let kinds = KINDS.get_or_init(|| CLASSES.iter()
        .flat_map(|(kind, words)| words.split_whitespace().map(move |word| (stem(word), *kind))).collect());
    kinds.get(stemmed).copied()
}

/// The subject of a statement, with replaceable values such as languages and numbers reduced to their kind.
pub(crate) fn subject(text: &str) -> HashSet<String> {
    words(text).into_iter().map(|w| {
        if w.raw.chars().all(char::is_numeric) { "#number".to_owned() }
        else if w.raw.ends_with(':') { "#drive".to_owned() }
        else { value_class(&w.stem).map_or(w.stem, str::to_owned) }
    }).collect()
}

/// What a text explicitly replaces: "SQLite" in "Postgres instead of SQLite".
fn replaced(text: &str) -> Vec<String> {
    let folded = fold(text);
    let mut out = Vec::new();
    for cue in ["istallet for ", "i stallet for ", "instead of ", "rather than ", "inte langre ", "no longer ", ", inte ", ", not ",
        "byt ut ", "sluta med ", "sluta anvanda ", "stop using ", "inte anvanda ", "anvand inte ", "don't use ", "do not use "] {
        for (at, _) in folded.match_indices(cue) {
            let rest = folded[at + cue.len()..].split(['.', ',', ';', '!', '?', '\n']).next().unwrap_or_default();
            let rest = rest.split(" utan ").next().unwrap_or(rest).split(" mot ").next().unwrap_or(rest).split(" but ").next().unwrap_or(rest);
            out.extend(words(rest).into_iter().take(1).map(|w| w.stem));
        }
    }
    // "inte X utan Y" and "not X but Y"
    for (cue, end) in [("inte ", " utan "), ("not ", " but ")] {
        for (at, _) in folded.match_indices(cue) {
            let rest = folded[at + cue.len()..].split(['.', '!', '?', '\n']).next().unwrap_or_default();
            if let Some((old, _)) = rest.split_once(end) { out.extend(words(old).into_iter().take(2).map(|w| w.stem)); }
        }
    }
    out.sort();
    out.dedup();
    out
}

pub(crate) fn forbids(text: &str) -> bool {
    let folded = fold(text);
    // "A comma, not a point" asks for the comma.
    let said = folded.split(", inte ").next().unwrap_or_default().split(", not ").next().unwrap_or_default();
    said.split(|c: char| !c.is_alphanumeric() && c != '\'').any(|w|
        matches!(w, "aldrig" | "never" | "inte" | "not" | "sluta" | "stop" | "don't" | "dont" | "ej" | "undvik" | "avoid"))
}

/// Whether a newer statement makes an older one wrong. Only clear cases count, because hiding a valid fact is worse
/// than showing two dated ones.
pub(crate) fn supersedes(newer: &str, older: &str) -> bool {
    let (new, old) = (stems(newer), stems(older));
    let gone = replaced(newer);
    if gone.iter().any(|word| old.contains(word)) && old.iter().any(|word| new.contains(word) && !gone.contains(word)) {
        return true;
    }
    let (a, b) = (subject(newer), subject(older));
    if a.len().min(b.len()) < 2 { return false; }
    if a == b { return new != old || forbids(newer) != forbids(older); }
    let shared = a.intersection(&b).count();
    forbids(newer) != forbids(older) && shared >= 2 && shared * 4 >= a.len().max(b.len()) * 3
}

/// The same statement in other words or another order.
pub(crate) fn repeats(a: &str, b: &str) -> bool {
    let (x, y) = (stems(a), stems(b));
    !x.is_empty() && x == y && forbids(a) == forbids(b)
}

/// The same point made again in other words, without a contradiction. Compared with the longer text, because a
/// message that says much more is about something more.
pub(crate) fn restates(newer: &str, older: &str) -> bool {
    let (a, b) = (stems(newer), stems(older));
    let shared = a.intersection(&b).count();
    forbids(newer) == forbids(older) && shared >= 2 && shared * 4 >= a.len().max(b.len()) * 3
}

/// Both concern the same thing and little else, apart from a word that one of them replaces with another.
pub(crate) fn same_subject(newer: &str, older: &str) -> bool {
    let (a, b) = (subject(newer), subject(older));
    let swapped = replaced(newer).iter().filter(|word| b.contains(*word)).count();
    let shared = a.intersection(&b).count();
    (shared + swapped) * 4 >= a.len().max(b.len()) * 3
}

/// Saved text inside a section of a prompt. It cannot look like the frame around it.
pub(crate) fn unframed(text: &str) -> String {
    text.replace('[', "(").replace(']', ")").replace('"', "'")
}

/// Without the ids that the app makes: those of Anton's threads, which he links to in his answers, and the marks
/// before the name of an attached file. They look like keys and card numbers.
fn without_ids(text: &str) -> String {
    let thread = format!("{}-", crate::assistant::ID);
    let mut parts = text.split(&thread);
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        // Anything but an id of the right length stays, and so does what follows it.
        let id = part.find(|c: char| !matches!(c, '0'..='9' | 'a'..='f')).unwrap_or(part.len());
        out.push_str(if id == 12 { &part[id..] } else { part });
    }
    out.split_inclusive(['/', '\\']).enumerate().map(|(n, part)| {
        let marked = |mark: &str, len: usize, of: fn(&u8) -> bool| {
            part.strip_prefix(mark).filter(|rest| rest.bytes().take_while(of).count() == len && rest[len..].starts_with('-')).map(|rest| &rest[len + 1..])
        };
        let file = marked("mobile-", 32, |c| matches!(c, b'0'..=b'9' | b'a'..=b'f')).or_else(|| marked("", 13, u8::is_ascii_digit).filter(|_| part.starts_with('1')));
        file.filter(|_| n > 0).unwrap_or(part)
    }).collect()
}

fn key(token: &str) -> bool {
    token.len() >= 20 && token.bytes().filter(u8::is_ascii_digit).count() >= 3 && token.bytes().filter(u8::is_ascii_alphabetic).count() >= 3
}

/// Ordinary words in the path of a web address or in the name of a file. Anywhere else, words and numbers with hyphens
/// may be a password, also after the path: in a query, after a comma or before "@".
fn names_page_or_file(text: &str, token: &str) -> bool {
    const FILES: &[&str] = &["pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "csv", "txt", "md", "json", "xml", "html", "htm", "yml", "yaml", "toml", "log", "sql", "zip",
        "png", "jpg", "jpeg", "gif", "webp", "svg", "heic", "psd", "mp3", "wav", "m4a", "mp4", "mov", "rs", "py", "js", "ts", "tsx", "css"];
    let mut parts = token.split(['?', '#']);
    // "%20" parts two words.
    let name = &percent(parts.next().unwrap_or_default().trim_end_matches(['.', ':', '!']), |_| Some('-'));
    let file = name.rsplit_once('.').is_some_and(|(_, end)| FILES.contains(&end.to_lowercase().as_str()));
    ordinary(name) && (file || !name.is_empty() && in_address(text, token, "?#=&\\")) && parts.all(|rest| rest.is_empty() || ordinary(rest) && !key(rest))
}

/// Capitals, small letters and digits in turn, as only a random key has them. "getUserById2FromDatabase" has whole words.
fn jumbled(token: &str) -> bool {
    let kind = |c: u8| (c.is_ascii_uppercase(), c.is_ascii_lowercase(), c.is_ascii_digit());
    token.len() >= 20 && token.is_ascii() && token.bytes().filter(u8::is_ascii_alphabetic).count() * 2 >= token.len() && token.as_bytes().windows(2).filter(|two| kind(two[0]) != kind(two[1])).count() * 2 >= token.len()
}

/// Whether the token only stands in web addresses, before any of the signs in `stops`.
fn in_address(text: &str, token: &str, stops: &str) -> bool {
    text.match_indices(token).all(|(at, _)| {
        text[..at].rsplit(|c: char| c.is_whitespace() || "\"'`<>()[]{},;|".contains(c) || stops.contains(c)).next().is_some_and(|before| before.contains("://"))
    })
}

/// What a browser has written as numbers, with another sign in its place where `sign` has one.
fn percent(text: &str, sign: fn(u8) -> Option<char>) -> String {
    let mut parts = text.split('%');
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        match part.get(..2).and_then(|code| u8::from_str_radix(code, 16).ok()).and_then(sign) {
            Some(sign) => { out.push(sign); out.push_str(&part[2..]); }
            None => { out.push('%'); out.push_str(part); }
        }
    }
    out
}

/// Words, years and short names such as "v2", "5rum" and "28x120", as in the name of an article or a file.
fn ordinary(name: &str) -> bool {
    let (mut words, mut mixed) = (0, 0);
    name.split(['-', '_', '.', '+', '%', '~']).filter(|part| !part.is_empty()).all(|part| {
        let count = part.chars().count();
        let digit = |c: char| c.is_ascii_digit();
        if part.chars().all(char::is_alphabetic) { words += usize::from(count >= 4); return true; }
        if part.chars().all(digit) { return count <= 8; }
        mixed += 1;
        let sides = [part.trim_end_matches(digit), part.trim_start_matches(digit)];
        count <= 6 && sides.iter().any(|side| side.chars().all(char::is_alphabetic)) || part.split_once('x').is_some_and(|(a, b)| [a, b].iter().all(|n| matches!(n.len(), 1..=4) && n.chars().all(digit)))
    }) && words > 0 && words >= mixed
}

/// Whether the last digit is the right check digit, as in card numbers and Swedish personal numbers.
fn checked(digits: &str) -> bool {
    digits.bytes().rev().enumerate().map(|(i, b)| {
        let n = u32::from(b - b'0') * if i % 2 == 1 { 2 } else { 1 };
        if n > 9 { n - 9 } else { n }
    }).sum::<u32>() % 10 == 0
}

/// The six last digits are a date, as in a personal number. Some are given 60 more as the day.
fn birthday(digits: &str) -> bool {
    let two = |at: usize| digits.get(digits.len() - at..digits.len() + 2 - at).and_then(|n| n.parse::<u8>().ok()).unwrap_or_default();
    digits.len() >= 6 && matches!(two(4), 1..=12) && matches!(two(2), 1..=31 | 61..=91)
}

/// "20261223-0800" in the name of a backup is a date and a clock time, unless the check digit makes it a personal number.
fn time_stamp(date: &str, time: &str) -> bool {
    date.len() == 8 && date.starts_with("20") && birthday(date) && time < "2400" && &time[2..] < "60" && !checked(&format!("{}{time}", &date[2..]))
}

/// A Swedish personal number anywhere in the text, as in the name of a payslip. With a hyphen the date is enough. Written
/// in another way it needs the right check digit too, or the word for it.
fn personal_number(text: &str) -> bool {
    let folded = fold(text);
    let named = ["personnummer", "personnumret", "personnr", "personal number"].iter().any(|name| folded.contains(name));
    let mut runs: Vec<(usize, &str)> = Vec::new();
    let mut from = 0;
    for part in text.split_inclusive(|c: char| !c.is_ascii_digit()) {
        let digits = part.trim_end_matches(|c: char| !c.is_ascii_digit());
        if !digits.is_empty() { runs.push((from, digits)); }
        from += part.len();
    }
    let century = |digits: &str| digits.starts_with("19") || digits.starts_with("20");
    runs.iter().enumerate().any(|(n, &(at, digits))| {
        if digits.len() == 12 && century(digits) || digits.len() == 10 && named {
            let number = &digits[digits.len() - 10..];
            // "0701231234" is a telephone.
            return birthday(&number[..6]) && (named && !digits.starts_with("07") || checked(number));
        }
        let Some(&(next, last)) = runs.get(n + 1) else { return false };
        if !matches!(digits.len(), 6 | 8) || last.len() != 4 || !birthday(digits) { return false; }
        match &text[at + digits.len()..next] {
            "-" | "+" => named || !time_stamp(digits, last),
            " " => (digits.len() == 6 || century(digits)) && (named || checked(&format!("{}{last}", &digits[digits.len() - 6..]))),
            gap => named && gap.chars().all(|c| matches!(c, ' ' | '\u{a0}' | '-' | '–')),
        }
    })
}

/// Conservative check for passwords, keys and personal numbers. A text that it stops is not remembered, not found
/// again and left out of a summary, so an ordinary answer with a link must not look like a key.
pub(crate) fn secret(text: &str) -> bool {
    // "R%C3%A4ksm%C3%B6rg%C3%A5s" has letters that a browser wrote as numbers.
    let text = &percent(&without_ids(text), |code| (code >= 0x80).then_some('a'));
    if crate::claude_import::redact(text) != *text { return true; }
    let folded = fold(text);
    let tokens: Vec<&str> = text.split(|c: char| c.is_whitespace() || "\"'`,;()[]{}<>|/\\=".contains(c)).filter(|t| !t.is_empty()).collect();
    if folded.contains("-----begin") || tokens.iter().any(|t| {
        ["sk-", "sk_", "pk_", "rk_", "ghp_", "gho_", "ghs_", "github_pat_", "xox", "AKIA", "AIza", "eyJ", "glpat-", "whsec_"].iter().any(|p| t.starts_with(p) && t.len() >= 12)
    }) {
        return true;
    }
    // A long run of mixed letters and digits is a key, not a word.
    let hidden = |t: &str| key(t) && !names_page_or_file(text, t);
    // "?checkin=2026-12-27&checkout=2026-12-29" has several values, each for itself.
    if tokens.iter().copied().filter(|t| key(t)).any(|t| if in_address(text, t, "") { t.split('&').any(hidden) } else { hidden(t) }) { return true; }
    // The id of a song or a video in a link may look like this too.
    if tokens.iter().any(|t| jumbled(t) && !in_address(text, t, "")) { return true; }
    if tokens.iter().any(|t| {
        let t = t.trim_end_matches(['.', ':', '!', '?']);
        t.split_once(['-', '+']).is_some_and(|(a, b)| matches!(a.len(), 6 | 8) && b.len() == 4 && a.bytes().chain(b.bytes()).all(|c| c.is_ascii_digit()) && !time_stamp(a, b))
    }) {
        return true;
    }
    if card_number(text) || personal_number(text) { return true; }
    ["losenord", "password", "passwd", "passphrase", "pinkod", "pin-kod", "pin code", "api-nyckel", "api nyckel", "api key", "api-key", "apikey",
        "token", "secret", "client secret", "cvc", "cvv", "portkod", "engangskod", "aterstallningskod", "recovery code"].iter().any(|name| {
        folded.match_indices(name).any(|(at, _)| {
            // Skip the ending, as in "lösenordet", then look for a value.
            let rest = folded[at + name.len()..].trim_start_matches(char::is_alphabetic);
            let near: String = rest.chars().take(40).collect();
            // "lösenordet till routern är ..."
            let sentence: String = rest.split(['.', '!', '?', '\n']).next().unwrap_or_default().chars().take(80).collect();
            if [" ar ", " is ", ": "].iter().any(|cue| sentence.contains(cue)) { return true; }
            let near = near.trim_start();
            near.starts_with([':', '=']) && near.len() > 2
                || near.starts_with("ar ") || near.starts_with("is ")
                || near.split_whitespace().take(3).any(|w| w.len() >= 4 && w.bytes().any(|c| c.is_ascii_digit()))
        })
    })
}

/// A card number with its check digit: 13 to 19 digits in one piece, or in the groups that cards have. Other groups are
/// something else, such as the date and the time in the name of a screenshot.
fn card_number(text: &str) -> bool {
    const GROUPS: &[&[usize]] = &[&[4, 4, 4, 4, 3], &[4, 6, 5], &[4, 6, 4], &[4, 8, 4], &[8, 8]];
    text.split(|c: char| !c.is_ascii_digit() && !matches!(c, ' ' | '-' | '\u{a0}' | '\u{202f}')).any(|row| {
        let groups: Vec<&str> = row.split(|c: char| !c.is_ascii_digit()).filter(|group| !group.is_empty()).collect();
        groups.iter().any(|group| (13..=19).contains(&group.len()) && checked(group))
            // Four fours for each card, or five when the last is the month and the year. Others are prices or clock times.
            || groups.split(|group| group.len() != 4).any(|fours| !fours.is_empty() && fours.len() % 4 == 0 && fours.chunks(4).all(|card| checked(&card.concat()))
                || fours.len() == 5 && ("01".."13").contains(&&fours[4][..2]) && checked(&fours[..4].concat()))
            || GROUPS.iter().any(|sizes| groups.windows(sizes.len()).any(|found| found.iter().map(|group| group.len()).eq(sizes.iter().copied()) && checked(&found.concat())))
    })
}

/// Sentences and lines. Keeps "3.5" and "K:" whole.
pub(crate) fn sentences(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut from = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let ends = c == '\n' || matches!(c, '.' | '!' | '?') && chars.peek().is_none_or(|(_, next)| next.is_whitespace());
        // "t.ex. " and "bl.a. " continue the sentence.
        let short = c == '.' && text[from..at].split_whitespace().next_back().map(|w| w.trim_start_matches(|c: char| !c.is_alphanumeric())).is_some_and(|w| w.contains('.') && w.split('.').all(|part| part.chars().count() <= 2) || matches!(w, "o.dyl" | "ca" | "kl" | "nr" | "etc" | "resp"));
        if ends && !short {
            out.push(text[from..at + c.len_utf8()].trim());
            from = at + c.len_utf8();
        }
    }
    out.push(text[from..].trim());
    out.retain(|s| !s.is_empty());
    out
}

/// The best sentence can itself fill several screens. Locate a matching
/// passage in overlapping half-width spans, then leave room for the rest
/// of the fact on either side. All offsets are characters in the source.
fn passage(sentence: &str, max: usize, earlier: bool, value: impl Fn(&str) -> f32) -> String {
    if max <= 3 { return "…".chars().take(max).collect(); }
    let offsets: Vec<_> = sentence.char_indices().map(|(i, _)| i).chain([sentence.len()]).collect();
    let len = offsets.len() - 1;
    let room = max - 3; // "… " before the extract and "…" after it.
    let span = (room / 2).max(1);
    let mut best = 0;
    let mut score = 0.0;
    for i in (0..=len - span).step_by((span / 2).max(1)).chain([len - span]) {
        let next = value(&sentence[offsets[i]..offsets[i + span]]);
        if next > score + 0.01 { (best, score) = (i, next); }
    }
    let mut start = best.saturating_sub((room - span) / 2).min(len - room);
    let mut end = start + room;
    // Avoid chopping a word when there is a nearby break outside the match.
    let space = |i: usize| sentence.as_bytes()[offsets[i]] == b' ';
    if start > 0 && !space(start - 1) {
        if let Some(i) = (start..best).find(|&i| space(i)) { start = i + 1; }
    }
    if end < len && !space(end) {
        if let Some(i) = (best + span..end).rev().find(|&i| space(i)) { end = i; }
    }
    let mut out = String::new();
    if earlier || start > 0 { out.push_str("… "); }
    out.push_str(sentence[offsets[start]..offsets[end]].trim());
    if end < len { out.push('…'); }
    out
}

/// The part of a longer text that is about the request, at most `max` characters.
pub(crate) fn excerpt(text: &str, about: &str, max: usize) -> String {
    let flat = crate::supervisor::one_line(text, usize::MAX);
    if flat.chars().count() <= max { return flat; }
    let asked = words(about);
    let parts = sentences(text);
    let value = |s: &str| {
        let found = words(s);
        asked.iter().map(|q| found.iter().map(|d| quality(q, d)).fold(0f32, f32::max)).sum::<f32>()
    };
    let mut best = 0;
    let mut most = 0f32;
    for (i, part) in parts.iter().enumerate() {
        let v = value(part);
        if v > most + 0.01 { (best, most) = (i, v); }
    }
    let mut picked = crate::supervisor::one_line(parts[best], usize::MAX);
    if picked.chars().count() + if best > 0 { 2 } else { 0 } > max {
        return passage(&picked, max, best > 0, value);
    }
    if best > 0 { picked.insert_str(0, "… "); }
    for part in &parts[best + 1..] {
        let part = crate::supervisor::one_line(part, usize::MAX);
        if picked.chars().count() + part.chars().count() + 1 > max { break; }
        picked.push(' ');
        picked.push_str(&part);
    }
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(query: &str, docs: &[&str]) -> Vec<usize> {
        let docs: Vec<Doc> = docs.iter().map(|d| Doc { main: (*d).into(), extra: String::new() }).collect();
        rank(query, &docs).into_iter().map(|h| h.doc).collect()
    }

    #[test]
    fn word_forms_share_a_stem_in_both_languages() {
        for group in [
            &["faktura", "fakturor", "fakturan", "fakturorna", "fakturornas"][..],
            &["export", "exporten", "exportera", "exporterade", "exports", "exported", "exporting"],
            &["kund", "kunder", "kunden", "kundens", "kunderna"], &["bygg", "bygga", "bygger", "byggde", "byggt"],
            &["inställning", "inställningar", "inställningarna"], &["invoice", "invoices", "invoiced"],
            &["server", "servern", "servers"], &["knapp", "knappen", "knappar"], &["token", "tokens"], &["company", "companies"],
        ] {
            let stems: HashSet<String> = group.iter().map(|w| stem(&fold(w))).collect();
            assert_eq!(stems.len(), 1, "{group:?} -> {stems:?}");
        }
        assert_ne!(stem("dator"), stem("data"));
        assert_ne!(stem("status"), stem("stat"));
    }

    #[test]
    fn finds_typos_compounds_and_the_other_language() {
        let docs = ["Fakturor exporteras som CSV med semikolon", "Katten heter Mimmi", "Använd mörkblå färg på knappar", "Mötet är på tisdag"];
        assert_eq!(found("Bygg om fakturaexporten", &docs), [0]);
        assert_eq!(found("fixa faktruor", &docs), [0]);
        assert_eq!(found("What format do the invoices use?", &docs), [0]);
        assert_eq!(found("button color", &docs), [2]);
        assert!(found("Boka tandläkare i Lund", &docs).is_empty(), "nothing is better than a guess");
        assert!(found("kan du göra det?", &docs).is_empty());
        assert!(found("\"OR ( NEAR* ''", &docs).is_empty());
    }

    #[test]
    fn newer_statements_replace_only_what_they_contradict() {
        for (newer, older) in [
            ("Svara alltid på engelska", "Svara på svenska"), ("Vi kör Postgres istället för SQLite i databasen", "Databasen är SQLite"),
            ("Bygg på Z:", "Bygg på K:"), ("Never use tabs in the export", "Always use tabs in the export"),
            ("Mötet är inte på tisdag utan på torsdag", "Mötet är på tisdag"),
        ] {
            assert!(supersedes(newer, older), "{newer} / {older}");
        }
        for (newer, older) in [
            ("Kunden Alfa betalar på 30 dagar", "Kunden Beta betalar på 10 dagar"), ("Fakturor till Norge skickas på måndag", "Fakturor till Finland skickas på fredag"),
            ("Använd blå knappar", "Använd inte röda rubriker"), ("Katten heter Mimmi", "Hunden heter Bosse"),
        ] {
            assert!(!supersedes(newer, older), "{newer} / {older}");
        }
        assert!(repeats("Skicka aldrig fakturor på fredagar", "aldrig skicka fakturor på fredagar!"));
        assert!(!repeats("Skicka fakturor på fredagar", "Skicka aldrig fakturor på fredagar"));
    }

    #[test]
    fn a_longer_statement_is_not_the_same_point() {
        assert!(restates("Beloppen i fakturor ska ha decimalkomma", "Fakturor ska ha decimalkomma i beloppen"));
        for (newer, older) in [("Skriv alltid ut rapporter med datum, sidnummer, logotyp och stora marginaler", "Skriv alltid datum i rapporter"),
            ("Skriv alltid datum i rapporter", "Skriv alltid ut rapporter med datum, sidnummer, logotyp och stora marginaler")] {
            assert!(!restates(newer, older), "{newer} / {older}");
        }
    }

    #[test]
    fn secrets_are_recognized_and_ordinary_rules_are_not() {
        for text in ["Lösenordet är sommarkatt", "Lösenordet till routern i hallen är sommarkatt", "använd password: hunter2", "nyckeln är sk-test-abcdef123456", "token=abc123def", "Mitt personnummer är 19800101-1234",
            "kortet 4242 4242 4242 4242", "ghp_abcdefghijklmnop1234", "portkod 4711"] {
            assert!(secret(text), "{text}");
        }
        for text in ["Skriv aldrig lösenord i loggen", "Never print an API key", "Bygg alltid på K:", "Ring mig på 070-123 45 67", "Rapporten ska vara klar 2026-12-24",
            "Use tokens from the design system", "Kör commit f324077 igen",
            "Läs [guiden](https://example.se/artikel/58213/guide-b750-odling-i-vaxthus)", "Boken finns på https://example.se/bocker/tradgard-aret-om-2025-andra-upplagan.",
            "Öppna rapport-2026-12-23-v2.pdf", "Filen heter bokslut-2025-slutversion.xlsx", "Skärmbild 2026-12-23 080007.png", "Trallen: https://example.se/trall-28x120-furu-4500#fakta",
            "Lägenheten är https://example.se/bostad/5rum-storgatan-2025-1200",
            "Kopian heter backup-20261223-0800.zip", "Mappen Anton-20261219-2111 finns kvar", "Klart 20261223-0800", "Skärmbilden skarm-20261223-080007.png är sparad",
            "Hotellet: https://example.se/hotell/lund.sv.html?checkin=2026-12-27&checkout=2026-12-29&group_adults=2",
            "https://example.se/?utm_campaign=julmarknad-2026&utm_medium=email", "https://sv.example.org/wiki/R%C3%A4ksm%C3%B6rg%C3%A5s", "https://example.se/@anna/odling-i-vaxthus-2025-andra-upplagan",
            "https://example.se/tr%C3%A4dg%C3%A5rd-f%C3%B6r-nyb%C3%B6rjare-2025", "Priser: 1200 1350 1490 1580 1610 1720 1830 1900 2010 2100 2250 2300", "Tider: 0815 0930 1045 1200 1315 1430",
            "IBAN SE35 5000 0000 0549 1000 0003", "Ring 0701231234. Personnumret skickar jag sen", "Funktionen getUserById2FromDatabase är borta", "Klart 2026-12-23T08:00:00+01:00", "Loggen säger 2026-12-23T08:00:00.123Z", "Tider: 10:00-11:00-12:00-13:00", "2026-12-23_08.00.07.xlsx", "https://example.se/spar/QaWsEdRfTgYhUjIkOlPm"] {
            assert!(!secret(text), "{text}");
        }
        for text in ["Skriv korrekt-hast-batteri-2025 i rutan", "550e8400-e29b-41d4-a716-446655440000", "https://example.se/d/550e8400-e29b-41d4-a716-446655440000",
            "https://example.se/dela/Zk3mQ81xTr9vLp0aWc7e", "A1B2C-D3E4F-5G6H7-J8K9L-1M2N3.txt",
            "lonebesked-19800101-1234.pdf", "Filen lonebesked-800101-1234.pdf är klar", "https://example.se/elev/anna-svensson-19800101-1234", "19800101-1234.pdf",
            "ftp till anna:korrekt-hast-batteri-2025@ftp.example.se", "https://example.se/start,anna,korrekt-hast-batteri-2025", "https://example.se/start|anna|korrekt-hast-batteri-2025",
            "https://example.se/v1?id=korrekt-hast-batteri-2025", "https://example.se/v1#korrekt-hast-batteri-2025", "https://example.se/start:korrekt-hast-batteri-2025", "Skriv korrekt-hast-batteri-2025.nu i rutan",
            "kort 12 4242-4242-4242-4242", "4242 - 4242 - 4242 - 4242", "kort 4242 4242  4242 4242", "4242 4242-4242 4242", "kort 4242 4242 4242 4242 12/28 123", "4242 4242 4242 4242 123",
            "2026-12-23 4242 4242 4242 4242", "3782 822463 10005", "Mitt nummer är 198001011231", "Ring 800101 1231 om det", "personnummer 8001011234", "personnummer 800101–1234", "personnummer 800101 - 1234", "barnet-20200512-1237.pdf",
            "4242 4242 4242 4242 1228", "4242 42424242 4242", "4242 4242 4242 4242 5555 5555 5555 4444", "Nyckeln: QaWsEdRfTgYhUjIkOlPm", "https://example.se/start&korrekt-hast-batteri-2025",
            "https://example.se/a=korrekt-hast-batteri-2025", "https://example.se/v1?a=1&id=korrekt-hast-batteri-2025", "https://example.se/dela/%5BZk3mQ81xTr9vLp0aWc7e%5D"] {
            assert!(secret(text), "{text}");
        }
    }

    #[test]
    fn the_apps_own_ids_are_no_secret_but_a_key_beside_them_is() {
        let id = "bb713cebfb04";
        for text in [format!("Jag har startat [Fixa startsidan](#{}-{id}).", crate::assistant::ID), format!("Thread: Startsidan ({}-{id}). Request: r1.", crate::assistant::ID),
            format!("Grenen heter jarvis/Anton---{}-{id}/Anton", crate::assistant::ID),
            // The time stamp has a valid check digit, as one in ten has.
            "Titta på felet\nBifogad fil: R:\\data\\uploads\\anton-direct\\1766480000004-Skärmbild 2026-12-23.png".into(),
            "Vad är det här?\nBifogad fil: R:\\data\\uploads\\anton-direct\\mobile-0a1b2c3d4e5f60718293a4b5c6d7e8f9-IMG_2043.jpg".into()] {
            assert!(!secret(&text), "{text}");
        }
        assert!(card_number("1766480000004"), "the time stamp above must look like a card number");
        for text in [format!("{}-{id}a81c22d9", crate::assistant::ID), format!("{}-{id}-Zk3mQ81xTr9vLp0aWc7e", crate::assistant::ID),
            "R:\\data\\1766480000004-Zk3mQ81xTr9vLp0aWc7e".into(), "R:\\data\\1766480000004-19800101-1234.pdf".into(), "kortet 4242424242424242".into(), "mobile-0a1b2c3d4e5f60718293a4b5c6d7e8f9-x".into()] {
            assert!(secret(&text), "{text}");
        }
    }

    #[test]
    fn one_long_line_keeps_the_relevant_passage_at_the_start_middle_or_end() {
        let cases = [
            ("Vilken färgkod har entrédörren?", "entrédörrens färgkod är havsblå", "övriga uppgifter finns i inventarielistan "),
            ("What is the export folder?", "the export folder is Harbour-West", "the other entries were checked last week "),
            ("Vilken spänning behöver kylboxen?", "kylboxen behöver en spänning på 12,5 V", "skåpet rymmer två extra lådor 📦 "),
        ];
        let mut found = [0; 3];
        for (question, fact, filler) in cases {
            for (slot, at) in [0, 10, 20].into_iter().enumerate() {
                let source = format!("{}{} {}", filler.repeat(at), fact, filler.repeat(20 - at));
                let part = excerpt(&source, question, 96);
                let original = part.trim_matches('…').trim();
                assert!(!original.is_empty() && source.contains(original), "non-contiguous evidence: {part}");
                found[slot] += usize::from(part.contains(fact));
            }
        }
        println!("single-line passages, 3 per position: start {} middle {} end {}", found[0], found[1], found[2]);
        assert_eq!(found, [3, 3, 3]);
    }

    #[test]
    fn one_long_line_accounts_for_both_ellipses_in_the_character_budget() {
        let text = format!("Första meningen. {}sittplatsen är 18B {}",
            "📍 följ skyltarna genom hallen ".repeat(20), "gå sedan genom nästa dörr ".repeat(20));
        for max in [0, 1, 2, 3, 12, 72, 140, 200] {
            let part = excerpt(&text, "Vilken sittplats?", max);
            assert!(part.chars().count() <= max, "{max}: {part}");
            if max >= 72 { assert!(part.contains("sittplatsen är 18B"), "{part}"); }
        }
        assert_eq!(excerpt("  Kort   rad.  ", "rad", 10), "Kort rad.");
    }

    #[test]
    fn splits_sentences_and_picks_the_relevant_part() {
        assert_eq!(sentences("Kör t.ex. 3.5 på K: nu. Sen klart!\nNy rad"), ["Kör t.ex. 3.5 på K: nu.", "Sen klart!", "Ny rad"]);
        assert_eq!(sentences("Läs rapport.pdf. Rör den inte"), ["Läs rapport.pdf.", "Rör den inte"]);
        assert_eq!(sentences("Allt (bl.a. stolar o.dyl. saker) ska bort"), ["Allt (bl.a. stolar o.dyl. saker) ska bort"]);
        let long = format!("{} Fakturan skickas på fredag. {}", "Inledning som inte hör hit. ".repeat(20), "Avslutning utan värde. ".repeat(20));
        let part = excerpt(&long, "när går fakturan?", 90);
        assert!(part.contains("Fakturan skickas på fredag"), "{part}");
        assert!(part.chars().count() <= 93);
    }
}
