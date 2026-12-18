//! Watches a team's GitHub issues and pull requests and wakes the team's issue agent.
//!
//! Anton asks the `gh` CLI (already signed in on this machine) for open issues and PRs
//! in the team's project folder every few minutes. Anything new or updated since the last
//! look is sent as one message to the member named [`WATCHER`]. Nothing is posted to GitHub.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

/// The member that gets GitHub news. Add a member with this name to turn the watcher on.
pub const WATCHER: &str = "issue-fixer";
/// Sender name shown in chat for these messages.
pub const SENDER: &str = "github";
/// How often a team's repo is checked.
pub const POLL_EVERY: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GhItem {
    #[serde(skip)]
    pub kind: Kind,
    pub number: i64,
    pub title: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub author: Option<Author>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Author {
    #[serde(default)]
    pub login: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    Issue,
    Pr,
}

impl GhItem {
    fn key(&self) -> String {
        match self.kind {
            Kind::Issue => format!("issue#{}", self.number),
            Kind::Pr => format!("pr#{}", self.number),
        }
    }
}

fn gh(project: &Path, args: &[&str]) -> Result<String> {
    let mut c = std::process::Command::new("gh");
    c.args(args).current_dir(project).stdin(std::process::Stdio::null());
    crate::providers::hide_window(&mut c);
    let out = c.output().context("GitHub CLI (gh) hittades inte. Installera den och kör gh auth login.")?;
    if !out.status.success() {
        bail!("gh {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// Open issues and pull requests of the repo in `project`.
pub fn poll(project: &Path) -> Result<Vec<GhItem>> {
    let fields = "number,title,updatedAt,url,author";
    let mut items = vec![];
    for (kind, sub) in [(Kind::Issue, "issue"), (Kind::Pr, "pr")] {
        let text = gh(project, &[sub, "list", "--state", "open", "--limit", "50", "--json", fields])?;
        let mut list: Vec<GhItem> = serde_json::from_str(&text).with_context(|| format!("gh {sub} list gav oväntat svar"))?;
        for i in &mut list {
            i.kind = kind;
        }
        items.extend(list);
    }
    Ok(items)
}

/// Items that are new or changed since `seen`, and the new `seen` map
/// (closed items drop out of it, so a reopened issue counts as new again).
pub fn changes(seen: &BTreeMap<String, String>, items: &[GhItem]) -> (Vec<GhItem>, BTreeMap<String, String>) {
    let mut fresh = vec![];
    let mut next = BTreeMap::new();
    for i in items {
        let key = i.key();
        if seen.get(&key) != Some(&i.updated_at) {
            fresh.push(i.clone());
        }
        next.insert(key, i.updated_at.clone());
    }
    (fresh, next)
}

/// The message the issue agent wakes up to.
pub fn compose(items: &[GhItem]) -> String {
    let mut out = String::from("New or updated on GitHub since the last check:\n");
    for i in items {
        let what = match i.kind {
            Kind::Issue => "Issue",
            Kind::Pr => "PR",
        };
        let by = i.author.as_ref().map(|a| format!(" by @{}", a.login)).unwrap_or_default();
        out.push_str(&format!("- {what} #{}: {}{by} {}\n", i.number, i.title, i.url));
    }
    out.push_str("\nRead each one with `gh issue view <n> --comments` or `gh pr view <n> --comments` / `gh pr diff <n>`, then handle it as your role says.");
    out
}

/// Per-team settings: watch GitHub, and how often the lead makes a plan (0 = never).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Watch {
    pub on: bool,
    pub plan_hours: u32,
}

impl Watch {
    pub fn defer_plan(&self, store: &crate::store::Store, members: &[crate::model::Member], last: i64, now: i64) -> bool {
        use crate::model::Provider;
        // Zero explicitly requests an immediate plan. Leave the owner's work alone.
        if self.plan_hours == 0 || last == 0 { return false; }
        let Some(lead) = members.iter().find(|m| m.is_lead) else { return false; };
        if lead.provider == Provider::OpenCode && !lead.model.starts_with("opencode-go/") { return false; }
        let Some(q) = crate::quota::load(store, lead.provider, lead.account_id.as_deref()) else { return false; };
        q.windows.iter().any(|w| {
            let relevant = match lead.provider {
                Provider::Antigravity => w.label.starts_with("Gemini · "),
                Provider::Codex | Provider::Claude | Provider::OpenCode =>
                    matches!(w.label.as_str(), "Veckogräns" | "5-timmarsgräns" | "Månadsgräns"),
            };
            relevant && w.resets_at_ms.is_some_and(|reset| reset > now)
                && w.remaining_pct.is_some_and(|left| left <= 10)
        })
    }

    /// Default: on when the team has an issue agent, plan every 6 hours.
    pub fn load(store: &crate::store::Store, team_id: &str) -> Watch {
        if team_id == crate::assistant::ID {
            return Watch { on: false, plan_hours: 0 };
        }
        let has_agent = store
            .members(team_id)
            .map(|ms| ms.iter().any(|m| m.name.eq_ignore_ascii_case(WATCHER)))
            .unwrap_or(false);
        Watch {
            on: store.get_meta(&format!("github_watch:{team_id}")).map(|v| v == "1").unwrap_or(has_agent),
            plan_hours: store.get_meta(&format!("plan_hours:{team_id}")).and_then(|v| v.parse().ok()).unwrap_or(6),
        }
    }

    pub fn save(&self, store: &crate::store::Store, team_id: &str) -> Result<()> {
        store.set_meta(&format!("github_watch:{team_id}"), if self.on { "1" } else { "0" })?;
        store.set_meta(&format!("plan_hours:{team_id}"), &self.plan_hours.to_string())
    }
}

/// Who gets GitHub news: the issue agent if the team has one, else the lead.
pub fn recipient(members: &[crate::model::Member]) -> String {
    members
        .iter()
        .find(|m| m.name.eq_ignore_ascii_case(WATCHER))
        .map(|m| m.name.clone())
        .unwrap_or_else(|| "lead".into())
}

pub fn plan_key(team_id: &str) -> String {
    format!("plan_last:{team_id}")
}

/// The planning round the lead gets every few hours.
pub fn plan_prompt(hours: u32) -> String {
    format!(
        "Planning round (Anton asks for this every {hours} h while the team runs). Look at the whole picture and decide what happens next:\n\
1. Open issues and pull requests: `gh issue list`, `gh pr list` (skip if the project has no GitHub repo).\n\
2. What changed since the last release: `gh release list --limit 3` and `git log --oneline <last tag>..HEAD`.\n\
3. The board (`list_tasks`): what is stuck, what is done but not shipped.\n\n\
Then send `user` ONE short plan in Swedish with three headings: **Nu** (what the team starts now, at most 3), **Behöver fixas** (bugs and risks, most important first) and **Redo att släppa** (what could be released and what is missing).\n\
Create and assign board tasks for the Nu items yourself, unless they need the owner's decision. Never push, release, merge or post on GitHub without the owner's OK. If nothing changed since your last plan, send nothing."
    )
}

pub fn seen_key(team_id: &str) -> String {
    format!("github_seen:{team_id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn personal_chat_never_runs_team_planning() {
        let store=crate::store::Store::open_in_memory().unwrap();
        let watch=Watch::load(&store,crate::assistant::ID);
        assert_eq!(watch.plan_hours,0);
        assert!(!watch.on);
    }

    #[test]
    fn automatic_planning_reserves_last_quota_for_owner() {
        use crate::{model::{Provider,Member},quota::{AccountQuota,QuotaWindow}};
        let store=crate::store::Store::open_in_memory().unwrap();
        let mut lead=Member::new("x","lead",true);
        lead.provider=Provider::Codex;
        let members=[lead];
        let watch=Watch::load(&store,"x");
        let q=AccountQuota{provider:Provider::Codex, account_id:None,plan:None,note:None,checked_at_ms:1000, windows:vec![
            QuotaWindow{label:"Veckogräns".into(),remaining_pct:Some(8),resets_at_ms:Some(9000),status:"ok".into()}
        ]};
        crate::quota::save(&store,&q);
        assert!(watch.defer_plan(&store,&members,1,2000));
        assert!(!watch.defer_plan(&store,&members,0,2000));
        assert!(!watch.defer_plan(&store,&members,1,9000));
    }

    fn item(kind: Kind, n: i64, upd: &str) -> GhItem {
        GhItem { kind, number: n, title: format!("t{n}"), updated_at: upd.into(), url: String::new(), author: None }
    }

    #[test]
    fn only_new_or_changed_items_wake_the_agent() {
        let first = vec![item(Kind::Issue, 1, "a"), item(Kind::Pr, 1, "a")];
        let (fresh, seen) = changes(&BTreeMap::new(), &first);
        assert_eq!(fresh.len(), 2, "issue #1 and PR #1 are different things");
        let (fresh, _) = changes(&seen, &first);
        assert!(fresh.is_empty());
        let second = vec![item(Kind::Issue, 1, "b"), item(Kind::Issue, 2, "a")];
        let (fresh, seen2) = changes(&seen, &second);
        assert_eq!(fresh.iter().map(|i| i.number).collect::<Vec<_>>(), vec![1, 2]);
        assert!(!seen2.contains_key("pr#1"), "closed PRs are forgotten");
    }

    #[test]
    fn parses_gh_json() {
        let v: Vec<GhItem> = serde_json::from_str(
            r#"[{"number":7,"title":"Crash","updatedAt":"2026-12-01T10:00:00Z","url":"u","author":{"login":"x"}}]"#,
        )
        .unwrap();
        assert_eq!(v[0].number, 7);
        assert!(compose(&v).contains("Issue #7: Crash by @x"));
    }
}
