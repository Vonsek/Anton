//! Translate known quota strings at display time. The cached labels are also
//! used for provider lookups, so they must retain their original spelling.
use crate::language::Words;

pub(crate) fn note(words: Words, stored: &str) -> &str {
    match stored {
        "Visas automatiskt efter nästa tur med det här kontot." => {
            words.text("Appears after the next turn on this account.")
        }
        "Visas automatiskt efter första turen med det här kontot." => {
            words.text("Appears after the first turn on this account.")
        }
        "Lägg till OPENCODE_API_KEY i Antons nyckelvalv för att visa Go-kvoter." => {
            words.text("Add OPENCODE_API_KEY to Anton’s key vault to see Go quotas.")
        }
        "Kunde inte tolka Go-kvoterna." => words.text("Could not read the Go quotas."),
        "OpenCode avvisade API-nyckeln." => words.text("OpenCode rejected the API key."),
        "Nyckeln saknar tillgång till OpenCode Go." => {
            words.text("This key cannot access OpenCode Go.")
        }
        "Kunde inte hämta Go-kvoter. Försök igen." => {
            words.text("Could not load Go quotas. Try again.")
        }
        "Antigravity är inte installerat." => words.text("Antigravity is not installed."),
        "Kunde inte läsa kvoten. Kontrollera att kontot är inloggat." => {
            words.text("Could not read the quota. Check that you are signed in.")
        }
        "Antigravity svarade inte i tid." => words.text("Antigravity timed out."),
        "Go-kvoter hämtas för standardkontot. Övriga konton visar lokal förbrukning." => {
            words.text("Go quotas are available for the default account. Other accounts show local usage.")
        }
        _ => stored,
    }
}

pub(crate) fn window(words: Words, stored: &str) -> String {
    let (group, kind) = stored.rsplit_once(" · ").unwrap_or(("", stored));
    let label = match kind {
        "Veckogräns" => words.text("Weekly limit").to_owned(),
        "Veckogräns med extra användning" => words.text("Weekly limit with extra usage").to_owned(),
        "Månadsgräns" => words.text("Monthly limit").to_owned(),
        _ if kind.starts_with(jarvis_core::quota::EXTRA_MODEL) => {
            kind.replacen(jarvis_core::quota::EXTRA_MODEL, words.text("Extra usage"), 1)
        }
        _ if kind.starts_with("Veckogräns (") => {
            kind.replacen("Veckogräns", words.text("Weekly limit"), 1)
        }
        _ => {
            let Some((count, unit)) = kind.split_once('-') else {
                return stored.to_owned();
            };
            if count.is_empty() || !count.bytes().all(|c| c.is_ascii_digit()) {
                return stored.to_owned();
            }
            let template = match unit {
                "timmarsgräns" => words.text("{count}-hour limit"),
                "dagarsgräns" => words.text("{count}-day limit"),
                _ => return stored.to_owned(),
            };
            template.replace("{count}", count)
        }
    };
    if group.is_empty() {
        label
    } else {
        format!("{group} · {label}")
    }
}

pub(crate) fn reset(words: Words, ts: i64, now: i64) -> String {
    let countdown = jarvis_core::quota::format_reset(ts, now);
    let relative = match countdown.strip_prefix("återställs om ") {
        Some(duration) => words.text("Resets in {duration}").replace("{duration}", duration),
        None if countdown == "återställd" => words.text("Quota reset").to_owned(),
        None => countdown,
    };
    if let Some(time) = chrono::DateTime::from_timestamp_millis(ts) {
        format!("{} · {relative}", time.with_timezone(&chrono::Local).format("%d/%m %H:%M"))
    } else {
        relative
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_windows_keep_provider_names_and_window_sizes() {
        let en = Words::new("en");
        assert_eq!(window(en, "Gemini · Veckogräns"), "Gemini · Weekly limit");
        assert_eq!(window(en, "Veckogräns (Sonnet)"), "Weekly limit (Sonnet)");
        assert_eq!(window(en, "Veckogräns med extra användning"), "Weekly limit with extra usage");
        assert_eq!(window(en, "Claude & GPT · 5-timmarsgräns"), "Claude & GPT · 5-hour limit");
        assert_eq!(window(en, "14-dagarsgräns"), "14-day limit");
        assert_eq!(window(Words::new("sv"), "5-timmarsgräns"), "5-timmarsgräns");
        assert_eq!(window(Words::new("es"), "Månadsgräns"), "Límite mensual");
        assert_eq!(window(en, "Beta · 10 requests"), "Beta · 10 requests");
        assert_eq!(window(en, "custom-timmarsgräns"), "custom-timmarsgräns");
    }

    #[test]
    fn cached_quota_notes_follow_language_changes_without_rewriting_provider_text() {
        let stored = "OpenCode avvisade API-nyckeln.";
        assert_eq!(note(Words::new("en"), stored), "OpenCode rejected the API key.");
        assert_eq!(note(Words::new("sv"), stored), stored);
        assert_eq!(note(Words::new("sv"), "Custom provider note"), "Custom provider note");
    }

    #[test]
    fn quota_reset_reuses_the_core_countdown() {
        let en = Words::new("en");
        assert!(reset(en, 7650000, 0).ends_with("Resets in 2 h 8 min"));
        assert!(reset(en, 0, 1000).ends_with("Quota reset"));
    }
}
