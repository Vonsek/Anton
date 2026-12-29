//! Side-channel quick answers: when the owner sends a short question to a team's lead,
//! answer fast in parallel using a read-only, fresh-session one-shot at the cheapest tier,
//! without interrupting or resuming the lead's live session.

use crate::model::*;
use crate::providers::TurnSpec;
use crate::store::Store;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

/// Prefix placed on quick replies stored in `messages` so desktop, phone and logs can mark them.
pub const QUICK_PREFIX: &str = "⚡ ";

/// Maximum length of a message eligible for a side-channel quick answer.
pub const MAX_CHARS: usize = 200;

/// Hard wall-clock limit for a single quick-answer CLI call.
pub const TIMEOUT: Duration = Duration::from_secs(60);

/// Formats a quick reply with the standard marker prefix (without doubling it).
pub fn format_reply(reply: &str) -> String {
    let trimmed = reply.trim();
    if let Some(rest) = strip_marker(trimmed) {
        format!("{QUICK_PREFIX}{rest}")
    } else {
        format!("{QUICK_PREFIX}{trimmed}")
    }
}

/// If `text` is a quick reply, returns the body without the leading marker.
pub fn strip_marker(text: &str) -> Option<&str> {
    let t = text.trim_start();
    t.strip_prefix(QUICK_PREFIX)
        .or_else(|| t.strip_prefix('⚡').map(str::trim_start))
}

/// True when a message from `from` to `to` (for a team whose lead is `lead_name`)
/// should trigger a fast side-channel quick answer.
///
/// When `lead_busy` is true (the lead is currently mid-turn and cannot read its inbox),
/// any short non-action message from the owner (greetings, pings, complaints, observations,
/// spoken questions without `?`) triggers a fast side-channel reply so the owner never
/// waits minutes in silence. Explicit action commands still wait for the lead's real turn.
pub fn should_quick_answer(
    from: &str,
    to: &str,
    lead_name: &str,
    text: &str,
    lead_busy: bool,
) -> bool {
    if from != USER {
        return false;
    }
    if !(to.eq_ignore_ascii_case("lead") || to.eq_ignore_ascii_case(lead_name)) {
        return false;
    }
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_CHARS {
        return false;
    }
    if is_ping_or_greeting(trimmed) {
        return true;
    }
    let lower = trimmed.to_lowercase();
    if starts_with_interrogative(&lower) {
        return true;
    }
    if has_action_command(&lower) {
        return false;
    }
    if is_bare_ack(&lower) {
        return false;
    }
    if lead_busy {
        return true;
    }
    is_question_form(trimmed, &lower)
}

/// True when a message from `from` to `to` (for a team whose lead is `lead_name`)
/// is a standalone quick question or ping (used when the lead is idle).
pub fn is_quick_question(from: &str, to: &str, lead_name: &str, text: &str) -> bool {
    should_quick_answer(from, to, lead_name, text, false)
}

fn collapse_repeats(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    let mut prev: Option<char> = None;
    let mut run = 0usize;
    for c in word.chars() {
        if prev == Some(c) {
            run += 1;
            if run <= 2 {
                out.push(c);
            }
        } else {
            prev = Some(c);
            run = 1;
            out.push(c);
        }
    }
    out
}

pub(crate) fn is_ping_or_greeting(trimmed: &str) -> bool {
    let norm: String = trimmed
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() || c.is_whitespace() { c } else { ' ' })
        .collect();
    let words: Vec<String> = norm.split_whitespace().map(collapse_repeats).collect();
    if words.is_empty() || words.len() > 4 {
        return false;
    }
    let joined = words.join(" ");
    // Also strip trailing repeated vowel/letter completely for stretched calls like "hallååå" -> "hallå".
    let squashed: String = words
        .iter()
        .map(|w| {
            let mut s = String::with_capacity(w.len());
            let mut last = None;
            for c in w.chars() {
                if last != Some(c) {
                    s.push(c);
                    last = Some(c);
                }
            }
            s
        })
        .collect::<Vec<_>>()
        .join(" ");
    const PINGS: &[&str] = &[
        "hej", "hejsan", "hallå", "halla", "tja", "tjena", "tjabba", "yo",
        "hello", "hi", "hey", "ping", "jarvis", "lead",
        "hej jarvis", "hallå jarvis", "halla jarvis", "anton", "hej anton", "hallå anton", "halla anton", "hej lead", "hallå lead",
        "test", "test test", "är du där", "ar du dar", "hör du mig", "hor du mig",
        "lever du", "vaken",
    ];
    if PINGS.contains(&joined.as_str()) {
        return true;
    }
    const SQUASHED_PINGS: &[&str] = &[
        "hej", "hejsan", "halå", "hala", "tja", "tjena", "tjaba", "yo",
        "helo", "hi", "hey", "ping", "jarvis", "lead",
        "hej jarvis", "halå jarvis", "hala jarvis", "anton", "hej anton", "halå anton", "hala anton", "hej lead", "halå lead",
    ];
    SQUASHED_PINGS.contains(&squashed.as_str())
}

/// Short replies to a lead's question ("ja", "ok", "kör på 2", "ja tack") are not
/// questions of their own and must not trigger a side-channel quick answer.
fn is_bare_ack(lower: &str) -> bool {
    let clean: String = lower
        .chars()
        .map(|c| if c.is_alphanumeric() || c.is_whitespace() { c } else { ' ' })
        .collect();
    let words: Vec<&str> = clean.split_whitespace().collect();
    if words.is_empty() || words.len() > 5 {
        return false;
    }
    const ACKS: &[&str] = &[
        "ja", "jaa", "yes", "ok", "okej", "okay", "nej", "no", "nope", "tack", "tackar",
        "bra", "perfekt", "great", "nice", "visst", "absolut", "kör", "kor", "gör", "gor",
        "go", "sure", "fine", "det", "den", "detta", "denna", "båda", "bada", "allt",
    ];
    const FILLERS: &[&str] = &["på", "pa", "alternativ", "alt", "tack", "du", "ni", "gärna", "garna", "bara"];
    let first_ok = matches!(
        words[0],
        "ja" | "jaa" | "yes" | "ok" | "okej" | "okay" | "nej" | "no" | "nope" | "tack"
            | "tackar" | "bra" | "perfekt" | "great" | "nice" | "visst" | "absolut" | "kör"
            | "kor" | "gör" | "gor" | "go" | "sure" | "fine"
    );
    first_ok
        && words[1..]
            .iter()
            .all(|w| ACKS.contains(w) || FILLERS.contains(w) || w.chars().all(|c| c.is_ascii_digit()))
}

fn has_action_command(lower: &str) -> bool {
    // Multi-word action phrases always indicate real work, never a quick question.
    const ACTION_PHRASES: &[&str] = &[
        "lägg till",
        "ta bort",
        "stäng av",
        "sätt igång",
        "sätt på",
        "slå på",
        "slå av",
    ];
    if ACTION_PHRASES.iter().any(|p| contains_phrase(lower, p)) {
        return true;
    }

    // Reuse level0::ACTION_WORDS (includes kolla/check/undersök/felsök/debugga/förklara/etc.),
    // skipping only words handled with noun/adjective context below.
    if crate::level0::ACTION_WORDS
        .iter()
        .filter(|w| !is_context_word(w))
        .any(|w| contains_word(lower, w))
    {
        return true;
    }

    // Extra inflections / command words not in level0::ACTION_WORDS.
    const EXTRA_ACTION_VERBS: &[&str] = &[
        "bygga",
        "släppa",
        "refaktorera",
        "merga",
        "mergea",
        "committa",
        "pausa",
        "avbryt",
        "skriva",
        "köra",
        "byta",
        "radera",
        "stäng",
        "deploya",
        "publicera",
        "make",
        "edit",
        "delete",
        "pause",
        "cancel",
        "open",
        "write",
        "publish",
        "switch",
        "investigate",
    ];
    if EXTRA_ACTION_VERBS.iter().any(|w| contains_word(lower, w)) {
        return true;
    }

    // Context-sensitive words: "gör"/"göra", Swedish "öppna" (adjective in "öppna uppgifter"),
    // and English verb/noun pairs ("the build", "in review", "the test") used as nouns.
    has_context_action_verb(lower)
}

fn normalize_question_text(lower: &str) -> String {
    let mut clean: String = lower
        .chars()
        .map(|c| if c.is_alphanumeric() || c.is_whitespace() || c == '\'' { c } else { ' ' })
        .collect();
    clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    for prefix in ["hej anton ", "hej jarvis ", "hej lead ", "anton ", "jarvis ", "lead ", "hej "] {
        if let Some(rest) = clean.strip_prefix(prefix) {
            clean = rest.trim().to_string();
        }
    }
    clean
}

/// An interrogative opener ("när lägger du till...", "hur fixar du...") asks for
/// information, not an action command, even when it contains an action verb.
fn starts_with_interrogative(lower: &str) -> bool {
    let clean = normalize_question_text(lower);
    // "När du är klar, släpp en ny version" is a conditional command, not a question.
    if ["när du ", "när ni ", "when you "].iter().any(|p| clean.starts_with(p)) {
        return false;
    }
    const INTERROGATIVES: &[&str] = &[
        "vad ", "hur ", "när ", "varför ", "vem ", "vilken ", "vilket ", "vilka ", "var ",
        "what ", "whats ", "what's ", "how ", "hows ", "how's ", "when ", "why ", "who ",
        "which ", "where ",
    ];
    INTERROGATIVES.iter().any(|s| clean.starts_with(s))
}

fn is_question_form(trimmed: &str, lower: &str) -> bool {
    if trimmed.ends_with('?') {
        return true;
    }
    let clean = normalize_question_text(lower);

    const STARTERS: &[&str] = &[
        "vad ",
        "hur ",
        "när ",
        "varför ",
        "vem ",
        "vilken ",
        "vilket ",
        "vilka ",
        "var ",
        "kan du ",
        "kommer du ",
        "blir det ",
        "blev det ",
        "blev du ",
        "funkar ",
        "går det ",
        "hänger ",
        "är det ",
        "är ",
        "har ",
        "finns ",
        "what ",
        "whats ",
        "what's ",
        "how ",
        "hows ",
        "how's ",
        "when ",
        "why ",
        "who ",
        "which ",
        "where ",
        "can you ",
        "is ",
        "are ",
        "do ",
        "does ",
        "did ",
        "has ",
        "have ",
    ];
    STARTERS.iter().any(|s| clean.starts_with(s))
}

/// True when a side-channel model quick answer is allowed to run.
/// - Skipped whenever the monthly budget is exceeded (`Budget::Out`).
/// - Skipped for `Provider::OpenCode` (paid per token) unless opted in via `prefs.quick_answer_opencode`.
pub fn model_allowed(
    provider: Provider,
    budget: crate::supervisor::Budget,
    prefs: &crate::prefs::Prefs,
) -> bool {
    if budget == crate::supervisor::Budget::Out {
        return false;
    }
    if provider == Provider::OpenCode && !prefs.quick_answer_opencode {
        return false;
    }
    true
}

/// Cheapest tier for the one-shot quick answer, per provider:
/// - Claude: `haiku` + `Effort::Low`
/// - Codex: configured model + `Effort::Low`
/// - Others (OpenCode, Antigravity): configured model + `Effort::Default` (no extra flags)
pub fn model_and_effort(lead: &Member) -> (String, Effort) {
    match lead.provider {
        Provider::Claude => ("haiku".to_string(), Effort::Low),
        Provider::Codex => (lead.model.clone(), Effort::Low),
        Provider::OpenCode => (crate::adaptive::flash_only(&lead.model).unwrap_or(&lead.model).to_owned(), Effort::Default),
        Provider::Antigravity => (crate::adaptive::neon_id(&lead.model, Effort::Default).into(), Effort::Default),
    }
}

/// The only reply a quick answer may give when a status question has no verified answer in
/// the status source. It leaves the answer to the lead and makes no claim.
pub const LOOKING_REPLY: &str = "Jag kollar och svarar strax.";

/// True when `text` asks about status/progress of a task or feature. Such questions are
/// answered only from `crate::status`, never by a model.
pub fn is_status_question(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_lowercase();
    let clean = normalize_question_text(&lower);
    let question_like = trimmed.contains('?')
        || ["är ", "ar ", "har ", "hur ", "vad ", "vilken ", "vilket ", "vilka ", "när ", "nar ", "var ", "status", "statusen", "is ", "are ", "has ", "have ", "did "]
            .iter()
            .any(|p| clean.starts_with(p));
    if !question_like {
        return false;
    }
    const STATUS_WORDS: &[&str] = &[
        "status", "statusen", "klar", "klart", "klara", "fardig", "färdig", "färdigt", "fardigt",
        "main", "release", "slappt", "släppt", "publicerad", "utgiven", "testad", "testat",
        "testats", "testade", "implementerad", "implementerat", "implementerade", "aktiv",
        "aktivt", "live", "mergad", "mergat", "merged", "done", "ready", "implemented",
        "tested", "active", "released", "shipped", "pågår", "pagar", "pågående", "granskning",
        "review", "planerad", "planned", "fungerar", "funkar", "fungerande", "klarade",
        "blev klar", "blivit klar", "är klar", "ar klar", "hur går det", "hur gar det",
        "hur går", "hur gar", "hur långt", "hur langt", "vilken status", "vad är status",
    ];
    if STATUS_WORDS.iter().any(|w| contains_word(&lower, w)) {
        return true;
    }
    // A bare task reference in a question ("vad är #12?") is a status question too.
    (trimmed.contains('?') || clean.starts_with("vad ") || clean.starts_with("hur ")) && has_hash_number(&lower)
}

fn has_hash_number(text: &str) -> bool {
    let b = text.as_bytes();
    (0..b.len().saturating_sub(1)).any(|i| b[i] == b'#' && b[i + 1].is_ascii_digit())
}

/// Extracts the task/feature part of a status question ("är #12 klar?" -> "#12",
/// "hur går det med röstläget?" -> "röstläget").
pub fn status_query(text: &str) -> String {
    let lower = text.to_lowercase();
    let b = lower.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'#' {
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j > i + 1 {
                return lower[i..j].to_string();
            }
        }
        i += 1;
    }
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let stop = [
        "hej", "jarvis", "anton", "lead", "ar", "är", "har", "hade", "hur", "gar", "går",
        "det", "den", "denna", "detta", "med", "vad", "vilken", "vilket", "vilka", "nar",
        "när", "var", "status", "statusen", "en", "ett", "om", "pa", "på", "i", "till", "av",
        "for", "för", "kan", "du", "ni", "jag", "vi", "och", "som", "att", "blir", "blev",
        "test", "testad", "testat", "testats", "testade", "implementerad", "implementerat",
        "implementerade", "klar", "klart", "klara", "fardig", "färdig", "färdigt", "fardigt",
        "main", "release", "slappt", "släppt", "publicerad", "utgiven", "aktiv", "aktivt",
        "live", "mergad", "mergat", "merged", "done", "ready", "implemented", "tested",
        "active", "released", "shipped", "pågår", "pagar", "pågående", "granskning", "review",
        "planerad", "planned", "fungerar", "funkar", "the", "is", "are", "has", "have", "did",
        "a", "an", "of", "to", "in", "on", "it", "this", "that", "task", "uppgift",
        "uppgiften", "uppgifter", "feature", "funktionen",
    ];
    let kept: Vec<&str> = words.into_iter().filter(|w| !stop.contains(w)).collect();
    kept.join(" ")
}

/// Deterministic quick answer for a status question, from the verified status source only.
/// Returns `None` when the question is not a status question or the source has no answer;
/// callers then use `LOOKING_REPLY` and leave the answer to the lead.
pub fn quick_status_reply(store: &Store, team_id: &str, text: &str) -> Option<String> {
    if !is_status_question(text) {
        return None;
    }
    let query = status_query(text);
    if query.is_empty() {
        return None;
    }
    crate::status::status_of(store, Some(team_id), &query)
        .ok()
        .flatten()
        .map(|info| info.describe())
}

/// A model quick reply must never claim or promise status. If it does, fall back to
/// `LOOKING_REPLY` and leave the answer to the lead.
pub fn sanitize_quick_reply(reply: &str) -> String {
    let trimmed = reply.trim();
    if trimmed.is_empty() {
        return LOOKING_REPLY.into();
    }
    let lower = trimmed.to_lowercase();
    const CLAIMS: &[&str] = &[
        "klart", "klar", "klara", "grönt", "grön", "godkänd", "godkänt", "implementerad",
        "implementerat", "testad", "testat", "aktiv", "aktivt", "live", "släppt", "slappt",
        "publicerad", "utgiven", "pågår", "pagar", "färdig", "fardig", "fixat", "löst",
        "kommer att", "ska fixa", "blir klar",
    ];
    if CLAIMS.iter().any(|w| contains_word(&lower, w) || lower.contains(w) && w.contains(' ')) {
        LOOKING_REPLY.into()
    } else {
        trimmed.to_string()
    }
}

/// Short system prompt plus compact team snapshot (open tasks, member statuses,
/// last ~10 messages between owner and lead).
pub fn build_system_prompt(
    team: &Team,
    members: &[Member],
    runtimes: &HashMap<String, MemberRuntime>,
    tasks: &[Task],
    messages: &[Message],
    launched: bool,
) -> String {
    let lead_name = members
        .iter()
        .find(|m| m.is_lead)
        .map(|m| m.name.as_str())
        .unwrap_or("lead");

    let mut out = format!(
        "Du är {}s lead. Svara kort på svenska, 1-4 meningar. Om meddelandet är en hälsning, berätta kort vad teamet gör just nu. Om frågan kräver arbete, säg att du tar det i nästa tur.\n\
         Svara bara utifrån uppgifterna nedan. Står svaret inte där, säg att du kollar och svarar strax. Gissa aldrig och säg aldrig att något är klart, grönt eller godkänt om det inte står här.\n\
         Statusfrågor får bara besvaras från den verifierade statuskällan (planned, in_progress, implemented, tested, active) och måste citera state-ordet. Finns inget verifierat svar, säg exakt: Jag kollar och svarar strax. Utlova eller påstå aldrig något annat.\n",
        team.name
    );

    // Open tasks on the team's board.
    out.push_str("\n## Öppna uppgifter\n");
    let open: Vec<&Task> = tasks.iter().filter(|t| t.status != TaskStatus::Done).collect();
    if open.is_empty() {
        out.push_str("- Inga öppna uppgifter.\n");
    } else {
        for t in open.iter().take(20) {
            let who = t.assignee.as_deref().map(|a| format!(", {a}")).unwrap_or_default();
            out.push_str(&format!("- #{} {} ({}{})\n", t.number, t.title, t.status.label(), who));
        }
        if open.len() > 20 {
            out.push_str(&format!("- … och {} till\n", open.len() - 20));
        }
    }

    // Each member's live status and activity.
    out.push_str("\n## Teamet just nu\n");
    for m in members {
        let rt = runtimes.get(&m.id);
        let status = if !launched {
            RunStatus::Offline
        } else {
            rt.map(|r| r.status).unwrap_or(RunStatus::Idle)
        };
        let act = rt
            .map(|r| crate::supervisor::one_line(&r.activity, 90))
            .unwrap_or_default();
        let role = if m.is_lead { " (lead)" } else { "" };
        if act.is_empty() {
            out.push_str(&format!("- {}{}: {}\n", m.name, role, status.label()));
        } else {
            out.push_str(&format!("- {}{}: {} — {}\n", m.name, role, status.label(), act));
        }
    }

    // Last ~10 messages between owner and lead.
    let chat: Vec<&Message> = messages
        .iter()
        .filter(|m| {
            (m.from == USER && (m.to == lead_name || m.to.eq_ignore_ascii_case("lead")))
                || m.to == USER
        })
        .collect();
    let start = chat.len().saturating_sub(10);
    out.push_str("\n## Senaste meddelanden (ägaren och lead)\n");
    if chat.is_empty() {
        out.push_str("- Inga tidigare meddelanden.\n");
    } else {
        for m in &chat[start..] {
            let who = if m.from == USER { "user" } else { m.from.as_str() };
            out.push_str(&format!("- {}: {}\n", who, crate::supervisor::one_line(&m.text, 200)));
        }
    }

    out
}

/// Builds a fresh-session, read-only, MCP-off `TurnSpec` at the lead provider's cheapest tier.
#[allow(clippy::too_many_arguments)]
pub fn build_spec(
    team: &Team,
    lead: &Member,
    members: &[Member],
    runtimes: &HashMap<String, MemberRuntime>,
    tasks: &[Task],
    messages: &[Message],
    launched: bool,
    question: &str,
    cwd: PathBuf,
    account_dir: Option<String>,
    scratch_dir: PathBuf,
) -> TurnSpec {
    let (model, effort) = model_and_effort(lead);
    let system_prompt = build_system_prompt(team, members, runtimes, tasks, messages, launched);
    TurnSpec {
        provider: lead.provider,
        model,
        effort,
        prompt: question.trim().to_string(),
        system_prompt,
        resume_session: None,
        cwd,
        mcp: None,
        permission_mode: PermissionMode::Ask,
        own_tools_only: true,
        account_dir,
        scratch_dir,
        context_tokens: 0,
        read_only: true,
        is_lead: false,
        codex_check: Vec::new(),
    }
}

const EN_VERB_OR_NOUN: &[&str] = &[
    "fix", "build", "release", "change", "update", "review", "merge", "commit", "test", "deploy",
];

fn is_context_word(w: &str) -> bool {
    w == "öppna" || EN_VERB_OR_NOUN.contains(&w)
}

fn has_context_action_verb(lower: &str) -> bool {
    const NOUN_PRECEDERS: &[&str] = &[
        "the", "a", "an", "this", "that", "in", "last", "latest", "next", "new", "our", "your",
    ];
    let tokens: Vec<String> = lower
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_string())
        .filter(|w| !w.is_empty())
        .collect();
    for (i, w) in tokens.iter().enumerate() {
        let prev = i.checked_sub(1).and_then(|p| tokens.get(p)).map(String::as_str);
        let next = tokens.get(i + 1).map(String::as_str);
        if w == "gör" && !matches!(prev, Some("vad")) {
            return true;
        }
        if w == "göra" && !matches!(prev, Some("att")) {
            return true;
        }
        if w == "öppna" {
            let is_adj = next.is_some_and(|n| {
                n.starts_with("uppgift")
                    || n.starts_with("ärende")
                    || n.starts_with("fråg")
                    || n.starts_with("issue")
                    || n.starts_with("pr")
            });
            if !is_adj {
                return true;
            }
        }
        if EN_VERB_OR_NOUN.contains(&w.as_str()) {
            let is_noun = prev.is_some_and(|p| NOUN_PRECEDERS.contains(&p));
            if !is_noun {
                return true;
            }
        }
    }
    false
}

fn contains_word(haystack: &str, word: &str) -> bool {
    let mut start = 0;
    while let Some(rel) = haystack[start..].find(word) {
        let idx = start + rel;
        let end = idx + word.len();
        let before_ok = haystack[..idx]
            .chars()
            .next_back()
            .map(|c| !c.is_alphanumeric())
            .unwrap_or(true);
        let after_ok = haystack[end..]
            .chars()
            .next()
            .map(|c| !c.is_alphanumeric())
            .unwrap_or(true);
        if before_ok && after_ok {
            return true;
        }
        start = end;
    }
    false
}

fn contains_phrase(haystack: &str, phrase: &str) -> bool {
    contains_word(haystack, phrase)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::build_invocation;

    #[test]
    fn classifier_accepts_quick_questions_sv_and_en() {
        for q in [
            "Hur går det med röstläget?",
            "Vad jobbar developer på?",
            "Vad gör teamet just nu?",
            "Vad finns att göra?",
            "När blir #17 klar?",
            "Varför misslyckades bygget?",
            "Vem har uppgift #12?",
            "Vilken modell använder reviewer?",
            "Kan du se om testerna gick igenom?",
            "Är det några öppna uppgifter kvar",
            "Hej, hur går det med modellroutern",
            "What is developer working on?",
            "How is the voice feature going?",
            "Why did the last turn fail?",
            "Is the build green?",
            "Is #12 in review?",
            "Did the test pass?",
            "Which task is next",
            "Can you see if #12 is approved?",
            // Live Jarvis case: a question that mentions an action verb ("ladda") is still a question.
            "när lägger du till så att jag kan ladda upp filer till dig",
            "Hur fixar du det?",
        ] {
            assert!(is_quick_question(USER, "lead", "lead", q), "should classify as quick question: {q}");
        }
        // Custom lead name works with both "lead" alias and actual name.
        assert!(is_quick_question(USER, "boss", "boss", "Hur går det med kartan?"));
        assert!(is_quick_question(USER, "lead", "boss", "Hur går det med kartan?"));
    }

    #[test]
    fn classifier_rejects_commands_long_text_and_non_user_or_non_lead() {
        // Commands / action verbs (even with trailing '?').
        for cmd in [
            "Fixa buggen i röstläget",
            "Kan du fixa buggen i röstläget?",
            "Kan du kolla loggarna?",
            "Can you check the logs?",
            "Undersök varför bygget failar?",
            "Felsök kraschen i ljudet?",
            "Debugga det här felet?",
            "Förklara hur routern fungerar?",
            "Kan du öppna loggen?",
            "Bygg en ny inställningssida",
            "Gör en release nu",
            "Kan du göra en ny plan?",
            "Starta om teamet?",
            "Släpp en ny version",
            "Ändra färgen på knappen?",
            "Lägg till en ny knapp i menyn?",
            "Ta bort den gamla filen?",
            "Build the CSV export",
            "Can you build a dashboard?",
            "Can you fix the crash?",
            "Please add a button?",
            "Run cargo test?",
            "Ja",
            "Ok, kör på",
            "Bra jobbat!",
        ] {
            assert!(!is_quick_question(USER, "lead", "lead", cmd), "must NOT classify as quick question: {cmd}");
        }

        // Too long (> 200 chars).
        let long = format!("Vad tycker du om {}?", "detta ".repeat(40));
        assert!(long.chars().count() > MAX_CHARS);
        assert!(!is_quick_question(USER, "lead", "lead", &long));

        // Non-user senders must never trigger.
        assert!(!is_quick_question("developer", "lead", "lead", "Vad ska jag göra?"));
        assert!(!is_quick_question("jarvis", "lead", "lead", "Hur går det?"));
        assert!(!is_quick_question("reviewer", "lead", "lead", "Is #12 ready?"));

        // Non-lead recipients must never trigger.
        assert!(!is_quick_question(USER, "developer", "lead", "Hur går det?"));
        assert!(!is_quick_question(USER, EVERYONE, "lead", "Hur går det?"));
    }

    #[test]
    fn one_shot_invocation_args_per_provider() {
        let dir = tempfile::tempdir().unwrap();
        let team = Team {
            id: "t1".into(),
            name: "Jarvis".into(),
            description: String::new(),
            project_path: "R:/Jarvis".into(),
            permission_mode: PermissionMode::Full,
            isolate_plugins: false,
            created_at: 0,
        };

        // 1. Claude: haiku + low effort, fresh session, no tools, MCP off, no skip-permissions.
        let mut claude_lead = Member::new(&team.id, "lead", true);
        claude_lead.provider = Provider::Claude;
        claude_lead.model = "claude-opus-5-5".into();
        claude_lead.effort = Effort::Max;
        let sp = build_spec(
            &team,
            &claude_lead,
            std::slice::from_ref(&claude_lead),
            &HashMap::new(),
            &[],
            &[],
            true,
            "Hur går det?",
            PathBuf::from("R:/Jarvis"),
            None,
            dir.path().join("claude"),
        );
        let inv = build_invocation(&sp);
        let joined = inv.args.join(" ");
        assert!(inv.args.windows(2).any(|w| w[0] == "--model" && w[1] == "haiku"), "{joined}");
        assert!(inv.args.windows(2).any(|w| w[0] == "--effort" && w[1] == "low"), "{joined}");
        assert!(inv.args.windows(2).any(|w| w[0] == "--tools" && w[1].is_empty()), "{joined}");
        assert!(inv.args.contains(&"--strict-mcp-config".to_string()), "{joined}");
        assert!(inv.args.contains(&"--no-session-persistence".to_string()), "{joined}");
        assert!(!inv.args.contains(&"--resume".to_string()), "{joined}");
        assert!(!inv.args.contains(&"--mcp-config".to_string()), "{joined}");
        assert!(!inv.args.contains(&"--dangerously-skip-permissions".to_string()), "{joined}");
        assert!(!inv.args.contains(&"--allowedTools".to_string()), "{joined}");

        // 2. Codex: configured model + low effort, read-only sandbox, ephemeral, no resume, no MCP.
        let mut codex_lead = Member::new(&team.id, "lead", true);
        codex_lead.provider = Provider::Codex;
        codex_lead.model = "gpt-6.3".into();
        codex_lead.effort = Effort::High;
        let sp = build_spec(
            &team,
            &codex_lead,
            std::slice::from_ref(&codex_lead),
            &HashMap::new(),
            &[],
            &[],
            true,
            "Hur går det?",
            PathBuf::from("R:/Jarvis"),
            None,
            dir.path().join("codex"),
        );
        let inv = build_invocation(&sp);
        assert_eq!(inv.args[0], "exec");
        assert_ne!(inv.args.get(1).map(String::as_str), Some("resume"));
        assert!(inv.args.windows(2).any(|w| w[0] == "-m" && w[1] == "gpt-6.3"));
        assert!(inv.args.contains(&"model_reasoning_effort=\"low\"".to_string()));
        assert!(inv.args.contains(&"sandbox_mode=\"read-only\"".to_string()));
        assert!(inv.args.contains(&"--ephemeral".to_string()));
        assert!(inv.args.contains(&"--ignore-user-config".to_string()));
        assert!(!inv.args.contains(&"--dangerously-bypass-approvals-and-sandbox".to_string()));
        assert!(!inv.args.iter().any(|a| a.contains("mcp_servers")));

        // 3. OpenCode: configured model, no --variant, no --session, no --auto, deny edit/bash/write, no MCP.
        let mut oc_lead = Member::new(&team.id, "lead", true);
        oc_lead.provider = Provider::OpenCode;
        oc_lead.model = "deepseek/deepseek-v4-pro".into();
        oc_lead.effort = Effort::High;
        let sp = build_spec(
            &team,
            &oc_lead,
            std::slice::from_ref(&oc_lead),
            &HashMap::new(),
            &[],
            &[],
            true,
            "Hur går det?",
            PathBuf::from("R:/Jarvis"),
            None,
            dir.path().join("opencode"),
        );
        let inv = build_invocation(&sp);
        assert!(inv.args.windows(2).any(|w| w[0] == "-m" && w[1] == "deepseek/deepseek-flash"));
        assert!(!inv.args.contains(&"--variant".to_string()));
        assert!(!inv.args.contains(&"--session".to_string()));
        assert!(!inv.args.contains(&"--auto".to_string()));
        assert!(inv.args.contains(&"--pure".to_string()));
        let cfg_path = inv.env.iter().find(|(k, _)| k == "OPENCODE_CONFIG").unwrap().1.clone();
        let cfg: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(cfg_path).unwrap()).unwrap();
        assert!(cfg.get("mcp").is_none());
        assert_eq!(cfg["permission"]["edit"], "deny");
        assert_eq!(cfg["permission"]["bash"], "deny");

        // 4. Antigravity: configured model, no --effort, no --conversation, --mode plan, no mcp_config.json.
        let mut agy_lead = Member::new(&team.id, "lead", true);
        agy_lead.provider = Provider::Antigravity;
        agy_lead.model = "gemini-4-neon-high".into();
        agy_lead.effort = Effort::High;
        let agy_scratch = dir.path().join("agy");
        let sp = build_spec(
            &team,
            &agy_lead,
            std::slice::from_ref(&agy_lead),
            &HashMap::new(),
            &[],
            &[],
            true,
            "Hur går det?",
            PathBuf::from("R:/Jarvis"),
            None,
            agy_scratch.clone(),
        );
        let inv = build_invocation(&sp);
        assert!(inv.args.windows(2).any(|w| w[0] == "--model" && w[1] == "gemini-4-neon-high"));
        assert!(!inv.args.contains(&"--effort".to_string()));
        assert!(!inv.args.contains(&"--conversation".to_string()));
        assert!(!inv.args.contains(&"--dangerously-skip-permissions".to_string()));
        assert!(inv.args.windows(2).any(|w| w[0] == "--mode" && w[1] == "plan"));
        assert!(!agy_scratch.join(".agents").join("mcp_config.json").exists());
    }

    #[test]
    fn system_prompt_includes_compact_team_snapshot() {
        let team = Team {
            id: "t1".into(),
            name: "Spelet".into(),
            description: String::new(),
            project_path: "R:/Spelet".into(),
            permission_mode: PermissionMode::Auto,
            isolate_plugins: true,
            created_at: 0,
        };
        let lead = Member::new(&team.id, "lead", true);
        let dev = Member::new(&team.id, "developer", false);
        let mut runtimes = HashMap::new();
        runtimes.insert(
            dev.id.clone(),
            MemberRuntime {
                member_id: dev.id.clone(),
                status: RunStatus::Working,
                activity: "Bygger kartan".into(),
                ..Default::default()
            },
        );
        let tasks = vec![
            Task {
                id: "1".into(),
                team_id: team.id.clone(),
                number: 1,
                title: "Skapa karta".into(),
                description: String::new(),
                status: TaskStatus::InProgress,
                assignee: Some("developer".into()),
                created_by: "lead".into(),
                created_at: 0,
                updated_at: 0,
                checkout_by: None,
                checkout_at: None,
            },
            Task {
                id: "2".into(),
                team_id: team.id.clone(),
                number: 2,
                title: "Stängd uppgift".into(),
                description: String::new(),
                status: TaskStatus::Done,
                assignee: None,
                created_by: "lead".into(),
                created_at: 0,
                updated_at: 0,
                checkout_by: None,
                checkout_at: None,
            },
        ];
        let msgs = vec![
            Message { id: "m1".into(), team_id: team.id.clone(), from: "lead".into(), to: "developer".into(), text: "intern prat".into(), created_at: 1 },
            Message { id: "m2".into(), team_id: team.id.clone(), from: USER.into(), to: "lead".into(), text: "Bygg kartan".into(), created_at: 2 },
            Message { id: "m3".into(), team_id: team.id.clone(), from: "lead".into(), to: USER.into(), text: "På gång!".into(), created_at: 3 },
        ];
        let prompt = build_system_prompt(&team, &[lead, dev], &runtimes, &tasks, &msgs, true);
        assert!(prompt.starts_with("Du är Spelets lead. Svara kort på svenska, 1-4 meningar."));
        assert!(
            prompt.contains("Svara bara utifrån uppgifterna nedan. Står svaret inte där, säg att du kollar och svarar strax. Gissa aldrig och säg aldrig att något är klart, grönt eller godkänt om det inte står här."),
            "system prompt must forbid guessing: {prompt}"
        );
        assert!(prompt.contains("#1 Skapa karta"));
        assert!(!prompt.contains("Stängd uppgift"));
        assert!(prompt.contains("developer: Jobbar — Bygger kartan"));
        assert!(prompt.contains("user: Bygg kartan"));
        assert!(prompt.contains("lead: På gång!"));
        assert!(!prompt.contains("intern prat"));
    }

    #[test]
    fn status_questions_are_answered_only_from_the_verified_source() {
        let mut s = Store::open_in_memory().unwrap();
        let team = Team {
            id: "t1".into(),
            name: "alpha".into(),
            description: String::new(),
            project_path: "R:/missing".into(),
            permission_mode: PermissionMode::Auto,
            isolate_plugins: false,
            created_at: 0,
        };
        s.create_team(&team, &[Member::new(&team.id, "lead", true)]).unwrap();
        let t = s.create_task(&team.id, "Fix voice glossary", "", Some("dev"), "lead").unwrap();
        s.set_task_status(&t.id, TaskStatus::Review).unwrap();

        assert!(is_status_question("Är uppgift #1 klar?"));
        assert!(is_status_question("Hur går det med röstläget?"));
        assert!(is_status_question("Har #1 testats?"));
        assert!(!is_status_question("Hej!"));
        assert!(!is_status_question("Vad jobbar developer på?"));
        assert!(!is_status_question("du har ju inte bytt modeller"));
        assert_eq!(status_query("Är uppgift #1 klar?"), "#1");
        assert_eq!(status_query("Hur går det med röstläget?"), "röstläget");

        let reply = quick_status_reply(&s, &team.id, "Är uppgift #1 klar?").expect("verified status answer");
        let lower = reply.to_lowercase();
        assert!(reply.contains("in_progress"), "{reply}");
        assert!(!lower.contains("klart") && !lower.contains("klar"), "review must not say klart: {reply}");
        assert!(quick_status_reply(&s, &team.id, "Är röstläget klart?").is_none(), "no verified answer means jag kollar");
        assert_eq!(
            quick_status_reply(&s, &team.id, "Hej!"),
            None,
            "greetings are not status questions"
        );
        assert_eq!(sanitize_quick_reply("Allt är klart!"), LOOKING_REPLY);
        assert_eq!(sanitize_quick_reply("Hej, jag är här."), "Hej, jag är här.");
    }

    #[test]
    fn marker_formats_and_strips_cleanly() {
        assert_eq!(format_reply("Allt är grönt."), "⚡ Allt är grönt.");
        assert_eq!(format_reply("⚡ Allt är grönt."), "⚡ Allt är grönt.");
        assert_eq!(strip_marker("⚡ Allt är grönt."), Some("Allt är grönt."));
        assert_eq!(strip_marker("Vanligt svar."), None);
    }

    #[test]
    fn model_allowed_respects_budget_and_opencode_opt_in() {
        let mut prefs = crate::prefs::Prefs::default();
        assert!(model_allowed(Provider::Claude, crate::supervisor::Budget::Fine, &prefs));
        assert!(model_allowed(Provider::Claude, crate::supervisor::Budget::Tight, &prefs));
        assert!(
            !model_allowed(Provider::Claude, crate::supervisor::Budget::Out, &prefs),
            "exceeded budget must skip model quick answers"
        );
        assert!(
            !model_allowed(Provider::OpenCode, crate::supervisor::Budget::Fine, &prefs),
            "OpenCode model quick answers must be off by default"
        );
        prefs.quick_answer_opencode = true;
        assert!(model_allowed(Provider::OpenCode, crate::supervisor::Budget::Fine, &prefs));
        assert!(!model_allowed(Provider::OpenCode, crate::supervisor::Budget::Out, &prefs));
    }

    #[test]
    fn busy_lead_and_pings_trigger_quick_answer_without_firing_on_commands() {
        // Pings and greetings fire even when idle (including stretched Swedish calls).
        for ping in ["hej", "JARVIS", "Hallååå", "test test", "hej jarvis", "är du där"] {
            assert!(is_quick_question("user", "lead", "lead", ping), "expected ping match: {ping}");
            assert!(should_quick_answer("user", "lead", "lead", ping, true), "expected busy ping match: {ping}");
        }
        // Statements / complaints / dictated questions fire when lead is busy so owner never waits minutes.
        for msg in [
            "du har ju inte bytt modeller",
            "Jag väntar tills appen är helt klar 40/40",
            "k disken är nästan full",
            "Och hans PRs till demoatlas ops då hänger dem med",
            "Du är fortfarande seg på att svara",
        ] {
            assert!(should_quick_answer("user", "lead", "lead", msg, true), "expected busy quick answer: {msg}");
            assert!(!should_quick_answer("user", "lead", "lead", msg, false), "idle lead answers statements directly: {msg}");
        }
        // Explicit action commands still wait for the real lead turn, even when busy.
        for cmd in [
            "Fixa kraschen i ljudet",
            "Lägg till en sökknapp",
            "Kolla om testerna gick igenom",
            "Bygg en ny version",
        ] {
            assert!(!should_quick_answer("user", "lead", "lead", cmd, true), "command must not fire quick answer: {cmd}");
        }
        // The live question that went unanswered while the Jarvis lead was busy 248 s.
        let live = "när lägger du till så att jag kan ladda upp filer till dig";
        assert!(is_quick_question("user", "lead", "lead", live), "live Jarvis question must classify as quick");
        assert!(should_quick_answer("user", "lead", "lead", live, true));
    }

    #[test]
    fn conditional_commands_are_not_questions() {
        for cmd in [
            "När du är klar, släpp en ny version",
            "när ni är klara, släpp en ny version",
            "When you are done, release a new version",
        ] {
            assert!(!is_quick_question("user", "lead", "lead", cmd), "conditional command must not be quick: {cmd}");
            assert!(!should_quick_answer("user", "lead", "lead", cmd, true), "conditional command must wait while busy: {cmd}");
        }
        assert!(is_quick_question("user", "lead", "lead", "När du har tid, vad är status?"), "a real question ending in ? still works");
    }

    #[test]
    fn bare_acks_do_not_trigger_quick_answers() {
        for ack in ["ja", "ok", "Ok!", "kör på 2", "kör på alternativ 2", "ja tack", "nej", "tack", "absolut", "gör det", "ok kör"] {
            assert!(!is_quick_question("user", "lead", "lead", ack), "ack must not be a quick question: {ack}");
            assert!(!should_quick_answer("user", "lead", "lead", ack, true), "ack must not trigger a quick answer while busy: {ack}");
        }
        // Real statements/questions still fire while the lead is busy.
        assert!(should_quick_answer("user", "lead", "lead", "du har ju inte bytt modeller", true));
        assert!(should_quick_answer("user", "lead", "lead", "Hur går det med röstläget?", true));
    }
}
