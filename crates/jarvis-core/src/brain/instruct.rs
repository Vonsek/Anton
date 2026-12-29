//! Reads what the owner tells Anton to do. A missed instruction costs a repeated sentence, a wrong one keeps
//! steering the work, so only plain instructions count and everything uncertain is left alone.
//!
//! The owner's sentence is always kept whole. Nothing is rewritten and nothing is cut off.
use super::text;

pub(super) const MAX_CHARS: usize = 300;
/// A pasted document is not a correction, and may contain other people's instructions.
const MAX_MESSAGE: usize = 1_500;
const MAX_PER_MESSAGE: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Said {
    /// "Always ...", "never ...", "from now on ...".
    Standing,
    /// "No, do it like this".
    Correction,
}

/// Verbs that open an instruction, folded. A verb that is missing here only means that nothing is saved.
const VERBS: &str = "
anropa anvand avrunda avsluta bekrafta berakna beratta beskar bestall betala bifoga bygg byt citera dela dokumentera dolj dop ersatt exportera fakturera flytta
folj foresla forklara formatera fraga godkann granska gruppera hamta hoppa importera inkludera installera justera kolla kommentera kontrollera kopiera koppla kor ladda
lagg lamna las lat mala markera meddela mejla namnge oppna paminn placera prioritera publicera pusha radera rakna rapportera rensa ring rita ror sammanfatta satt sortera
skapa skicka skriv spara stang starta stada svara ta testa undvik uppdatera utelamna valj verifiera visa vanta
add adjust answer approve ask attach avoid begin build calculate call change check choose clean comment commit confirm copy count create delete deploy display document
download draw edit email explain export expose follow format group hide import include install invoice keep leave let link list log make mark merge modify move name notify
omit order overwrite pay pick prioritize print publish push put quote read remind remove rename replace reply report retry round run save send set share show skip sort start
stop store suggest summarize take tell test touch translate update upload use verify wait write";
/// The same word in the present tense, so "Kör alltid ..." can also be a description.
const ALSO_PRESENT: &[&str] = &["kor", "ror"];
/// What such a word says when nobody is asked to do it: "kör alltid slut på bläcket", "kör alltid fast".
const HAPPENS: &[&str] = &["slut", "fast", "fel", "vilse", "sonder", "over", "omkull"];
/// English verbs that are just as often a thing, as in "order numbers start at 1000". They need a word such as "the" after them.
const ALSO_THINGS: &[&str] = &["answer", "attach", "call", "change", "check", "comment", "copy", "count", "design", "display", "document", "download", "draw", "email", "export", "format", "group",
    "import", "invoice", "link", "list", "log", "mark", "move", "name", "order", "pick", "place", "print", "quote", "read", "report", "retry", "round", "run", "set", "share", "show", "sort", "start", "stop", "store", "test", "touch", "update", "upload"];
const BEFORE_THINGS: &[&str] = &["a", "an", "the", "my", "your", "our", "their", "its", "all", "every", "each", "any", "it", "them", "me", "us", "only", "in", "on", "to", "with", "at", "by", "for", "from", "as", "everything", "no", "both",
    "these", "those", "this", "that", "what", "how", "if", "when", "before", "after", "always", "never"];
/// Work that is done once. As the answer to a mistake it says what to do now, not how it should be.
const ONE_TIME: &[&str] = &["anropa", "avsluta", "begin", "bestall", "bygg", "build", "call", "check", "commit", "create", "delete", "deploy", "download", "email", "fraga", "ask", "hamta", "hoppa", "importera", "import", "installera", "install",
    "kolla", "kontrollera", "ladda", "lat", "mejla", "merge", "oppna", "open", "paminn", "publicera", "publish", "pusha", "push", "radera", "remind", "remove", "retry", "ring", "run", "send", "skapa", "skicka", "stang", "starta", "start", "stop",
    "test", "testa", "tell", "upload", "vanta", "wait", "verifiera", "verify"];
/// How something is right now. "The button should work" reports a fault.
const STATES: &[&str] = &["work", "exist", "appear", "disappear", "start", "open", "empty", "visible", "there", "possible", "closed", "available", "clickable", "gone", "fixed", "ready", "done", "working", "running",
    "fungera", "funka", "finnas", "synas", "ga", "oppnas", "starta", "forsvinna", "tom", "tomt", "tomma", "synlig", "synligt", "synliga", "klar", "klart", "klara", "borta", "kvar", "igang", "uppe", "tillganglig", "mojlig", "mojligt"];
/// Verbs that tell how things are. In lower case with their dots, because "har" is not "här".
const TELLS: &[&str] = &["är", "blir", "blev", "har", "hade", "går", "gick", "finns", "fanns", "står", "stod", "verkar", "verkade", "ser", "såg", "ligger", "sitter", "hette", "heter", "brukar", "brukade", "funkar", "funkade", "fungerar", "fungerade",
    "hjälper", "hjälpte", "kommer", "kom", "gäller", "gällde", "betyder", "betydde", "kostar", "krävs", "krävdes", "räcker", "saknas", "saknades", "syns", "syntes", "kraschar", "kraschade", "slutar", "slutade", "försvann", "försvinner", "hände", "händer",
    "gör", "gjorde", "fick", "får", "kan", "kunde", "vill", "ville", "ska", "skulle", "måste", "behöver", "låter", "känns", "kändes", "tar", "tog", "tror", "suger", "stämmer", "dyker", "dök", "ger", "gav", "sparar", "sparade", "ändras", "ändrades",
    "is", "are", "was", "were", "has", "had", "does", "did", "isn't", "aren't", "wasn't", "weren't", "doesn't", "didn't", "hasn't", "won't", "wouldn't", "can't", "couldn't", "goes", "went", "gets", "got", "gives", "gave", "keeps", "kept", "makes", "comes",
    "came", "takes", "took", "seems", "seemed", "looks", "looked", "says", "shows", "showed", "stays", "stayed", "becomes", "became", "remains", "means", "meant", "helps", "helped", "fails", "failed", "breaks", "broke", "crashes", "crashed", "stopped",
    "happens", "happened", "disappears", "disappeared", "vanished", "appears", "appeared", "resets", "will", "would", "sucks"];
/// A word after which a verb belongs to the instruction itself: "check that it is saved".
const OPENS: &[&str] = &["som", "att", "om", "när", "tills", "medan", "eftersom", "så", "vad", "vem", "vilka", "vilken", "vilket", "hur", "varför", "var", "där", "förrän", "ifall",
    "that", "which", "who", "what", "if", "when", "where", "because", "until", "unless", "while", "how", "whether", "why", "whose", "whatever", "so", "sure"];
/// These can also stand before a thing: "ask before download". Then nothing is opened.
const MAY_OPEN: &[&str] = &["innan", "efter", "utan", "för", "än", "before", "after", "as", "than", "since", "without", "for"];
const SOMEONE: &[&str] = &["jag", "du", "vi", "han", "hon", "de", "dom", "det", "den", "man", "ni", "någon", "alla", "i", "you", "we", "he", "she", "they", "it", "the", "a", "an", "my", "your", "our", "someone", "everyone", "min", "din", "vår", "mina", "dina", "våra"];
/// Words before "alltid" and "aldrig" that say who should do it. What follows is the instruction.
const WISHES: &[&str] = &["jag vill att du", "jag vill att ni", "jag skulle vilja att du", "se till att du", "se till att", "kom ihag att du", "kom ihag att", "glom inte bort att", "glom inte att", "tank pa att", "var noga med att",
    "i want you to", "i would like you to", "i'd like you to", "i need you to", "remember that you", "remember to", "make sure that you", "make sure you", "make sure to", "be sure to", "don't forget to", "dont forget to"];
const FILLERS: &[&str] = &["och", "and", "men", "but", "please", "snalla", "so", "du", "anton"];
const MODALS: &[&str] = &["ska", "skall", "maste", "far", "bor", "should", "must", "shall", "may"];
/// May stand between the verb and "alltid" or "aldrig".
const PARTICLES: &[&str] = &["mig", "oss", "det", "den", "dem", "in", "ut", "upp", "ner", "om", "bort", "till", "pa", "av", "med", "fram"];
/// "Han ska ...", "it should ...": about someone else, or about something that is not named.
const PRONOUNS: &[&str] = &["jag", "vi", "han", "hon", "de", "dom", "det", "den", "man", "ni", "detta", "i", "we", "he", "she", "they", "it", "this", "that", "there", "what", "vad", "vem", "who"];
const NO: &[&str] = &["nej", "no", "nope", "fel", "wrong", "inte sa", "not like that", "det ar fel", "det dar ar fel", "det var fel", "that's wrong", "that is wrong", "inte ratt", "that's not right"];
const LIKE_THIS: &[&str] = &["gor sa har", "gor det sa har", "do it like this", "do this", "like this", "sa har"];
const AS_I_SAID: &[&str] = &["jag sa ju att", "jag har ju sagt att", "jag har sagt att", "i told you that", "i already said that", "i told you to"];
/// Short words that may come before an instruction.
const POLITE: &[&str] = &["tack", "thanks", "thank you", "ok", "okej", "okay", "bra", "good", "great", "ja", "yes", "hej", "hi", "hello", "anton", "hej anton", "hi anton", "please", "snalla",
    "perfekt", "perfect", "super", "fint", "nice"];
const LABELS: &[&str] = &["viktigt", "regel", "ny regel", "obs", "important", "rule", "new rule", "note"];
const CONDITIONS: &[&str] = &["om", "nar", "innan", "efter", "vid", "for", "if", "when", "whenever", "before", "after"];
const FROM_NOW: &[&str] = &["fran och med nu", "i fortsattningen", "hadanefter", "framover", "from now on", "going forward"];
const NEVER_AGAIN: &[&str] = &["gor aldrig det igen", "gor aldrig sa igen", "gor inte sa igen", "never do that again", "don't do that again", "do not do that again"];
/// A correction about this one time does not say how it should be done.
const ONCE: &[&str] = &["igen", "again", "nu", "now", "idag", "today", "imorgon", "tomorrow", "vanta", "wait", "stopp", "stop"];

/// Folded for comparing. "Ändra" is kept apart from "andra", which means "other".
fn folded(text: &str) -> String {
    text::fold(&text.to_lowercase().replace("ändra", "justera"))
}

fn tokens(folded: &str) -> Vec<&str> {
    folded.split(|c: char| !c.is_alphanumeric() && c != '\'').filter(|w| !w.is_empty()).collect()
}

/// The words of a phrase, for comparing it as a whole.
fn plain(text: &str) -> String {
    tokens(&text::fold(text)).join(" ")
}

fn verb(word: &str) -> bool {
    let known = |w: &str| VERBS.split_whitespace().any(|v| v == w);
    // "Du ska skriva" has the infinitive.
    known(word) || word.len() > 3 && word.strip_suffix('a').is_some_and(known)
}

/// More that a request can open with. They are not in `VERBS`, because a rule seldom does.
const ORDERS: &[&str] = &["gor", "fixa", "kop", "kopa", "boka", "hjalp", "hjalpa", "leta", "sok", "soka", "hitta", "ordna", "planera", "klipp", "klippa", "fix", "buy", "book", "help", "find", "search", "plan", "arrange"];

/// A word for what to do, which says nothing of what it is done to.
pub(super) fn orders(word: &str) -> bool { verb(word) || ORDERS.contains(&word) }

/// Whether the request is about what a correction was about. A short correction such as "fakturor ska ha decimalkomma"
/// shares one word with a request for an invoice, and that is the word that matters.
pub(super) fn concerns(said: &str, request: &str) -> bool {
    // A long text mentions a little of everything.
    const SHORT: usize = 30;
    let subject: Vec<_> = text::words(core(said)).into_iter().filter(|w| !verb(&w.raw)).collect();
    let request = text::words(request);
    request.len() <= SHORT && text::share(&subject, &request) >= 1.0 / 3.0
}

/// Whether a message asks for something else than the one before it. A correction often names nothing, as in
/// "snickaren sa 195", so only a question or an order that shares no thing with what was said counts as new.
pub(super) fn new_subject(text: &str, before: &str) -> bool {
    changes_subject(text, before, false)
}

/// When the owner already got an answer, the next statement can start a separate
/// conversation. In an explicit search we still show the surrounding context.
pub(super) fn new_subject_after_answer(text: &str, before: &str) -> bool {
    changes_subject(text, before, true)
}

fn changes_subject(text: &str, before: &str, answered: bool) -> bool {
    const POLITE: &[&str] = &["ok", "okej", "tack", "ja", "japp", "jepp", "jo", "aa", "mm", "bra", "och", "o", "sa", "sen", "da", "du", "forresten", "yes", "yeah", "thanks", "and", "so", "then", "also"];
    const BACK: &[&str] = &["nej", "na", "naa", "nae", "nja", "men", "fast", "eller", "hellre", "fel", "no", "nope", "nah", "but", "or", "actually", "wrong"];
    const ASKS: &[&str] = &["hur", "vad", "va", "vilken", "vilket", "vilka", "nar", "vart", "vem", "varfor", "kan", "kunde", "finns", "behover", "ar",
        "how", "what", "which", "when", "where", "who", "why", "can", "could", "is", "are", "do", "does", "will"];
    // "Har du bokat" asks, but "har pratat med snickaren" tells.
    const TURNED: &[&str] = &["har", "ska", "blir", "var"];
    const AFTER: &[&str] = &["du", "vi", "ni", "jag", "man", "det", "den", "han", "hon", "dom", "de", "ar", "finns", "ligger", "star", "kan"];
    const REFERS: &[&str] = &["den", "det", "dom", "dem", "de", "it", "them", "that", "those"];
    let folded = folded(text);
    let words = tokens(&folded);
    let Some(at) = words.iter().position(|w| !POLITE.contains(w)) else { return false };
    let first = &words[at];
    if BACK.contains(first) || words.iter().any(|w| matches!(*w, "istallet" | "stallet" | "instead")) { return false; }
    let asks = text.contains('?') || ASKS.contains(first) || TURNED.contains(first) && words.get(at + 1).is_some_and(|next| AFTER.contains(next));
    // "Send it now" and "take 195" go on.
    let orders = orders(first) && !words.iter().any(|w| REFERS.contains(w) || w.bytes().all(|b| b.is_ascii_digit()));
    // "Send the invoice" names a thing, though "invoice" can also be an order.
    let thing = |word: &str| words.windows(2).any(|pair| pair[1] == word && matches!(pair[0], "the" | "a" | "an" | "my" | "our" | "your" | "his" | "her" | "their" | "this"));
    // "Hur då?" and "blir det 195 då?" name nothing, so they are about what was just said.
    let said: Vec<_> = text::words(text).into_iter().filter(|w| (!self::orders(&w.raw) || thing(&w.raw)) && !w.raw.chars().all(char::is_numeric)).collect();
    if said.is_empty() { return false; }
    if !answered { return (asks || orders) && text::share(&said, &text::words(before)) == 0.0; }

    // "Can I have them in blue?" refers back even though it names a new option.
    // A determiner ("den nya bilen") or a dummy subject ("is it raining?") need not.
    let object = words.windows(2).any(|p| {
        matches!(p[0], "den" | "dem" | "dom" | "them" | "those" | "it")
            && matches!(p[1], "med" | "i" | "utan" | "som" | "in" | "with" | "without" | "as")
    });
    if object || words.last().is_some_and(|w| REFERS.contains(w)) { return false; }
    let request = asks || self::orders(first);
    if !request {
        // A short answer and a detail introduced by "and" often name only what is new.
        if said.len() < 2 || words[..at].iter().any(|w| matches!(*w, "och" | "and")) { return false; }
    } else if !asks && !orders && said.len() == 1 {
        return false;
    }

    let earlier = text::words(before);
    let shared = |word: &text::Word| text::share(std::slice::from_ref(word), &earlier) > 0.0;
    let mut matched = said.iter().filter(|w| shared(w));
    let Some(only) = matched.next() else { return true };
    // "Can Anna collect the parcel?" and "Did Anna order the books?" have
    // only a name in common. A shared object still ties the questions together.
    request && said.len() >= 3 && text.split(|c: char| !c.is_alphanumeric()).skip(1)
        .any(|w| w.starts_with(char::is_uppercase) && self::folded(w) == only.raw)
        && matched.next().is_none()
}

/// Words that set a limit wherever they stand.
const LIMITS: &[&str] = &["aldrig", "never", "hogst", "maximalt", "max", "minst", "endast", "maste", "must", "forbjudet", "forbjuden", "skyddad", "skyddade", "skyddat", "sekretess", "hemlig", "hemligt", "allergi", "allergisk", "mustn't", "shouldn't",
    "confidential", "secret", "allergic", "forbidden"];
/// Together with "inte", "aldrig" or "bara" close by these say what may be done. "Kan inte" only tells what does not work.
const ALLOWS: &[&str] = &["far", "fick", "ska", "skall", "skulle", "bor", "vill", "tal", "may", "should", "shall", "want", "do", "not"];
const NARROWS: &[&str] = &["inte", "ej", "bara", "inga", "inget", "ingen", "not", "only", "no", "allowed"];

/// Whether the owner says what must not, may only or has to be done. It decides nothing. It only finds what somebody
/// who gets a brief may have to know.
pub(super) fn limits(text: &str) -> bool {
    text::sentences(text).into_iter().flat_map(pieces).any(limit)
}

/// The parts at ";" and at a "?" that has no space after it, though not inside a web address.
fn pieces(sentence: &str) -> Vec<&str> {
    let (mut out, mut from) = (Vec::new(), 0);
    for (at, _) in sentence.match_indices([';', '?']) {
        if sentence[..at].rsplit(char::is_whitespace).next().is_some_and(|word| word.contains("://")) { continue; }
        out.push(&sentence[from..=at]);
        from = at + 1;
    }
    out.push(&sentence[from..]);
    out
}

/// "Skicka inte mejlet" and the like are left out, because they are mostly about that one time.
fn limit(sentence: &str) -> bool {
    const WHICH: &[&str] = &["hur", "vad", "vilken", "vilket", "vilka", "vem", "varfor", "how", "what", "which", "who", "why"];
    // These also open a condition: "När du mejlar ska du aldrig ..."
    const WHEN: &[&str] = &["nar", "var", "vart", "when", "where"];
    const TURNED: &[&str] = &["ar", "var", "ska", "skulle", "har", "blir", "gar", "kommer", "borjar", "slutar", "oppnar", "stanger", "kan", "far", "maste",
        "is", "are", "was", "do", "does", "did", "will", "can", "should", "must"];
    const WHO: &[&str] = &["du", "vi", "ni", "jag", "man", "det", "den", "han", "hon", "dom", "de", "you", "we", "i", "they", "it", "he", "she"];
    let folded = folded(sentence);
    let words = tokens(&folded);
    let opening = words.iter().position(|w| !POLITE.contains(w)).unwrap_or_default();
    let (first, next) = (words.get(opening).copied().unwrap_or_default(), words.get(opening + 1).copied().unwrap_or_default());
    let asks = sentence.trim_end().ends_with('?');
    let last = sentence.rsplit_once(',');
    // "Max 500 kr, kan du fixa det?" says something before it asks.
    let wonders = words.iter().any(|w| matches!(*w, "undrar" | "fragar" | "wonder" | "asks"));
    if let Some((before, question)) = last.filter(|_| asks && !wonders && (!TURNED.contains(&first) || NARROWS.contains(&next))) {
        let question = self::folded(question);
        let question = tokens(&question);
        let asked = question.first().is_some_and(|w| WHICH.contains(w) || WHEN.contains(w) || TURNED.contains(w) || matches!(*w, "vill" | "kunde" | "would" | "could"))
            || matches!(question[..], [_, "du" | "ni" | "you", ..]);
        // "Om max är 500, vad kostar två?" supposes a limit. "Om du hittar en, max 500 kr, kan du köpa den?" sets one.
        let before = if matches!(first, "om" | "if") { before.split_once(',').map_or("", |(_, rest)| rest) } else { before };
        if asked && limit(before.trim_end_matches(|c: char| c == '?' || c.is_whitespace())) { return true; }
    }
    // "Max 500 kr, ok?" only wants a yes. "Är max 500 ok?" wants to know.
    let agreed = matches!(words[..], [.., "ok" | "okej" | "okay" | "va" | "visst" | "right"] | [.., "eller", "hur"]) && words.len() > 2
        && (!TURNED.contains(&first) || last.is_some_and(|(_, end)| tokens(&self::folded(end)).len() <= 2));
    let third = words.get(opening + 2).copied().unwrap_or_default();
    // "Vill du att jag ska skicka bara den?" and "will you do it or not?" only ask.
    let requested = matches!(first, "kan" | "kunde" | "can" | "could" | "skulle" | "vill" | "would" | "will") && third != "att" && !matches!(words[..], [.., "or", "not"] | [.., "eller", "inte" | "ej"])
        && (matches!(next, "du" | "ni" | "vi" | "you" | "we") || !matches!(next, "jag" | "man" | "i") && (folded.contains("se till att") || folded.contains("make sure")));
    // "Hur som helst", "vad gäller priset: ...", "vilket betyder att", "vad han än säger": not a question.
    let told = match next {
        "som" | "matters" => true,
        "galler" => sentence.contains(':') || sentence.contains(',') && !matches!(third, "om" | "for" | "nar"),
        "betyder" | "innebar" | "means" => matches!(first, "vilket" | "which"),
        // "Dyrare än" compares.
        _ => sentence.to_lowercase().contains(" än ") && words.iter().skip(opening + 1).take(4).zip(words.iter().skip(opening + 2)).any(|(w, an)| *an == "an" && !w.ends_with("re") && !matches!(*w, "mer" | "fler" | "annat" | "annan")),
    };
    // A question asks for a limit and sets none: "vad var max för Svantes sida". "Kan du se till att ..." does set one.
    if sentence.trim_end().ends_with('?') && !requested && !agreed
        || (WHICH.contains(&first) || first == "va") && !WHO.contains(&next) && !told || WHEN.contains(&first) && TURNED.contains(&next) { return false; }
    // "Räkna om vad lådorna måste kosta" wants to know something. "Jag vet inte hur, men det måste gå" does not.
    folded.split(',').flat_map(|part| part.split(" men ")).flat_map(|part| part.split(" but ")).any(|part| {
        let words = tokens(part);
        // So does "kan du kolla vad max är för bagaget", but not "kan du köpa vilken som helst för max 500".
        let asks_for = |at: usize| requested && words.get(at + 1).is_some_and(|w| matches!(*w, "ar" | "var" | "is" | "was"));
        let wondered = |at: usize| (asks_for(at) || matches!(words[at], "maste" | "must")) && words[at.saturating_sub(4)..at].iter().any(|w| WHICH.contains(w));
        words.iter().enumerate().any(|(at, w)| (LIMITS.contains(w) || *w == "don't") && !wondered(at))
    })
        // "Vill du inte ha en paus?" forbids nothing.
        || words.iter().enumerate().any(|(at, w)| ALLOWS.contains(w) && !(requested && at == opening)
            && words[at.saturating_sub(1)..words.len().min(at + 4)].iter().any(|near| near != w && NARROWS.contains(near)))
}

fn always(word: &str) -> bool {
    matches!(word, "alltid" | "aldrig" | "always" | "never")
}

fn skip_fillers<'a, 'b>(mut words: &'b [&'a str]) -> &'b [&'a str] {
    while let [first, rest @ ..] = words {
        // "Du" opens "du ska".
        if !FILLERS.contains(first) || *first == "du" && rest.first().is_some_and(|w| MODALS.contains(w)) { break; }
        words = rest;
    }
    words
}

/// "Svarar" and "skriver", as in "jag vill att du alltid svarar".
fn present(word: &str) -> bool {
    const OTHERS: &[&str] = &["bygger", "byter", "doljer", "ersatter", "foljer", "foreslar", "lagger", "later", "ringer", "satter", "skriver", "stanger", "tar", "valjer"];
    word.strip_suffix('r').is_some_and(|w| verb(w) && w.ends_with('a')) || OTHERS.contains(&word) || ALSO_PRESENT.contains(&word)
}

fn someone(word: &str) -> bool {
    // "Kunden", "huset". A name or a loose thing is not enough.
    SOMEONE.contains(&word) || word.len() > 4 && ["en", "et", "na"].iter().any(|end| word.ends_with(end))
}

/// A verb that belongs to the words around it, and not to a sentence that only mentions the instruction.
fn opens(word: &str, next: Option<&&str>) -> bool {
    OPENS.contains(&word) || MAY_OPEN.contains(&word) && next.is_some_and(|w| someone(w))
}

/// "Använd alltid funkar inte som inställning" talks about an instruction. `words` is what follows it, not folded.
fn tells(words: &[&str]) -> bool {
    for (i, word) in words.iter().enumerate() {
        if opens(word, words.get(i + 1)) { return false; }
        let plain = text::fold(word);
        if TELLS.contains(word) || i > 0 && plain.len() > 4 && plain.ends_with('r') && present(&plain) { return true; }
        // "Sparade" before a thing only describes it.
        if word.ends_with("ade") && words.get(i + 1).is_none_or(|w| matches!(*w, "inte" | "när" | "för" | "i" | "på" | "efter" | "idag" | "igår" | "igen" | "aldrig" | "alltid")) { return true; }
    }
    false
}

/// The words after "always ..." when the clause is such an instruction. "Det fungerar aldrig" and "you always forget" are not.
fn always_part(words: &[&str]) -> Option<usize> {
    let all = words.len();
    let words = skip_fillers(words);
    let skipped = all - words.len();
    let end = match words {
        [adverb, next, _, ..] if always(adverb) => (verb(next) && !(matches!(*adverb, "always" | "never") && words.contains(&"i") && !words.contains(&"that"))).then_some(2),
        ["du" | "you", modal, adverb, next, _, ..] if MODALS.contains(modal) && always(adverb) => verb(next).then_some(4),
        // Only in Swedish. "Mark always forgets" starts with a name.
        [first, ..] if verb(first) => words.iter().skip(1).position(|w| matches!(*w, "alltid" | "aldrig")).filter(|at| {
            *at < 4 && words[1..=*at].iter().all(|w| PARTICLES.contains(w)) && at + 2 < words.len()
                && !(ALSO_PRESENT.contains(first) && (words.contains(&"jag") || HAPPENS.contains(&words[at + 2])))
        }).map(|at| at + 2),
        _ => None,
    };
    end.map(|end| skipped + end)
}

/// "Jag vill att du alltid ...", "remember to always ...".
fn wish_part(words: &[&str]) -> Option<usize> {
    let all = words.len();
    let words = skip_fillers(words);
    let skipped = all - words.len();
    let at = WISHES.iter().map(|w| tokens(w)).filter(|w| words.starts_with(w)).map(|w| w.len()).max()?;
    let modal = |w: Option<&&str>| usize::from(w.is_some_and(|w| MODALS.contains(w)));
    let mut next = at + modal(words.get(at));
    if !always(words.get(next)?) { return None; }
    next += 1;
    next += modal(words.get(next));
    let word = words.get(next)?;
    ((verb(word) || present(word)) && next + 1 < words.len()).then_some(skipped + next + 1)
}

/// Pairs the folded words with the words as they were written. None when they cannot be paired.
fn paired<'a>(clause: &str, folded: &'a mut String) -> Option<(Vec<String>, Vec<&'a str>)> {
    let lower = clause.to_lowercase();
    *folded = self::folded(clause);
    let raw: Vec<String> = tokens(&lower).into_iter().map(str::to_owned).collect();
    let words = tokens(&*folded);
    (raw.len() == words.len()).then_some((raw, words))
}

/// "Skicka aldrig ...", "never delete ...", "du ska alltid ...", "jag vill att du alltid ...".
fn always_clause(clause: &str) -> bool {
    let mut folded = String::new();
    let Some((raw, words)) = paired(clause, &mut folded) else { return false };
    let raw: Vec<&str> = raw.iter().map(String::as_str).collect();
    let twice = ["never", "aldrig"].iter().any(|w| words.iter().filter(|x| **x == *w).count() > 1);
    !twice && always_part(&words).or_else(|| wish_part(&words)).is_some_and(|at| !tells(&raw[at..]))
}

fn ordered(words: &[&str]) -> bool {
    let after = |rest: &[&str]| rest.iter().find(|w| !matches!(**w, "inte" | "not" | "ocksa" | "also") && !always(w)).is_some_and(|w| verb(w));
    match skip_fillers(words) {
        ["du" | "you", modal, rest @ ..] | [modal, "du" | "you", rest @ ..] if MODALS.contains(modal) => after(rest),
        ["don't" | "dont", next, ..] | ["do", "not", next, ..] => verb(next),
        // "Kör jag", "kör vi": someone does it, nobody is asked to. "Order numbers" is a thing.
        [first, next, ..] => verb(first) && !matches!(*next, "jag" | "vi" | "han" | "hon" | "de" | "man" | "ni" | "i" | "we" | "he" | "she" | "they")
            && (!ALSO_THINGS.contains(first) || BEFORE_THINGS.contains(next)),
        _ => false,
    }
}

/// "Skriv datumet först", "you should use tabs", "ska du svara kort".
fn order_clause(clause: &str) -> bool {
    let mut folded = String::new();
    let Some((raw, words)) = paired(clause, &mut folded) else { return false };
    // The verb "ska" in "du ska svara" is part of the order.
    let from = words.iter().position(|w| verb(w)).map_or(words.len(), |at| at + 1);
    ordered(&words) && !tells(&raw[from..].iter().map(String::as_str).collect::<Vec<_>>())
}

/// "Ska alla datum skrivas med streck", "all prices should be shown in euro": a rule for everything of a kind.
fn everything(clause: &str) -> bool {
    let folded = folded(clause);
    let words = tokens(&folded);
    let all = |w: &str| matches!(w, "alla" | "allt" | "varje" | "samtliga" | "all" | "every" | "each");
    match &words[..] {
        ["ska" | "skall" | "maste", first, _, rest @ ..] if all(first) => rest.iter().any(|w| w.strip_suffix('s').is_some_and(|w| w.ends_with('a') && verb(w))),
        [first, _, rest @ ..] if all(first) => rest.windows(3).any(|w| matches!(w[0], "should" | "must" | "shall") && w[1] == "be"
            && (matches!(w[2], "written" | "shown" | "put" | "kept" | "sent" | "made" | "drawn") || w[2].strip_suffix("ed").is_some_and(verb) || w[2].strip_suffix('d').is_some_and(verb))),
        _ => false,
    }
}

/// "Fakturor ska ha decimalkomma": how something should be. Only read after the owner has said that it was wrong.
fn requirement(clause: &str) -> bool {
    let mut folded = String::new();
    let Some((raw, all)) = paired(clause, &mut folded) else { return false };
    let words = skip_fillers(&all);
    let raw: Vec<&str> = raw[all.len() - words.len()..].iter().map(String::as_str).collect();
    let Some(at) = words.iter().position(|w| matches!(*w, "ska" | "skall" | "maste" | "should" | "must" | "shall")) else { return false };
    let rest = &words[at + 1..];
    let what = rest.iter().find(|w| !matches!(**w, "be" | "vara" | "bli" | "alltid" | "always" | "ocksa" | "also"));
    at > 0 && !PRONOUNS.contains(&words[0]) && !PRONOUNS.contains(&words[at - 1]) && !rest.first().is_none_or(|w| PRONOUNS.contains(w))
        && !what.is_none_or(|w| STATES.contains(w)) && !tells(&raw[at + 1..])
}

/// "... but it shows ten rows", "men nu måste du nog": what follows takes the instruction back or reports a fault.
fn takes_back(sentence: &str) -> bool {
    let lower = sentence.to_lowercase();
    let words = tokens(&lower);
    words.windows(2).any(|w| matches!(w[0], "men" | "but" | "fast" | "though") && (matches!(w[1], "nu" | "now" | "ändå" | "still") || TELLS.contains(&w[1]) || PRONOUNS.contains(&w[1])))
}

/// The name of a film or a button: "Never Let Me Go".
fn title(sentence: &str) -> bool {
    let words: Vec<&str> = sentence.split_whitespace().filter(|w| w.chars().any(char::is_alphabetic)).collect();
    words.len() >= 3 && sentence.chars().any(char::is_lowercase) && words.iter().all(|w| w.chars().find(|c| c.is_alphabetic()).is_some_and(char::is_uppercase))
}

/// The sentence tells what someone else said or wrote. "Utan att jag sagt ok" and "what the customer wrote" do not.
fn reported(sentence: &str) -> bool {
    // Not folded, because "så" would become "sa".
    let lower = sentence.to_lowercase();
    let words = tokens(&lower);
    words.iter().enumerate().any(|(at, w)| matches!(*w, "säger" | "sa" | "sade" | "sagt" | "skrev" | "skriver" | "berättade" | "tycker" | "påstår" | "heter" | "står" | "lyder"
        | "says" | "said" | "told" | "wrote" | "writes" | "thinks" | "claims" | "called" | "reads" | "titled")
        // The clause it stands in has its own beginning and its own person, and comes after the instruction.
        && !(at.saturating_sub(4)..at.saturating_sub(1)).any(|from| words[..from].iter().any(|w| always(w)) && (OPENS.contains(&words[from]) || MAY_OPEN.contains(&words[from])) && someone(words[from + 1])))
}

fn clauses(sentence: &str) -> Vec<&str> {
    sentence.split([',', ';', ':', '!', '.']).map(str::trim).filter(|c| !c.is_empty()).collect()
}

/// Words that may stand before an instruction without changing whose it is.
fn leads_in(clause: &str) -> bool {
    let said = plain(clause);
    [POLITE, LABELS, NO, LIKE_THIS, FROM_NOW].iter().any(|list| list.contains(&said.as_str()))
        || tokens(&said).first().is_some_and(|w| CONDITIONS.contains(w))
}

/// Applies from now on, in the owner's own words to Anton.
pub(super) fn standing(sentence: &str) -> bool {
    if reported(sentence) || takes_back(sentence) || title(sentence) { return false; }
    let lower = sentence.to_lowercase();
    let parts = clauses(&lower);
    for (i, clause) in parts.iter().enumerate() {
        if always_clause(clause) { return true; }
        // "Från och med nu, svara på engelska" and "Från och med nu ska du svara på engelska"
        let written = |cue: &str| match cue { "fran och med nu" => "från och med nu".to_owned(), "hadanefter" => "hädanefter".into(), "i fortsattningen" => "i fortsättningen".into(), "framover" => "framöver".into(), cue => cue.to_owned() };
        let cut = |by: &dyn Fn(&str) -> Option<String>| FROM_NOW.iter().find_map(|cue| by(cue).or_else(|| by(&written(cue))));
        let rest = match cut(&|cue: &str| clause.strip_prefix(cue).map(|rest| rest.trim().to_owned())) {
            Some(rest) if rest.is_empty() => parts.get(i + 1).map(|next| (*next).to_owned()),
            // "Från och med nu kör Lisa barnen": without a comma this verb can be about anyone.
            Some(rest) => (!tokens(&text::fold(&rest)).first().is_some_and(|w| ALSO_PRESENT.contains(w))).then_some(rest),
            None => cut(&|cue: &str| clause.strip_suffix(cue).map(|rest| rest.trim().to_owned())),
        };
        if rest.is_some_and(|rest| order_clause(&rest) || everything(&rest)) { return true; }
        if !leads_in(clause) { return false; }
    }
    false
}

/// Says it straight out, without conditions or a sentence before it.
pub(super) fn plainly(said: &str) -> bool {
    const SHORT: usize = 120;
    let lower = said.to_lowercase();
    said.chars().count() <= SHORT && standing(said) && clauses(&lower).iter().find(|c| !POLITE.contains(&plain(c).as_str()) && !LABELS.contains(&plain(c).as_str())).is_some_and(|c| always_clause(c))
}

/// The part after "Nej," or "No, do it like this:". None when the sentence does not open like that.
/// "No emojis please" and "Fel 500" have no comma, and are not an answer to anything.
fn after_no(sentence: &str) -> Option<&str> {
    let end = sentence.find([',', '.', ':', ';', '!']).unwrap_or(sentence.len());
    if !NO.contains(&plain(&sentence[..end]).as_str()) { return None; }
    let rest = sentence.get(end + 1..).unwrap_or_default().trim();
    let end = rest.find([',', ':']).unwrap_or(rest.len());
    if LIKE_THIS.contains(&plain(&rest[..end]).as_str()) { return Some(rest.get(end + 1..).unwrap_or_default().trim()); }
    Some(rest)
}

fn after_as_i_said(sentence: &str) -> Option<&str> {
    let words = plain(sentence);
    let cue = AS_I_SAID.iter().find(|cue| words.starts_with(&format!("{cue} ")))?;
    let count = tokens(cue).len();
    let mut seen = 0;
    let mut inside = false;
    sentence.char_indices().find_map(|(at, c)| {
        let word = c.is_alphanumeric() || c == '\'';
        if !word && inside { seen += 1; }
        inside = word;
        (seen == count && word).then(|| &sentence[at..])
    })
}

/// The point itself without the opening. Only for comparing two statements, never saved or shown.
pub(super) fn core(said: &str) -> &str {
    after_no(said).or_else(|| after_as_i_said(said)).filter(|rest| !rest.is_empty()).unwrap_or(said)
}

fn corrects(rest: &str) -> bool {
    let lower = rest.to_lowercase();
    let parts = clauses(&lower);
    let folded = folded(rest);
    let words = tokens(&folded);
    let once = words.iter().any(|w| ONCE.contains(w))
        || skip_fillers(&words).first().is_some_and(|w| ONE_TIME.contains(w)) || words.windows(2).any(|w| w == ["ta", "bort"]);
    // "The total should be 500, it says 300" reports what is there.
    let fault = parts.iter().skip(1).any(|c| { let words = tokens(c); words.first().is_some_and(|w| PRONOUNS.contains(w)) && words.iter().skip(1).any(|w| TELLS.contains(w)) });
    !once && !fault && !takes_back(rest) && parts.first().is_some_and(|c| order_clause(c) || requirement(c))
}

fn substance(sentence: &str) -> bool {
    text::words(sentence).len() >= 2
}

/// Sentences in the owner's own words. Quotes, code, attachments and pasted text are left out, and so is every
/// sentence that is partly a quote.
pub(super) fn own_sentences(message: &str) -> Vec<&str> {
    let line_starts = |cues: &[&str]| message.lines().any(|l| { let l = text::fold(l.trim_start()); cues.iter().any(|c| l.starts_with(c)) });
    // A signature or a mail header: someone else's letter, or one that the owner wants sent.
    if line_starts(&["mvh", "med vanlig", "vanliga halsningar", "halsningar", "best regards", "kind regards", "regards", "sincerely", "from:", "fran:", "subject:", "amne:", "sent:", "skickat:"]) {
        return Vec::new();
    }
    let mut out = Vec::new();
    let (mut code, mut quoted, mut single) = (false, false, false);
    let mut lines = message.lines().filter(|l| !l.trim().is_empty()).peekable();
    while let Some(line) = lines.next() {
        let start = line.trim_start();
        if start.starts_with("```") { code = !code; continue; }
        if code || start.starts_with('>') || start.starts_with("Bifogad fil:") { continue; }
        for sentence in text::sentences(line) {
            let mut touched = quoted || single;
            let mut before = ' ';
            let mut chars = sentence.chars().peekable();
            while let Some(c) = chars.next() {
                let next = chars.peek().copied().unwrap_or(' ');
                match c {
                    '"' | '\u{201d}' => quoted = !quoted,
                    '\u{201c}' | '\u{201e}' | '\u{ab}' => quoted = true,
                    '\u{bb}' => quoted = false,
                    // Not the apostrophe in "don't".
                    '\'' | '\u{2019}' | '\u{2018}' if !before.is_alphanumeric() && next.is_alphanumeric() => single = true,
                    '\'' | '\u{2019}' if single && !next.is_alphanumeric() => single = false,
                    _ => { before = c; continue; }
                }
                touched = true;
                before = c;
            }
            if touched { continue; }
            out.push(sentence);
            if introduces(sentence) { return out; }
        }
        // A line without an end that is not an instruction itself is a heading, or says where the next lines come from.
        let open = !line.trim_end().ends_with(['.', '!', '?', ':', ';', ',']);
        if open && !quoted && !single && lines.peek().is_some() && !(standing(line) || leads_in(line) || after_no(line).is_some() || after_as_i_said(line).is_some()) { return out; }
    }
    out
}

/// What follows was written by someone else, or is material to work with.
fn introduces(sentence: &str) -> bool {
    let folded = text::fold(sentence);
    let words = tokens(&folded);
    if folded.ends_with(':') {
        let last = clauses(&folded).last().map(|c| plain(c)).unwrap_or_default();
        return !LIKE_THIS.contains(&last.as_str()) && !LABELS.contains(&last.as_str());
    }
    // "Vad tycker du om detta?"
    if words.last().is_some_and(|w| matches!(*w, "detta" | "dessa" | "this" | "these")) || words.ends_with(&["det", "har"]) || words.ends_with(&["de", "har"]) { return true; }
    if words.iter().any(|w| ["handbok", "policy", "avtalet", "manual", "dokumentet", "artikel", "lapp", "handbook", "contract", "article", "kontraktet", "guiden", "villkor"].iter().any(|d| w.starts_with(d))) { return true; }
    // "Lina på banken svarade." The server that did not answer is something else.
    if words.last().is_some_and(|w| matches!(*w, "svarade" | "ringde" | "sa" | "sade" | "meddelade" | "horde" | "replied" | "answered" | "responded" | "said")) { return true; }
    let joined = words.join(" ");
    words.iter().any(|w| matches!(*w, "oversatt" | "oversatta" | "sammanfatta" | "korrekturlas" | "ratta" | "translate" | "summarize" | "summarise" | "proofread" | "paraphrase" | "rewrite" | "rephrase"
        | "nedan" | "nedanstaende" | "foljande" | "below" | "following" | "klistrar" | "pasted" | "texten" | "mejlet" | "mailet" | "brevet" | "citatet" | "skylten" | "email" | "skrev" | "skickade" | "wrote" | "received"))
        || ["har ar", "har kommer", "here is", "here's", "here are", "this is the", "the text", "the message", "jag fick", "i got this", "sent me", "star det", "hittade", "found", "copied", "kopierade"].iter().any(|cue| format!(" {joined} ").contains(&format!(" {cue} ")))
}

/// Statements in the owner's message that are worth keeping, each with his whole sentence.
pub(super) fn extract(message: &str) -> Vec<(Said, String)> {
    if message.chars().count() > MAX_MESSAGE { return Vec::new(); }
    let parts = own_sentences(message);
    let mut out: Vec<(Said, String)> = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        if part.ends_with('?') || part.contains("://") { continue; }
        let never_again = NEVER_AGAIN.contains(&plain(part).as_str());
        let found = if never_again {
            // Needs the sentence before it, about what Anton did.
            i.checked_sub(1).map(|b| parts[b]).filter(|b| substance(b) && !b.ends_with('?') && !reported(b) && tokens(&text::fold(b)).iter().take(3).any(|w| matches!(*w, "du" | "you")))
                .map(|before| (Said::Standing, format!("{before} {part}")))
        } else if standing(part) {
            substance(part).then(|| (Said::Standing, (*part).to_string()))
        } else if let Some(rest) = after_no(part) {
            // "No, do it like this:" explains itself in the next line.
            // "Nej." only answers a question, and what follows is something new.
            let answer = rest.is_empty() && matches!(plain(part).as_str(), "nej" | "no" | "nope");
            if answer { None } else if rest.is_empty() { parts.get(i + 1).filter(|n| !n.ends_with('?') && !standing(n) && !reported(n) && corrects(n) && substance(n)).map(|next| (Said::Correction, format!("{part} {next}"))) }
            else { (!reported(rest) && corrects(rest) && substance(rest)).then(|| (Said::Correction, (*part).to_string())) }
        } else {
            after_as_i_said(part).filter(|rest| !reported(rest) && corrects(rest) && substance(rest)).map(|_| (Said::Correction, (*part).to_string()))
        };
        let Some((kind, said)) = found else { continue };
        let said = crate::supervisor::one_line(&said, usize::MAX);
        if said.chars().count() > MAX_CHARS || text::secret(&said) || out.iter().any(|(_, t)| *t == said) { continue; }
        out.push((kind, said));
        if out.len() == MAX_PER_MESSAGE { break; }
    }
    out
}

/// A message that is only a reaction to the previous answer: true when it worked, false when it did not.
/// "Skrivaren funkar inte" is a new problem and not a verdict.
pub(super) fn reaction(message: &str) -> Option<bool> {
    const FILL: &[&str] = &["nej", "no", "tack", "thanks", "hmm", "anton", "tyvarr", "sorry", "men", "but", "fortfarande", "still", "nu", "now", "ja", "yes", "ok", "okej", "super", "och", "and"];
    const FAILED: &[&str] = &["det funkar inte", "det fungerar inte", "funkar inte", "fungerar inte", "det funkade inte", "it doesn't work", "it does not work", "doesn't work", "does not work", "didn't work", "that didn't work",
        "it is broken", "it's broken", "broken", "samma fel", "same error", "det blev fel", "blev fel", "det var inte det jag bad om", "inte det jag bad om", "not what i asked for", "that's not what i asked for",
        "det ar fel", "that's wrong", "that is wrong", "helt fel", "det ar helt fel", "fel", "wrong"];
    const WORKED: &[&str] = &["perfekt", "perfect", "precis sa", "exakt sa", "det funkar", "det fungerar", "funkar det", "fungerar det", "funkar", "fungerar", "det funkade", "det fungerade", "it works", "that works", "works", "that worked", "it worked",
        "exactly like that", "bra jobbat", "snyggt jobbat", "well done", "great job"];
    if message.contains('?') { return None; }
    let own = own_sentences(message).join(" ");
    let folded = text::fold(&own);
    let all = tokens(&folded);
    let words: Vec<&str> = all.iter().copied().filter(|w| !FILL.contains(w)).collect();
    let made_of = |phrases: &[&str]| {
        let mut rest = &words[..];
        while !rest.is_empty() {
            let Some(count) = phrases.iter().map(|p| tokens(p)).filter(|p| rest.starts_with(p)).map(|p| p.len()).max() else { return false };
            rest = &rest[count..];
        }
        !words.is_empty()
    };
    if made_of(FAILED) { return Some(false); }
    (made_of(WORKED) && !all.iter().any(|w| matches!(*w, "nej" | "no" | "men" | "but"))).then_some(true)
}

/// "You no longer have to ..." takes a rule back.
pub(super) fn withdraws(sentence: &str) -> bool {
    let said = plain(sentence);
    !sentence.ends_with('?') && !reported(sentence)
        && ["du behover inte langre", "glom regeln", "strunta i regeln", "you no longer need", "you don't have to", "you do not have to", "forget the rule", "ignore the rule"].iter().any(|cue| said.starts_with(cue))
}

/// A choice the owner states as made. Guesses, wishes, regrets and plans for today are only talk.
pub(super) fn decides(sentence: &str) -> bool {
    if sentence.ends_with('?') || reported(sentence) || text::words(sentence).len() < 2 { return false; }
    if standing(sentence) { return true; }
    let folded = text::fold(sentence);
    let words = tokens(&folded);
    if words.iter().any(|w| ONCE.contains(w) || matches!(*w, "kanske" | "maybe" | "perhaps" | "might" | "tror" | "think" | "funderar" | "wonder" | "undrar" | "om" | "if" | "eller" | "or" | "kunde" | "could" | "skulle" | "would" | "borde"
        | "men" | "but" | "tyvarr" | "unfortunately" | "nothing" | "inget" | "ingenting" | "wrong" | "fel" | "bad" | "badly" | "daligt" | "dalig" | "daliga" | "poor" | "mistake" | "misstag" | "late" | "igar" | "yesterday" | "yet")) {
        return false;
    }
    clauses(&folded).iter().find(|c| !leads_in(c)).is_some_and(|c| ["vi kor pa ", "vi kor med ", "vi valjer ", "jag valjer ", "vi bestammer ", "vi har bestamt ", "jag har bestamt ",
        "we'll use ", "we will use ", "we'll go with ", "let's go with ", "go with ", "we decided ", "i decided ", "we have decided ", "we chose ", "i choose "].iter().any(|cue| c.starts_with(cue)))
}
