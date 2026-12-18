//! Members-as-JSON import/export (compatible with Agent Teams AI's "Edit as JSON"),
//! team files, and agent-kit profile import.

use crate::model::{Effort, Member, Provider};
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// One member in portable JSON. Unknown fields are ignored; aliases cover other tools.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PortableMember {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub role: String,
    #[serde(default, alias = "prompt", alias = "systemPrompt", alias = "instructions")]
    pub workflow: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, alias = "provider", rename = "providerId", skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub worktree: bool,
}

impl PortableMember {
    pub fn is_lead(&self) -> bool {
        let r = self.role.to_ascii_lowercase();
        r == "lead" || r == "team-lead" || r == "team_lead" || r == "leader"
    }

    pub fn from_member(m: &Member, account_name: Option<String>) -> PortableMember {
        PortableMember {
            name: m.name.clone(),
            role: if m.is_lead { "lead".into() } else { "member".into() },
            workflow: m.prompt.clone(),
            model: Some(m.model.clone()).filter(|s| !s.is_empty()),
            effort: (m.effort != Effort::Default).then(|| m.effort.as_str().to_string()),
            provider_id: Some(m.provider.as_str().to_string()),
            account: account_name,
            worktree: m.worktree,
        }
    }

    /// Builds a member. Returns a warning when a field had to fall back.
    pub fn to_member(&self, team_id: &str, position: i64) -> (Member, Option<String>) {
        let mut warning = None;
        let provider = match self.provider_id.as_deref() {
            None => Provider::Claude,
            Some(p) => Provider::parse(p).unwrap_or_else(|| {
                warning = Some(format!(
                    "{}: okänd provider \"{p}\", använder Claude Code",
                    self.name
                ));
                Provider::Claude
            }),
        };
        let mut m = Member::new(team_id, &self.name, self.is_lead());
        m.prompt = self.workflow.clone();
        m.provider = provider;
        m.model = self
            .model
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| provider.default_model().to_string());
        m.effort = self.effort.as_deref().map(Effort::parse).unwrap_or_default();
        m.worktree = self.worktree;
        m.position = position;
        (m, warning)
    }
}

/// Valid member names: letters, digits, `-` and `_`, 1-40 chars, not reserved.
pub fn validate_member_name(name: &str) -> Result<()> {
    let n = name.trim();
    if n.is_empty() {
        bail!("Namnet får inte vara tomt");
    }
    if n.len() > 40 {
        bail!("Namnet \"{n}\" är för långt (max 40 tecken)");
    }
    if !n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        bail!("\"{n}\" får bara innehålla a-z, 0-9, - och _");
    }
    if matches!(n.to_ascii_lowercase().as_str(), "user" | "team" | "all" | "everyone") {
        bail!("\"{n}\" är ett reserverat namn");
    }
    Ok(())
}

/// Parses member JSON: a list, `{ "members": [...] }`, or a single object.
pub fn parse_members_json(text: &str) -> Result<Vec<PortableMember>> {
    let v: serde_json::Value =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).context("Ogiltig JSON")?;
    let arr = match v {
        serde_json::Value::Array(a) => a,
        serde_json::Value::Object(ref o) if o.contains_key("members") => o["members"]
            .as_array()
            .cloned()
            .ok_or_else(|| anyhow!("\"members\" måste vara en lista"))?,
        serde_json::Value::Object(_) => vec![v],
        _ => bail!("Förväntade en lista med medlemmar"),
    };
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (i, item) in arr.into_iter().enumerate() {
        let m: PortableMember = serde_json::from_value(item)
            .with_context(|| format!("Medlem nummer {} har fel format", i + 1))?;
        validate_member_name(&m.name).with_context(|| format!("Medlem nummer {}", i + 1))?;
        if !seen.insert(m.name.to_ascii_lowercase()) {
            bail!("Namnet \"{}\" finns två gånger", m.name);
        }
        out.push(m);
    }
    Ok(out)
}

pub fn members_to_json(members: &[PortableMember]) -> String {
    serde_json::to_string_pretty(members).unwrap_or_else(|_| "[]".into())
}

/// A whole team as a portable file (used by team export and templates).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PortableTeam {
    #[serde(default)]
    pub jarvis_team: u32,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub lead: Option<PortableMember>,
    #[serde(default)]
    pub members: Vec<PortableMember>,
}

/// An agent-kit profile turned into a team draft.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct KitProfile {
    pub name: String,
    pub lead_prompt: String,
    pub members: Vec<PortableMember>,
    pub warnings: Vec<String>,
}

fn read_opt(p: &Path) -> Option<String> {
    std::fs::read_to_string(p).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn strip_front_matter(s: &str) -> String {
    let t = s.trim_start_matches('\u{feff}');
    if let Some(rest) = t.strip_prefix("---") {
        if let Some(end) = rest.find("\n---") {
            return rest[end + 4..].trim().to_string();
        }
    }
    t.trim().to_string()
}

/// Lists profiles in an agent-kit folder (skips `_template`).
pub fn list_kit_profiles(kit: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(kit.join("profiles"))
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter(|e| e.path().is_dir())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| !n.starts_with('_'))
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// Reads `profiles/<name>` of an agent-kit checkout.
/// Members come from `team/members.json`; the lead prompt is
/// `base/lean/LEAD.md` (or `base/LEAD.md`) + the profile's `LEAD.md` + `RULES.md`.
pub fn load_kit_profile(kit: &Path, name: &str) -> Result<KitProfile> {
    let prof = kit.join("profiles").join(name);
    if !prof.is_dir() {
        bail!("Profilen \"{name}\" finns inte i {}", kit.display());
    }
    let mut warnings = Vec::new();
    let members = match std::fs::read_to_string(prof.join("team").join("members.json")) {
        Ok(t) => parse_members_json(&t)?,
        Err(_) => {
            warnings.push("Profilen saknar team/members.json, så teamet får bara en lead".into());
            Vec::new()
        }
    };
    let base_lead = read_opt(&kit.join("base").join("lean").join("LEAD.md"))
        .or_else(|| read_opt(&kit.join("base").join("LEAD.md")));
    let parts: Vec<String> = [
        base_lead,
        read_opt(&prof.join("LEAD.md")),
        read_opt(&prof.join("RULES.md")),
    ]
    .into_iter()
    .flatten()
    .map(|s| strip_front_matter(&s))
    .collect();
    Ok(KitProfile { name: name.to_string(), lead_prompt: parts.join("\n\n"), members, warnings })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_agent_teams_members_json() {
        let json = r#"[
          {"name":"helper","role":"member","workflow":"Help.","model":"deepseek/deepseek-flash","providerId":"opencode"},
          {"name":"reviewer","role":"member","workflow":"Review.","model":"claude-opus-5-5","effort":"high"}
        ]"#;
        let m = parse_members_json(json).unwrap();
        assert_eq!(m.len(), 2);
        let (helper, w) = m[0].to_member("t", 0);
        assert!(w.is_none());
        assert_eq!(helper.provider, Provider::OpenCode);
        let (rev, _) = m[1].to_member("t", 1);
        assert_eq!(rev.provider, Provider::Claude);
        assert_eq!(rev.effort, Effort::High);
    }

    #[test]
    fn rejects_duplicates_and_bad_names() {
        assert!(parse_members_json(r#"[{"name":"a"},{"name":"A"}]"#).is_err());
        assert!(parse_members_json(r#"[{"name":"bad name"}]"#).is_err());
        assert!(parse_members_json(r#"[{"name":"user"}]"#).is_err());
        assert!(parse_members_json("not json").is_err());
    }

    #[test]
    fn accepts_wrapped_and_single() {
        assert_eq!(parse_members_json(r#"{"members":[{"name":"x"}]}"#).unwrap().len(), 1);
        assert_eq!(parse_members_json(r#"{"name":"x","prompt":"p"}"#).unwrap()[0].workflow, "p");
    }

    #[test]
    fn unknown_provider_warns() {
        let m = parse_members_json(r#"[{"name":"x","providerId":"cursor"}]"#).unwrap();
        let (mem, w) = m[0].to_member("t", 0);
        assert_eq!(mem.provider, Provider::Claude);
        assert!(w.unwrap().contains("cursor"));
    }

    #[test]
    fn round_trip_export() {
        let mut mem = Member::new("t", "dev", false);
        mem.provider = Provider::Codex;
        mem.model = "gpt-6.3".into();
        mem.effort = Effort::Medium;
        let p = PortableMember::from_member(&mem, None);
        let json = members_to_json(&[p]);
        let back = parse_members_json(&json).unwrap();
        let (m2, _) = back[0].to_member("t", 0);
        assert_eq!(m2.provider, Provider::Codex);
        assert_eq!(m2.effort, Effort::Medium);
        assert_eq!(m2.model, "gpt-6.3");
    }

    #[test]
    fn loads_kit_profile() {
        let dir = tempfile::tempdir().unwrap();
        let k = dir.path();
        std::fs::create_dir_all(k.join("base/lean")).unwrap();
        std::fs::create_dir_all(k.join("profiles/demo/team")).unwrap();
        std::fs::create_dir_all(k.join("profiles/_template")).unwrap();
        std::fs::write(k.join("base/lean/LEAD.md"), "---\nname: lead\n---\nYou lead.").unwrap();
        std::fs::write(k.join("profiles/demo/RULES.md"), "Rules here.").unwrap();
        std::fs::write(
            k.join("profiles/demo/team/members.json"),
            r#"[{"name":"dev","role":"member","workflow":"w"}]"#,
        )
        .unwrap();
        assert_eq!(list_kit_profiles(k), vec!["demo".to_string()]);
        let p = load_kit_profile(k, "demo").unwrap();
        assert_eq!(p.members.len(), 1);
        assert!(p.lead_prompt.starts_with("You lead."));
        assert!(p.lead_prompt.contains("Rules here."));
        assert!(load_kit_profile(k, "nope").is_err());
    }
}
