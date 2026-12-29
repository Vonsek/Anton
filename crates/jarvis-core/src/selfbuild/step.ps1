# One checked step of a change Anton makes to himself. Embedded in the running program.
param([string]$Main, [string]$Step, [string]$Target, [string]$Output)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
function Exit-Later([string]$Why) { Write-Output $Why; exit 75 }
if ($Step -in 'test', 'build') {
    try {
        # The build guard and its settings come from the main line, not from the change.
        . (Join-Path $Main 'scripts\env.ps1')
        # The settings make an empty output folder for the copy they come from.
        if ("$env:CARGO_TARGET_DIR" -like '*\target-check-tools') { try { [IO.Directory]::Delete($env:CARGO_TARGET_DIR) } catch { } }
        $env:CARGO_TARGET_DIR = $Output
        Set-Location -LiteralPath $Target
        $global:LASTEXITCODE = 75
        if ($Step -eq 'test') { cargo test --workspace --locked --offline -j 3 }
        else { cargo build --release --locked --offline -j 3 -p jarvis-app }
    } catch { Exit-Later "$_" }
    # 124 is the guard's own timeout in the queue.
    if ($LASTEXITCODE -in 75, 124) { Exit-Later 'The build guard did not start the job.' }
    exit $LASTEXITCODE
}
if ($Step -eq 'single') {
    if (!(Get-Command python -ErrorAction SilentlyContinue)) { Exit-Later 'Python is missing.' }
    python (Join-Path $Main 'scripts\check-single-instance.py') $Target
    exit $LASTEXITCODE
}
if ($Step -eq 'rehearsal') {
    $root = Join-Path $Output 'rehearsal'
    [void][IO.Directory]::CreateDirectory($root)
    $env:ANTON_REHEARSAL_ROOT = $root; $env:TEMP = $root; $env:TMP = $root
    # The real swap runs in Windows PowerShell, which every Windows has.
    powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File (Join-Path $Target 'scripts\test-update-rehearsal.ps1')
    exit $LASTEXITCODE
}
if ($Step -eq 'upgrade') {
    $p = Start-Process -FilePath $Target -ArgumentList '--check-profile', "`"$Output`"" -PassThru -WindowStyle Hidden
    if (!$p.WaitForExit(300000)) { $p.Kill(); Write-Output 'The profile check did not finish.'; exit 1 }
    exit $p.ExitCode
}
Write-Output "Unknown step $Step"
exit 1
