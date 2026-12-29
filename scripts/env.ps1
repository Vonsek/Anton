# Optional, scoped to this PowerShell session. Keep Cargo's default target directory.
$env:JARVIS_STORAGE_FOLDERS = 'Archives,Builds,Cache,Models,Artifacts,Temp,Logs,Backups'
$env:CARGO_BUILD_JOBS = '4'
$env:RUST_TEST_THREADS = '4'

$checkout = Split-Path $PSScriptRoot -Parent
$workspace = Split-Path $checkout -Parent
if ($workspace -and (Test-Path -LiteralPath (Join-Path $workspace '.anton-workspace') -PathType Leaf)) {
    Set-Item -Path Env:CARGO_TARGET_DIR -Value (Join-Path $workspace ('target-' + (Split-Path $checkout -Leaf)))
}
. (Join-Path $PSScriptRoot 'cargo-guard.ps1')
