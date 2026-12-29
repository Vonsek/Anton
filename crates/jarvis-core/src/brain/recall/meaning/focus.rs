//! A veto for explicit question forms. It never makes a match on its own.
//! Unclear or missing details cannot be used as evidence against a match.
use super::text;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Focus {
    Place, Time, Person, Frequency, Quantity, Count, Dimension, Duration, Reason, Colour, Method,
    Property, Choice,
}

impl Focus {
    pub(super) fn of(question: &str) -> Option<Self> {
        use Focus::*;
        if question.matches('?').count() != 1 { return None; }
        // Folding accents conflates Swedish "är" (is) with "år" (year).
        let lower = question.to_lowercase();
        let mut words = lower.split(|c: char| !c.is_alphabetic()).filter(|w| !w.is_empty());
        let first = words.next()?;
        let next = words.next()?;
        if matches!(next, "och" | "eller" | "and" | "or") { return None; }
        Some(match (first, next) {
            ("var", "det" | "den" | "de" | "du" | "ni" | "vi" | "jag") => return None,
            ("var" | "vart" | "varifrån" | "where", _) => Place,
            ("vem" | "who" | "whom" | "whose", _) => Person,
            ("när" | "when", _) | ("hur", "dags") => Time,
            ("varför" | "why", _) => Reason,
            ("hur", "ofta") | ("how", "often" | "frequently") => Frequency,
            ("hur", "länge") | ("how", "long") => Duration,
            ("hur", "lång") if words.next() == Some("tid") => Duration,
            ("hur", "många") | ("how", "many") => Count,
            ("hur", "stor" | "stort" | "hög" | "högt" | "bred" | "brett" | "lång" | "långt") |
            ("how", "large" | "big" | "high" | "wide" | "far") => Dimension,
            ("hur", "mycket") | ("how", "much") | ("vad", "kostar" | "kostade") => Quantity,
            ("hur", "gör" | "kan" | "ska" | "skall") | ("how", "do" | "does" | "can" | "should") => Method,
            ("vilken" | "vilket" | "vilka" | "what" | "which", word) => match word {
                "tid" | "datum" | "dag" | "år" | "månad" | "time" | "date" | "day" | "year" | "month" => Time,
                "färg" | "colour" | "color" => Colour,
                "plats" | "adress" | "ort" | "stad" | "land" | "place" | "address" | "location" | "city" | "country" => Place,
                "person" | "personer" | "people" | "namn" | "name" => Person,
                "summa" | "belopp" | "pris" | "price" | "amount" => Quantity,
                "antal" | "count" => Count,
                "storlek" | "mått" | "bredd" | "höjd" | "längd" | "size" | "width" | "height" | "length" => Dimension,
                "material" | "modell" | "upplaga" | "sort" | "typ" | "version" | "form" | "yta" |
                "model" | "edition" | "kind" | "type" | "shape" | "finish" => Property,
                "är" | "var" | "av" | "ska" | "skulle" | "har" | "hade" | "kan" | "vill" |
                "s" | "is" | "are" | "was" | "were" | "will" | "would" | "can" | "could" |
                "should" | "do" | "does" | "did" | "have" | "has" | "had" | "if" | "the" |
                "of" | "else" | "about" | "happened" => return None,
                _ => Choice,
            },
            _ => return None,
        })
    }

    pub(super) fn conflicts(self, other: &str) -> bool {
        // "Which ...?" can be asking who, where or when. An unspecified
        // choice alone only disambiguates choosing a thing from counting it.
        use Focus::*;
        match (self, Self::of(other)) {
            (_, None) => false,
            (Choice, Some(Count)) | (Count, Some(Choice)) => true,
            (Choice, _) | (_, Some(Choice)) => false,
            (a, Some(b)) => a != b,
        }
    }
}

/// Compare explicit details independently of the similarity score. Only a
/// single value on each side is unambiguous. Ranges and lists are left alone.
pub(super) struct Details {
    focus: Option<Focus>,
    code: Option<String>,
    day: Option<text::Word>,
}

impl Details {
    pub(super) fn of(question: &str) -> Self {
        fn single<T>(mut values: impl Iterator<Item = T>) -> Option<T> {
            let first = values.next()?;
            values.next().is_none().then_some(first)
        }
        let numbers = question.split(|c: char| !c.is_alphanumeric())
            .filter(|s| s.bytes().any(|b| b.is_ascii_digit()));
        let days = text::words(question).into_iter().filter_map(|word| {
            // Stemming stops after two steps. Remove plural endings first
            // so that "Saturdays" and "Saturday" reach the same stem.
            let base = if word.raw.ends_with("days") { word.raw.strip_suffix('s') }
                else if word.raw.ends_with("dagar") { word.raw.strip_suffix("ar") }
                else { None };
            let day = match base { Some(raw) => text::words(raw).pop()?, None => word };
            (text::value_class(&day.stem) == Some("#day")).then_some(day)
        });
        Self { focus: Focus::of(question), code: single(numbers).map(str::to_lowercase), day: single(days) }
    }

    pub(super) fn conflicts(&self, other: &str) -> bool {
        if self.focus.is_some_and(|f| f.conflicts(other)) { return true; }
        if self.code.is_none() && self.day.is_none() { return false; }
        let prior = Self::of(other);
        self.code.as_ref().zip(prior.code.as_ref()).is_some_and(|(a, b)| a != b)
            || self.day.as_ref().zip(prior.day.as_ref()).is_some_and(|(a, b)|
                text::share(std::slice::from_ref(a), std::slice::from_ref(b)) == 0.0)
    }
}

#[test]
fn compare_unique_days_across_languages_and_numbers_without_treating_ranges_as_keys() {
    let subject = Details::of("När kom lastbil TX19 på torsdag?");
    assert!(!subject.conflicts("When did truck tx19 arrive on Thursday?"));
    assert!(subject.conflicts("När kom lastbil TX91 på torsdag?"));
    assert!(subject.conflicts("When did truck TX19 arrive on Tuesday?"));
    assert!(!subject.conflicts("When did the truck arrive?"));
    assert!(!subject.conflicts("När kom TX11 och BC22 på måndag och tisdag?"));
}

#[test]
fn recurrent_weekdays_keep_the_same_identity_across_languages() {
    let pairs = [
        ("måndagar", "Mondays"), ("tisdagar", "Tuesdays"), ("onsdagar", "Wednesdays"),
        ("torsdagar", "Thursdays"), ("fredagar", "Fridays"), ("lördagar", "Saturdays"), ("söndagar", "Sundays"),
    ];
    for (day, counterpart) in pairs {
        let query = Details::of(&format!("När tränar vi på {day}?"));
        for (_, other) in pairs {
            assert_eq!(query.conflicts(&format!("When do we exercise on {other}?")), other != counterpart, "{day} {other}");
        }
    }
}

#[test]
fn question_openings_can_also_ask_for_a_place_a_responsible_party_or_a_measurement() {
    for (a,b) in [
        ("Vilken bredd ska hyllan ha?", "How wide should the shelf be?"),
        ("Vilket område är stationen i?", "Where is the station?"),
        ("Which contractor will fix the roof?", "Vem ska reparera taket?"),
        ("Hur lång tid tar det att torka?", "How long does it take to dry?"),
        ("What size table do we need?", "Hur stort bord behöver vi?"),
    ] {
        assert!(!Details::of(a).conflicts(b) && !Details::of(b).conflicts(a), "{a}");
    }
}

#[test]
fn an_explicit_attribute_is_not_a_location_a_date_or_an_owner() {
    for (a,b) in [
        ("Vilket mått fick glaset?", "Where do we keep the glass?"),
        ("Which finish did we choose for the handrail?", "Vem monterade räcket?"),
        ("Vilken upplaga har du köpt?", "When did you buy the book?"),
        ("How many pages were printed?", "Vilken bok tryckte vi?"),
    ] {
        assert!(Focus::of(a).is_some_and(|x| x.conflicts(b)), "{a}");
        assert!(Focus::of(b).is_some_and(|x| x.conflicts(a)), "{b}");
    }
    for line in ["What is on the agenda?", "What would you say?", "Vilket är ditt?", "Which of these?"] {
        assert_eq!(Focus::of(line), None);
    }
}

#[test]
fn year_and_copula_are_different_in_swedish() {
    assert_eq!(Focus::of("Vilket år flyttade vi?"), Some(Focus::Time));
    assert_eq!(Focus::of("Vilken är bästa rutten?"), None);
}

#[test]
fn same_form_across_languages_is_not_a_topic_match_by_itself() {
    for (a, b) in [
        ("Hur dags ses vi?", "What time is the flight?"),
        ("Vilket belopp gäller?", "How much should we spend?"),
        ("Vart skickade hon brevet?", "Where were the shirts made?"),
        ("Hur ofta hämtas glas?", "How frequently is the museum open?"),
        ("Vilken färg har väggen?", "What colour was the boat?"),
    ] {
        let form = Focus::of(a).unwrap();
        assert_eq!(Some(form), Focus::of(b));
        assert!(!form.conflicts(b));
        assert!(form.conflicts("Who collects the deliveries?"));
        for uncertain in ["Var det din tur?", "När och var ses vi?", "Hur då?", "¿Qué libro lees?", "När? Var?"] {
            assert_eq!(Focus::of(uncertain), None);
            assert!(!form.conflicts(uncertain));
        }
    }
}
