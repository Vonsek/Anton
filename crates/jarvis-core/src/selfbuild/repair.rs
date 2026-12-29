//! Explicit offline migration of the three original app-development roles.
//! Fingerprints identify shipped English templates, never user-authored prompts.
use super::{builder_members, is_builders_name, is_source, SOURCE_KEY};
use crate::{archive::sha256_hex, model::*, org, store::Store};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Transaction, TransactionBehavior};
use std::path::Path;

const STOCK: [[&str; 3]; 2] = [
    [
        "a84d8692142f73c569bcfbd0f1261a72bf51e2c0bde94d8e5f35646dc4944f78",
        "368b22d616ca965f2ea6634449ccd88b04dd3cbb8da45cef5086a07430e738b4",
        "4ea571489e9d7e8c90e6b240c617c3f8612527d057d9c84bd312029d9d54a0d3",
    ],
    [
        "d1a53f37d8e619cdaf25078cf843346a442787fa9cd1d148a2146ede55220e2d",
        "13d1ca307ea562cf442de6e5d0594fffedabc6344e4a6fb0354a8770fb58f063",
        "ba226b2634a7b497375bc06298b32f3481c4fc9e28ab9f4080c950550e2ed6e2",
    ],
];

/// Run only on a stopped profile. Avoid redirecting unrelated chats or live work.
pub fn relocate_builders(profile: &Path, source: &Path) -> Result<bool> {
    use std::fs::File;
    let db = profile.join("jarvis.db");
    ensure!(
        db.is_file() && source.is_absolute() && is_source(source),
        "Expected a profile and Anton checkout."
    );
    let root = crate::storage::git_text(source, &["rev-parse", "--show-toplevel"])?;
    ensure!(
        source.canonicalize()? == Path::new(&root).canonicalize()?,
        "Select the repository root."
    );
    let branch = crate::storage::git_text(source, &["symbolic-ref", "--short", "HEAD"])?;
    ensure!(
        !matches!(branch.as_str(), "main" | "master" | "stable"),
        "Select an isolated development branch."
    );
    let guard = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(profile.join("anton.lock"))?;
    guard.try_lock().context("Close Anton first.")?;
    let store = Store::open(&db)?;
    apply(&store, source, &STOCK)
}

pub(super) fn apply(s: &Store, source: &Path, stock: &[[&str; 3]]) -> Result<bool> {
    ensure!(
        source.is_absolute() && is_source(source),
        "Invalid checkout."
    );
    let path = source.to_str().context("Unsupported source path.")?;
    let version: i64 = s
        .conn()
        .query_row("PRAGMA data_version", [], |r| r.get(0))?;
    let saved = s
        .get_meta(SOURCE_KEY)
        .context("No original development project.")?;
    ensure!(!saved.trim().is_empty(), "Missing project path.");
    if saved != path {
        ensure!(
            !Path::new(&saved).try_exists()?,
            "The previous project is still present."
        );
    }
    let teams = s.teams()?;
    let matches: Vec<_> = teams
        .iter()
        .filter(|t| is_builders_name(&t.name) && t.project_path == saved)
        .collect();
    let [old] = matches.as_slice() else {
        anyhow::bail!("Expected exactly one original builder project.")
    };
    ensure!(
        !teams
            .iter()
            .any(|t| t.id != old.id && t.project_path.eq_ignore_ascii_case(path)),
        "Checkout already in use."
    );
    let mut team = (**old).clone();
    if saved == path && crate::adaptive::managed(&s.lead(&team.id)?.prompt) {
        return Ok(false);
    }
    let mut changes = Vec::new();
    let mut hashes = Vec::new();
    for fresh in builder_members(s, &team.id)? {
        let mut existing = s
            .member_by_name(&team.id, &fresh.name)?
            .context("Missing standard role.")?;
        let (p, m) = if fresh.name == "developer" {
            (Provider::Antigravity, "gemini-4-neon-high")
        } else {
            (Provider::Claude, "claude-opus-5-5")
        };
        ensure!(
            existing.name == fresh.name
                && existing.is_lead == fresh.is_lead
                && existing.provider == p
                && existing.model == m
                && existing.effort == Effort::High
                && existing.account_id.is_none()
                && !existing.worktree,
            "Customized role. No changes were made."
        );
        hashes.push(sha256_hex(existing.prompt.replace("\r\n", "\n").as_bytes()));
        existing.prompt = fresh.prompt;
        existing.provider = fresh.provider;
        existing.model = fresh.model;
        existing.effort = fresh.effort;
        changes.push(existing);
    }
    ensure!(
        stock
            .iter()
            .any(|known| hashes.iter().map(String::as_str).eq(known.iter().copied())),
        "Custom role instructions. No changes were made."
    );
    if s.path() != Path::new(":memory:") {
        crate::migration::snapshot(s.conn(), s.path())?;
    }

    let tx = Transaction::new_unchecked(s.conn(), TransactionBehavior::Immediate)?;
    ensure!(
        tx.query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0))? == version,
        "Profile changed during migration."
    );
    let idle:bool=tx.query_row("SELECT NOT EXISTS(SELECT 1 FROM org_runs WHERE team_id=?1 AND status='running')
        AND NOT EXISTS(SELECT 1 FROM runtime r JOIN members m ON r.member_id=m.id
        WHERE m.team_id=?1 AND (r.pid IS NOT NULL OR r.status IN ('starting','working','needs_approval')))",
        [&team.id],|r|r.get(0))?;
    ensure!(idle, "Wait for the development team to stop.");
    ensure!(
        s.get_meta(SOURCE_KEY).as_deref() == Some(saved.as_str())
            && s.team(&team.id)?.project_path == saved,
        "Source changed during migration."
    );
    team.project_path = path.into();
    s.update_team(&team)?;
    s.set_meta(SOURCE_KEY, path)?;
    tx.execute(
        "UPDATE org_projects SET root_path=?1 WHERE root_path=?2 AND name=?3 COLLATE NOCASE",
        params![path, saved, team.name],
    )?;
    // The three fingerprinted roles change together. Interactive member
    // edits would enqueue each pending task as soon as a reviewer matches
    // the lead, before the migration sends its single consolidated request.
    for m in &changes {
        let changed = tx.execute(
            "UPDATE members SET prompt=?1,provider=?2,model=?3,effort=?4
             WHERE id=?5 AND team_id=?6",
            params![m.prompt, m.provider.as_str(), m.model, m.effort.as_str(), m.id, team.id],
        )?;
        ensure!(changed == 1, "The original role is missing.");
        tx.execute(
            "UPDATE runtime SET session_id=NULL WHERE member_id=?1",
            [&m.id],
        )?;
    }
    let review = s.pending_reviews(&team.id)?;
    if !review.is_empty() {
        let reviewer = s
            .member_by_name(&team.id, "reviewer")?
            .context("Reviewer missing.")?;
        let mut numbers = Vec::new();
        for t in &review {
            // A stock role upgrade can also run without a project move.
            crate::review_proof::reviewer_changed(s, t)?;
            s.add_comment(
                &t.id,
                "[review]",
                "Ny granskning efter byte av utvecklingsteamets standardroller.",
            )?;
            crate::review_proof::begin(s, t)?;
            numbers.push(format!("#{}", t.number));
        }
        let message=s.post_display_message(&team.id,"lead","reviewer",
            &format!("Review {} in the new checkout. Inspect the diff and verify the actual tests. Report any missing changes. Do not rely on old approvals.",numbers.join(", ")))?;
        tx.execute(
            "INSERT INTO inbox(message_id,member_id,delivered_at) VALUES(?1,?2,NULL)",
            params![message.id, reviewer.id],
        )?;
    }
    org::append_event(
        s,
        org::NewEvent::new(
            "builders.relocated",
            "owner",
            &serde_json::json!({"roles":changes.len(),"review":review.len()}),
        )
        .with_team(Some(team.id)),
    )?;
    tx.commit()?;
    Ok(true)
}
