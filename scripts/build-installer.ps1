# Build the desktop and MCP binaries before the setup crate embeds them.
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\env.ps1"
Push-Location (Split-Path $PSScriptRoot -Parent)
try {
    $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
    cargo build --locked --release -p jarvis-app --bins --features semantic-memory --target-dir $target
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo build --locked --release -p jarvis-setup --target-dir $target
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    Get-Item -LiteralPath (Join-Path $target 'release\jarvis-setup.exe')
} finally {
    Pop-Location
}
