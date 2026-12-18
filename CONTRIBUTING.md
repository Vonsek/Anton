# Contributing to Anton

Write public documentation, code comments, commit messages, issue descriptions, pull requests and release notes in English. Keep language-specific strings in localization resources and localized test fixtures. Users can speak to Anton in their preferred language.

## Development

- Use a topic branch and one logical change per commit. Include a regression test that fails before the fix.
- Target Windows as the host and macOS as the desktop companion. iPhone uses the web app served by Windows.
- Keep project identifiers, API fields, saved data and compatibility file names stable. Do not translate user messages, file names or model identifiers.
- Use synthetic profiles and sample projects. Never include a real pairing URL, credentials, database, log, private screenshot or provider configuration.
- Describe which checks you ran, which devices you actually tried and what remains untested.

## Checks

Run the following checks on a Windows machine with Rust, Node.js and Python 3.11 or later.

```powershell
cargo test --locked --workspace --no-fail-fast -- --test-threads=1
node scripts/glod-cadence.cjs
python -m unittest discover -s scripts
python scripts/check-public.py
```

The workflows in this repository are started manually by maintainers. Use public source files and test fixtures only. Do not add credentials or signing profiles to a workflow.
