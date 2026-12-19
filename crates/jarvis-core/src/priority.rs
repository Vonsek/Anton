//! Explicit owner preference for ordinary project work. Never starts or stops a team.
use crate::{
    assistant, level0,
    model::{now_ms, USER},
    store::Store,
    supervisor::Supervisor,
};
use anyhow::{anyhow, Result};
use chrono::{DateTime, Local, TimeZone};
use rusqlite::OptionalExtension;

const KEY: &str = "owner.project_priority.v1";

#[derive(serde::Serialize, serde::Deserialize)]
struct Preference {
    id: String,
    until: i64,
}

pub(crate) struct Active {
    pub id: String,
    pub name: String,
    pub until: i64,
}

pub(crate) fn active(store: &Store, now: i64) -> Result<Option<Active>> {
    let value: Option<String> = store
        .conn()
        .query_row("SELECT value FROM meta WHERE key=?1", [KEY], |row| {
            row.get(0)
        })
        .optional()?;
    let Some(value) = value.filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let pref: Preference = serde_json::from_str(&value)?;
    if pref.until <= now || pref.id == assistant::ID {
        return Ok(None);
    }
    Ok(store.workspace(&pref.id)?.map(|t| Active {
        id: t.id,
        name: t.name,
        until: pref.until,
    }))
}

enum Command {
    Clear,
    Show,
    Set(String, i64, bool),
    Invalid,
}

fn parse(text: &str, now: DateTime<Local>) -> Option<Command> {
    let line = text
        .trim()
        .trim_end_matches(['.', '!', '?'])
        .trim_end()
        .to_lowercase();
    match line.as_str() {
        "ta bort prioriteringen"
        | "ta bort prioritering"
        | "sluta prioritera"
        | "clear priority" => return Some(Command::Clear),
        "visa prioritering" | "vad är prioriterat" | "vad prioriterar du" | "show priority" => {
            return Some(Command::Show)
        }
        _ => {}
    }
    let rest = line
        .strip_prefix("prioritera ")
        .or_else(|| line.strip_prefix("prioritize "))?
        .trim();
    if rest.contains(['\n', '\r']) || rest.starts_with("att ") {
        return None;
    }
    for suffix in [
        " i kväll",
        " ikväll",
        " till midnatt",
        " tills imorgon",
        " tills i morgon",
        " tonight",
        " until midnight",
        " until tomorrow",
    ] {
        if let Some(name) = rest.strip_suffix(suffix) {
            let end = now.date_naive().succ_opt()?.and_hms_opt(0, 0, 0)?;
            let until = Local
                .from_local_datetime(&end)
                .earliest()?
                .timestamp_millis();
            return Some(Command::Set(name.trim().to_owned(), until, true));
        }
    }
    let (name, minutes) = if let Some((name, duration)) = rest
        .rsplit_once(" i ")
        .or_else(|| rest.rsplit_once(" for "))
    {
        let Some((n, unit)) = duration.trim().split_once(' ') else {
            return Some(Command::Invalid);
        };
        let Ok(n) = n.parse::<u16>() else {
            return Some(Command::Invalid);
        };
        let minutes = match unit.trim() {
            "timme" | "timmar" | "h" | "hour" | "hours" => u32::from(n) * 60,
            "minut" | "minuter" | "min" | "minute" | "minutes" => u32::from(n),
            _ => return Some(Command::Invalid),
        };
        (name.trim(), minutes)
    } else {
        (rest, 120)
    };
    if name.is_empty() || !(1..=1440).contains(&minutes) {
        return Some(Command::Invalid);
    }
    Some(Command::Set(
        name.to_owned(),
        now.timestamp_millis() + i64::from(minutes) * 60_000,
        false,
    ))
}

fn clock(until: i64) -> Result<String> {
    let time = Local
        .timestamp_millis_opt(until)
        .single()
        .ok_or_else(|| anyhow!("Ogiltig sluttid för prioriteringen"))?;
    Ok(time.format("%H.%M").to_string())
}

pub(crate) fn handle(store: &Store, sup: &Supervisor, text: &str) -> Result<Option<String>> {
    let Some(command) = parse(text, Local::now()) else {
        return Ok(None);
    };
    let response = store.try_interactive_write(|| {
        let reply = match command {
            Command::Show => match active(store, now_ms())? {
                Some(p) => format!("{} har förtur i kön till kl. {}.", p.name, clock(p.until)?),
                None => "Inget projekt har förtur just nu.".into(),
            },
            Command::Clear => {
                store.set_meta(KEY, "")?;
                "Jag har tagit bort förturen. Kön följer den vanliga ordningen igen.".into()
            }
            Command::Invalid => "Prioriteringen är oförändrad. Ange en tid mellan en minut och 24 timmar.".into(),
            Command::Set(name, until, midnight) => {
                let projects = store.teams()?;
                let matches: Vec<_> = projects.iter().filter(|t| {
                    t.name.to_lowercase() == name || assistant::chat_name(store,t).to_lowercase() == name
                }).collect();
                if let [team] = matches.as_slice() {
                    let end = if midnight { "midnatt".to_owned() } else { format!("kl. {}",clock(until)?) };
                    let pref = Preference { id: team.id.clone(), until };
                    store.set_meta(KEY, &serde_json::to_string(&pref)?)?;
                    format!("{} får förtur i kön till {end}. Pauser och pågående jobb ligger kvar.", assistant::chat_name(store,team))
                } else {
                    "Prioriteringen är oförändrad. Ange ett entydigt projektnamn, till exempel ”Prioritera mitt projekt i kväll”.".into()
                }
            }
        };
        store.post_display_message(assistant::ID, USER, assistant::NAME, text.trim())?;
        store.post_display_message(assistant::ID, level0::SENDER, USER, &reply)?;
        Ok(reply)
    })?;
    if let Err(e) = sup.refresh_priority(store) {
        eprintln!("Kunde inte läsa sparad prioritering. Försöker igen vid nästa körning. {e:#}");
    }
    Ok(Some(response))
}
