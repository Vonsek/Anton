//! Read-only Git commands a team lead may run through the jarvis MCP `git` tool.
//!
//! Leads have shell and file-writing tools blocked at the provider boundary. This allowlist
//! keeps read-only Git inspection available (status, log, diff, show, branch/worktree lists)
//! without giving a lead any write path: merge, push, tag, checkout and every other mutating
//! operation are refused. Approved branches are merged and pushed outside this tool on the
//! lead's go.

use anyhow::{anyhow, bail, Result};
use serde_json::Value;
use std::path::Path;
use std::process::Command;

/// Most output a lead gets from one Git call; longer diffs are cut so they cannot flood
/// the lead's context.
pub const MAX_GIT_OUTPUT_BYTES: usize = 60 * 1024;

/// A lead waits for the answer, and nothing it may ask for takes this long.
const LIMIT: std::time::Duration = std::time::Duration::from_secs(120);

/// Runs `git` with already-validated arguments in `cwd`. Tests inject a fake runner.
pub fn run<F>(op: &str, args: &Value, cwd: &Path, runner: &F) -> Result<String>
where
    F: Fn(&Path, &[String]) -> Result<String>,
{
    let argv = plan(op, args)?;
    let text = runner(cwd, &argv)?;
    Ok(cap_output(text))
}

fn cap_output(text: String) -> String {
    if text.len() <= MAX_GIT_OUTPUT_BYTES {
        return text;
    }
    let mut end = MAX_GIT_OUTPUT_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n… truncated", &text[..end])
}

/// The real runner used by the MCP server. `--no-optional-locks` keeps read-only commands
/// such as `status` from refreshing `.git/index` behind the owner's back.
pub fn run_git(cwd: &Path, argv: &[String]) -> Result<String> {
    let mut git = Command::new("git");
    git.arg("--no-optional-locks").args(argv).current_dir(cwd);
    let out = crate::launch::finished(&mut git, LIMIT).map_err(|e| match e.kind() {
        std::io::ErrorKind::TimedOut => anyhow!("git {}: {e}", argv.join(" ")),
        _ => anyhow!("git not found: {e}"),
    })?;
    let stdout = out.text().trim().to_string();
    let stderr = out.error();
    let text = match (stdout.is_empty(), stderr.is_empty()) {
        (true, true) => String::new(),
        (true, false) => stderr,
        (false, true) => stdout,
        (false, false) => format!("{stdout}\n{stderr}"),
    };
    if !out.ok() {
        bail!("git {} failed: {text}", argv.join(" "));
    }
    Ok(text)
}

/// Turns `(op, args)` into the exact `git` argv, rejecting anything outside the read-only
/// allowlist. Only fixed read commands and validated revision tokens are accepted.
pub fn plan(op: &str, args: &Value) -> Result<Vec<String>> {
    match op {
        "status" => Ok(vec!["status".into(), "--short".into(), "--branch".into()]),
        "log" => {
            let n = match args.get("n") {
                Some(v) => v.as_i64().ok_or_else(|| anyhow!("`n` must be an integer between 1 and 100"))?,
                None => 20,
            };
            if !(1..=100).contains(&n) {
                bail!("`n` must be between 1 and 100");
            }
            Ok(vec!["log".into(), "--oneline".into(), "-n".into(), n.to_string()])
        }
        "diff" => {
            let mut v = vec!["diff".to_string(), "--no-ext-diff".to_string(), "--no-textconv".to_string()];
            if let Some(rev) = args.get("rev").and_then(|v| v.as_str()) {
                v.push(safe_token("rev", rev)?);
            }
            Ok(v)
        }
        "show" => {
            let rev = match args.get("rev").and_then(|v| v.as_str()) {
                Some(r) => safe_token("rev", r)?,
                None => "HEAD".into(),
            };
            Ok(vec!["show".into(), "--stat".into(), "--no-ext-diff".into(), "--no-textconv".into(), rev])
        }
        "branch_list" => Ok(vec!["branch".into(), "--list".into()]),
        "worktree_list" => Ok(vec!["worktree".into(), "list".into()]),
        other => bail!(
            "Git operation `{other}` is not allowed for leads: only read-only status, log, diff, show, branch_list and worktree_list are permitted. Merge, push, tag and checkout are refused; approved branches are merged and pushed outside this tool on the lead's go."
        ),
    }
}

/// A plain revision token: never an option (leading `-`) and no whitespace or shell syntax.
fn safe_token(what: &str, value: &str) -> Result<String> {
    let v = value.trim();
    if v.is_empty()
        || v.len() > 200
        || v.starts_with('-')
        || !v.chars().all(|c| c.is_ascii_alphanumeric() || "._/@^~:-".contains(c))
    {
        bail!("Invalid {what}: `{value}`");
    }
    Ok(v.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    fn record() -> (Arc<Mutex<Vec<(std::path::PathBuf, Vec<String>)>>>, impl Fn(&Path, &[String]) -> Result<String>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let sink = calls.clone();
        let runner = move |cwd: &Path, argv: &[String]| -> Result<String> {
            sink.lock().unwrap().push((cwd.to_path_buf(), argv.to_vec()));
            Ok("ok".into())
        };
        (calls, runner)
    }

    #[test]
    fn read_only_git_operations_run_with_the_exact_argv() {
        let (calls, runner) = record();
        let cwd = Path::new("R:/proj");
        assert_eq!(run("status", &json!({}), cwd, &runner).unwrap(), "ok");
        run("log", &json!({"n": 5}), cwd, &runner).unwrap();
        run("diff", &json!({"rev": "main..HEAD"}), cwd, &runner).unwrap();
        run("show", &json!({"rev": "HEAD~1"}), cwd, &runner).unwrap();
        run("branch_list", &json!({}), cwd, &runner).unwrap();
        run("worktree_list", &json!({}), cwd, &runner).unwrap();
        let got = calls.lock().unwrap().clone();
        assert_eq!(got.len(), 6);
        assert!(got.iter().all(|(c, _)| c == cwd));
        assert_eq!(got[0].1, vec!["status", "--short", "--branch"]);
        assert_eq!(got[1].1, vec!["log", "--oneline", "-n", "5"]);
        assert_eq!(got[2].1, vec!["diff", "--no-ext-diff", "--no-textconv", "main..HEAD"]);
        assert_eq!(got[3].1, vec!["show", "--stat", "--no-ext-diff", "--no-textconv", "HEAD~1"]);
        assert_eq!(got[4].1, vec!["branch", "--list"]);
        assert_eq!(got[5].1, vec!["worktree", "list"]);
    }

    #[test]
    fn long_git_output_is_capped() {
        let huge = "x".repeat(MAX_GIT_OUTPUT_BYTES + 5000);
        let runner = move |_: &Path, _: &[String]| -> Result<String> { Ok(huge.clone()) };
        let out = run("log", &json!({}), Path::new("R:/proj"), &runner).unwrap();
        assert!(out.len() < MAX_GIT_OUTPUT_BYTES + 100, "output should be capped, was {} bytes", out.len());
        assert!(out.ends_with("… truncated"), "capped output is marked: {out:?}");
    }

    #[test]
    fn real_runner_keeps_index_untouched_and_disables_external_diff() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        let git = |args: &[&str]| {
            let out = Command::new("git").args(args).current_dir(repo).output().unwrap();
            assert!(out.status.success(), "git {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "user.name", "Test"]);
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        git(&["add", "a.txt"]);
        git(&["commit", "-q", "-m", "one"]);

        // A changed file timestamp must not make read-only status rewrite .git/index.
        let index = repo.join(".git").join("index");
        let before = std::fs::read(&index).unwrap();
        let f = std::fs::OpenOptions::new().write(true).open(repo.join("a.txt")).unwrap();
        f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(10)).unwrap();
        drop(f);
        let status = run_git(repo, &plan("status", &json!({})).unwrap()).unwrap();
        assert!(status.contains("a.txt") || !status.is_empty(), "{status}");
        let after = std::fs::read(&index).unwrap();
        assert_eq!(before, after, "read-only status must not refresh .git/index");

        // Repo-configured external diff programs must not run from diff/show.
        git(&["config", "diff.external", "echo EXTERNAL_DIFF_RAN"]);
        std::fs::write(repo.join("a.txt"), "two\n").unwrap();
        let diff = run_git(repo, &plan("diff", &json!({})).unwrap()).unwrap();
        assert!(!diff.contains("EXTERNAL_DIFF_RAN"), "external diff must be disabled: {diff}");
        assert!(diff.contains("-one") && diff.contains("+two"), "normal diff output expected: {diff}");
    }

    #[test]
    fn merge_push_and_other_write_operations_are_rejected_before_running_git() {
        let (calls, runner) = record();
        let cwd = Path::new("R:/proj");
        for (op, args) in [
            ("merge", json!({"ref": "upload-files"})),
            ("push", json!({"remote": "origin", "branch": "main"})),
            ("tag", json!({"ref": "v1"})),
            ("checkout", json!({})),
            ("commit", json!({})),
            ("rebase", json!({})),
            ("reset", json!({})),
            ("diff", json!({"rev": "--output=C:/x"})),
            ("log", json!({"n": 0})),
            ("log", json!({"n": 101})),
            ("log", json!({"n": "five"})),
        ] {
            let r = run(op, &args, cwd, &runner);
            assert!(r.is_err(), "{op} {args} should be rejected");
        }
        assert!(calls.lock().unwrap().is_empty(), "git must not run for rejected operations");
    }
}
