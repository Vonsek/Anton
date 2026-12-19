//! A read-only snapshot of everything the UI shows, rebuilt when the database changes.

use jarvis_core::model::*;
use jarvis_core::review_proof::automatic::{self, Access};
use jarvis_core::store::Store;
use std::collections::HashMap;

#[derive(Clone, Default)]
pub struct TeamView {
    pub team: Option<Team>,
    pub chat_name: String,
    pub members: Vec<Member>,
    pub runtime: HashMap<String, MemberRuntime>,
    pub tasks: std::sync::Arc<Vec<Task>>,
    pub messages: std::sync::Arc<Vec<Message>>,
    pub seen_user: jarvis_core::receipts::Receipt,
    pub logs: std::sync::Arc<Vec<LogEntry>>,
    pub perms: Vec<PermissionRequest>,
    pub inbox: HashMap<String, i64>,
    pub launched: bool,
    pub quick_answering: bool,
    pub review_tests: bool,
    pub review_access: Access,
    pub lab_queued: bool,
    pub lab_result: Option<String>,
    /// Model of each member's latest turn (the router may pick a cheaper one than configured).
    pub used_models: HashMap<String, jarvis_core::store::LastTurnModel>,
}

/// Keep a search result stable as background messages rotate out of the snapshot.
#[derive(Default)]
pub struct Reading {
    page: Option<std::sync::Arc<Vec<Message>>>,
    pub generation: u64,
}

impl Reading {
    pub fn open(&mut self, view: &TeamView, id: &str) {
        let Some(end) = view.messages.iter().position(|m| m.id == id) else {return};
        let mut page: Vec<_> = view.messages[..=end].iter().rev()
            .filter(|m| view.owner_message(m)).take(60).cloned().collect();
        page.reverse();
        self.generation = self.generation.wrapping_add(1);
        self.page = Some(std::sync::Arc::new(page));
    }

    pub fn latest(&mut self) {
        if self.page.take().is_some() {
            self.generation = self.generation.wrapping_add(1);
        }
    }

    pub fn page(&self, team: &str) -> Option<std::sync::Arc<Vec<Message>>> {
        self.page.as_ref().filter(|v| v.last().is_some_and(|m| m.team_id == team)).cloned()
    }
}

impl TeamView {
    pub fn owner_message(&self, m: &Message) -> bool {
        if self.id() == jarvis_core::assistant::ID {
            m.to == USER || m.from == USER || m.from == jarvis_core::assistant::DISCORD
        } else {
            let lead = self.lead().map_or("lead", |m| m.name.as_str());
            crate::chat::show_in_chat(m, lead, lead)
        }
    }

    /// The last matching turn or the model a saved setting currently resolves to.
    pub fn model_of<'a>(&'a self, m: &'a Member) -> &'a str {
        match self.used_models.get(&m.name) {
            Some(last) if last.fits(m) => &last.model,
            _ if m.provider == Provider::Antigravity => jarvis_core::adaptive::neon_id(&m.model, m.effort),
            _ if m.provider == Provider::OpenCode => match jarvis_core::adaptive::flash_only(&m.model) {
                Ok(model) => model,
                // Keep an unsupported custom ID visible so it can be corrected in settings.
                Err(_) => &m.model,
            },
            _ => &m.model,
        }
    }

    /// Hover label: the used model, with the configured one when they differ.
    pub fn model_hover(&self, m: &Member) -> String {
        let used = self.model_of(m);
        if used != m.model {
            format!("{used} (inställd: {})", m.model)
        } else {
            used.to_string()
        }
    }

    pub fn team(&self) -> &Team {
        self.team.as_ref().expect("team view always has a team")
    }

    pub fn id(&self) -> &str {
        &self.team().id
    }

    pub fn rt(&self, member_id: &str) -> MemberRuntime {
        self.runtime.get(member_id).cloned().unwrap_or_default()
    }

    pub fn lead(&self) -> Option<&Member> {
        self.members.iter().find(|m| m.is_lead)
    }

    /// The lead is in the middle of a turn, so the owner's chat shows it is thinking.
    pub fn lead_busy(&self) -> bool {
        if self.team.as_ref().is_some_and(|t| t.id == jarvis_core::assistant::ID) {
            return self.working() > 0;
        }
        self.lead().is_some_and(|m| self.rt(&m.id).status.is_busy())
    }

    #[allow(dead_code)]
    pub fn member(&self, name: &str) -> Option<&Member> {
        self.members.iter().find(|m| m.name == name)
    }

    pub fn count(&self, s: RunStatus) -> usize {
        self.members.iter().filter(|m| self.rt(&m.id).status == s).count()
    }

    pub fn working(&self) -> usize {
        self.members.iter().filter(|m| self.rt(&m.id).status.is_busy()).count()
    }

    pub fn tasks_in(&self, s: TaskStatus) -> usize {
        self.tasks.iter().filter(|t| t.status == s).count()
    }

    pub fn tokens(&self) -> i64 {
        self.runtime.values().map(|r| r.input_tokens + r.output_tokens).sum()
    }

    /// One phrase that says what the team is doing.
    pub fn headline(&self) -> (RunStatus, String) {
        if self.team.as_ref().is_some_and(|t| t.id == jarvis_core::assistant::ID) {
            let status = self.members.first().map(|m| self.rt(&m.id).status).unwrap_or(RunStatus::Idle);
            return match status {
                RunStatus::Error => (status, "Kunde inte svara".into()),
                RunStatus::NeedsApproval => (status, "Väntar på ditt svar".into()),
                RunStatus::Paused => (status, "Pausad".into()),
                s if s.is_busy() => (s, "Tänker…".into()),
                _ => (RunStatus::Idle, "Huvudchatt".into()),
            };
        }
        if !self.launched {
            return (RunStatus::Offline, "Avstängt".into());
        }
        if !self.perms.is_empty() {
            return (RunStatus::NeedsApproval, format!("{} väntar på ditt OK", self.perms.len()));
        }
        let errors = self.count(RunStatus::Error);
        if errors > 0 {
            return (RunStatus::Error, format!("{errors} agent{} har fel", if errors == 1 { "" } else { "er" }));
        }
        let w = self.working();
        if w > 0 {
            return (RunStatus::Working, format!("{w} av {} jobbar", self.members.len()));
        }
        let paused = self.count(RunStatus::Paused);
        if paused > 0 {
            return (RunStatus::Paused, format!("{paused} pausad{}", if paused == 1 { "" } else { "e" }));
        }
        (RunStatus::Idle, "Redo, väntar på uppdrag".into())
    }
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub user_name: Option<String>,
    pub last_closed: Option<i64>,
    pub patch_seen: Option<i64>,
    pub automation_paused: bool,
    pub roadmaps: HashMap<String,Result<jarvis_core::roadmap::Roadmap,String>>,
    pub assistant: Option<TeamView>,
    pub teams: Vec<TeamView>,
    pub accounts: Vec<Account>,
    pub templates: Vec<Template>,
    pub secrets: Vec<SecretInfo>,
    pub projects: Vec<Project>,
}

impl Snapshot {
    pub fn load(store: &Store, launched: &[String], quick_answering: &[String]) -> anyhow::Result<Snapshot> {
        let mut teams = vec![];
        let mut assistant = None;
        let mut roadmaps = HashMap::new();
        for team in store.workspaces()? {
            if let Some(result)=jarvis_core::roadmap::read(store,&team.id).transpose() {
                roadmaps.insert(team.id.clone(),result.map_err(|e|e.to_string()));
            }
            let members = store.members(&team.id)?;
            let runtime = members.iter().map(|m| (m.id.clone(), store.runtime(&m.id))).collect();
            let review_access = automatic::access(store, &team.id)?;
            let view = TeamView {
                chat_name: jarvis_core::assistant::chat_name(store, &team).to_owned(),
                tasks: store.tasks(&team.id)?.into(),
                messages: store.conversation_window(&team.id, 400)?.into(),
                seen_user: jarvis_core::receipts::Receipt::load(store, &team.id)?,
                logs: store.recent_logs(&team.id, 600)?.into(),
                perms: store.pending_permissions(Some(&team.id))?,
                inbox: store.inbox_counts(&team.id)?,
                launched: launched.contains(&team.id),
                quick_answering: quick_answering.contains(&team.id),
                review_tests: matches!(review_access, Access::Allowed(_)),
                review_access,
                lab_queued: store.get_meta(&format!("lab:queued:{}",team.id)).is_some(),
                lab_result: store.get_meta(&format!("lab_result:{}",team.id)),
                used_models: store.last_member_models(&team.id).unwrap_or_default(),
                members,
                runtime,
                team: Some(team),
            };
            if view.id() == jarvis_core::assistant::ID {
                assistant = Some(view);
            } else {
                teams.push(view);
            }
        }
        let mut templates = jarvis_core::templates::builtin_templates();
        templates.extend(store.custom_templates()?);
        Ok(Snapshot {
            user_name: store.get_meta("user_name"),
            last_closed: store.get_meta("last_closed").and_then(|s| s.parse().ok()),
            patch_seen: store.get_meta("patch_seen").and_then(|s| s.parse().ok()),
            roadmaps,
            automation_paused: jarvis_core::monitor::anton_paused(store)?,
            assistant,
            teams,
            accounts: store.accounts()?,
            templates,
            secrets: store.secrets()?,
            projects: store.projects()?,
        })
    }

    pub fn chats(&self) -> impl Iterator<Item = &TeamView> {
        self.assistant.iter().chain(self.teams.iter())
    }

    pub fn team(&self, id: &str) -> Option<&TeamView> {
        self.chats().find(|t| t.id() == id)
    }

    pub fn pending_total(&self) -> usize {
        self.chats().map(|t| t.perms.len()).sum()
    }

    pub fn any_busy(&self) -> bool {
        self.chats().any(|t| t.working() > 0 || t.quick_answering)
    }

    pub fn account(&self, id: &Option<String>) -> Option<&Account> {
        id.as_ref().and_then(|id| self.accounts.iter().find(|a| &a.id == id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_of_prefers_the_model_the_last_turn_ran_on() {
        let mut m = Member::new("t", "lead", true);
        m.model = "claude-opus-5-5".into();
        let mut tv = TeamView::default();
        assert_eq!(tv.model_of(&m), "claude-opus-5-5");
        tv.used_models.insert("lead".into(), last("claude", "haiku"));
        assert_eq!(tv.model_of(&m), "haiku");
        assert_eq!(tv.model_hover(&m), "haiku (inställd: claude-opus-5-5)");
    }

    #[test]
    fn model_of_ignores_a_stale_provider_or_model_change() {
        let mut m = Member::new("t", "lead", true);
        m.provider = Provider::Claude;
        m.model = "claude-sonnet-5-5".into();
        let mut tv = TeamView::default();
        // Provider switched away from Claude: old Claude turn row must not show.
        tv.used_models.insert("lead".into(), last("codex", "haiku"));
        assert_eq!(tv.model_of(&m), "claude-sonnet-5-5");
        // Claude configured model lowered from opus to sonnet: old opus row no longer fits.
        tv.used_models.insert("lead".into(), last("claude", "opus"));
        assert_eq!(tv.model_of(&m), "claude-sonnet-5-5");
        // A cheaper family still fits the configured sonnet and is shown.
        tv.used_models.insert("lead".into(), last("claude", "haiku"));
        assert_eq!(tv.model_of(&m), "haiku");
        // A legacy Pro setting now dispatches Flash on that same billing route.
        let mut dev = Member::new("t", "dev", false);
        dev.provider = Provider::OpenCode;
        dev.model = "deepseek/deepseek-v4-pro".into();
        tv.used_models.insert("dev".into(), last("opencode", "deepseek/deepseek-flash"));
        assert_eq!(tv.model_of(&dev), "deepseek/deepseek-flash");
        assert_eq!(tv.model_hover(&dev), "deepseek/deepseek-flash (inställd: deepseek/deepseek-v4-pro)");
        dev.model = jarvis_core::adaptive::FLASH.into();
        assert_eq!(tv.model_of(&dev), jarvis_core::adaptive::FLASH, "direct billing row is stale");
        // Gemini switched down to Low: a stale Neon High row must not show.
        let mut gem = Member::new("t", "gem", false);
        gem.provider = Provider::Antigravity;
        gem.model = "gemini-4-neon-low".into();
        tv.used_models.insert("gem".into(), last("antigravity", "gemini-4-neon-high"));
        assert_eq!(tv.model_of(&gem), "gemini-4-neon-low");
        // Hydrogen is a historical value. The current budget fallback is Neon Low.
        gem.model = "gemini-4-neon-high".into();
        tv.used_models.insert("gem".into(), last("antigravity", "gemini-4-hydrogen-low"));
        assert_eq!(tv.model_of(&gem), "gemini-4-neon-high");
        tv.used_models.insert("gem".into(), last("antigravity", "gemini-4-neon-low"));
        assert_eq!(tv.model_of(&gem), "gemini-4-neon-low");
    }

    #[test]
    fn model_badges_normalize_legacy_settings_even_without_a_current_turn() {
        let tv = TeamView::default();
        let mut m = Member::new("t", "dev", false);
        m.provider = Provider::OpenCode;
        m.model = "opencode-go/deepseek-v4-pro".into();
        assert_eq!(tv.model_of(&m), jarvis_core::adaptive::FLASH);
        assert!(tv.model_hover(&m).contains(&m.model));
        m.provider = Provider::Antigravity;
        m.model = "gemini-4-hydrogen-low".into();
        assert_eq!(tv.model_of(&m), "gemini-4-neon-low");
        assert!(tv.model_hover(&m).contains(&m.model));
    }

    fn last(provider: &str, model: &str) -> jarvis_core::store::LastTurnModel {
        jarvis_core::store::LastTurnModel { provider: provider.into(), model: model.into() }
    }
}
