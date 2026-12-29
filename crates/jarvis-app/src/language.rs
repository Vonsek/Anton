//! Offline interface strings. The catalog is shared with the phone and Mac;
//! a language change never edits messages, voice recognition or project data.
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::OnceLock;

pub const JSON: &str = include_str!("../../../locales/translations.json");
/// Swedish desktop phrases with an English text only. Every other language shows the English one.
const ENGLISH: &str = include_str!("../../../locales/english.json");

#[derive(Deserialize)]
struct Catalog {
    languages: Vec<Language>,
    messages: HashMap<String, Vec<String>>,
}

#[derive(Deserialize)]
pub struct Language {
    pub id: String,
    pub name: String,
}

fn catalog() -> &'static Catalog {
    static CONTENT: OnceLock<Catalog> = OnceLock::new();
    CONTENT.get_or_init(|| serde_json::from_str(JSON).expect("invalid bundled language catalog"))
}

fn english() -> &'static HashMap<String, String> {
    static CONTENT: OnceLock<HashMap<String, String>> = OnceLock::new();
    CONTENT.get_or_init(|| serde_json::from_str(ENGLISH).expect("invalid bundled English phrases"))
}

#[derive(Clone, Copy, PartialEq)]
pub struct Words(usize);

thread_local! {
    // The window sets this before each frame, so shared widgets can translate their own text.
    static CURRENT: std::cell::Cell<Words> = const { std::cell::Cell::new(Words(1)) };
}

pub fn set_current(words: Words) {
    CURRENT.set(words);
}

pub fn current() -> Words {
    CURRENT.get()
}

/// Translate fixed interface text that is written in Swedish. Never pass names or messages.
pub fn tr(text: &str) -> &str {
    CURRENT.get().sv(text)
}

/// Like `tr`, but keeps a leading icon or sign, such as "+ Lägg till".
pub fn tr_label(text: &str) -> String {
    let word = text.trim_start_matches(|c: char| !c.is_alphanumeric());
    format!("{}{}", &text[..text.len() - word.len()], tr(word))
}

/// Translate a finished message, such as an error from a background job. A catalog phrase
/// with placeholders matches the text around them, and the values are kept as they are.
pub fn tr_text(text: impl AsRef<str>) -> String {
    CURRENT.get().message(text.as_ref())
}

/// An agent's activity is a fixed verb, often followed by what it works on.
pub fn tr_activity(text: &str) -> String {
    match text.split_once(": ") {
        // A command can hold a password. Say what it is for.
        Some(("Kör kommando", command)) => current().text(jarvis_core::turn::command(command).key(false)).to_owned(),
        Some((verb, rest)) => format!("{}: {rest}", tr(verb)),
        None => tr(text).to_owned(),
    }
}

/// A short count, such as "1.2 M".
pub fn tokens(n: i64) -> String {
    if n >= 1_000_000 {
        format!("{:.1} M", n as f64 / 1e6)
    } else if n >= 1000 {
        format!("{:.1} k", n as f64 / 1e3)
    } else {
        n.to_string()
    }
}

impl Words {
    pub fn new(id: &str) -> Self {
        Self(Self::languages().iter().position(|lang| lang.id == id).unwrap_or(0))
    }

    pub fn languages() -> &'static [Language] {
        &catalog().languages
    }

    pub fn name(self) -> &'static str {
        &Self::languages()[self.0].name
    }

    /// A day in full, such as "Wednesday, December 23", in the order of the language.
    pub fn date(self, day: chrono::NaiveDate) -> String {
        use chrono::Datelike;
        const DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
        const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
        let order = match Self::languages()[self.0].id.as_str() {
            "en" => "{weekday}, {month} {day}",
            "sv" | "fr" | "it" | "nl" => "{weekday} {day} {month}",
            "es" | "pt" => "{weekday}, {day} de {month}",
            "de" => "{weekday}, {day}. {month}",
            "tr" => "{day} {month} {weekday}",
            "ar" | "ur" => "{weekday}، {day} {month}",
            "zh-Hans" | "ja" => "{month}{day}日{weekday}",
            "ko" => "{month} {day}일 {weekday}",
            _ => "{weekday}, {day} {month}",
        };
        order.replace("{weekday}", self.text(DAYS[day.weekday().num_days_from_monday() as usize]))
            .replace("{month}", self.text(MONTHS[day.month0() as usize]))
            .replace("{day}", &day.day().to_string())
    }

    pub fn text(self, key: &'static str) -> &'static str {
        catalog().messages.get(key).and_then(|row| row.get(self.0)).map_or(key, String::as_str)
    }

    /// `tr_text` for a language that is not the window's, such as in a background job.
    pub fn message(self, text: &str) -> String {
        let words = self;
        if words == Words(1) { return text.to_owned(); }
        let exact = words.sv(text);
        if !std::ptr::eq(exact, text) { return exact.to_owned(); }
        struct Template { literals: Vec<&'static str>, names: Vec<&'static str>, swedish: &'static str, row: Option<&'static [String]> }
        static TEMPLATES: OnceLock<Vec<Template>> = OnceLock::new();
        let templates = TEMPLATES.get_or_init(|| {
            let mut all: Vec<(usize, Template)> = catalog().messages.values()
                .map(|row| (row[1].as_str(), Some(row.as_slice())))
                .chain(english().keys().map(|swedish| (swedish.as_str(), None)))
                .filter_map(|(swedish, row)| {
                let (mut literals, mut names, mut rest) = (Vec::new(), Vec::new(), swedish);
                while let Some((before, after)) = rest.split_once('{') {
                    let (name, tail) = after.split_once('}')?;
                    literals.push(before);
                    names.push(name);
                    rest = tail;
                }
                literals.push(rest);
                let fixed: usize = literals.iter().map(|part| part.chars().filter(|c| c.is_alphabetic()).count()).sum();
                // A few fixed letters, such as "till {name}", would match ordinary sentences.
                (!names.is_empty() && fixed >= 6).then_some((fixed, Template { literals, names, swedish, row }))
            }).collect();
            all.sort_by_key(|(fixed, t)| (std::cmp::Reverse(*fixed), t.swedish));
            all.into_iter().map(|(_, t)| t).collect()
        });
        'next: for t in templates {
            let last = t.literals.len() - 1;
            let Some(mut rest) = text.strip_prefix(t.literals[0]) else { continue };
            let mut values = Vec::with_capacity(last);
            for literal in &t.literals[1..last] {
                // Two placeholders with nothing between them cannot be told apart.
                let Some((value, after)) = (!literal.is_empty()).then(|| rest.split_once(literal)).flatten() else { continue 'next };
                values.push(value);
                rest = after;
            }
            let Some(value) = rest.strip_suffix(t.literals[last]) else { continue };
            values.push(value);
            let mut out = String::new();
            let mut translated = t.row.map_or_else(|| english()[t.swedish].as_str(), |row| row[words.0].as_str());
            while let Some((before, after)) = translated.split_once('{') {
                let Some((name, tail)) = after.split_once('}') else { break };
                out.push_str(before);
                if let Some(i) = t.names.iter().position(|n| *n == name) {
                    // The cause of an error follows the phrase and can be a phrase of its own.
                    if i == last - 1 && t.literals[i].ends_with([' ', '\n']) && t.literals[i].trim_end().ends_with([':', '.', '·']) {
                        out.push_str(&words.message(values[i]));
                    } else {
                        out.push_str(values[i]);
                    }
                }
                translated = tail;
            }
            return out + translated;
        }
        // Errors are chained as "what failed: why".
        match text.split_once(": ") {
            Some((what, why)) if !std::ptr::eq(words.sv(what), what) => format!("{}: {}", words.sv(what), words.message(why)),
            _ => text.to_owned(),
        }
    }

    /// Core labels and older screens are written in Swedish. Find the same row from that text.
    pub fn sv(self, text: &str) -> &str {
        static ROWS: OnceLock<HashMap<&'static str, &'static [String]>> = OnceLock::new();
        let rows = ROWS.get_or_init(|| {
            let mut rows: HashMap<&str, &[String]> = HashMap::new();
            for row in catalog().messages.values() {
                // Several keys can share one Swedish word. Pick the same one every time.
                let kept = rows.entry(&row[1]).or_insert(row);
                if (row[0].len(), &row[0]) < (kept[0].len(), &kept[0]) { *kept = row; }
            }
            rows
        });
        match rows.get(text) {
            Some(row) => &row[self.0],
            None if self != Words(1) => english().get(text).map_or(text, |english| self.text(english)),
            None => text,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_happens_after_an_error_is_translated_everywhere() {
        let shown = jarvis_core::supervisor::humanize_error;
        let stored = ["Avslutades med kod 3", "prompt is too long", "No conversation found", "permission denied", "disk is full",
            "model_not_found", "[interrupted] unknown", "Månadsbudgeten på $20 är slut. Höj den under Inställningar › Budget.", "overloaded (Anton tries again by itself)",
            "[interrupted] overloaded (Anton tries again by itself)",
            "[interrupted] You've hit your weekly limit", "[interrupted] You've hit your weekly limit | resumes 1798000000000",
            "[interrupted] Agentens tillfälliga filer höll på att fylla disken. Anton stoppade agenten och tar bort filerna."];
        for language in Words::languages().iter().filter(|l| l.id != "sv") {
            set_current(Words::new(&language.id));
            for raw in stored {
                let swedish = shown(raw);
                let text = tr_text(&swedish);
                assert_ne!(text, swedish, "{} {raw}", language.id);
                assert!(!text.contains("Tjänsten") && !text.contains('{'), "{} {raw}: {text}", language.id);
            }
            for notice in ["Disken {disk} är nästan full, så arbetet här väntar. Frigör utrymme så att minst {gb} GB är ledigt. Sedan fortsätter Anton av sig själv.",
                "Arbetet här har stannat och kan inte fortsätta av sig själv. {reason} Välj {button} när felet är löst.",
                "{name} i {project} har stannat och kan inte fortsätta av sig själv. {reason} Välj {button} när felet är löst.",
                "Arbetet här har skapat mer än {size} GB tillfälliga filer. Anton tar bort dem när arbetet är klart och stoppar det om disken håller på att ta slut.",
                "{name} i {project} har skapat mer än {size} GB tillfälliga filer. Anton tar bort dem när agenten är klar och stoppar den om disken håller på att ta slut.",
                "Disken höll på att ta slut, så Anton tog bort de tillfälliga filerna för ett arbete som ska fortsätta: {name}. Agenten får veta det när arbetet fortsätter.",
                "Agenternas tillfälliga filer tar ungefär {size} GB. Anton kan inte ta bort dem än, eftersom ett program kan använda dem eller ett arbete ska fortsätta med dem. De som ett program använder går att ta bort när datorn har startats om.",
                "Disken höll på att ta slut, så Anton stängde det som fortfarande kördes efter ett arbete av {name}: {programs}.",
                "Disken håller på att ta slut. Spara det du vill ha kvar i {programs}. Om det fortfarande är för lite plats om tre minuter stoppar Anton arbetet av {name}, och då stängs {programs}.",
                "Tjänsten har inte svarat på 20 minuter. Spara det du vill ha kvar i {programs}. Om den fortfarande inte har svarat om tre minuter stoppar Anton arbetet av {name}, och då stängs {programs}.",
                "Disken håller på att ta slut. Anton kan inte ta bort de tillfälliga filerna från ett arbete av {name} förrän du har stängt {programs}. Spara först det du vill ha kvar."] {
                assert_ne!(current().sv(notice), notice, "{}", language.id);
            }
        }
        set_current(Words::new("sv"));
    }

    #[test]
    fn a_day_is_written_in_the_language_of_the_window() {
        let day = chrono::NaiveDate::from_ymd_opt(2026, 12, 23).unwrap();
        for (language, text) in [("sv", "onsdag 23 december"), ("en", "Wednesday, December 23"), ("de", "Mittwoch, 23. Dezember"),
            ("es", "miércoles, 23 de diciembre"), ("pl", "środa, 23 grudnia"), ("ja", "12月23日水曜日"), ("ar", "الأربعاء، 23 ديسمبر")] {
            assert_eq!(Words::new(language).date(day), text);
        }
    }

    #[test]
    fn desktop_uses_the_same_catalog_for_every_language() {
        let options = Words::languages();
        assert_eq!(options.len(), 21);
        assert_eq!(Words::new("unknown").text("Settings"), "Settings");
        assert_eq!(Words::new("sv").text("Settings"), "Inställningar");
        for (index, option) in options.iter().enumerate() {
            assert_eq!(Words::new(&option.id).name(), option.name);
            for (key, values) in &catalog().messages {
                assert_eq!(values.len(), options.len(), "{key}");
                assert_eq!(&values[0], key);
                assert!(!values[index].trim().is_empty(), "{key}");
            }
        }
        for (key, values) in &catalog().messages {
            assert_eq!(Words::new("sv").sv(&values[1]), values[1], "{key}");
        }
        for (swedish, text) in english() {
            assert!(!text.trim().is_empty(), "{swedish}");
            assert!(!catalog().messages.values().any(|row| row[1] == *swedish), "translated twice: {swedish}");
        }
        // A second Swedish wording shares the translation of its English text.
        assert_eq!(Words::new("en").sv("nej"), "no");
        assert_eq!(Words::new("de").sv("nej"), Words::new("de").text("no"));
        assert_eq!(Words::new("sv").sv("nej"), "nej");
        assert_ne!(Words::new("de").sv("Snabbhjälp"), "Quick help");
        assert_eq!(Words::new("en").sv("Fel"), "Error");
        assert_eq!(Words::new("de").sv("okänd text"), "okänd text");
        assert_eq!(tr_label("+ Lägg till agent"), "+ Lägg till agent");
        set_current(Words::new("en"));
        assert_eq!(tr_label("+ Lägg till agent"), "+ Add agent");
        assert_eq!(tr_label("\u{E036} Försök igen"), "\u{E036} Try again");
        assert_eq!(tr_label("\u{E036}"), "\u{E036}");
        assert_eq!(tr_text("Flytta till Pågår nu"), "Move to Pågår nu");
        assert_eq!(tr_text("Kunde inte läsa milstolparna. disk {name} full"), "Could not read the milestones. disk {name} full");
        assert_eq!(tr_text("3 av 9 klara på tavlorna"), "3 of 9 done on the boards");
        assert_eq!(tr_text("Kunde inte ladda ner röstmodellen: 404"), "Could not download röstmodellen: 404");
        assert_eq!(tr_text("Kunde inte starta: Teamet finns inte längre"), "Could not start: The team no longer exists");
        assert_eq!(tr_text("Minnet behöver en text: Uppgift #7 finns inte"), "The memory needs text: Task #7 does not exist");
        assert_eq!(tr_text("Flyttade #3 till Fel"), "Moved #3 to Fel");
        assert_eq!(tr_text("en rapport till Eva"), "en rapport till Eva");
        assert_eq!(tr_activity("Söker: Fel"), "Searching: Fel");
        assert_eq!(tr_activity("Granskar Fel: Klart"), "Granskar Fel: Klart");
        assert_eq!(tr_activity("Kör kommando: cargo test --token sk-FIXTURE"), "Running tests");
        assert_eq!(tr_activity("Kör kommando: deploy sk-FIXTURE"), "Running a command");
        set_current(Words::new("sv"));
        use jarvis_core::model::{RunStatus::*, TaskStatus};
        let labels = [Offline, Starting, Working, Idle, NeedsApproval, Paused, Error].map(|s| s.label());
        for label in labels.into_iter().chain(TaskStatus::ALL.map(|s| s.label())) {
            assert_ne!(Words::new("en").sv(label), label, "status without translation");
        }
        for (_, items) in crate::settings::GROUPS {
            for (_, label) in items {
                assert!(catalog().messages.contains_key(*label), "missing settings text: {label}");
            }
        }
    }
}
