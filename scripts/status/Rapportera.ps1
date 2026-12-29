#Requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Repository,
    [Parameter(Mandatory)][string]$Branch,
    [Parameter(Mandatory)][string]$OutputDirectory,
    [Parameter(Mandatory)][ValidateLength(1,48)][string]$Rubrik,
    [Parameter(Mandatory)][ValidateLength(1,220)][string]$Nu,
    [Parameter(Mandatory)][ValidateLength(1,140)][string]$Sedan,
    [switch]$Paus
)
$ErrorActionPreference = 'Stop'
foreach ($line in @($Rubrik, $Nu, $Sedan)) {
    if (!$line.Trim() -or $line -match '[\\\r\n]|[a-z]:/|(?:^| )/(?:home|Users|mnt)/|https?:|bearer\s|-----BEGIN ') {
        throw 'Use plain text without links, paths or private data.'
    }
}
$repo = (Resolve-Path -LiteralPath $Repository).ProviderPath
$share = (Resolve-Path -LiteralPath $OutputDirectory).ProviderPath
$current = git -C $repo branch --show-current
if ($LASTEXITCODE -or !$current -or $current -cne $Branch) { throw 'Check the repository and expected branch.' }
$ref = git -C $repo rev-parse HEAD
if ($LASTEXITCODE -or $ref -cnotmatch '^[0-9a-f]{40}$') { throw 'Missing project revision.' }
$report = [ordered]@{
    at = [DateTimeOffset]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ')
    active = !$Paus
    ref = $ref
    title = $Rubrik.Trim()
    text = $Nu.Trim()
    next = $Sedan.Trim()
}
$file = Join-Path $share 'peer.json'
$tmp = Join-Path $share "peer.$([guid]::NewGuid().ToString('N')).tmp"
try {
    [IO.File]::WriteAllText($tmp, (ConvertTo-Json -InputObject $report -Compress), [Text.UTF8Encoding]::new($false))
    [IO.File]::Move($tmp, $file, $true)
} finally {
    if ([IO.File]::Exists($tmp)) { [IO.File]::Delete($tmp) }
}
Get-Content -LiteralPath $file -Encoding utf8 -Raw
