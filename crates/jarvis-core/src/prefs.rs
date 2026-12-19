//! The owner's settings, one JSON value in the meta table. Every field has a default, so an
//! older or partial value still loads, and a new setting never needs a migration.

use crate::store::Store;
use serde::{Deserialize, Serialize};

const KEY: &str = "prefs";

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
    pub blocked_tools: std::collections::BTreeSet<String>,
    pub project_advice: bool,
    pub shadow_version: crate::shadow::Version,
    // Agents
    /// Model router mode: Eco (Sparsam), Balanced (Smart, default), or Max.
    pub usage_mode: UsageMode,
    /// Allow side-channel model quick answers on OpenCode (paid per token). Off by default.
    pub quick_answer_opencode: bool,
    /// Compress verbose cargo/git command output for agents (keeping errors/failures in full).
    pub filter_command_output: bool,
    /// Compact a conversation before it passes this many thousand tokens (0 = CLI default).
    pub context_limit_k: u32,
    /// Planning rounds for the self-building team, in hours (0 = off).
    pub selfbuild_every_h: u32,
    /// Reassign quiet work in managed projects after this many hours. Zero disables it.
    pub stuck_task_hours: u32,
    /// Restart into a new Jarvis build by itself when no agent is working.
    pub auto_update: bool,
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
            blocked_tools: Default::default(),
            usage_mode: UsageMode::Balanced,
            project_advice: true,
            shadow_version: crate::shadow::Version::Off,
            quick_answer_opencode: false,
            filter_command_output: true,
            context_limit_k: 250,
            selfbuild_every_h: 0,
            stuck_task_hours: u32::try_from(crate::monitor::DEFAULT_STUCK_TASK_MS / crate::monitor::HOUR_MS)
                .expect("default recovery threshold is a positive number of hours"),
            auto_update: false,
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
            handover_on: false,
            handover_dir: String::new(),
            handover_team: String::new(),
        }
    }
}

impl Prefs {
    pub fn check_connector(s: &Store, name: &str) -> anyhow::Result<()> {
        use rusqlite::OptionalExtension;
        if !matches!(name, "calendar" | "send_email" | "discord_post" | "ssh_run" | "screenshot") {
            return Ok(());
        }
        let value: Option<String> = s.conn().query_row("SELECT value FROM meta WHERE key=?1", [KEY], |row| row.get(0)).optional()?;
        if let Some(raw) = value {
            let prefs: Self = serde_json::from_str(&raw).map_err(|_| anyhow::anyhow!("Kan inte läsa behörigheterna"))?;
            anyhow::ensure!(!prefs.blocked_tools.contains(name), "Tjänsten är avstängd i Kopplingar");
        }
        Ok(())
    }

    /// A failed read must never turn recovery back on.
    pub(crate) fn recovery_threshold(s: &Store) -> anyhow::Result<Option<i64>> {
        use rusqlite::OptionalExtension;
        let raw: Option<String> = s.conn().query_row(
            "SELECT value FROM meta WHERE key=?1", [KEY], |row| row.get(0),
        ).optional()?;
        let Some(raw) = raw else {
            return Ok(Some(crate::monitor::DEFAULT_STUCK_TASK_MS));
        };
        let prefs: Self = serde_json::from_str(&raw)?;
        let hours = prefs.stuck_task_hours;
        Ok((hours != 0).then(|| i64::from(hours) * crate::monitor::HOUR_MS))
    }

    pub fn load(s: &Store) -> Prefs {
        s.get_meta(KEY).and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default()
    }

    pub fn save_desktop(&self, s: &Store) -> anyhow::Result<()> {
        let team = crate::selfbuild::find_team(s)?;
        s.try_interactive_write(|| {
            self.save(s)?;
            if let Some(t) = team {
                let mut watch = crate::github::Watch::load(s, &t.id);
                if watch.plan_hours != self.selfbuild_every_h {
                    watch.plan_hours = self.selfbuild_every_h;
                    watch.save(s, &t.id)?;
                }
            }
            Ok(())
        })
    }

    pub fn save(&self, s: &Store) -> anyhow::Result<()> {
        s.set_meta(KEY, &serde_json::to_string(self)?)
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
}
