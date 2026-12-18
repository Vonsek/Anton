//! Packs the release build of Jarvis into the installer.
//! Build `cargo build --release -p jarvis-app` first (scripts/build-installer.ps1 does both).

use std::path::PathBuf;

fn main() {
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    // OUT_DIR = <target>/[<triple>/]<profile>/build/<pkg>-<hash>/out
    let target = std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from).unwrap_or_else(|| {
        let build = out.ancestors().find(|a| a.file_name().map(|n| n == "build").unwrap_or(false)).unwrap_or(&out);
        build.parent().and_then(|p| p.parent()).map(PathBuf::from).unwrap_or_default()
    });
    let release = std::env::var_os("JARVIS_PAYLOAD").map(PathBuf::from).unwrap_or_else(|| target.join("release"));
    for name in ["jarvis.exe", "jarvis-mcp.exe"] {
        let src = release.join(name);
        println!("cargo:rerun-if-changed={}", src.display());
        let dst = out.join(name);
        if src.exists() {
            std::fs::copy(&src, &dst).expect("copy payload");
        } else {
            println!("cargo:warning={} saknas: bygg jarvis-app i release först", src.display());
            std::fs::write(&dst, b"").unwrap();
        }
    }
    println!("cargo:rerun-if-env-changed=JARVIS_PAYLOAD");
    println!("cargo:rerun-if-changed=../../assets/jarvis.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/jarvis.ico");
        res.set("ProductName", "Anton");
        res.set("FileDescription", "Installera Anton");
        // asInvoker: without it Windows treats any exe named "setup" as an installer and asks for admin.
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
