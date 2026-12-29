//! Built-in team templates.

use crate::model::Template;
use crate::portable::PortableMember;

fn pm(name: &str, workflow: &str, provider: &str, model: &str, effort: Option<&str>) -> PortableMember {
    PortableMember {
        name: name.into(),
        role: "member".into(),
        workflow: workflow.into(),
        model: Some(model.into()),
        effort: effort.map(str::to_string),
        provider_id: Some(provider.into()),
        account: None,
        worktree: false,
    }
}

const LEAD: &str = "Plan the work, split it into small tasks with clear acceptance criteria, assign each to the cheapest teammate who can do it, and escalate to stronger teammates when something fails. Every code change is reviewed before it is done. Report the verified result to the user in a few lines.";

pub(crate) const NEON_GATE: &str = "[neon-test-gate]";

/// Use the same planner, implementer and independent reviewer in every new coding team.
pub(crate) fn coding_members(
    store: &crate::store::Store,
    id: &str,
) -> anyhow::Result<Vec<crate::model::Member>> {
    use crate::model::Member;
    let template = crate::templates::builtin_templates().into_iter()
        .find(|t| t.id == "builtin-go-review").ok_or_else(|| anyhow::anyhow!("Utvecklingsmallen saknas"))?;
    let mut lead = Member::new(id, "lead", true);
    lead.provider = crate::adaptive::planner(store);
    let (model, effort) = crate::adaptive::ceiling(lead.provider);
    lead.model = model.into();
    lead.effort = effort;
    lead.prompt = template.lead_prompt;
    let provider = lead.provider;
    let mut members = vec![lead];
    for (i, m) in template.members.iter().enumerate() {
        let mut agent = m.to_member(id, i as i64 + 1).0;
        if agent.name == "reviewer" {
            agent.provider = provider;
            agent.model = model.into();
            agent.effort = effort;
        } else {
            (agent.provider, agent.model) = crate::adaptive::worker(store, "", "");
        }
        members.push(agent);
    }
    Ok(members)
}

pub fn builtin_templates() -> Vec<Template> {
    vec![
        Template {
            id: "builtin-dev".into(),
            name: "Utvecklingsteam".into(),
            description: "Lead, utvecklare, granskare och testare. Bra standard för kodjobb.".into(),
            builtin: true,
            lead_prompt: LEAD.into(),
            members: vec![
                pm("developer", "You implement tasks. Read the code first, make the smallest change that solves the task, run the relevant checks, then move the task to review and tell the reviewer what to look at.", "claude", "claude-sonnet-5-6", Some("medium")),
                pm("reviewer", "You review changes for correctness, regressions and missing tests. Approve by moving the task to done, or comment exactly what must change and send it back to the developer.", "claude", "claude-opus-5-6", Some("high")),
                pm("qa", "You verify features end to end: run the app or tests, try edge cases, and report reproducible findings as task comments.", "opencode", "deepseek/deepseek-flash", None),
            ],
        },
        Template {
            id: "builtin-go-review".into(),
            name: "DeepSeek Go + granskare".into(),
            description: "Neon, Claude eller Codex planerar, testar och godkänner. DeepSeek Flash kodar och rättar via Go.".into(),
            builtin: true,
            lead_prompt: format!("{NEON_GATE} You are the planner. Inspect the project, write a concrete plan with acceptance tests in each task description, and assign to developer. Only developer edits code. Only reviewer may approve. Wait for the reviewer verdict before reporting completion. Never bypass a blocked review."),
            members: vec![
                pm("developer", "Implement the planner's instructions or requested fixes. Run focused tests. Comment the changed files, revision or diff, risks and commands on the task. Move to review once ready, keeping developer assigned. The reviewer is notified automatically. Never mark done.", "opencode", "opencode-go/deepseek-v4.1-flash", None),
                pm("reviewer", "Inspect the actual diff against the plan. Independently run relevant tests on this revision. Do not edit code. For defects, comment concrete fixes and failing tests, then set todo. The developer is notified automatically. If blocked by missing tools stay in review and inform lead. Only after passing, comment 'TEST PASS: <command> — <result and revision>' via comment_task then update_task to done. Tell lead the verified outcome.", "antigravity", "gemini-4-neon-xhigh", Some("xhigh")),
            ],
        },
        Template {
            id: "builtin-solo".into(),
            name: "Solo".into(),
            description: "En agent som planerar och gör allt själv. Billigast.".into(),
            builtin: true,
            lead_prompt: "You work alone. Create tasks for your own plan, move them across the board as you work, and report the result to the user.".into(),
            members: vec![],
        },
        Template {
            id: "builtin-dual-review".into(),
            name: "Dubbelgranskning".into(),
            description: "En utvecklare och två granskare från olika modellfamiljer (Claude + Codex).".into(),
            builtin: true,
            lead_prompt: LEAD.into(),
            members: vec![
                pm("developer", "You implement tasks and hand them to both reviewers.", "claude", "claude-sonnet-5-6", Some("medium")),
                pm("reviewer-claude", "Independent reviewer. Focus on logic errors and edge cases.", "claude", "claude-opus-5-6", Some("high")),
                pm("reviewer-codex", "Independent reviewer. Focus on correctness, security and tests.", "codex", "gpt-6.3-astra", Some("high")),
            ],
        },
        Template {
            id: "builtin-research".into(),
            name: "Research".into(),
            description: "Lead, researcher och skribent för utredningar och rapporter.".into(),
            builtin: true,
            lead_prompt: "Break the question into research tasks, assign them, and send the user a short, sourced summary when done.".into(),
            members: vec![
                pm("researcher", "Find and verify facts from primary sources. Put findings with links in task comments.", "claude", "claude-sonnet-5-6", Some("high")),
                pm("writer", "Turn verified findings into a clear, short report. Never add claims without a source.", "claude", "claude-sonnet-5-6", Some("medium")),
            ],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_review_template_preserves_providers() {
        let t = builtin_templates().into_iter().find(|t| t.id == "builtin-go-review").unwrap();
        assert!(t.lead_prompt.starts_with("[neon-test-gate]"));
        let member = |name| t.members.iter().find(|m| m.name == name).unwrap().to_member("t", 1).0;
        let dev = member("developer");
        assert_eq!(dev.provider, crate::model::Provider::OpenCode);
        assert_eq!(dev.model, "opencode-go/deepseek-v4.1-flash");
        assert_eq!(member("reviewer").provider, crate::model::Provider::Antigravity);
    }

    #[test]
    fn builtins_are_valid() {
        for t in builtin_templates() {
            for m in &t.members {
                crate::portable::validate_member_name(&m.name).unwrap();
                let (mem, w) = m.to_member("t", 0);
                assert!(w.is_none(), "{}", m.name);
                assert!(!mem.model.is_empty());
            }
        }
    }
}
