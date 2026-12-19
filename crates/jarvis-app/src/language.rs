//! Offline interface strings. The catalog is shared with the phone and Mac;
//! a language change never edits messages, voice recognition or project data.
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::OnceLock;

pub const JSON: &str = include_str!("../../../locales/translations.json");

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

#[derive(Clone, Copy)]
pub struct Words(usize);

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

    pub fn text(self, key: &'static str) -> &'static str {
        catalog().messages.get(key).and_then(|row| row.get(self.0)).map_or(key, String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        for (_, items) in crate::settings::GROUPS {
            for (_, label) in items {
                assert!(catalog().messages.contains_key(*label), "missing settings text: {label}");
            }
        }
    }
}
