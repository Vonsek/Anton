//! Git Bash has one `/tmp` for all its programs on the computer. The first one that starts decides
//! where it is, and it stays there until the last one has ended. An agent has a TEMP of its own, so
//! its Bash must never be the first: the owner's own Bash would then put its files with the agent.
use super::*;

/// One small program from Git Bash that Anton keeps running, started with the ordinary TEMP.
pub(super) struct Kept {
    child: std::process::Child,
    tmp: PathBuf,
}

impl Drop for Kept {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// After a failure Git Bash is left alone for this long, so that not every agent waits for it.
const AGAIN: Duration = Duration::from_secs(5 * 60);

/// The kept program, or when it last failed.
struct Holder {
    kept: Option<Kept>,
    failed: Option<Instant>,
}

impl Holder {
    fn tmp(&mut self, sh: &Path, now: Instant) -> Result<PathBuf> {
        anyhow::ensure!(self.failed.is_none_or(|at| now.duration_since(at) >= AGAIN), "Git Bash svarade inte nyss");
        let found = tmp(sh, &mut self.kept);
        self.failed = found.is_err().then_some(now);
        found
    }
}

/// Where `/tmp` is now, and stays while `kept` runs.
pub(super) fn tmp(sh: &Path, kept: &mut Option<Kept>) -> Result<PathBuf> {
    if let Some(k) = kept.as_mut() {
        if k.child.try_wait()?.is_none() {
            return Ok(k.tmp.clone());
        }
    }
    *kept = None;
    let mut cmd = std::process::Command::new(sh);
    // `cat` ends by itself when Anton does, because nobody holds the other end any more.
    cmd.args(["-c", "/usr/bin/cygpath -w /tmp && exec /usr/bin/cat"]).current_dir(sh.parent().context("Git Bash har ingen mapp")?)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    providers::hide_window(&mut cmd);
    let mut child = cmd.spawn().context("Git Bash kunde inte starta")?;
    let out = child.stdout.take().context("Git Bash gav inget svar")?;
    let mut k = Kept { child, tmp: PathBuf::new() };
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(out).read_line(&mut line);
        let _ = tell.send(line);
    });
    let line = told.recv_timeout(Duration::from_secs(10)).context("Git Bash svarade inte")?;
    anyhow::ensure!(!line.trim().is_empty(), "Git Bash sa inte var /tmp är");
    k.tmp = line.trim().into();
    Ok(kept.insert(k).tmp.clone())
}

/// Git Bash from the same installation as `git` on PATH, which is the one the agents' programs use.
/// None without Git.
fn installed() -> Result<Option<PathBuf>> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let chosen = std::env::var_os("CLAUDE_CODE_GIT_BASH_PATH").map(PathBuf::from)
        .or_else(|| std::env::split_paths(&path).map(|dir| dir.join("git.exe")).find(|git| git.is_file()));
    chosen.map(|program| beside(&program)).transpose()
}

/// A `git.exe` that only passes the call on, as Scoop has, lies somewhere else than its Git Bash.
fn beside(program: &Path) -> Result<PathBuf> {
    program.ancestors().skip(1).take(4).map(|root| root.join("usr").join("bin").join("sh.exe")).find(|sh| sh.is_file())
        .with_context(|| format!("Git Bash finns inte vid {}", program.display()))
}

/// Whether `/tmp` in Git Bash is somewhere in `dir`. Without Git there is none.
pub(super) fn is_in(dir: &Path) -> Result<bool> {
    static HOLDER: std::sync::Mutex<Holder> = std::sync::Mutex::new(Holder { kept: None, failed: None });
    static SH: std::sync::OnceLock<Result<Option<PathBuf>>> = std::sync::OnceLock::new();
    let sh = match SH.get_or_init(installed) {
        Ok(Some(sh)) => sh,
        Ok(None) => return Ok(false),
        Err(e) => bail!("{e:#}"),
    };
    let mut holder = HOLDER.lock().unwrap_or_else(|e| e.into_inner());
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.into());
    let inside = real(&holder.tmp(sh, Instant::now())?).starts_with(real(dir));
    if inside {
        // An agent's Bash from before still runs. Ours must not keep its choice alive.
        holder.kept = None;
    }
    Ok(inside)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// A Git Bash of its own, so that the computer's real one is neither asked nor changed.
    fn copy(to: &Path) -> Option<PathBuf> {
        let from = installed().ok()??;
        let (bin, root) = (from.parent()?, from.ancestors().nth(3)?);
        let new = to.join("usr").join("bin");
        std::fs::create_dir_all(&new).unwrap();
        std::fs::create_dir_all(to.join("etc")).unwrap();
        std::fs::copy(root.join("etc").join("fstab"), to.join("etc").join("fstab")).unwrap();
        for file in std::fs::read_dir(bin).unwrap().flatten() {
            let name = file.file_name().to_string_lossy().into_owned();
            if ["sh.exe", "cat.exe", "cygpath.exe"].contains(&name.as_str()) || name.starts_with("msys-") && name.ends_with(".dll") {
                std::fs::copy(file.path(), new.join(name)).unwrap();
            }
        }
        Some(new.join("sh.exe"))
    }

    fn asked(sh: &Path, temp: &Path) -> PathBuf {
        let out = std::process::Command::new(sh).args(["-c", "/usr/bin/cygpath -w /tmp"]).env("TEMP", temp).env("TMP", temp).output().unwrap();
        String::from_utf8(out.stdout).unwrap().trim().into()
    }

    #[test]
    fn a_git_bash_that_fails_is_left_alone_for_a_while() {
        let dir = tempfile::tempdir().unwrap();
        let git = dir.path().join("shims").join("git.exe");
        assert!(beside(&git).is_err(), "nobody knows where its /tmp is");
        let Some(sh) = copy(dir.path()) else { return eprintln!("Git Bash is not installed") };
        assert_eq!(beside(&dir.path().join("mingw64").join("bin").join("git.exe")).unwrap(), sh);
        let mut holder = Holder { kept: None, failed: None };
        let now = Instant::now();
        assert!(holder.tmp(&dir.path().join("gone").join("sh.exe"), now).is_err());
        assert!(holder.tmp(&sh, now + AGAIN / 2).is_err());
        assert!(holder.tmp(&sh, now + AGAIN).is_ok() && holder.tmp(&sh, now + AGAIN).is_ok());
    }

    #[test]
    fn an_agents_bash_does_not_move_tmp_for_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let Some(sh) = copy(dir.path()) else { return eprintln!("Git Bash is not installed") };
        let (agent, owner) = (dir.path().join("agent"), dir.path().join("owner"));
        for temp in [&agent, &owner] {
            std::fs::create_dir(temp).unwrap();
        }
        // This is what the kept program is for.
        let mut first = std::process::Command::new(&sh).args(["-c", "echo ready && exec /usr/bin/cat"]).env("TEMP", &agent).env("TMP", &agent)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        BufReader::new(first.stdout.take().unwrap()).read_line(&mut String::new()).unwrap();
        assert!(asked(&sh, &owner).ends_with("agent"), "Git Bash no longer shares /tmp, so nothing has to be kept running");
        let mut kept = None;
        assert!(tmp(&sh, &mut kept).unwrap().ends_with("agent"), "it has to tell when it came too late");
        kept = None;
        drop(first.stdin.take());
        first.wait().unwrap();

        let ordinary = tmp(&sh, &mut kept).unwrap();
        assert!(!ordinary.starts_with(dir.path().join("agent")), "{ordinary:?}");
        assert_eq!(asked(&sh, &agent), ordinary);
        assert_eq!(asked(&sh, &owner), ordinary);
        // The same program answers the next time.
        let id = kept.as_ref().unwrap().child.id();
        assert_eq!(tmp(&sh, &mut kept).unwrap(), ordinary);
        assert_eq!(kept.as_ref().unwrap().child.id(), id);
        // It ends when nobody holds it.
        drop(kept.as_mut().unwrap().child.stdin.take());
        let ended = kept.as_mut().unwrap().child.wait().unwrap();
        assert!(ended.success(), "{ended:?}");
    }
}
