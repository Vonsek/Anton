//! Domain types shared by the GUI, the supervisor and the MCP bridge.

use serde::{Deserialize, Serialize};

pub type Id = String;

pub fn new_id() -> Id {
    uuid::Uuid::new_v4().simple().to_string()[..12].to_string()
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Which agent CLI runs a member.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[default]
    Claude,
    Codex,
    OpenCode,
    /// Google Antigravity CLI (`agy`): Gemini 4 Neon, Hydrogen and Carbon.
    Antigravity,
}

impl Provider {
    pub const ALL: [Provider; 4] = [Provider::Claude, Provider::Codex, Provider::OpenCode, Provider::Antigravity];

    pub fn as_str(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Codex => "codex",
            Provider::OpenCode => "opencode",
            Provider::Antigravity => "antigravity",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Provider::Claude => "Claude Code",
            Provider::Codex => "Codex",
            Provider::OpenCode => "OpenCode",
            Provider::Antigravity => "Antigravity",
        }
    }

    /// Parses ids used by Anton and by Agent Teams AI member JSON (`providerId`).
    pub fn parse(s: &str) -> Option<Provider> {
        match s.trim().to_ascii_lowercase().as_str() {
            "claude" | "anthropic" | "claude-code" | "claude_code" | "" => Some(Provider::Claude),
            "codex" | "openai" | "codex-cli" => Some(Provider::Codex),
            "opencode" | "open-code" | "deepseek" | "openrouter" => Some(Provider::OpenCode),
            "antigravity" | "agy" | "gemini" | "google" => Some(Provider::Antigravity),
            _ => None,
        }
    }

    /// Suggested models for the picker. Free text is always allowed too.
    pub fn suggested_models(self) -> &'static [&'static str] {
        match self {
            Provider::Claude => &[
                OPUS,
                SONNET,
                "claude-haiku-5-5",
                "claude-fable-5-2",
                "claude-opus-5-5",
                "claude-sonnet-5-5",
                "opus",
                "sonnet",
                "haiku",
            ],
            Provider::Codex => &["gpt-6.3-astra", "gpt-6.3", "gpt-6.3-mini"],
            Provider::OpenCode => &[
                "deepseek/deepseek-flash",
                "opencode-go/deepseek-v4.1-flash",
                "opencode/deepseek-v4.1-flash-free",
                "openrouter/anthropic/claude-sonnet-5-6",
                "openrouter/anthropic/claude-sonnet-5-5",
            ],
            Provider::Antigravity => &[
                "gemini-4-neon-high",
                "gemini-4-neon-medium",
                "gemini-4-neon-xhigh",
                "gemini-4-neon-low",
            ],
        }
    }

    pub fn default_model(self) -> &'static str {
        self.suggested_models()[0]
    }
}

/// The strongest and the balanced current Claude models.
pub const OPUS: &str = "claude-opus-5-6";
pub const SONNET: &str = "claude-sonnet-5-6";

#[test]
fn current_claude_models_are_listed_with_opus_first() {
    let listed = Provider::Claude.suggested_models();
    for id in [OPUS, SONNET, "claude-haiku-5-5", "claude-fable-5-2"] {
        assert!(listed.contains(&id), "{id} is missing");
    }
    assert!(listed.contains(&"claude-opus-5-5"), "existing members still find their model");
    assert_eq!(Member::new("t", "new", false).model, OPUS);
    assert!(Provider::OpenCode.suggested_models().contains(&"openrouter/anthropic/claude-sonnet-5-6"));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    #[default]
    Default,
    Low,
    Medium,
    High,
    XHigh,
    Max,
}

impl Effort {
    pub const ALL: [Effort; 6] = [
        Effort::Default,
        Effort::Low,
        Effort::Medium,
        Effort::High,
        Effort::XHigh,
        Effort::Max,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Effort::Default => "default",
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::XHigh => "xhigh",
            Effort::Max => "max",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Effort::Default => "Modellens val",
            Effort::Low => "Låg",
            Effort::Medium => "Medel",
            Effort::High => "Hög",
            Effort::XHigh => "Extra hög",
            Effort::Max => "Max",
        }
    }

    pub fn parse(s: &str) -> Effort {
        match s.trim().to_ascii_lowercase().as_str() {
            "low" | "minimal" => Effort::Low,
            "medium" | "med" => Effort::Medium,
            "high" => Effort::High,
            "xhigh" | "x-high" | "extra-high" => Effort::XHigh,
            "max" | "maximum" => Effort::Max,
            _ => Effort::Default,
        }
    }

    /// Value passed to Codex's `model_reasoning_effort` (it has no "max").
    pub fn codex_value(self) -> Option<&'static str> {
        match self {
            Effort::Default => None,
            Effort::Low => Some("low"),
            Effort::Medium => Some("medium"),
            Effort::High => Some("high"),
            Effort::XHigh | Effort::Max => Some("xhigh"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    /// Anton decides itself by its built-in rules; the owner is never asked.
    #[default]
    Auto,
    /// Every risky tool call waits for the user to approve or deny it.
    Ask,
    /// File edits are fine, other risky actions are asked about.
    AcceptEdits,
    /// The agent may do anything without asking.
    Full,
}

impl PermissionMode {
    pub const ALL: [PermissionMode; 4] =
        [PermissionMode::Auto, PermissionMode::Ask, PermissionMode::AcceptEdits, PermissionMode::Full];

    pub fn as_str(self) -> &'static str {
        match self {
            PermissionMode::Auto => "auto",
            PermissionMode::Ask => "ask",
            PermissionMode::AcceptEdits => "accept_edits",
            PermissionMode::Full => "full",
        }
    }

    pub fn parse(s: &str) -> PermissionMode {
        match s {
            "accept_edits" => PermissionMode::AcceptEdits,
            "auto" => PermissionMode::Auto,
            "full" => PermissionMode::Full,
            _ => PermissionMode::Ask,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PermissionMode::Auto => "Anton bestämmer",
            PermissionMode::Ask => "Fråga mig",
            PermissionMode::AcceptEdits => "Tillåt redigeringar",
            PermissionMode::Full => "Tillåt allt",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            PermissionMode::Auto => "Agenterna jobbar utan att fråga dig. Anton stoppar själv det som inte går att ångra, som att radera hela diskar, tvinga-pusha main eller läsa nycklar.",
            PermissionMode::Ask => "Agenterna frågar innan de kör kommandon eller ändrar filer.",
            PermissionMode::AcceptEdits => {
                "Agenterna får ändra filer i projektet, men frågar innan andra kommandon."
            }
            PermissionMode::Full => "Agenterna gör allt utan att fråga. Använd bara i projekt du litar på.",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Account {
    pub id: Id,
    pub name: String,
    pub provider: Provider,
    /// Config folder handed to the CLI (CLAUDE_CONFIG_DIR / CODEX_HOME / XDG_DATA_HOME).
    pub config_dir: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Member {
    pub id: Id,
    pub team_id: Id,
    pub name: String,
    pub is_lead: bool,
    pub prompt: String,
    pub provider: Provider,
    pub model: String,
    pub effort: Effort,
    pub account_id: Option<Id>,
    pub worktree: bool,
    pub position: i64,
}

impl Member {
    pub fn new(team_id: &str, name: &str, is_lead: bool) -> Member {
        Member {
            id: new_id(),
            team_id: team_id.to_string(),
            name: name.to_string(),
            is_lead,
            prompt: String::new(),
            provider: Provider::Claude,
            model: Provider::Claude.default_model().to_string(),
            effort: Effort::Default,
            account_id: None,
            worktree: false,
            position: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Team {
    pub id: Id,
    pub name: String,
    pub description: String,
    pub project_path: String,
    pub permission_mode: PermissionMode,
    /// Run agents without the user's own plugins, hooks and MCP servers.
    pub isolate_plugins: bool,
    pub created_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    /// Team not launched.
    #[default]
    Offline,
    /// Process is starting a turn.
    Starting,
    /// Process is running a turn.
    Working,
    /// Launched, waiting for messages.
    Idle,
    /// Waiting for the user to approve a tool call.
    NeedsApproval,
    /// Paused automatically (too many wake-ups) or by the user.
    Paused,
    /// The last turn failed.
    Error,
}

impl RunStatus {
    /// Waits for the owner or for a new message from the owner.
    pub fn halted(self) -> bool {
        matches!(self, RunStatus::Paused | RunStatus::Error)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            RunStatus::Offline => "offline",
            RunStatus::Starting => "starting",
            RunStatus::Working => "working",
            RunStatus::Idle => "idle",
            RunStatus::NeedsApproval => "needs_approval",
            RunStatus::Paused => "paused",
            RunStatus::Error => "error",
        }
    }

    pub fn parse(s: &str) -> RunStatus {
        match s {
            "starting" => RunStatus::Starting,
            "working" => RunStatus::Working,
            "idle" => RunStatus::Idle,
            "needs_approval" => RunStatus::NeedsApproval,
            "paused" => RunStatus::Paused,
            "error" => RunStatus::Error,
            _ => RunStatus::Offline,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            RunStatus::Offline => "Avstängd",
            RunStatus::Starting => "Startar",
            RunStatus::Working => "Jobbar",
            RunStatus::Idle => "Redo",
            RunStatus::NeedsApproval => "Väntar på ditt OK",
            RunStatus::Paused => "Pausad",
            RunStatus::Error => "Fel",
        }
    }

    pub fn is_busy(self) -> bool {
        matches!(self, RunStatus::Starting | RunStatus::Working | RunStatus::NeedsApproval)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct MemberRuntime {
    pub member_id: Id,
    pub status: RunStatus,
    pub session_id: Option<String>,
    pub pid: Option<u32>,
    /// One line of what the agent is doing right now.
    pub activity: String,
    pub last_error: Option<String>,
    pub turns: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cost_usd: f64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    #[default]
    Todo,
    InProgress,
    Review,
    Done,
}

impl TaskStatus {
    pub const ALL: [TaskStatus; 4] =
        [TaskStatus::Todo, TaskStatus::InProgress, TaskStatus::Review, TaskStatus::Done];

    pub fn as_str(self) -> &'static str {
        match self {
            TaskStatus::Todo => "todo",
            TaskStatus::InProgress => "in_progress",
            TaskStatus::Review => "review",
            TaskStatus::Done => "done",
        }
    }

    pub fn parse(s: &str) -> Option<TaskStatus> {
        match s.trim().to_ascii_lowercase().replace([' ', '-'], "_").as_str() {
            "todo" | "pending" | "open" => Some(TaskStatus::Todo),
            "in_progress" | "doing" | "started" | "active" => Some(TaskStatus::InProgress),
            "review" | "in_review" => Some(TaskStatus::Review),
            "done" | "completed" | "complete" | "approved" => Some(TaskStatus::Done),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TaskStatus::Todo => "Att göra",
            TaskStatus::InProgress => "Pågår",
            TaskStatus::Review => "Granskning",
            TaskStatus::Done => "Klart",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub id: Id,
    pub team_id: Id,
    pub number: i64,
    pub title: String,
    pub description: String,
    pub status: TaskStatus,
    pub assignee: Option<String>,
    pub created_by: String,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default)]
    pub checkout_by: Option<String>,
    #[serde(default)]
    pub checkout_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskComment {
    pub id: Id,
    pub task_id: Id,
    pub author: String,
    pub text: String,
    pub created_at: i64,
}

pub const USER: &str = "user";
pub const EVERYONE: &str = "team";

/// A chat message. `to` is a member name, `user`, or `team` (group chat).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub id: Id,
    pub team_id: Id,
    pub from: String,
    pub to: String,
    pub text: String,
    pub created_at: i64,
}

impl Message {
    pub fn is_group(&self) -> bool {
        self.to == EVERYONE
    }

    /// Which conversation the message belongs to, seen from the user.
    /// Group chat is `team`; direct chats are keyed by the agent's name.
    pub fn conversation(&self) -> String {
        if self.is_group() {
            EVERYONE.to_string()
        } else if self.from == USER {
            self.to.clone()
        } else if self.to == USER {
            self.from.clone()
        } else {
            // Agent to agent: shown in the group stream as internal traffic.
            EVERYONE.to_string()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogKind {
    Text,
    Thinking,
    Tool,
    ToolResult,
    System,
    Error,
    Stderr,
}

impl LogKind {
    pub fn as_str(self) -> &'static str {
        match self {
            LogKind::Text => "text",
            LogKind::Thinking => "thinking",
            LogKind::Tool => "tool",
            LogKind::ToolResult => "tool_result",
            LogKind::System => "system",
            LogKind::Error => "error",
            LogKind::Stderr => "stderr",
        }
    }

    pub fn parse(s: &str) -> LogKind {
        match s {
            "thinking" => LogKind::Thinking,
            "tool" => LogKind::Tool,
            "tool_result" => LogKind::ToolResult,
            "system" => LogKind::System,
            "error" => LogKind::Error,
            "stderr" => LogKind::Stderr,
            _ => LogKind::Text,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogEntry {
    pub id: i64,
    pub team_id: Id,
    pub member: String,
    pub kind: LogKind,
    pub text: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionState {
    Pending,
    Allowed,
    Denied,
    Expired,
}

impl PermissionState {
    pub fn as_str(self) -> &'static str {
        match self {
            PermissionState::Pending => "pending",
            PermissionState::Allowed => "allowed",
            PermissionState::Denied => "denied",
            PermissionState::Expired => "expired",
        }
    }
    pub fn parse(s: &str) -> PermissionState {
        match s {
            "allowed" => PermissionState::Allowed,
            "denied" => PermissionState::Denied,
            "expired" => PermissionState::Expired,
            _ => PermissionState::Pending,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PermissionRequest {
    pub id: Id,
    pub team_id: Id,
    pub member: String,
    pub tool: String,
    pub input: String,
    pub state: PermissionState,
    pub reason: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Template {
    pub id: Id,
    pub name: String,
    pub description: String,
    pub builtin: bool,
    pub lead_prompt: String,
    pub members: Vec<crate::portable::PortableMember>,
}

/// An API key as the UI sees it: never the value, only a mask.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SecretInfo {
    pub id: Id,
    pub name: String,
    pub masked: String,
    pub share: bool,
    pub source: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub path: String,
    pub name: String,
    pub last_used: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_parse_accepts_agent_teams_ids() {
        assert_eq!(Provider::parse("anthropic"), Some(Provider::Claude));
        assert_eq!(Provider::parse(""), Some(Provider::Claude));
        assert_eq!(Provider::parse("codex"), Some(Provider::Codex));
        assert_eq!(Provider::parse("OpenCode"), Some(Provider::OpenCode));
        assert_eq!(Provider::parse("antigravity"), Some(Provider::Antigravity));
        assert_eq!(Provider::parse("cursor"), None);
    }

    #[test]
    fn effort_round_trip() {
        for e in Effort::ALL {
            assert_eq!(Effort::parse(e.as_str()), e);
        }
        assert_eq!(Effort::Max.codex_value(), Some("xhigh"));
    }

    #[test]
    fn task_status_aliases() {
        assert_eq!(TaskStatus::parse("in progress"), Some(TaskStatus::InProgress));
        assert_eq!(TaskStatus::parse("completed"), Some(TaskStatus::Done));
        assert_eq!(TaskStatus::parse("bogus"), None);
    }

    #[test]
    fn conversation_keys() {
        let m = |from: &str, to: &str| Message {
            id: "x".into(),
            team_id: "t".into(),
            from: from.into(),
            to: to.into(),
            text: String::new(),
            created_at: 0,
        };
        assert_eq!(m("user", "team").conversation(), "team");
        assert_eq!(m("user", "dev").conversation(), "dev");
        assert_eq!(m("dev", "user").conversation(), "dev");
        assert_eq!(m("dev", "qa").conversation(), "team");
    }
}
