//! Rule-based model and effort router: picks a tier (0–4) from the incoming messages of a
//! turn and downgrades effort (and Claude Code model alias on fresh sessions) to save weekly
//! limits without ever making a model call to pick a model.

use crate::model::{Effort, Member, Message, Provider, USER};
use crate::prefs::UsageMode;

/// Complexity tier 0..=4 for one agent turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Tier(pub u8);

impl Tier {
    pub const T0: Tier = Tier(0);
    pub const T1: Tier = Tier(1);
    pub const T2: Tier = Tier(2);
    pub const T3: Tier = Tier(3);
    pub const T4: Tier = Tier(4);

    pub fn level(self) -> u8 {
        self.0.min(4)
    }

    pub fn bump(self, delta: i8) -> Tier {
        Tier((self.level() as i8 + delta).clamp(0, 4) as u8)
    }
}

/// True when a short single message from the owner is a bare go-ahead ("ja", "ok", "kör", "yes")
/// that often approves and kicks off important work.
fn is_user_approval(msgs: &[Message]) -> bool {
    if msgs.len() != 1 || msgs[0].from != USER {
        return false;
    }
    let clean: String = msgs[0]
        .text
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() || c.is_whitespace() { c } else { ' ' })
        .collect();
    let norm = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    matches!(
        norm.as_str(),
        "ja" | "ok" | "okej" | "kör" | "kör på" | "gör det" | "yes" | "go" | "go ahead" | "do it" | "approved" | "godkänd" | "ja kör" | "ok kör"
    )
}

/// Classifies the incoming inbox messages for a turn into tier 0–4 using pure rules.
pub fn classify(msgs: &[Message]) -> Tier {
    if msgs.is_empty() {
        return Tier::T1;
    }
    if is_user_approval(msgs) {
        return Tier::T2;
    }
    let combined: String = msgs.iter().map(|m| m.text.trim()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
    if combined.is_empty() {
        return Tier::T0;
    }
    let lower = combined.to_lowercase();
    let chars = combined.chars().count();

    // Explicit maximum / deep-work keywords (Swedish + English).
    // Plain "max" (e.g. "max 5 rader") does NOT force T4; require explicit max-mode phrasing.
    const MAX_PHRASES: &[&str] = &[
        "kör max", "max effort", "max kvalitet", "max kraft", "full kraft", "maximal", "maximalt",
        "noggrant", "thorough", "thoroughly", "deep dive", "djupanalys", "kritisk", "critical",
        "omfattande", "fullständig", "hela systemet", "hela kodbasen", "entire codebase",
    ];

    // Complex engineering / architecture / review / debugging keywords (Swedish + English).
    const HIGH_PHRASES: &[&str] = &[
        "fixa bugg", "fix bug", "fixa fel", "arkitektur", "architecture", "refaktor", "refactor",
        "review", "re-review", "granska", "must-fix", "must fix", "felsök", "debug", "säkerhet",
        "security", "prestanda", "performance", "optimera", "optimize", "redesign", "ombyggnad",
        "migrera", "migration", "pull request", "overhaul",
    ];
    const HIGH_WORDS: &[&str] = &["bugg", "buggen", "bug", "bugs", "crash", "krasch", "race", "deadlock"];

    // Task / handover signals from teammates or GitHub.
    const HANDOVER_PHRASES: &[&str] = &[
        "assigned task #", "task #", "uppgift #", "ready for review", "handover", "överlämning",
        "new or updated on github", "pr #", "issue #", "implementera", "implement",
    ];

    // Simple acknowledgements / status / short requests (Swedish + English).
    // Applied ONLY to short single messages (<= 80 chars) so longer work is never downgraded.
    const DOWN_PHRASES: &[&str] = &[
        "vad gör", "hur går det", "vilka uppgifter", "vad är kvar", "klockan", "status",
        "sammanfatta kort", "short summary", "looks good", "ser bra ut",
    ];
    const DOWN_WORDS: &[&str] = &[
        "kort", "tack", "toppen", "bra", "klart", "thanks", "short", "brief", "lgtm", "ping",
    ];

    let has_max = has_any_phrase(&lower, MAX_PHRASES);
    let has_high = has_any_phrase(&lower, HIGH_PHRASES) || has_any_word(&lower, HIGH_WORDS);
    let has_handover = has_any_phrase(&lower, HANDOVER_PHRASES);
    let is_short_single = msgs.len() == 1 && chars <= 80;
    let has_down = is_short_single && (has_any_phrase(&lower, DOWN_PHRASES) || has_any_word(&lower, DOWN_WORDS));

    // Baseline tier from length and batch size.
    let mut tier: u8 = if is_short_single {
        1
    } else if chars <= 700 && msgs.len() < 3 {
        2
    } else {
        3
    };

    if has_handover {
        tier = tier.max(2);
    }
    if has_high {
        tier = tier.max(3);
    }
    if has_max {
        tier = 4;
    }
    if chars > 2500 {
        tier = (tier + 1).min(4);
    }

    // Down-signals apply only to short single messages with no high/max/handover signal.
    if has_down && !has_high && !has_max && !has_handover {
        if chars <= 40 {
            tier = 0;
        } else {
            tier = tier.min(1);
        }
    }

    Tier(tier.min(4))
}

/// Like [`classify`], preserving at least `prev_tier` on bare user approvals ("ja", "ok", "kör")
/// and bumping by +1 when the agent's previous turn failed.
pub fn classify_turn(msgs: &[Message], prev_failed: bool, prev_tier: Option<Tier>) -> Tier {
    let mut tier = classify(msgs);
    if is_user_approval(msgs) {
        if let Some(prev) = prev_tier {
            tier = tier.max(prev);
        }
    }
    if prev_failed {
        tier = tier.bump(1);
    }
    tier
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ClaudeFamily {
    Haiku = 1,
    Sonnet = 2,
    Opus = 3,
}

impl ClaudeFamily {
    fn detect(model: &str) -> Option<Self> {
        let m = model.trim().to_ascii_lowercase();
        if m.is_empty() {
            return None;
        }
        if m == "haiku" || m.contains("haiku") {
            Some(Self::Haiku)
        } else if m == "sonnet" || m.contains("sonnet") {
            Some(Self::Sonnet)
        } else if m == "opus" || m.contains("opus") || m.contains("fable") {
            Some(Self::Opus)
        } else {
            None
        }
    }

    fn alias(self) -> &'static str {
        match self {
            Self::Haiku => "haiku",
            Self::Sonnet => "sonnet",
            Self::Opus => "opus",
        }
    }
}

fn effort_rank(e: Effort) -> u8 {
    match e {
        Effort::Low => 1,
        Effort::Medium => 2,
        Effort::High => 3,
        Effort::XHigh => 4,
        Effort::Max => 5,
        Effort::Default => 2,
    }
}

fn clamp_effort(provider: Provider, wanted: Effort, ceiling: Effort) -> Effort {
    if ceiling == Effort::Default {
        // When no effort was set on the member: lighter turns get Low/Medium on Claude and
        // Codex, heavy turns keep the CLI's own default (no flag, which may be above Medium),
        // and OpenCode and Antigravity never get an extra flag.
        return match provider {
            Provider::Claude | Provider::Codex => match wanted {
                Effort::Low => Effort::Low,
                Effort::Medium => Effort::Medium,
                _ => Effort::Default,
            },
            Provider::OpenCode | Provider::Antigravity => Effort::Default,
        };
    }
    if effort_rank(wanted) <= effort_rank(ceiling) {
        wanted
    } else {
        ceiling
    }
}

/// An effort the owner set for his own assistant is used as it is: how hard a question is cannot be told from its
/// length. Without one, a short message gets no less thought and a hard request gets more.
fn direct_effort(tier: Tier, member: &Member) -> Effort {
    match (member.provider, member.effort) {
        (Provider::Claude | Provider::Codex, Effort::Default) => match tier.level() {
            4 => Effort::XHigh,
            3 => Effort::High,
            _ => Effort::Default,
        },
        (_, set) => set,
    }
}

/// Picks `(optional_model_override, effort)` for a turn.
/// - `UsageMode::Max` always keeps the member's configured model (`None`) and effort.
/// - `UsageMode::Eco` always uses the lowest effort (`Low`, clamped) and the cheapest model
///   for Claude (`haiku`) and Antigravity (`gemini-4-neon-low`).
/// - `UsageMode::Balanced` scales effort (`Low`/`Medium`/`High`/`Max`) by tier.
/// - Model routing never exceeds the configured model:
///   - Claude maps `haiku`/`sonnet`/`opus` within the configured family ceiling.
///   - Codex keeps the model the owner set on the member: ChatGPT-account Codex only
///     guarantees that model (`gpt-6.3-astra` or whatever is configured), so the router
///     never substitutes `gpt-6.3` or `gpt-6.3-mini`.
///   - Antigravity maps light turns to `gemini-4-neon-low`, medium to
///     `gemini-4-neon-medium`, hard keeps configured.
///   - OpenCode keeps its configured model.
/// - The owner's direct assistant keeps its configured model and effort in `Balanced` (see `direct_effort`).
pub fn route(tier: Tier, mode: UsageMode, member: &Member) -> (Option<String>, Effort) {
    if mode == UsageMode::Max {
        return (None, member.effort);
    }

    if mode == UsageMode::Balanced && crate::memory::private::direct(member) {
        return (None, direct_effort(tier, member));
    }

    let wanted_effort = match mode {
        UsageMode::Eco => Effort::Low,
        UsageMode::Balanced => match tier.level() {
            0 | 1 => Effort::Low,
            2 => Effort::Medium,
            3 => Effort::High,
            _ => Effort::Max,
        },
        UsageMode::Max => member.effort,
    };
    let effort = clamp_effort(member.provider, wanted_effort, member.effort);

    let model_override = if member.provider == Provider::Claude {
        ClaudeFamily::detect(&member.model).and_then(|configured| {
            let wanted = match mode {
                UsageMode::Eco => ClaudeFamily::Haiku,
                UsageMode::Balanced => match tier.level() {
                    0 | 1 => ClaudeFamily::Haiku,
                    2 => ClaudeFamily::Sonnet,
                    _ => ClaudeFamily::Opus,
                },
                UsageMode::Max => configured,
            };
            let chosen = wanted.min(configured);
            if chosen < configured {
                Some(chosen.alias().to_string())
            } else {
                None
            }
        })
    } else {
        provider_model_override(member.provider, &member.model, tier, mode)
    };

    (model_override, effort)
}

/// Ordered by effort. Historical slugs are accepted only as saved settings.
const NEON_MODELS: &[&str] = &[
    "gemini-4-neon-low",
    "gemini-4-neon-medium",
    "gemini-4-neon-high",
    "gemini-4-neon-xhigh",
];

fn neon_rank(model: &str) -> Option<usize> {
    NEON_MODELS.iter().position(|id| id.eq_ignore_ascii_case(model.trim()))
}

fn configured_neon_rank(model: &str) -> Option<usize> {
    neon_rank(model).or_else(|| {
        let legacy = model.trim().to_ascii_lowercase();
        match legacy.as_str() {
            "gemini-pro-orchestrator-neon" => Some(NEON_MODELS.len() - 1),
            "gemini-4-hydrogen-low" | "gemini-4-hydrogen-medium" | "gemini-4-hydrogen-high"
            | "gemini-4-carbon-high" => neon_rank(crate::adaptive::neon_id(&legacy, Effort::Default)),
            _ => None,
        }
    })
}

/// Keep the configured ceiling for heavy jobs. Codex and OpenCode keep their
/// configured account and model, with Flash normalization at dispatch.
fn provider_model_override(provider: Provider, configured: &str, tier: Tier, mode: UsageMode) -> Option<String> {
    if provider != Provider::Antigravity {
        return None;
    }
    let target = match (mode, tier.level()) {
        (UsageMode::Eco, _) | (UsageMode::Balanced, 0 | 1) => 0,
        (UsageMode::Balanced, 2) => 1,
        _ => return None,
    };
    (target < configured_neon_rank(configured)?).then(|| NEON_MODELS[target].to_owned())
}

/// Whether a resumed session keeps its pinned model name: only when the routed
/// model is the same Claude family and version, or the exact same non-Claude model, so every
/// tier and every configured-model change really switches.
pub fn keep_pinned(pinned: &str, candidate: &str) -> bool {
    match (ClaudeFamily::detect(pinned), ClaudeFamily::detect(candidate)) {
        // Two full IDs name exact versions, so a newer one the owner picked must win.
        (Some(p), Some(c)) => p == c
            && (pinned.eq_ignore_ascii_case(candidate) || !pinned.contains("claude-") || !candidate.contains("claude-")),
        _ => pinned == candidate,
    }
}

/// True when a recorded `used` model still fits `configured` for `provider`:
/// either the same model, or a cheaper model the router/budget guard may pick
/// from the same family.
pub fn used_model_fits(provider: Provider, configured: &str, used: &str) -> bool {
    let used = used.trim();
    let configured = configured.trim();
    if used.is_empty() || configured.is_empty() {
        return false;
    }
    match provider {
        Provider::OpenCode => crate::adaptive::flash_only(configured)
            .is_ok_and(|normalized| normalized.eq_ignore_ascii_case(used)),
        Provider::Antigravity => configured_neon_rank(configured).zip(neon_rank(used))
            .is_some_and(|(ceiling, actual)| actual <= ceiling),
        Provider::Claude if !used.eq_ignore_ascii_case(configured) => {
            match (ClaudeFamily::detect(configured), ClaudeFamily::detect(used)) {
                (Some(c), Some(u)) => u <= c,
                _ => false,
            }
        }
        Provider::Claude | Provider::Codex => used.eq_ignore_ascii_case(configured),
    }
}

/// One concise Swedish log line describing what the router chose for a turn.
pub fn log_line(mode: UsageMode, tier: Tier, model: &str, effort: Effort) -> String {
    let m = if model.trim().is_empty() { "standard" } else { model.trim() };
    format!("{}: nivå {} → {}, {}", mode.label(), tier.level(), m, effort.as_str())
}

fn has_any_phrase(lower: &str, phrases: &[&str]) -> bool {
    phrases.iter().any(|p| lower.contains(p))
}

fn has_any_word(lower: &str, words: &[&str]) -> bool {
    words.iter().any(|w| contains_word(lower, w))
}

fn contains_word(haystack: &str, word: &str) -> bool {
    let mut start = 0;
    while let Some(rel) = haystack[start..].find(word) {
        let idx = start + rel;
        let end = idx + word.len();
        let before_ok = haystack[..idx].chars().next_back().map(|c| !c.is_alphanumeric()).unwrap_or(true);
        let after_ok = haystack[end..].chars().next().map(|c| !c.is_alphanumeric()).unwrap_or(true);
        if before_ok && after_ok {
            return true;
        }
        start = end;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(text: &str) -> Message {
        Message { id: "m".into(), team_id: "t".into(), from: USER.into(), to: "lead".into(), text: text.into(), created_at: 0 }
    }

    fn peer_msg(from: &str, text: &str) -> Message {
        Message { id: "m".into(), team_id: "t".into(), from: from.into(), to: "lead".into(), text: text.into(), created_at: 0 }
    }

    fn member(provider: Provider, model: &str, effort: Effort) -> Member {
        let mut m = Member::new("t", "dev", false);
        m.provider = provider;
        m.model = model.into();
        m.effort = effort;
        m
    }

    #[test]
    fn direct_assistant_keeps_the_owners_model_on_short_messages() {
        use crate::supervisor::{route_turn, Budget};
        let turn = |provider, model: &str, effort, mode, budget, text: &str, pinned: Option<&str>| {
            let mut me = Member::new(crate::assistant::ID, crate::assistant::NAME, false);
            (me.provider, me.model, me.effort) = (provider, model.into(), effort);
            let prefs = crate::prefs::Prefs { usage_mode: mode, ..std::default::Default::default() };
            let (_, model, effort) = route_turn(&prefs, budget, "Anton", &me, &[msg(text)], false, None, pinned.is_some(), pinned).unwrap();
            (model, effort)
        };
        use {Effort::*, Provider::*, UsageMode::*};
        let opus = crate::model::OPUS;
        let (short, medium, hard, max) = ("tack!", "Uppgift #5: uppdatera texten", "Fixa bugg i exporten", "Granska allt noggrant");
        for text in [short, medium, hard, max] {
            for pinned in [None, Some("haiku"), Some(opus)] {
                assert_eq!(turn(Claude, opus, Default, Balanced, Budget::Fine, text, pinned).0, opus, "{text}");
            }
            assert_eq!(turn(Antigravity, "gemini-4-neon-high", High, Balanced, Budget::Fine, text, None).0, "gemini-4-neon-high");
        }
        // The model's own level stays for ordinary messages, and hard ones get more.
        assert_eq!(turn(Claude, opus, Default, Balanced, Budget::Fine, short, None).1, Default);
        assert_eq!(turn(Claude, opus, Default, Balanced, Budget::Fine, hard, None).1, High);
        assert_eq!(turn(Codex, "gpt-6.3-astra", Default, Balanced, Budget::Fine, max, None).1, XHigh);
        assert_eq!(turn(OpenCode, "deepseek/deepseek-flash", Default, Balanced, Budget::Fine, max, None).1, Default);
        // A level the owner picked is what he gets, on every kind of message.
        for text in [short, medium, hard, max, "Ska vi sälja eller hyra ut lägenheten?"] {
            for (provider, model) in [(Claude, opus), (Codex, "gpt-6.3-astra"), (OpenCode, "deepseek/deepseek-flash")] {
                for level in [Low, High, Effort::Max] {
                    assert_eq!(turn(provider, model, level, Balanced, Budget::Fine, text, None).1, level, "{text}");
                }
            }
        }
        // Saving is the owner's own choice, and a tight budget goes one step down, never two.
        assert_eq!(turn(Claude, opus, High, Eco, Budget::Fine, hard, None), ("haiku".into(), Low));
        assert_eq!(turn(Claude, opus, High, Balanced, Budget::Tight, short, None).0, crate::model::SONNET);
    }

    #[test]
    fn classifies_swedish_and_english_messages() {
        // Simple short down-signals.
        assert_eq!(classify(&[msg("status?")]), Tier::T0);
        assert_eq!(classify(&[msg("tack!")]), Tier::T0);
        assert_eq!(classify(&[msg("Ge mig en kort status på morgonens läge tack")]), Tier::T1);

        // Bare approvals from owner ("ja", "ok", "kör", "yes") get at least T2 (or previous tier).
        for approval in ["ja", "ok", "kör", "yes", "Ja!", "ok."] {
            assert!(classify(&[msg(approval)]) >= Tier::T2, "owner approval '{approval}' must be >= T2");
        }
        assert_eq!(classify_turn(&[msg("ja")], false, Some(Tier::T3)), Tier::T3, "approval keeps higher previous tier");
        assert_eq!(classify_turn(&[msg("ok")], false, Some(Tier::T1)), Tier::T2, "approval floors at T2");

        // Long implementation request containing "bra" must NOT be downgraded by down-words.
        let long_req = "Det här ser bra ut som bas, men nu behöver vi bygga stöd för att spara valda filter per projekt i databasen och ladda dem när appen öppnas.";
        assert!(classify(&[msg(long_req)]) >= Tier::T2, "long text containing 'bra' must be >= T2");

        // Multi-message batch containing a down-word must NOT be downgraded to T0/T1.
        assert!(classify(&[peer_msg("dev", "tack"), peer_msg("dev", "ny ändring klar")]).level() >= 2);

        // Plain "max" (e.g. "max 5 rader") must NOT force T4.
        assert!(classify(&[msg("Visa max 5 rader i listan och lägg till en knapp för resten")]).level() < 4);

        // Task handover -> at least T2.
        assert_eq!(classify(&[msg("I assigned task #12 to you: Model router")]), Tier::T2);
        assert_eq!(classify(&[msg("Uppgift #5: uppdatera inställningar")]), Tier::T2);

        // Hard engineering / review keywords in both Swedish and English -> T3.
        assert_eq!(classify(&[msg("Fixa bugg i röstinspelningen")]), Tier::T3);
        assert_eq!(classify(&[msg("Gör en refaktor av chatten")]), Tier::T3);
        assert_eq!(classify(&[msg("Review av commit 123456")]), Tier::T3);
        assert_eq!(classify(&[msg("Planera arkitektur för synkronisering")]), Tier::T3);

        // Explicit max-mode phrasing / thorough -> T4.
        assert_eq!(classify(&[msg("Granska säkerheten noggrant innan release")]), Tier::T4);
        assert_eq!(classify(&[msg("Kör max på detta problem")]), Tier::T4);
        assert_eq!(classify(&[msg("Use max effort to solve this race condition")]), Tier::T4);

        // Bump after a failed previous turn.
        assert_eq!(classify_turn(&[msg("I assigned task #12 to you: Model router")], false, None), Tier::T2);
        assert_eq!(classify_turn(&[msg("I assigned task #12 to you: Model router")], true, None), Tier::T3);
        assert_eq!(classify_turn(&[msg("kör max")], true, None), Tier::T4, "clamps at 4");
    }

    #[test]
    fn route_clamps_and_never_exceeds_configured_model_or_effort() {
        let opus_high = member(Provider::Claude, "claude-opus-5-5", Effort::High);
        assert_eq!(route(Tier::T0, UsageMode::Balanced, &opus_high), (Some("haiku".into()), Effort::Low));
        assert_eq!(route(Tier::T1, UsageMode::Balanced, &opus_high), (Some("haiku".into()), Effort::Low));
        assert_eq!(route(Tier::T2, UsageMode::Balanced, &opus_high), (Some("sonnet".into()), Effort::Medium));
        assert_eq!(route(Tier::T3, UsageMode::Balanced, &opus_high), (None, Effort::High));
        assert_eq!(route(Tier::T4, UsageMode::Balanced, &opus_high), (None, Effort::High), "never exceeds configured High effort");

        // Sonnet/Medium ceiling: never upgrades to opus or High.
        let sonnet_med = member(Provider::Claude, "claude-sonnet-5-5", Effort::Medium);
        assert_eq!(route(Tier::T1, UsageMode::Balanced, &sonnet_med), (Some("haiku".into()), Effort::Low));
        assert_eq!(route(Tier::T2, UsageMode::Balanced, &sonnet_med), (None, Effort::Medium));
        assert_eq!(route(Tier::T4, UsageMode::Balanced, &sonnet_med), (None, Effort::Medium));

        // Haiku/Low ceiling: stays haiku/Low on every tier.
        let haiku_low = member(Provider::Claude, "haiku", Effort::Low);
        assert_eq!(route(Tier::T4, UsageMode::Balanced, &haiku_low), (None, Effort::Low));

        // Default ceiling: Claude and Codex route Low/Medium only (never above Medium);
        // OpenCode and Antigravity keep Default (no extra effort flag).
        let claude_def = member(Provider::Claude, "claude-opus-5-5", Effort::Default);
        assert_eq!(route(Tier::T1, UsageMode::Balanced, &claude_def), (Some("haiku".into()), Effort::Low));
        assert_eq!(route(Tier::T2, UsageMode::Balanced, &claude_def), (Some("sonnet".into()), Effort::Medium));
        assert_eq!(route(Tier::T4, UsageMode::Balanced, &claude_def), (None, Effort::Default), "a heavy turn keeps the CLI's own default effort");

        let codex_def = member(Provider::Codex, "gpt-6.3-astra", Effort::Default);
        assert_eq!(route(Tier::T1, UsageMode::Balanced, &codex_def), (None, Effort::Low), "Codex keeps the configured ChatGPT-account model");
        assert_eq!(route(Tier::T4, UsageMode::Balanced, &codex_def), (None, Effort::Default));

        let opencode_def = member(Provider::OpenCode, "deepseek/deepseek-flash", Effort::Default);
        assert_eq!(route(Tier::T1, UsageMode::Balanced, &opencode_def), (None, Effort::Default));
        assert_eq!(route(Tier::T4, UsageMode::Balanced, &opencode_def), (None, Effort::Default));
        assert_eq!(route(Tier::T1, UsageMode::Eco, &opencode_def), (None, Effort::Default));

        let agy_def = member(Provider::Antigravity, "gemini-4-neon-high", Effort::Default);
        assert_eq!(route(Tier::T1, UsageMode::Balanced, &agy_def), (Some("gemini-4-neon-low".into()), Effort::Default));
        assert_eq!(route(Tier::T4, UsageMode::Balanced, &agy_def), (None, Effort::Default));
        assert_eq!(route(Tier::T1, UsageMode::Eco, &agy_def), (Some("gemini-4-neon-low".into()), Effort::Default));
    }

    #[test]
    fn codex_keeps_the_configured_chatgpt_model_on_every_tier() {
        // ChatGPT-account Codex only guarantees the model the owner set on the member
        // (for example gpt-6.3-astra). Never route it to gpt-6.3 or gpt-6.3-mini.
        for configured in ["gpt-6.3-astra", "gpt-6.3", "gpt-6.3-mini", "gpt-custom-local"] {
            let m = member(Provider::Codex, configured, Effort::Medium);
            for t in [Tier::T0, Tier::T1, Tier::T2, Tier::T3, Tier::T4] {
                for mode in [UsageMode::Eco, UsageMode::Balanced, UsageMode::Max] {
                    let (model, _) = route(t, mode, &m);
                    assert_eq!(model, None, "Codex must keep configured {configured} on {t:?}/{mode:?}");
                }
            }
        }
    }

    #[test]
    fn neon_policy_budget_limits_model_and_effort_on_resumed_retries() {
        use crate::supervisor::{route_turn, Budget};
        let m = member(Provider::Antigravity, "gemini-4-neon-xhigh", Effort::XHigh);
        let mut prefs = crate::prefs::Prefs::default();
        for mode in [UsageMode::Balanced, UsageMode::Max] {
            prefs.usage_mode = mode;
            for pin in ["gemini-4-hydrogen-low", "gemini-4-neon-xhigh"] {
                let routed = |budget| route_turn(
                    &prefs, budget, "Product", &m, &[msg("yes")], true, Some(Tier::T3), true, Some(pin),
                ).unwrap();
                assert_eq!(routed(Budget::Fine), (Tier::T4, m.model.clone(), Effort::XHigh));
                let tight = routed(Budget::Tight);
                assert_eq!(tight, (Tier::T4, "gemini-4-neon-low".into(), Effort::Low),
                    "an effort flag must not reverse the budget limit on {mode:?} with pin {pin}");
            }
        }
    }

    #[test]
    fn neon_policy_model_badges_follow_actual_eco_turns() {
        use crate::supervisor::{route_turn, Budget};
        let m = member(Provider::Antigravity, "gemini-4-neon-high", Effort::High);
        let mut prefs = crate::prefs::Prefs::default();
        prefs.usage_mode = UsageMode::Eco;
        let (_, actual, _) = route_turn(
            &prefs, Budget::Fine, "Product", &m, &[msg("status?")], false, None, false, None,
        ).unwrap();
        assert_eq!(actual, "gemini-4-neon-low");
        assert!(used_model_fits(m.provider, &m.model, &actual), "missing actual model: {actual}");
        assert!(!used_model_fits(m.provider, &m.model, "gemini-4-hydrogen-low"));
    }

    #[test]
    fn neon_policy_flash_badges_accept_only_the_normalized_billing_route() {
        use crate::supervisor::{route_turn, Budget};
        for (old, expected, other) in [
            ("opencode-go/deepseek-v4-pro", crate::adaptive::FLASH, "deepseek/deepseek-flash"),
            ("deepseek/deepseek-v4-pro", "deepseek/deepseek-flash", crate::adaptive::FLASH),
        ] {
            let m = member(Provider::OpenCode, old, Effort::Default);
            let (_, actual, _) = route_turn(
                &crate::prefs::Prefs::default(), Budget::Fine, "Product", &m, &[msg("retry")],
                true, Some(Tier::T4), true, Some(old),
            ).unwrap();
            assert_eq!(actual, expected);
            assert!(used_model_fits(m.provider, old, &actual), "missing actual model: {actual}");
            assert!(!used_model_fits(m.provider, old, other), "different billing route");
            assert!(!used_model_fits(m.provider, &actual, old), "stale Pro");
            assert!(!used_model_fits(m.provider, old, old), "a legacy Pro setting is never executed");
            assert!(!used_model_fits(Provider::Codex, old, &actual), "wrong service");
        }
    }

    #[test]
    fn routes_gemini_models_per_tier_and_never_exceeds_configured() {
        let neon = member(Provider::Antigravity, "gemini-4-neon-high", Effort::High);
        assert_eq!(route(Tier::T0, UsageMode::Balanced, &neon), (Some("gemini-4-neon-low".into()), Effort::Low));
        assert_eq!(route(Tier::T1, UsageMode::Balanced, &neon), (Some("gemini-4-neon-low".into()), Effort::Low));
        assert_eq!(route(Tier::T2, UsageMode::Balanced, &neon), (Some("gemini-4-neon-medium".into()), Effort::Medium));
        assert_eq!(route(Tier::T3, UsageMode::Balanced, &neon), (None, Effort::High));
        assert_eq!(route(Tier::T4, UsageMode::Max, &neon), (None, Effort::High));
        for t in [Tier::T0, Tier::T1, Tier::T2, Tier::T3, Tier::T4] {
            assert_eq!(route(t, UsageMode::Eco, &neon), (Some("gemini-4-neon-low".into()), Effort::Low), "Eco sends Gemini to its cheapest model on every tier");
        }

        let neon_med = member(Provider::Antigravity, "gemini-4-neon-medium", Effort::Medium);
        assert_eq!(route(Tier::T1, UsageMode::Balanced, &neon_med), (Some("gemini-4-neon-low".into()), Effort::Low));
        assert_eq!(route(Tier::T2, UsageMode::Balanced, &neon_med), (None, Effort::Medium), "never exceeds configured neon-medium");
        assert_eq!(route(Tier::T3, UsageMode::Balanced, &neon_med), (None, Effort::Medium));

        let hydrogen = member(Provider::Antigravity, "gemini-4-hydrogen-high", Effort::High);
        assert_eq!(route(Tier::T1, UsageMode::Balanced, &hydrogen), (Some("gemini-4-neon-low".into()), Effort::Low));
        assert_eq!(route(Tier::T2, UsageMode::Balanced, &hydrogen), (Some("gemini-4-neon-medium".into()), Effort::Medium), "a legacy high setting still permits medium");
        assert_eq!(route(Tier::T3, UsageMode::Balanced, &hydrogen), (None, Effort::High));

        let cheapest = member(Provider::Antigravity, "gemini-4-hydrogen-low", Effort::Low);
        for t in [Tier::T0, Tier::T1, Tier::T2, Tier::T3, Tier::T4] {
            assert_eq!(route(t, UsageMode::Balanced, &cheapest), (None, Effort::Low), "configured cheapest model is never exceeded");
        }

        // A saved Orchestrator Neon slug retains its historical ceiling.
        let orch = member(Provider::Antigravity, "gemini-pro-orchestrator-neon", Effort::High);
        assert_eq!(route(Tier::T0, UsageMode::Balanced, &orch), (Some("gemini-4-neon-low".into()), Effort::Low));
        assert_eq!(route(Tier::T2, UsageMode::Balanced, &orch), (Some("gemini-4-neon-medium".into()), Effort::Medium));
        assert_eq!(route(Tier::T3, UsageMode::Balanced, &orch), (None, Effort::High));
        assert_eq!(route(Tier::T4, UsageMode::Eco, &orch), (Some("gemini-4-neon-low".into()), Effort::Low), "Eco sends Orchestrator Neon to the cheapest model too");
        assert_eq!(route(Tier::T4, UsageMode::Max, &orch), (None, Effort::High));

        // A truly unknown model stays untouched.
        let unknown = member(Provider::Antigravity, "gemini-9-experimental", Effort::Medium);
        assert_eq!(route(Tier::T1, UsageMode::Balanced, &unknown), (None, Effort::Low), "unknown model stays untouched");
        assert_eq!(route(Tier::T1, UsageMode::Eco, &unknown), (None, Effort::Low), "Eco leaves unknown model untouched");
    }

    #[test]
    fn max_mode_keeps_configured_and_eco_picks_lowest() {
        let opus_max = member(Provider::Claude, "claude-opus-5-5", Effort::Max);
        for t in [Tier::T0, Tier::T1, Tier::T2, Tier::T3, Tier::T4] {
            assert_eq!(route(t, UsageMode::Max, &opus_max), (None, Effort::Max));
            assert_eq!(route(t, UsageMode::Eco, &opus_max), (Some("haiku".into()), Effort::Low));
        }

        let agy_high = member(Provider::Antigravity, "gemini-4-neon-high", Effort::High);
        assert_eq!(route(Tier::T0, UsageMode::Max, &agy_high), (None, Effort::High));
        assert_eq!(route(Tier::T4, UsageMode::Eco, &agy_high), (Some("gemini-4-neon-low".into()), Effort::Low), "Eco sends Gemini to its cheapest model on every tier");
    }

    #[test]
    fn formats_swedish_log_line() {
        assert_eq!(log_line(UsageMode::Balanced, Tier::T2, "sonnet", Effort::Medium), "Smart: nivå 2 → sonnet, medium");
        assert_eq!(log_line(UsageMode::Eco, Tier::T1, "haiku", Effort::Low), "Sparsam: nivå 1 → haiku, low");
        assert_eq!(log_line(UsageMode::Max, Tier::T4, "claude-opus-5-5", Effort::High), "Max: nivå 4 → claude-opus-5-5, high");
    }

    #[test]
    fn keep_pinned_follows_a_changed_non_claude_model_and_family_changes() {
        assert!(keep_pinned("haiku", "claude-haiku-5-5"), "same Claude family keeps its cached name");
        assert!(!keep_pinned("haiku", "sonnet"), "different Claude family switches");
        assert!(!keep_pinned("claude-opus-5-5", crate::model::OPUS), "a newer version the owner chose really switches");
        assert!(keep_pinned("claude-opus-5-5", "claude-opus-5-5"));
        assert!(keep_pinned("gpt-6.3-astra", "gpt-6.3-astra"));
        assert!(!keep_pinned("gpt-6.3-astra", "gpt-6.4"), "changed Codex model must not keep the old pin");
        assert!(!keep_pinned("deepseek/deepseek-flash", "deepseek/deepseek-v4-pro"));
        assert!(keep_pinned("gemini-4-neon-high", "gemini-4-neon-high"));
        assert!(!keep_pinned("gemini-4-neon-high", "gemini-4-hydrogen-low"));
    }

    #[test]
    fn used_model_fits_only_the_configured_provider_model_or_cheaper_family() {
        assert!(used_model_fits(Provider::Claude, "claude-opus-5-5", "haiku"));
        assert!(used_model_fits(Provider::Claude, "claude-opus-5-5", "claude-sonnet-5-5"));
        assert!(!used_model_fits(Provider::Claude, "claude-sonnet-5-5", "opus"));
        assert!(!used_model_fits(Provider::Claude, "claude-haiku-5-5", "sonnet"));
        assert!(used_model_fits(Provider::Claude, "claude-opus-5-5", "claude-opus-5-5"));
        assert!(!used_model_fits(Provider::Codex, "gpt-6.4", "gpt-6.3-astra"));
        assert!(used_model_fits(Provider::Codex, "gpt-6.3-astra", "gpt-6.3-astra"));
        assert!(!used_model_fits(Provider::Codex, "gpt-6.3-astra", "gpt-6.3-mini"), "Codex never routes down to Mini");
        assert!(!used_model_fits(Provider::Codex, "gpt-6.3-astra", "gpt-6.3"), "gpt-6.3 is not a routed Codex model");
        assert!(used_model_fits(Provider::Codex, "gpt-6.3-mini", "gpt-6.3-mini"), "a configured model always fits itself");
        assert!(!used_model_fits(Provider::Codex, "gpt-6.3-mini", "gpt-6.3-astra"), "a stale stronger Codex model must not show");
        assert!(used_model_fits(Provider::OpenCode, "deepseek/deepseek-v4-pro", "deepseek/deepseek-flash"));
        assert!(!used_model_fits(Provider::Antigravity, "gemini-4-neon-high", "gemini-4-hydrogen-low"));
        assert!(used_model_fits(Provider::Antigravity, "gemini-4-neon-high", "gemini-4-neon-low"));
        assert!(used_model_fits(Provider::Antigravity, "gemini-4-neon-xhigh", "gemini-4-neon-high"));
        assert!(used_model_fits(Provider::Antigravity, "gemini-4-neon-high", "gemini-4-neon-medium"));
        assert!(!used_model_fits(Provider::Antigravity, "gemini-4-neon-high", "gemini-4-carbon-high"), "Carbon High is not a real downroute from Neon High");
        assert!(!used_model_fits(Provider::Antigravity, "gemini-4-hydrogen-low", "gemini-4-neon-high"), "stale stronger model after switching down must not show");
        assert!(!used_model_fits(Provider::Antigravity, "gemini-4-neon-medium", "gemini-4-neon-high"), "a stale upgrade must not show");
        assert!(used_model_fits(Provider::Antigravity, "gemini-4-carbon-high", "gemini-4-neon-medium"), "legacy High normalizes to Neon High");
        assert!(!used_model_fits(Provider::Antigravity, "gemini-4-carbon-high", "gemini-4-neon-xhigh"));
        assert!(!used_model_fits(Provider::Antigravity, "gemini-4-carbon-high", "gemini-4-hydrogen-low"));
        assert!(used_model_fits(Provider::Antigravity, "gemini-4-carbon-high", "gemini-4-neon-low"));
        assert!(!used_model_fits(Provider::Antigravity, "gemini-pro-orchestrator-neon", "gemini-4-hydrogen-low"));
        assert!(used_model_fits(Provider::Antigravity, "gemini-pro-orchestrator-neon", "gemini-4-neon-low"));
        assert!(used_model_fits(Provider::Antigravity, "gemini-pro-orchestrator-neon", "gemini-4-neon-medium"));
        assert!(!used_model_fits(Provider::Antigravity, "gemini-4-neon-high", "gemini-pro-orchestrator-neon"));
        assert!(!used_model_fits(Provider::Antigravity, "gemini-5-neon-high", "gemini-4-hydrogen-low"));
    }
}
