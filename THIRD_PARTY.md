# Third-Party Notices and Attribution

This repository contains small, pure-Rust logic adapted from permissively licensed open-source projects.

## rtk-ai/rtk (Apache-2.0)

- **Source:** https://github.com/rtk-ai/rtk (v1.4.0, commit `cc473bb`)
- **Licence:** Apache License, Version 2.0 — full licence text in `LICENSES/Apache-2.0.txt`
- **Upstream `NOTICE` file:** Checked against upstream `rtk-ai/rtk` tag `v1.4.0` (`cc473bb`); no `NOTICE` file exists in the upstream repository.
- **Modifications (Apache-2.0 Section 4(b)):** The Apache-2.0 output-filtering logic from `rtk` was modified and reimplemented in pure Rust in `crates/jarvis-core/src/output_filter.rs` for Jarvis/Anton:
  - Added an explicit off switch (`Prefs.filter_command_output` + `JARVIS_OUTPUT_FILTER=0|off|false`).
  - Scoped to `cargo test`, `cargo build`/`check`/`clippy`, `git status`, `git log`, and the `never_worse` guard with zero external dependencies (`git diff` and `git show` are deliberately left unfiltered).
  - Wired into Jarvis's MCP `git` and `ssh_run` tools while preserving all errors, warnings, and test failures verbatim.
- **Explicitly excluded:** `rtk-engine` and `rtk-proxy` (BUSL-1.1), shell hooks, telemetry, and the SQLite tracking DB are **not** used or ported.

## Typefaces

- Cascadia Mono — [license](assets/fonts/LICENSE.txt)
- Manrope — [license](assets/fonts/manrope-OFL.txt)
- Schibsted Grotesk — [license](assets/fonts/OFL-Schibsted.txt)
- Instrument Serif — [license](assets/fonts/instrumentserif-OFL.txt)
