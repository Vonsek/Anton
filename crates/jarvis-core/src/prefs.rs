//! The owner's settings, one JSON value in the meta table. Every field has a default, so an
//! older or partial value still loads, and a new setting never needs a migration.

use crate::store::Store;
use serde::{Deserialize, Serialize};

const KEY: &str = "prefs";
/// The saved text from before a save, when it held values this version could not read.
const COPY: &str = "prefs_unreadable";

/// Words and names the speech-to-text glossary starts with. The owner can edit the list in
/// Settings > Röst; their own additions live in the local prefs row and are never committed.
pub const DEFAULT_VOICE_GLOSSARY: &[&str] = &[
    "Anton",
    "Claude",
    "Codex",
    "GitHub",
    "Supabase",
    "Antigravity",
    "Blackmagic",
    "DaVinci Resolve",
    "Sony",
    "DJI",
    "RunPod",
    "Impeccable",
];

/// How aggressively Jarvis saves weekly model limits across turns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UsageMode {
    Eco,
    #[default]
    Balanced,
    Max,
}

impl UsageMode {
    pub const ALL: [UsageMode; 3] = [UsageMode::Eco, UsageMode::Balanced, UsageMode::Max];

    pub fn as_str(self) -> &'static str {
        match self {
            UsageMode::Eco => "eco",
            UsageMode::Balanced => "balanced",
            UsageMode::Max => "max",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            UsageMode::Eco => "Sparsam",
            UsageMode::Balanced => "Smart",
            UsageMode::Max => "Max",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            UsageMode::Eco => "Väljer snålaste modell och låg tankenivå för att spara dina gränser.",
            UsageMode::Balanced => "Anpassar modell och tankenivå efter uppgiften: enkelt går snabbt, svårt får full kraft.",
            UsageMode::Max => "Använder alltid varje agents fulla inställda modell och tankenivå.",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub desktop_targets: std::collections::BTreeSet<String>,
    pub status_services: std::collections::BTreeSet<String>,
    pub home_entity: String,
    pub global_anton: bool,
    /// Ctrl+Alt+P marks something on the screen to ask about.
    pub point_and_ask: bool,
    pub blocked_tools: std::collections::BTreeSet<String>,
    pub project_advice: bool,
    pub shadow_version: crate::shadow::Version,
    // Agents
    /// Model router mode: Eco (Sparsam), Balanced (Smart, default), or Max.
    pub usage_mode: UsageMode,
    /// Allow side-channel model quick answers on OpenCode (paid per token). Off by default.
    pub quick_answer_opencode: bool,
    /// Use a saved Codex reset when every Codex account is used up. It spends something limited.
    pub auto_saved_reset: bool,
    /// Compress verbose cargo/git command output for agents (keeping errors/failures in full).
    pub filter_command_output: bool,
    /// Compact a conversation before it passes this many thousand tokens (0 = CLI default).
    pub context_limit_k: u32,
    /// Planning rounds for the self-building team, in hours (0 = off).
    pub selfbuild_every_h: u32,
    /// Reassign quiet work in managed projects after this many hours. Zero disables it.
    pub stuck_task_hours: u32,
    /// Install an approved, verified update of Anton by itself when no agent is working.
    /// The older `auto_update` was on without anyone choosing it, so it is not carried over.
    pub self_install: bool,
    /// Let Anton build small improvements of himself without asking first.
    pub self_build_auto: bool,
    /// What those may use in 30 days, in million tokens.
    pub self_build_limit_m: u32,
    /// Text every agent gets in its instructions (house rules).
    pub house_rules: String,

    // Voice
    pub voice_input: bool,
    /// Hold this key to talk (egui key name, e.g. "F9").
    pub voice_key: String,
    /// Jarvis reads its own answers aloud.
    pub speak_replies: bool,
    /// Installed Windows voice to use ("" = the first Swedish one).
    pub voice_name: String,
    /// -10 (slow) .. 10 (fast).
    pub voice_rate: i32,
    /// Speech-to-text service: "local" (whisper.cpp, free), "openai", or "groq".
    pub stt_service: String,
    /// Local Whisper model: "small" ("Bättre", small-q5_1) or "base" ("Snabb", base-q5_1).
    pub voice_model: String,
    /// Display language for the desktop, independent of voice recognition.
    pub ui_language: String,
    pub voice_language: String,
    /// Terms passed to Whisper as its initial prompt so names and English words are spelled right.
    pub voice_glossary: Vec<String>,
    /// Hands-free conversation: listen continuously, send when the owner pauses, speak the reply.
    pub voice_conversation: bool,

    // Start and notifications
    pub morning_brief: bool,
    pub speak_brief: bool,
    pub desktop_notifications: bool,
    /// Push to the ntfy app on the phone.
    pub phone_push: bool,
    /// Leave the text and the answers out of the push: ntfy.sh can read what passes through it.
    pub phone_titles_only: bool,
    /// Secret ntfy topic; replies come back on `<topic>-svar`.
    pub phone_topic: String,

    // Mobile app (served on this PC, reached over Tailscale)
    pub mobile_on: bool,
    pub mobile_port: u16,
    pub mobile_token: String,

    // Computer
    pub resource_mode: crate::resources::ResourceMode,
    pub pc_watch: bool,
    /// Warn when a drive has less than this many GB free.
    pub disk_warn_gb: u32,
    /// Warn when RAM use passes this percentage.
    pub ram_warn_pct: u32,

    // Budget
    /// Monthly limit in USD across all teams (0 = no limit).
    pub budget_month_usd: f64,
    /// When the month passes 80 %, teams other than Jarvis switch to cheaper models.
    pub budget_save_mode: bool,

    // Connections
    pub discord_webhook: String,
    /// Hosts agents may reach with `ssh_run`, comma separated (names from ~/.ssh/config).
    pub ssh_hosts: String,
    /// Secret iCal address of the owner's calendar.
    pub calendar_ics: String,
    pub smtp_host: String,
    pub smtp_user: String,
    /// Where `send_email` may send without asking (comma separated; empty = only to the owner).
    pub mail_to_owner: String,

    // Look
    pub ui_scale: f32,
    pub reduce_motion: bool,
    pub ambient_light: bool,
    pub confirm_deletes: bool,
    /// Path of the game lock file agents must hold before running a game.
    pub game_lock_file: String,
    /// Start no builds, tests or local models while the owner has a game in use.
    pub wait_while_playing: bool,
    /// Watch this folder for handover notes and pass new ones to a team's lead.
    pub handover_on: bool,
    pub handover_dir: String,
    /// Team name that gets the notes; empty = the team matching the folder's project.
    pub handover_team: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            desktop_targets: Default::default(),
            status_services: Default::default(),
            home_entity: String::new(),
            global_anton: false,
            point_and_ask: true,
            blocked_tools: Default::default(),
            usage_mode: UsageMode::Balanced,
            project_advice: true,
            shadow_version: crate::shadow::Version::Off,
            quick_answer_opencode: false,
            auto_saved_reset: false,
            filter_command_output: true,
            context_limit_k: 250,
            selfbuild_every_h: 0,
            stuck_task_hours: u32::try_from(crate::monitor::DEFAULT_STUCK_TASK_MS / crate::monitor::HOUR_MS)
                .expect("default recovery threshold is a positive number of hours"),
            self_install: false,
            self_build_auto: false,
            self_build_limit_m: 5,
            house_rules: String::new(),
            voice_input: true,
            voice_key: "F9".into(),
            speak_replies: true,
            voice_name: String::new(),
            voice_rate: 0,
            stt_service: "local".into(),
            voice_model: "small".into(),
            ui_language: "sv".into(),
            voice_language: "sv".into(),
            voice_glossary: DEFAULT_VOICE_GLOSSARY.iter().map(|w| w.to_string()).collect(),
            voice_conversation: false,
            morning_brief: true,
            speak_brief: false,
            desktop_notifications: true,
            phone_push: false,
            phone_titles_only: false,
            phone_topic: String::new(),
            // Off until the owner switches it on: it publishes a page in the tailnet.
            mobile_on: false,
            mobile_port: 8787,
            mobile_token: String::new(),
            resource_mode: crate::resources::ResourceMode::Balanced,
            pc_watch: true,
            disk_warn_gb: 20,
            ram_warn_pct: 90,
            budget_month_usd: 0.0,
            budget_save_mode: true,
            discord_webhook: String::new(),
            ssh_hosts: String::new(),
            calendar_ics: String::new(),
            smtp_host: String::new(),
            smtp_user: String::new(),
            mail_to_owner: String::new(),
            ui_scale: 1.0,
            reduce_motion: false,
            ambient_light: true,
            confirm_deletes: true,
            game_lock_file: String::new(),
            wait_while_playing: true,
            handover_on: false,
            handover_dir: String::new(),
            handover_team: String::new(),
        }
    }
}

/// What is saved, field by field. A value this version does not know only affects its own field.
struct Stored {
    /// The saved object, with fields and values this version does not know.
    raw: serde_json::Map<String, serde_json::Value>,
    prefs: Prefs,
    /// Fields whose saved value could not be read. They have the default in `prefs`.
    unknown: Vec<String>,
}

impl Stored {
    fn parse(text: Option<&str>) -> anyhow::Result<Stored> {
        use serde_json::Value;
        let Some(text) = text else {
            return Ok(Stored { raw: Default::default(), prefs: Prefs::default(), unknown: vec![] });
        };
        let Ok(Value::Object(raw)) = serde_json::from_str::<Value>(text) else { anyhow::bail!(UNREADABLE) };
        if let Ok(prefs) = serde_json::from_value(Value::Object(raw.clone())) {
            return Ok(Stored { raw, prefs, unknown: vec![] });
        }
        let mut known = raw.clone();
        let mut unknown = vec![];
        for (key, value) in &raw {
            let alone = serde_json::Map::from_iter([(key.clone(), value.clone())]);
            if serde_json::from_value::<Prefs>(Value::Object(alone)).is_err() {
                known.remove(key);
                unknown.push(key.clone());
            }
        }
        let prefs = serde_json::from_value(Value::Object(known)).map_err(|_| anyhow::anyhow!(UNREADABLE))?;
        Ok(Stored { raw, prefs, unknown })
    }

    fn read(s: &Store) -> anyhow::Result<Stored> {
        Stored::parse(s.read_meta(KEY)?.as_deref())
    }
}

/// The error when the saved text is damaged. Nothing is written over it.
pub const UNREADABLE: &str = "Inställningarna går inte att läsa. Inget har skrivits över.";

/// The settings this program last read from each profile. A read that fails uses these,
/// so a busy moment never turns the owner's limits and connections into the defaults.
fn last_read() -> std::sync::MutexGuard<'static, std::collections::HashMap<std::path::PathBuf, Prefs>> {
    static LAST: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, Prefs>>> = std::sync::OnceLock::new();
    LAST.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

impl Prefs {
    pub fn check_connector(s: &Store, name: &str) -> anyhow::Result<()> {
        if !matches!(name, "calendar" | "send_email" | "discord_post" | "ssh_run" | "screenshot") {
            return Ok(());
        }
        let stored = Stored::read(s).ok().filter(|p| !p.unknown.iter().any(|field| field == "blocked_tools"))
            .ok_or_else(|| anyhow::anyhow!("Kan inte läsa behörigheterna"))?;
        anyhow::ensure!(!stored.prefs.blocked_tools.contains(name), "Tjänsten är avstängd i Kopplingar");
        Ok(())
    }

    /// A failed read must never turn recovery back on.
    pub(crate) fn recovery_threshold(s: &Store) -> anyhow::Result<Option<i64>> {
        let stored = Stored::read(s)?;
        anyhow::ensure!(!stored.unknown.iter().any(|field| field == "stuck_task_hours"), UNREADABLE);
        let hours = stored.prefs.stuck_task_hours;
        Ok((hours != 0).then(|| i64::from(hours) * crate::monitor::HOUR_MS))
    }

    /// For reading only. When the read fails these are the settings last read, or the defaults.
    /// To change something, use `change` or `save_changes`.
    pub fn load(s: &Store) -> Prefs {
        Self::read(s).unwrap_or_else(|_| last_read().get(s.path()).cloned().unwrap_or_default())
    }

    pub fn read(s: &Store) -> anyhow::Result<Prefs> {
        Ok(Self::read_with_unknown(s)?.0)
    }

    /// Also names the fields whose saved value this version cannot read.
    pub fn read_with_unknown(s: &Store) -> anyhow::Result<(Prefs, Vec<String>)> {
        let stored = Stored::read(s)?;
        if s.path() != std::path::Path::new(":memory:") {
            last_read().insert(s.path().to_owned(), stored.prefs.clone());
        }
        Ok((stored.prefs, stored.unknown))
    }

    /// Writes only the fields that differ from `opened`, the values this copy started from.
    /// Everything else keeps what is saved now, also fields and values from another version.
    /// Fails without writing when the saved settings cannot be read. Returns what is saved.
    pub fn save_changes(&self, opened: &Prefs, s: &Store) -> anyhow::Result<Prefs> {
        let (mine, before) = (serde_json::to_value(self)?, serde_json::to_value(opened)?);
        let changed: Vec<_> = mine.as_object().into_iter().flatten().filter(|(key, value)| before.get(key) != Some(value)).collect();
        s.write(|| {
            let old = s.read_meta(KEY)?;
            let mut stored = Stored::parse(old.as_deref())?;
            if changed.is_empty() {
                return Ok(stored.prefs);
            }
            if let Some(old) = old.filter(|_| !stored.unknown.is_empty()) {
                s.set_meta(COPY, &old)?;
            }
            for (key, value) in &changed {
                stored.raw.insert((*key).clone(), (*value).clone());
            }
            let text = serde_json::to_string(&stored.raw)?;
            s.set_meta(KEY, &text)?;
            Ok(Stored::parse(Some(&text))?.prefs)
        })
    }

    /// Reads, changes and saves in one step. Nothing is written when the read fails.
    pub fn change(s: &Store, edit: impl FnOnce(&mut Prefs)) -> anyhow::Result<Prefs> {
        s.write(|| {
            let opened = Self::read(s)?;
            let mut prefs = opened.clone();
            edit(&mut prefs);
            prefs.save_changes(&opened, s)
        })
    }

    /// The owner's own choice when the saved text is damaged. The damaged text is kept as a copy.
    pub fn start_over(s: &Store) -> anyhow::Result<Prefs> {
        s.try_interactive_write(|| {
            let old = s.read_meta(KEY)?;
            if let Ok(stored) = Stored::parse(old.as_deref()) {
                return Ok(stored.prefs);
            }
            s.set_meta(COPY, &old.unwrap_or_default())?;
            let prefs = last_read().get(s.path()).cloned().unwrap_or_default();
            s.set_meta(KEY, &serde_json::to_string(&prefs)?)?;
            Ok(prefs)
        })
    }

    /// `save_changes` for the window: gives up quickly when the database is busy.
    pub fn save_desktop(&self, opened: &Prefs, s: &Store) -> anyhow::Result<Prefs> {
        let team = crate::selfbuild::find_team(s)?;
        s.try_interactive_write(|| {
            let saved = self.save_changes(opened, s)?;
            if let Some(t) = team {
                let mut watch = crate::github::Watch::load(s, &t.id);
                if watch.plan_hours != saved.selfbuild_every_h {
                    watch.plan_hours = saved.selfbuild_every_h;
                    watch.save(s, &t.id)?;
                }
            }
            Ok(saved)
        })
    }

    /// Writes every field, for fixtures and first use. Damaged settings are never replaced.
    pub fn save(&self, s: &Store) -> anyhow::Result<()> {
        s.write(|| {
            let mut stored = Stored::read(s)?;
            if let serde_json::Value::Object(mine) = serde_json::to_value(self)? {
                stored.raw.extend(mine);
            }
            s.set_meta(KEY, &serde_json::to_string(&stored.raw)?)
        })
    }

    /// The secret the phone app sends with every request. Made once; renewed on demand.
    pub fn ensure_mobile_token(&mut self) {
        if self.mobile_token.trim().len() < 20 {
            self.renew_mobile_token();
        }
    }

    /// A new phone key: old links and home-screen icons stop working.
    pub fn renew_mobile_token(&mut self) {
        self.mobile_token = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    }

    /// A topic nobody can guess, made once.
    pub fn ensure_topic(&mut self) {
        if self.phone_topic.trim().is_empty() {
            self.phone_topic = format!("jarvis-{}", format!("{}{}", crate::model::new_id(), crate::model::new_id()).replace('-', ""));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_fills_missing_fields() {
        let s = Store::open_in_memory().unwrap();
        assert_eq!(Prefs::load(&s), Prefs::default());
        s.set_meta(KEY, r#"{"context_limit_k": 300}"#).unwrap();
        let p = Prefs::load(&s);
        assert_eq!(p.context_limit_k, 300);
        assert_eq!(p.selfbuild_every_h, 0);
        assert!(!p.self_install && !p.self_build_auto);
        assert!(!p.handover_on && p.handover_dir.is_empty());
        assert!(p.game_lock_file.is_empty());
        assert!(p.voice_input, "missing fields take the default");
        assert_eq!(p.stt_service, "local");
        assert_eq!(p.voice_model, "small");
        assert_eq!(p.voice_language, "sv");
        assert!(!p.voice_conversation, "conversation mode is off until the owner turns it on");
        assert_eq!(p.voice_glossary, DEFAULT_VOICE_GLOSSARY, "glossary has the default names");
        assert!(p.voice_glossary.iter().any(|w| w == "DaVinci Resolve"));
        assert_eq!(p.usage_mode, UsageMode::Balanced);
        assert!(!p.quick_answer_opencode, "paid OpenCode quick answers stay off by default");
        let mut q = p.clone();
        q.ensure_topic();
        q.save(&s).unwrap();
        assert_eq!(Prefs::load(&s).phone_topic, q.phone_topic);
        assert!(q.phone_topic.starts_with("jarvis-") && q.phone_topic.len() > 15);
    }

    #[test]
    fn a_value_from_another_version_only_affects_its_own_field() {
        let s = Store::open_in_memory().unwrap();
        let old = r#"{"usage_mode":"turbo","mobile_on":true,"mobile_token":"synthetic-phone-key-0001","budget_month_usd":40.0,"from_the_future":[1,2]}"#;
        s.set_meta(KEY, old).unwrap();
        let (opened, unknown) = Prefs::read_with_unknown(&s).unwrap();
        assert_eq!(unknown, ["usage_mode"]);
        assert_eq!(opened.usage_mode, UsageMode::Balanced);
        assert_eq!(opened.mobile_token, "synthetic-phone-key-0001");
        let mut edited = opened.clone();
        edited.ram_warn_pct = 77;
        let saved = edited.save_changes(&opened, &s).unwrap();
        assert_eq!((saved.ram_warn_pct, saved.budget_month_usd, saved.mobile_on), (77, 40.0, true));
        let raw: serde_json::Value = serde_json::from_str(&s.get_meta(KEY).unwrap()).unwrap();
        assert_eq!(raw["usage_mode"], "turbo", "a value nobody changed was replaced");
        assert_eq!(raw["from_the_future"], serde_json::json!([1, 2]));
        assert!(raw.get("voice_key").is_none(), "an untouched default was written");
        assert_eq!(s.get_meta(COPY).as_deref(), Some(old));
    }

    #[test]
    fn damaged_settings_are_never_replaced_by_the_defaults() {
        let s = Store::open_in_memory().unwrap();
        s.set_meta(KEY, r#"{"mobile_token":"synthetic"#).unwrap();
        assert!(Prefs::read(&s).is_err());
        let opened = Prefs::load(&s);
        let edited = Prefs { ram_warn_pct: 77, ..opened.clone() };
        assert!(edited.save_changes(&opened, &s).is_err());
        assert!(edited.save_desktop(&opened, &s).is_err());
        assert!(edited.save(&s).is_err());
        assert!(Prefs::change(&s, |p| p.ram_warn_pct = 77).is_err());
        assert_eq!(s.get_meta(KEY).as_deref(), Some(r#"{"mobile_token":"synthetic"#));
        // Only the owner's own choice starts over, and the old text is still there.
        Prefs::start_over(&s).unwrap();
        assert_eq!(Prefs::read(&s).unwrap(), Prefs::default());
        assert_eq!(s.get_meta(COPY).as_deref(), Some(r#"{"mobile_token":"synthetic"#));
    }

    #[test]
    fn a_save_keeps_what_someone_else_saved_meanwhile() {
        let s = Store::open_in_memory().unwrap();
        Prefs { house_rules: "Old".into(), ..Prefs::default() }.save(&s).unwrap();
        let opened = Prefs::read(&s).unwrap();
        Prefs::change(&s, |p| p.resource_mode = crate::resources::ResourceMode::Quiet).unwrap();
        let saved = Prefs { house_rules: "New".into(), ..opened.clone() }.save_changes(&opened, &s).unwrap();
        assert_eq!((saved.house_rules.as_str(), saved.resource_mode), ("New", crate::resources::ResourceMode::Quiet));
        assert_eq!(Prefs::read(&s).unwrap(), saved);
    }

    #[test]
    fn a_failed_read_keeps_the_settings_last_read() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(&dir.path().join("jarvis.db")).unwrap();
        Prefs { budget_month_usd: 40.0, ..Prefs::default() }.save(&s).unwrap();
        assert_eq!(Prefs::load(&s).budget_month_usd, 40.0);
        s.conn().execute_batch("ALTER TABLE meta RENAME TO meta_away").unwrap();
        assert!(Prefs::read(&s).is_err());
        assert_eq!(Prefs::load(&s).budget_month_usd, 40.0, "a failed read removed the budget");
    }

    #[test]
    fn unreadable_permissions_close_the_connectors() {
        let s = Store::open_in_memory().unwrap();
        s.set_meta(KEY, r#"{"usage_mode":"turbo","blocked_tools":["calendar"]}"#).unwrap();
        assert!(Prefs::check_connector(&s, "calendar").unwrap_err().to_string().contains("avstängd"));
        Prefs::check_connector(&s, "send_email").unwrap();
        s.set_meta(KEY, r#"{"blocked_tools":"calendar","stuck_task_hours":"never"}"#).unwrap();
        assert!(Prefs::check_connector(&s, "send_email").is_err());
        assert!(Prefs::recovery_threshold(&s).is_err());
    }
}
