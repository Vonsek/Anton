# Anton 0.3.0

Give Anton a goal, follow the work of each project team and review the evidence for each milestone. You can pick up the same conversation on another device.

**Windows is the home base.** It runs the agents and holds your conversations, project boards, memory and provider settings. The web interface and native Apple companions connect to that same instance over your private network. Keep the Windows computer awake and connected while using another device.

| Device | How to use Anton |
| --- | --- |
| Windows x64 | Run the desktop app. Set up your providers and connect your other devices here. |
| Mac | Open the private link in Safari or build the [native macOS 14+ companion](macOS/Package.swift) from source. |
| iPhone | In Safari, use **Share → Add to Home Screen** for quick access. The [iPhone guide](ios/README.md) also covers pairing the native iOS 17+ app built from source. |

[Downloads](https://github.com/Vonsek/Anton/releases) · [Feature guide](docs/feature-map.md) · [Contributing](CONTRIBUTING.md)

## Start on Windows

1. Download a Windows zip from Releases when available or [build it yourself](#build-on-windows).
2. Extract the zip into its own writable folder. Open `jarvis.exe` and keep `jarvis-mcp.exe` beside it. These file names are retained for compatibility.
3. In **Settings → Providers**, install and sign in to a provider you already use. The desktop app supports Claude Code, Codex, OpenCode and Antigravity.
4. Open **Details** in Anton's main chat. Select the provider, model and account. Start with an empty project folder you control.

**Use your own accounts.** No subscriptions or API keys are bundled. Some providers bill for usage. Check your limits and approval settings before delegating work. The DeepSeek Flash coding template uses OpenCode Go plus a separate planner and reviewer.

Try a first goal in the chat.

> Plan a simple website for a book club. Give me three milestones and a way to verify each one. Show me the plan before you write code.

## Work with Anton

- Press **Ctrl+K** on Windows to search chats, tasks, project files and saved memories. Open the [memory map](docs/memory-map.md) to trace a note back to its source.
- Press **Ctrl+Alt+P** to select a screen region and preview it before sharing. For hands-free input, set up [local dictation](docs/voice.md).
- Queue [overnight jobs](docs/overnight.md). Anton runs them one at a time. Review each thread's changes before deciding what to merge.

## Continue on another device

1. Sign in to your private Tailscale network on the Windows computer and your other device.
2. On Windows, open **Settings → Connections** and enable remote access. Follow the in-app steps to set up the private HTTPS address.
3. Use your own pairing link on the other device. Treat the link and QR code like a password. Never post them in an issue, a screenshot or a public chat.

All connected screens talk to the same assistant. Provider credentials stay on Windows. Pairing alone does not grant access to the rest of a phone or Mac.

To run the Mac companion from a checkout, open `macOS/Package.swift` in Xcode on macOS 14 or later and run the `AntonMac` scheme. Keep the [shared Apple client library](ios/JarvisKit/Package.swift) in its original location in the checkout.

<p>
  <img src="docs/images/start.png" width="30%" alt="A welcome screen with a glowing black hole and three sample projects">
  <img src="docs/images/chat.png" width="30%" alt="A conversation in the main chat">
  <img src="docs/images/goals.png" width="30%" alt="Project milestones and review status">
</p>

*Mobile web interface with sample data, shown in Swedish.*

## Local data

- Your profile is normally stored in `data` beside the Windows programs. Back it up before updating. Share the original release zip or a repository link. Never redistribute a used installation folder.
- Keep conversations, logs, pairing links, database files and configuration out of Git. Avoid screenshots of live projects when reporting a problem.
- Agents and project commands run with the permissions of your user account. Work only with trusted projects. A copy of a project provides no operating system isolation.
- Remote access is off by default. Review scheduling and folder monitoring settings before leaving Anton running unattended.

## Build on Windows

Use stable Rust for Windows x64 (MSVC), Visual Studio Build Tools with C++ and the Windows SDK, and Git. Run these commands in PowerShell from the repository root.

```powershell
cargo build --locked --release -p jarvis-app --bins
.\target\release\jarvis.exe
```

Set `$env:JARVIS_HOME` to an empty folder in the same PowerShell window first if you want to test with a separate profile.

### Create a portable zip

Build from a clean checkout. Use Python 3.11 or later. This script selects two executables by name and includes instructions, license notices and checksums. Inspect the result before you share it.

```powershell
$homeCargo = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME '.cargo' }
cargo tree --locked -p jarvis-app --edges normal --target x86_64-pc-windows-msvc --prefix none --format '{p}' | Set-Content -Encoding utf8 target/windows-tree.txt
python scripts/windows_portable.py --bin-dir target/release --out dist --cargo-home $homeCargo --tree target/windows-tree.txt
```

Each zip has a separate `.sha256` file. Use `Get-FileHash -Algorithm SHA256` and compare the result with the release checksum. The Windows binaries are unsigned.

## Licenses

The Rust workspace declares MIT in [Cargo.toml](Cargo.toml). See [third-party notices](THIRD_PARTY.md) and [font licenses](assets/fonts). Dependencies retain their own license terms.
