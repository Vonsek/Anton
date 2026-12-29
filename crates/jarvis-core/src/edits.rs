//! Saves a form without undoing what someone else did while it was open.
//! Only the fields the owner changed are written. A long text that was changed in both
//! places is not merged: the save stops, and the form shows the other text.
use crate::model::{Member, Task, Team};
use crate::store::Store;
use anyhow::Result;

/// The text in the database is newer than the one the form started from.
#[derive(Debug)]
pub struct Newer {
    pub text: String,
}

impl std::fmt::Display for Newer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Någon annan ändrade texten medan du skrev. Din text är kvar här.")
    }
}

impl std::error::Error for Newer {}

fn choice<T: PartialEq + Clone>(opened: &T, mine: &T, now: &T) -> T {
    if mine == opened { now.clone() } else { mine.clone() }
}

fn text(opened: &str, mine: &str, now: &str) -> Result<String> {
    if mine == opened {
        return Ok(now.to_owned());
    }
    if now != opened && now != mine {
        return Err(Newer { text: now.to_owned() }.into());
    }
    Ok(mine.to_owned())
}

/// Returns the task as saved.
pub fn save_task(s: &Store, opened: &Task, mine: &Task) -> Result<Task> {
    s.write(|| {
        let now = s.task(&opened.id)?;
        let next = Task {
            title: choice(&opened.title, &mine.title, &now.title),
            description: text(&opened.description, &mine.description, &now.description)?,
            status: choice(&opened.status, &mine.status, &now.status),
            assignee: choice(&opened.assignee, &mine.assignee, &now.assignee),
            ..now.clone()
        };
        if next == now {
            return Ok(now);
        }
        s.update_task(&next)?;
        s.task(&next.id)
    })
}

/// `account_picked`: the owner chose the account. Otherwise Anton may have moved it meanwhile.
pub fn save_member(s: &Store, opened: &Member, mine: &Member, account_picked: bool) -> Result<Member> {
    s.write(|| {
        let now = s.member(&opened.id)?;
        // A model belongs to its service, so they are one choice.
        let engine = |m: &Member| (m.provider, m.model.clone());
        let (provider, model) = choice(&engine(opened), &engine(mine), &engine(&now));
        let account_id = if (account_picked && provider == mine.provider) || provider != now.provider {
            mine.account_id.clone()
        } else {
            now.account_id.clone()
        };
        let next = Member {
            name: choice(&opened.name, &mine.name, &now.name),
            prompt: text(&opened.prompt, &mine.prompt, &now.prompt)?,
            provider,
            model,
            effort: choice(&opened.effort, &mine.effort, &now.effort),
            account_id,
            worktree: choice(&opened.worktree, &mine.worktree, &now.worktree),
            ..now.clone()
        };
        if next == now {
            return Ok(now);
        }
        if crate::assistant::is_direct(&next.team_id) {
            crate::assistant::configure(s, &next)?;
        } else {
            s.update_member(&next)?;
            if next.provider != now.provider {
                // A new service cannot resume the old conversation.
                s.update_runtime(&next.id, |r| r.session_id = None)?;
            }
        }
        s.member(&next.id)
    })
}

pub fn save_team(s: &Store, opened: &Team, mine: &Team) -> Result<Team> {
    s.write(|| {
        let now = s.team(&opened.id)?;
        let next = Team {
            name: choice(&opened.name, &mine.name, &now.name),
            description: text(&opened.description, &mine.description, &now.description)?,
            project_path: choice(&opened.project_path, &mine.project_path, &now.project_path),
            permission_mode: choice(&opened.permission_mode, &mine.permission_mode, &now.permission_mode),
            isolate_plugins: choice(&opened.isolate_plugins, &mine.isolate_plugins, &now.isolate_plugins),
            ..now.clone()
        };
        if next != now {
            s.update_team(&next)?;
        }
        s.team(&next.id)
    })
}

/// The project memory of a team. Returns the text as saved.
pub fn save_notes(s: &Store, team: &str, opened: &str, mine: &str) -> Result<String> {
    s.write(|| {
        let now = crate::workday::notes(s, team)?;
        let next = text(opened, mine, &now)?;
        if next != now {
            crate::workday::remember(s, team, &next)?;
        }
        crate::workday::notes(s, team)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Effort, PermissionMode, Provider, TaskStatus, USER};

    struct Fixture {
        _dir: tempfile::TempDir,
        s: Store,
        team: Team,
        lead: Member,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Store::open(&dir.path().join("jarvis.db")).unwrap();
        let team = Team {
            id: "shop".into(), name: "Shop".into(), description: "Old".into(), project_path: String::new(),
            permission_mode: PermissionMode::Auto, isolate_plugins: false, created_at: 1,
        };
        let mut lead = Member::new(&team.id, "lead", true);
        lead.prompt = "Old prompt".into();
        s.create_team(&team, std::slice::from_ref(&lead)).unwrap();
        let lead = s.member(&lead.id).unwrap();
        Fixture { _dir: dir, s, team, lead }
    }

    #[test]
    fn a_task_keeps_what_an_agent_changed_while_it_was_open() {
        let f = fixture();
        let opened = f.s.create_task(&f.team.id, "Cart", "Old text", None, USER).unwrap();
        f.s.update_task(&Task { status: TaskStatus::InProgress, description: "Agent text".into(), ..opened.clone() }).unwrap();

        let saved = save_task(&f.s, &opened, &Task { title: "Cart page".into(), ..opened.clone() }).unwrap();
        assert_eq!((saved.title.as_str(), saved.description.as_str(), saved.status), ("Cart page", "Agent text", TaskStatus::InProgress));

        let error = save_task(&f.s, &opened, &Task { description: "My text".into(), ..opened.clone() }).unwrap_err();
        assert_eq!(error.downcast_ref::<Newer>().unwrap().text, "Agent text");
        assert_eq!(f.s.task(&opened.id).unwrap().description, "Agent text", "a conflict writes nothing");

        // The form now starts from the other text, so saving again is a deliberate choice.
        let seen = Task { description: "Agent text".into(), ..opened.clone() };
        assert_eq!(save_task(&f.s, &seen, &Task { description: "My text".into(), ..opened }).unwrap().description, "My text");
    }

    #[test]
    fn a_member_keeps_a_service_and_model_that_changed_together() {
        let f = fixture();
        let opened = f.lead.clone();
        let moved = Member { provider: Provider::Codex, model: Provider::Codex.default_model().into(), ..opened.clone() };
        f.s.update_member(&moved).unwrap();
        let saved = save_member(&f.s, &opened, &Member { effort: Effort::High, prompt: "New prompt".into(), ..opened.clone() }, false).unwrap();
        assert_eq!((saved.provider, saved.model.as_str()), (Provider::Codex, Provider::Codex.default_model()));
        assert_eq!((saved.effort, saved.prompt.as_str()), (Effort::High, "New prompt"));

        assert!(save_member(&f.s, &opened, &Member { prompt: "Third".into(), ..opened.clone() }, false)
            .unwrap_err().is::<Newer>());
    }

    #[test]
    fn team_settings_and_notes_keep_newer_values() {
        let f = fixture();
        f.s.update_team(&Team { project_path: "R:/shop".into(), ..f.team.clone() }).unwrap();
        let saved = save_team(&f.s, &f.team, &Team { name: "Store".into(), ..f.team.clone() }).unwrap();
        assert_eq!((saved.name.as_str(), saved.project_path.as_str()), ("Store", "R:/shop"));

        crate::workday::remember(&f.s, &f.team.id, "From the agent").unwrap();
        assert!(save_notes(&f.s, &f.team.id, "", "Mine").unwrap_err().is::<Newer>());
        assert_eq!(save_notes(&f.s, &f.team.id, "", "").unwrap(), "From the agent");
        assert_eq!(save_notes(&f.s, &f.team.id, "From the agent", "Mine").unwrap(), "Mine");
    }
}
