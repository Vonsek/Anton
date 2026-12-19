use std::path::Path;
use std::process::Command;

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .current_dir(root)
        .arg("--no-optional-locks")
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8(output.stdout).ok()?.trim().to_owned())
}

/// Watch the real worktree HEAD and its branch. Advancing a branch leaves the
/// symbolic HEAD file untouched. Dirty checkouts cannot attest a committed build.
fn build_commit() -> Option<String> {
    let manifest = std::env::var_os("CARGO_MANIFEST_DIR")?;
    let root = Path::new(&manifest).parent()?.parent()?;
    let top = git(root, &["rev-parse", "--show-toplevel"])?;
    if Path::new(&top).canonicalize().ok()? != root.canonicalize().ok()? {
        return None;
    }
    let watch = |name: &str| -> Option<()> {
        let path = git(
            root,
            &["rev-parse", "--path-format=absolute", "--git-path", name],
        )?;
        if path.contains(['\n', '\r']) {
            return None;
        }
        println!("cargo:rerun-if-changed={path}");
        Some(())
    };
    watch("HEAD")?;
    if let Some(branch) = git(root, &["symbolic-ref", "-q", "HEAD"]) {
        watch(&branch)?;
    }
    let mut args = vec!["status", "--porcelain", "--untracked-files=normal", "--"];
    for path in [
        "Cargo.toml",
        "Cargo.lock",
        "crates",
        "assets",
        "scripts",
        "locales",
    ] {
        if root.join(path).exists() {
            println!("cargo:rerun-if-changed=../../{path}");
            args.push(path);
        }
    }
    let commit = git(root, &["rev-parse", "HEAD"])?;
    if !matches!(commit.len(), 40 | 64)
        || !commit.bytes().all(|b| b.is_ascii_hexdigit())
        || !git(root, &args)?.is_empty()
    {
        return None;
    }
    Some(commit)
}

fn main() {
    println!("cargo:rerun-if-changed=../../assets/jarvis.ico");
    let commit = build_commit().unwrap_or_default();
    println!("cargo:rustc-env=ANTON_BUILD_COMMIT={commit}");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/jarvis.ico");
        res.set("ProductName", "Anton");
        res.set("FileDescription", "Anton");
        // Per-monitor DPI (v2): Windows never bitmap-stretches the window, so it stays sharp
        // at any scaling and when moved between monitors.
        res.set_manifest(
            r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
<trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges>
<requestedExecutionLevel level="asInvoker" uiAccess="false"/>
</requestedPrivileges></security></trustInfo>
<application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings>
<dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
<dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
</windowsSettings></application>
</assembly>"#,
        );
        if let Err(e) = res.compile() {
            println!("cargo:warning=could not embed icon: {e}");
        }
    }
}
