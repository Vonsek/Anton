//! Pure-Rust command output filters for `cargo` and `git` to cut agent token usage.
//!
//! Adapted and modified from `rtk-ai/rtk` (v1.4.0, commit `cc473bb`, Apache-2.0) filter logic
//! only — never `rtk-engine` or `rtk-proxy` (BUSL-1.1).
//! Modifications (Apache-2.0 Section 4(b)): reimplemented in pure zero-dependency Rust for
//! Jarvis/Anton with an explicit off switch (`Prefs.filter_command_output` / `JARVIS_OUTPUT_FILTER`),
//! scoped to MCP `git` and `ssh_run` paths, and strict error/failure preservation.
//! See `THIRD_PARTY.md` and `LICENSES/Apache-2.0.txt`.
//!
//! Design invariants:
//! - Failures, panics, assertions, compiler errors/warnings, and git errors are ALWAYS kept in full.
//! - `never_worse` guard: if filtering would ever produce output longer than the raw input, the raw
//!   input is returned verbatim.
//! - Controlled by an explicit off switch (`enabled: bool`, wired to `Prefs.filter_command_output`
//!   and overridable with `JARVIS_OUTPUT_FILTER=0|off|false`).
//! - Zero external crates, zero network calls, zero hooks.

use std::collections::BTreeMap;

/// Kind of command output to filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputKind {
    CargoTest,
    CargoBuild,
    GitStatus,
    GitLog,
}

/// Measured size and estimated token savings (bytes / 4, matching Jarvis and RTK).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FilterStats {
    pub raw_bytes: usize,
    pub filtered_bytes: usize,
    pub raw_tokens_est: usize,
    pub filtered_tokens_est: usize,
    pub saved_pct: f32,
    pub bypassed_never_worse: bool,
    pub had_errors: bool,
}

/// Result of running an output filter.
#[derive(Debug, Clone, PartialEq)]
pub struct FilterOutcome {
    pub text: String,
    pub stats: FilterStats,
}

/// Environment override check: returns `false` if `JARVIS_OUTPUT_FILTER` is `0`, `false`, or `off`.
pub fn env_enabled() -> bool {
    match std::env::var("JARVIS_OUTPUT_FILTER") {
        Ok(v) => !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "off" | "no"),
        Err(_) => true,
    }
}

/// Estimates token count using the standard `bytes / 4` heuristic.
pub fn est_tokens(bytes: usize) -> usize {
    bytes / 4
}

/// Filters `raw` according to `kind` when `enabled` is true (and `JARVIS_OUTPUT_FILTER` is not off).
pub fn filter(kind: OutputKind, raw: &str, enabled: bool) -> FilterOutcome {
    let raw_bytes = raw.len();
    if !enabled || !env_enabled() || raw.is_empty() {
        return FilterOutcome {
            text: raw.to_string(),
            stats: stats_for(raw_bytes, raw_bytes, false, false),
        };
    }

    let (candidate, had_errors) = match kind {
        OutputKind::CargoTest => filter_cargo_test(raw),
        OutputKind::CargoBuild => filter_cargo_build(raw),
        OutputKind::GitStatus => filter_git_status(raw),
        OutputKind::GitLog => filter_git_log(raw),
    };

    // `never_worse` guard (ported from rtk-ai/rtk Apache-2.0): never return a longer string than raw.
    if candidate.len() >= raw_bytes {
        return FilterOutcome {
            text: raw.to_string(),
            stats: stats_for(raw_bytes, raw_bytes, true, had_errors),
        };
    }

    let filtered_bytes = candidate.len();
    FilterOutcome {
        text: candidate,
        stats: stats_for(raw_bytes, filtered_bytes, false, had_errors),
    }
}

/// Filters `raw` ONLY when `classify_command(command)` recognises a `cargo` or `git` command.
/// Never sniffs content: any other command (`cat`, `echo`, piped commands, etc.) returns `raw`
/// byte-identically.
pub fn filter_for_command(command: &str, raw: &str, enabled: bool) -> FilterOutcome {
    match classify_command(command) {
        Some(kind) => filter(kind, raw, enabled),
        None => {
            let n = raw.len();
            FilterOutcome {
                text: raw.to_string(),
                stats: stats_for(n, n, false, false),
            }
        }
    }
}

/// Maps a `gitops` read-only operation name (`status`, `log`) to an `OutputKind`.
/// `"diff"` and `"show"` are deliberately omitted so diffs always pass through byte-for-byte intact.
pub fn kind_for_git_op(op: &str) -> Option<OutputKind> {
    match op {
        "status" => Some(OutputKind::GitStatus),
        "log" => Some(OutputKind::GitLog),
        _ => None,
    }
}

/// Classifies a shell command string strictly by the executable in command position (never by
/// arguments or content sniffing). Returns `None` if piped or not a recognised `cargo`/`git`
/// invocation.
pub fn classify_command(command: &str) -> Option<OutputKind> {
    // Reject shell pipes (`|`, excluding `||`): piped output no longer has raw cargo/git shape.
    let mut prev_pipe = false;
    for b in command.bytes() {
        if b == b'|' {
            prev_pipe = !prev_pipe;
        } else if prev_pipe {
            return None;
        }
    }
    if prev_pipe {
        return None;
    }

    // Take the final command in a chain (`cd repo && cargo test`, `set -e; git diff`).
    let last_seg = command
        .rsplit("&&")
        .next()
        .unwrap_or(command)
        .rsplit("||")
        .next()
        .unwrap_or(command)
        .rsplit(';')
        .next()
        .unwrap_or(command)
        .trim();

    let tokens: Vec<&str> = last_seg.split_whitespace().collect();
    // Skip leading `KEY=VALUE` env assignments.
    let mut idx = 0;
    while idx < tokens.len() && tokens[idx].contains('=') && !tokens[idx].starts_with('-') {
        idx += 1;
    }
    let cmd = *tokens.get(idx)?;
    let base = cmd
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(cmd)
        .to_ascii_lowercase();
    let base = base.trim_end_matches(".exe");

    if base == "cargo" {
        for tok in tokens.iter().skip(idx + 1) {
            if tok.starts_with('-') || tok.starts_with('+') {
                continue;
            }
            return match tok.to_ascii_lowercase().as_str() {
                "test" | "nextest" => Some(OutputKind::CargoTest),
                "build" | "check" | "clippy" => Some(OutputKind::CargoBuild),
                _ => None,
            };
        }
    } else if base == "git" {
        let mut j = idx + 1;
        while j < tokens.len() {
            let t = tokens[j];
            if matches!(t, "-c" | "-C" | "--git-dir" | "--work-tree") {
                j += 2;
                continue;
            }
            if t.starts_with('-') {
                j += 1;
                continue;
            }
            return match t.to_ascii_lowercase().as_str() {
                "status" => Some(OutputKind::GitStatus),
                "log" => Some(OutputKind::GitLog),
                _ => None,
            };
        }
    }
    None
}

fn stats_for(
    raw_bytes: usize,
    filtered_bytes: usize,
    bypassed_never_worse: bool,
    had_errors: bool,
) -> FilterStats {
    let saved_pct = if raw_bytes == 0 {
        0.0
    } else {
        ((raw_bytes.saturating_sub(filtered_bytes)) as f32 / raw_bytes as f32) * 100.0
    };
    FilterStats {
        raw_bytes,
        filtered_bytes,
        raw_tokens_est: est_tokens(raw_bytes),
        filtered_tokens_est: est_tokens(filtered_bytes),
        saved_pct,
        bypassed_never_worse,
        had_errors,
    }
}

// ---------- Cargo test filter (Apache-2.0 logic from rtk-ai/rtk) ----------

fn is_cargo_noise_line(line: &str) -> bool {
    let t = line.trim();
    t.starts_with("Väntar:")
        || t.starts_with("Compiling ")
        || t.starts_with("Checking ")
        || t.starts_with("Fresh ")
        || t.starts_with("Downloading ")
        || t.starts_with("Downloaded ")
        || t.starts_with("Updating ")
        || t.starts_with("Locking ")
        || t.starts_with("Finished ")
        || t.starts_with("Blocking waiting for file lock")
}

fn parse_test_result_line(line: &str) -> Option<(usize, usize, usize, f64)> {
    // Format: `test result: ok. 174 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 2.40s`
    let rest = line.trim().strip_prefix("test result:")?.trim();
    let after_dot = rest.split_once('.')?.1;
    let mut passed = 0usize;
    let mut failed = 0usize;
    let mut ignored = 0usize;
    let mut secs = 0.0f64;
    for part in after_dot.split(';') {
        let p = part.trim();
        if let Some(n) = p.strip_suffix(" passed").and_then(|s| s.trim().parse::<usize>().ok()) {
            passed = n;
        } else if let Some(n) = p.strip_suffix(" failed").and_then(|s| s.trim().parse::<usize>().ok()) {
            failed = n;
        } else if let Some(n) = p.strip_suffix(" ignored").and_then(|s| s.trim().parse::<usize>().ok()) {
            ignored = n;
        } else if let Some(s) = p.strip_prefix("finished in ") {
            if let Some(v) = s.trim().strip_suffix('s').and_then(|x| x.trim().parse::<f64>().ok()) {
                secs = v;
            }
        }
    }
    Some((passed, failed, ignored, secs))
}

fn filter_cargo_test(raw: &str) -> (String, bool) {
    let mut total_passed = 0usize;
    let mut total_failed = 0usize;
    let mut total_ignored = 0usize;
    let mut suites = 0usize;
    let mut total_secs = 0.0f64;
    let mut saw_result = false;

    let mut compiler_diagnostics: Vec<String> = Vec::new();
    let mut failure_blocks: Vec<String> = Vec::new();
    let mut failed_test_lines: Vec<String> = Vec::new();

    let mut in_failure_block = false;
    let mut in_compiler_diag = false;

    for line in raw.lines() {
        let trimmed = line.trim();

        // Capture `failures:` section (including `---- test stdout ----`, panic, backtrace, and failed test list) IN FULL.
        if trimmed == "failures:" {
            in_failure_block = true;
            in_compiler_diag = false;
            failure_blocks.push(line.to_string());
            continue;
        }
        if in_failure_block {
            if trimmed.starts_with("test result:") {
                in_failure_block = false;
            } else {
                failure_blocks.push(line.to_string());
                continue;
            }
        }

        // Parse suite summary line.
        if let Some((p, f, ig, s)) = parse_test_result_line(line) {
            saw_result = true;
            in_compiler_diag = false;
            total_passed += p;
            total_failed += f;
            total_ignored += ig;
            total_secs += s;
            if p + f + ig > 0 {
                suites += 1;
            }
            continue;
        }

        // Capture compiler errors and warnings IN FULL.
        if trimmed.starts_with("error[")
            || trimmed.starts_with("error:")
            || trimmed.starts_with("warning:")
            || trimmed.starts_with("warning[")
        {
            // Ignore cargo's aggregate `warning: build failed, waiting for other jobs to finish...` only if we already have errors,
            // otherwise keep every diagnostic block intact.
            in_compiler_diag = true;
            compiler_diagnostics.push(line.to_string());
            continue;
        }
        if in_compiler_diag {
            if is_cargo_noise_line(line)
                || trimmed.starts_with("Running ")
                || trimmed.starts_with("Doc-tests ")
                || trimmed.starts_with("running ")
            {
                in_compiler_diag = false;
            } else {
                compiler_diagnostics.push(line.to_string());
                continue;
            }
        }

        if trimmed.starts_with("test ") && trimmed.ends_with("... FAILED") {
            failed_test_lines.push(line.to_string());
            continue;
        }

        // Drop passing lines, suite headers, and cargo build noise.
        if trimmed.is_empty()
            || is_cargo_noise_line(line)
            || trimmed.starts_with("Running ")
            || trimmed.starts_with("Doc-tests ")
            || trimmed.starts_with("running ")
            || (trimmed.starts_with("test ") && (trimmed.ends_with("... ok") || trimmed.ends_with("... ignored")))
        {
            continue;
        }

        // Unrecognised line (e.g. `--nocapture` stdout): fall back to raw so nothing is dropped.
        return (raw.to_string(), total_failed > 0 || !failure_blocks.is_empty());
    }

    let has_compile_errors = compiler_diagnostics
        .iter()
        .any(|l| l.trim_start().starts_with("error[") || l.trim_start().starts_with("error:"));
    let had_errors = total_failed > 0 || has_compile_errors || !failure_blocks.is_empty() || !failed_test_lines.is_empty();

    if !saw_result && !had_errors && compiler_diagnostics.is_empty() {
        return (raw.to_string(), false);
    }

    let mut out = Vec::new();
    if !compiler_diagnostics.is_empty() {
        out.push(compiler_diagnostics.join("\n").trim_end().to_string());
    }
    if !failed_test_lines.is_empty() && failure_blocks.is_empty() {
        out.push(failed_test_lines.join("\n"));
    }
    if !failure_blocks.is_empty() {
        out.push(failure_blocks.join("\n").trim_end().to_string());
    }
    if saw_result {
        let suite_word = if suites == 1 { "suite" } else { "suites" };
        let mut counts = format!("{total_passed} passed");
        if total_failed > 0 {
            counts.push_str(&format!(", {total_failed} failed"));
        }
        if total_ignored > 0 {
            counts.push_str(&format!(", {total_ignored} ignored"));
        }
        out.push(format!(
            "cargo test: {counts} ({suites} {suite_word}, {total_secs:.2}s)"
        ));
    }

    (out.join("\n\n"), had_errors)
}

// ---------- Cargo build / check / clippy filter ----------

fn filter_cargo_build(raw: &str) -> (String, bool) {
    let mut diagnostics: Vec<String> = Vec::new();
    let mut finished_line: Option<String> = None;
    let mut in_diag = false;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("Finished ") {
            in_diag = false;
            finished_line = Some(trimmed.to_string());
            continue;
        }
        if trimmed.starts_with("error[")
            || trimmed.starts_with("error:")
            || trimmed.starts_with("warning:")
            || trimmed.starts_with("warning[")
        {
            in_diag = true;
            diagnostics.push(line.to_string());
            continue;
        }
        if in_diag {
            if is_cargo_noise_line(line) {
                in_diag = false;
            } else {
                diagnostics.push(line.to_string());
                continue;
            }
        }
        if !trimmed.is_empty() && !is_cargo_noise_line(line) {
            return (raw.to_string(), false);
        }
    }

    let had_errors = diagnostics
        .iter()
        .any(|l| l.trim_start().starts_with("error[") || l.trim_start().starts_with("error:"));

    if diagnostics.is_empty() {
        if let Some(fin) = finished_line {
            return (format!("cargo build: ok ({fin})"), false);
        }
        return (raw.to_string(), false);
    }

    let mut text = diagnostics.join("\n").trim_end().to_string();
    if let Some(fin) = finished_line {
        text.push('\n');
        text.push_str(&fin);
    }
    (text, had_errors)
}

// ---------- Git status filter ----------

/// The first column is what the next commit contains and the second what it does not. Without
/// both, "M " and " M" look the same.
fn status_label(code: &str) -> String {
    let (staged, changed) = code.split_at(1);
    match (staged, changed) {
        ("?" | "!", _) | ("U", _) | (_, "U") | ("A", "A") | ("D", "D") => code.to_owned(),
        (" ", x) => format!("{x} not staged"),
        (x, " ") => format!("{x} staged"),
        (x, y) => format!("{x} staged, {y} not staged"),
    }
}

fn filter_git_status(raw: &str) -> (String, bool) {
    let mut branch: Option<String> = None;
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut errors: Vec<String> = Vec::new();

    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if t.starts_with("fatal:") || t.starts_with("error:") {
            errors.push(line.to_string());
            continue;
        }
        if t.starts_with("## ") {
            branch = Some(t.to_string());
            continue;
        }
        // Short / porcelain format: `XY path` (2 status chars + space).
        if line.len() >= 4 && line.as_bytes()[2] == b' ' {
            let code = &line[..2];
            let path = line[3..].trim();
            if !code.trim().is_empty() && !path.is_empty() {
                groups.entry(status_label(code)).or_default().push(path.to_string());
                continue;
            }
        }
        // Any unrecognised line (even after a branch header or status entry) falls back to raw so
        // nothing is ever silently dropped.
        return (raw.to_string(), !errors.is_empty());
    }

    if !errors.is_empty() {
        return (raw.to_string(), true);
    }
    if branch.is_none() && groups.is_empty() {
        return (raw.to_string(), false);
    }

    let mut out = Vec::new();
    if let Some(b) = branch {
        out.push(b);
    }
    if groups.is_empty() {
        out.push("clean".into());
    } else {
        for (code, paths) in groups {
            let max_show = if code.starts_with("??") { 20 } else { 50 };
            if paths.len() > max_show {
                let shown = paths[..max_show].join(", ");
                out.push(format!("{code} ({}): {shown}, ... (+{} more)", paths.len(), paths.len() - max_show));
            } else {
                out.push(format!("{code} ({}): {}", paths.len(), paths.join(", ")));
            }
        }
    }
    (out.join("\n"), false)
}

// ---------- Git log filter ----------

fn filter_git_log(raw: &str) -> (String, bool) {
    let had_errors = raw.lines().any(|l| l.starts_with("fatal:") || l.starts_with("error:"));
    if had_errors {
        return (raw.to_string(), true);
    }
    // If verbose `git log` (`commit <40-hex>`), compact to `<short-sha> <subject>`.
    if !raw.lines().any(|l| l.starts_with("commit ") && l.len() >= 15) {
        return (raw.to_string(), false);
    }
    let mut out = Vec::new();
    let mut cur_sha: Option<String> = None;
    let mut took_subject = false;
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("commit ") {
            let sha = rest.split_whitespace().next().unwrap_or("");
            cur_sha = Some(sha.chars().take(7).collect());
            took_subject = false;
        } else if line.starts_with("Author:") || line.starts_with("Date:") || line.starts_with("Merge:") {
            continue;
        } else if let Some(sha) = &cur_sha {
            let subj = line.trim();
            if !subj.is_empty() && !took_subject {
                out.push(format!("{sha} {subj}"));
                took_subject = true;
            }
        }
    }
    if out.is_empty() {
        (raw.to_string(), false)
    } else {
        (out.join("\n"), false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cargo_test_all_pass_shrinks_185_line_output_to_one_line() {
        let mut raw = String::from(
            "Väntar: R:\\Jarvis-wt\\rtk-filters (PowerShell PID 1234). Aktiva byggen: cargo.exe PID 999\n\
             Compiling jarvis-core v0.2.0 (R:\\Jarvis\\crates\\jarvis-core)\n\
             Finished `test` profile [unoptimized + debuginfo] target(s) in 1.25s\n\
             Running unittests src\\lib.rs (target\\debug\\deps\\jarvis_core-abc.exe)\n\n\
             running 175 tests\n",
        );
        for i in 0..174 {
            raw.push_str(&format!("test module::tests::long_descriptive_test_case_number_{i:03} ... ok\n"));
        }
        raw.push_str("test module::tests::ignored_network_test ... ignored\n\n");
        raw.push_str("test result: ok. 174 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 2.40s\n");

        assert!(raw.len() > 11_000, "fixture should match real ~12 KB output, got {}", raw.len());
        let out = filter(OutputKind::CargoTest, &raw, true);
        assert_eq!(out.text, "cargo test: 174 passed, 1 ignored (1 suite, 2.40s)");
        assert_eq!(out.text.len(), 50);
        assert!(out.stats.saved_pct > 99.0, "expected >99% savings, got {:.1}%", out.stats.saved_pct);
        assert!(!out.stats.had_errors);
        assert!(!out.stats.bypassed_never_worse);
    }

    #[test]
    fn cargo_test_failures_and_compile_errors_are_kept_in_full() {
        let raw = "\
Compiling jarvis-core v0.2.0 (R:\\Jarvis\\crates\\jarvis-core)
Running unittests src\\lib.rs

running 3 tests
test a::passes_one ... ok
test a::passes_two ... ok
test a::breaks_here ... FAILED

failures:

---- a::breaks_here stdout ----
thread 'a::breaks_here' panicked at crates\\jarvis-core\\src\\a.rs:42:9:
assertion `left == right` failed
  left: 1
 right: 2
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

failures:
    a::breaks_here

test result: FAILED. 2 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.15s
";
        let out = filter(OutputKind::CargoTest, raw, true);
        assert!(out.stats.had_errors);
        assert!(out.text.contains("---- a::breaks_here stdout ----"));
        assert!(out.text.contains("crates\\jarvis-core\\src\\a.rs:42:9"));
        assert!(out.text.contains("left: 1"));
        assert!(out.text.contains("right: 2"));
        assert!(out.text.contains("cargo test: 2 passed, 1 failed (1 suite, 0.15s)"));
        assert!(!out.text.contains("passes_one"), "passing tests stripped");

        let compile_err = "\
Compiling jarvis-core v0.2.0
error[E0425]: cannot find value `missing` in this scope
  --> crates\\jarvis-core\\src\\lib.rs:10:5
   |
10 |     missing
   |     ^^^^^^^ not found in this scope

error: could not compile `jarvis-core` (lib) due to 1 previous error
";
        let err_out = filter(OutputKind::CargoTest, compile_err, true);
        assert!(err_out.stats.had_errors);
        assert!(err_out.text.contains("error[E0425]"));
        assert!(err_out.text.contains("crates\\jarvis-core\\src\\lib.rs:10:5"));
        assert!(err_out.text.contains("not found in this scope"));
    }

    #[test]
    fn off_switch_returns_raw_verbatim() {
        let raw = "Compiling foo v0.1.0\nFinished `dev` profile in 0.5s\n";
        let out = filter(OutputKind::CargoBuild, raw, false);
        assert_eq!(out.text, raw);
        assert_eq!(out.stats.saved_pct, 0.0);
    }

    #[test]
    fn never_worse_guard_prevents_expansion() {
        let raw = "abc1234 short log\n";
        let out = filter(OutputKind::GitLog, raw, true);
        assert_eq!(out.text, raw);
        assert!(out.stats.bypassed_never_worse);
    }

    #[test]
    fn git_status_and_log_filters_compact_noise_and_keep_changes() {
        let mut status = String::from("## main...origin/main\n M crates/jarvis-core/src/lib.rs\n");
        for i in 0..30 {
            status.push_str(&format!("?? tmp_untracked_file_{i:02}.txt\n"));
        }
        let s_out = filter(OutputKind::GitStatus, &status, true);
        assert!(s_out.text.contains("## main...origin/main"));
        assert!(s_out.text.contains("M not staged (1): crates/jarvis-core/src/lib.rs"));
        assert!(s_out.text.contains("(+10 more)"));
        assert!(s_out.stats.filtered_bytes < s_out.stats.raw_bytes);

        // A list this short is returned as git wrote it, so the filter is called directly.
        let (staged, _) = filter_git_status("M  a.rs\n M b.rs\nMM c.rs\nA  d.rs\nUU e.rs\n");
        for line in ["M staged (1): a.rs", "M not staged (1): b.rs", "M staged, M not staged (1): c.rs", "A staged (1): d.rs", "UU (1): e.rs"] {
            assert!(staged.lines().any(|l| l == line), "missing {line}: {staged}");
        }

        let log = "\
commit 1234567890abcdef1234567890abcdef12345678
Author: Example <v@example.com>
Date:   Wed Dec 16 18:00:00 2026 +0100

    First commit message

commit fedcba0987654321fedcba0987654321fedcba09
Author: Example <v@example.com>
Date:   Wed Dec 16 17:00:00 2026 +0100

    Second commit message
";
        let l_out = filter(OutputKind::GitLog, log, true);
        assert_eq!(l_out.text, "1234567 First commit message\nfedcba0 Second commit message");
    }

    #[test]
    fn command_classification_is_strictly_by_command_position() {
        assert_eq!(kind_for_git_op("status"), Some(OutputKind::GitStatus));
        assert_eq!(kind_for_git_op("log"), Some(OutputKind::GitLog));
        assert_eq!(kind_for_git_op("diff"), None, "MCP git diff must stay unfiltered");
        assert_eq!(kind_for_git_op("show"), None, "MCP git show must stay unfiltered");
        assert_eq!(classify_command("cargo test -j 4 -p jarvis-core"), Some(OutputKind::CargoTest));
        assert_eq!(classify_command("cd /repo && cargo clippy --all-targets"), Some(OutputKind::CargoBuild));
        assert_eq!(classify_command("CARGO_TERM_COLOR=never git -C R:\\Jarvis diff HEAD~1"), None);
        assert_eq!(classify_command("git show HEAD"), None);
        assert_eq!(classify_command("git status --short"), Some(OutputKind::GitStatus));
        assert_eq!(classify_command("git log -n 20"), Some(OutputKind::GitLog));
        assert_eq!(classify_command("echo hello"), None);
        assert_eq!(classify_command("echo cargo test"), None);
        assert_eq!(classify_command("echo Compiling x"), None);
        assert_eq!(classify_command("cat README.md"), None);
        assert_eq!(classify_command("cat x.patch"), None);
        assert_eq!(classify_command("cargo test | grep foo"), None);
    }

    #[test]
    fn non_cargo_git_commands_pass_through_byte_identical_no_sniffing() {
        // Markdown starting with `## ` (looks like git status --branch) must never be mangled.
        let md = "## Architecture\n\nSome prose.\n## Details\n- bullet 1\n- bullet 2\n";
        assert_eq!(filter_for_command("cat README.md", md, true).text, md);

        // A patch file read via `cat x.patch` (contains `diff --git` and `@@`) must stay byte-identical.
        let patch = "\
diff --git a/src/lib.rs b/src/lib.rs
index 1234567..89abcdef 100644
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,8 +1,8 @@
 ctx1
 ctx2
 ctx3
 ctx4
-old
+new
";
        assert_eq!(filter_for_command("cat x.patch", patch, true).text, patch);

        // `echo Compiling x` (looks like cargo build) must stay byte-identical.
        let echo_out = "Compiling x\nFinished `dev` profile in 0.10s\n";
        assert_eq!(filter_for_command("echo Compiling x", echo_out, true).text, echo_out);

        // `echo cargo test` with cargo-like text must stay byte-identical.
        let echo_cargo = "running 2 tests\ntest a ... ok\ntest result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n";
        assert_eq!(filter_for_command("echo cargo test", echo_cargo, true).text, echo_cargo);
    }

    #[test]
    fn unrecognized_lines_in_cargo_or_git_status_fall_back_to_raw() {
        let raw_status = "## main\n M crates/jarvis-core/src/lib.rs\nwarning: LF will be replaced by CRLF\n";
        assert_eq!(
            filter(OutputKind::GitStatus, raw_status, true).text,
            raw_status,
            "unrecognized lines after branch header must never be silently dropped"
        );

        let raw_nocapture = "running 1 test\ncustom debug stdout line\ntest a ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n";
        assert_eq!(
            filter(OutputKind::CargoTest, raw_nocapture, true).text,
            raw_nocapture,
            "unrecognized stdout lines inside cargo test must fall back to raw"
        );
    }

    #[test]
    fn ssh_git_diff_and_show_pass_through_byte_identical() {
        let diff = "\
diff --git a/src/lib.rs b/src/lib.rs
index 1234567..89abcdef 100644
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,10 +1,10 @@
 ctx1
 ctx2
 ctx3
 ctx4
 ctx5
 ctx6
-old_line();
+new_line();
";
        let diff_out = filter_for_command("git diff HEAD~1", diff, true);
        assert_eq!(diff_out.text, diff, "ssh_run git diff must pass through byte-identical");
        assert_eq!(diff_out.stats.saved_pct, 0.0);

        let show = format!(
            "commit 1234567890abcdef1234567890abcdef12345678\nAuthor: Example <v@example.com>\n\n    Example commit\n\n{diff}"
        );
        let show_out = filter_for_command("git -C /repo show HEAD", &show, true);
        assert_eq!(show_out.text, show, "ssh_run git show must pass through byte-identical");
        assert_eq!(show_out.stats.saved_pct, 0.0);
    }
}
