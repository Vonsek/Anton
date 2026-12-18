fn main() {
    println!("cargo:rerun-if-changed=../../assets/jarvis.ico");
    // Embed the Git commit this build came from so the running app can record the release
    // build commit for the verified status source (active vs implemented/tested).
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let commit = std::process::Command::new("git")
        .args(["-C", &manifest, "rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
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
        );        if let Err(e) = res.compile() {
            println!("cargo:warning=could not embed icon: {e}");
        }
    }
}
