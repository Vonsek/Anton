# Optional, scoped to this PowerShell session. Keep Cargo's default target directory.
$env:JARVIS_STORAGE_FOLDERS = 'Archives,Builds,Cache,Models,Artifacts,Temp,Logs,Backups'
$env:CARGO_BUILD_JOBS = '4'
$env:RUST_TEST_THREADS = '4'
