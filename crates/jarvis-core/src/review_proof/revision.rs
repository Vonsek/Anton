//! Link a workspace check to a Git revision only when the exact copy is attributable.
use crate::{
    archive::ArchiveEntry,
    model::{new_id, now_ms, Task},
    org::{self, OrgVerifiedResult, VerificationKind, VerificationStatus},
    storage::git_text,
    store::Store,
};
use anyhow::Result;
use rusqlite::{params, OptionalExtension};
use std::path::Path;

/// Scope a review to the current commit even when local edits mean that a
/// runner receipt cannot be attributed to that commit. Projects in a
/// subdirectory still belong to their enclosing worktree.
pub(super) fn head(source: &Path) -> Result<Option<String>> {
    for parent in source.ancestors() {
        if !parent.join(".git").try_exists()? {
            continue;
        }
        let status = git_text(
            source,
            &["status", "--porcelain=v2", "--branch", "--no-ahead-behind", "--untracked-files=no"],
        )?;
        let oid = status
            .lines()
            .find_map(|line| line.strip_prefix("# branch.oid "))
            .ok_or_else(|| anyhow::anyhow!("Could not determine the project revision."))?;
        anyhow::ensure!(
            oid == "(initial)"
                || matches!(oid.len(), 40 | 64) && oid.bytes().all(|c| c.is_ascii_hexdigit()),
            "Invalid project revision."
        );
        return Ok(Some(oid.to_owned()));
    }
    Ok(None)
}

#[derive(PartialEq, Eq)]
pub(super) struct Revision {
    sha: String,
    branch: String,
    message: String,
}

impl Revision {
    pub(super) fn clean(source: &Path, entries: &[ArchiveEntry]) -> Result<Option<Self>> {
        // Source copies may include ignored local files, or omit tracked links or
        // private files. In either case the digest is useful but HEAD is not proof.
        if !source.join(".git").try_exists()? {
            return Ok(None);
        }
        let status = git_text(source, &["status", "--porcelain", "--untracked-files=normal"])?;
        if !status.is_empty() {
            return Ok(None);
        }
        let files = git_text(source, &["ls-files", "-v", "-z"])?;
        let mut tracked = files
            .split_terminator('\0')
            .filter_map(|s| s.strip_prefix("H "))
            .collect::<Vec<_>>();
        tracked.sort_unstable();
        if files.split_terminator('\0').count() != tracked.len()
            || !tracked.into_iter().eq(entries.iter().map(|e| e.path.as_str()))
        {
            return Ok(None);
        }
        let sha = git_text(source, &["rev-parse", "--verify", "HEAD"])?;
        if !matches!(sha.len(), 40 | 64) || !sha.bytes().all(|v| v.is_ascii_hexdigit()) {
            return Ok(None);
        }
        let branch = git_text(source, &["rev-parse", "--abbrev-ref", "HEAD"])?;
        let message = git_text(source, &["log", "-1", "--format=%B", &sha])?;
        Ok(Some(Self { sha, branch, message }))
    }

    pub(super) fn record(&self, store: &Store, task: &Task, log: &Path, passed: bool, check: crate::lab::Check) -> Result<()> {
        // The Git author belongs to the machine owner. Only a completed turn
        // which actually changed HEAD can attribute the commit to an agent.
        let author: Option<String> = store
            .conn()
            .query_row(
                "SELECT MIN(member) FROM org_runs WHERE team_id=?1 AND task_id=?2
             AND status='completed' AND head_after=?3 AND head_before IS NOT NULL
             AND head_before<>head_after GROUP BY task_id HAVING COUNT(DISTINCT member)=1",
                params![task.team_id, task.id, self.sha],
                |r| r.get(0),
            )
            .optional()?;
        if author.is_none() && !crate::status::refers_to_number(&self.message, task.number) {
            return Ok(());
        }
        let project_id = store
            .conn()
            .query_row(
                "SELECT p.id FROM org_projects p JOIN teams t
             ON p.name=t.name COLLATE NOCASE AND p.root_path=t.project_path WHERE t.id=?1",
                [&task.team_id],
                |r| r.get(0),
            )
            .optional()?;
        let receipt = OrgVerifiedResult {
            id: new_id(),
            project_id,
            team_id: Some(task.team_id.clone()),
            task_id: Some(task.id.clone()),
            kind: VerificationKind::Test,
            commit_sha: self.sha.clone(),
            branch: self.branch.clone(),
            status: if passed {
                VerificationStatus::Pass
            } else {
                VerificationStatus::Fail
            },
            summary: check.command_label().into(),
            artifact_path: Some(log.to_string_lossy().into_owned()),
            verified_by: check.runner().into(),
            verified_at: now_ms(),
            origin: "runner".into(),
            commit_author: author.unwrap_or_default(),
        };
        org::record_verified_result(store, &receipt, None)?;
        Ok(())
    }
}
