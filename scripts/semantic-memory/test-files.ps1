#Requires -Version 7.0
# Local smoke test on model files already supplied to the test environment.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Source, [Parameter(Mandatory)][string]$Zip)
$ErrorActionPreference = 'Stop'
$tool = Join-Path $PSScriptRoot 'prepare.ps1'
$area = Join-Path ([IO.Path]::GetTempPath()) ('anton-encoder-' + [guid]::NewGuid().ToString('N'))
$null = [IO.Directory]::CreateDirectory($area)
$target = Join-Path $area 'tested'
$corrupt = Join-Path $area 'corrupt'
$null = [IO.Directory]::CreateDirectory($corrupt)
[IO.File]::WriteAllText((Join-Path $corrupt 'minilm.onnx'), 'not a model')
function Assert-AntonRejected([scriptblock]$Run, [string]$Pattern) {
    try { & $Run } catch {
        if ($_.Exception.Message -notmatch $Pattern) { throw }
        return
    }
    throw "Expected a rejection matching $Pattern"
}
try {
    Assert-AntonRejected { & $tool -Folder $target } 'missing'
    Assert-AntonRejected { & $tool -Folder $target -Source $corrupt -Zip $Zip } 'minilm.onnx'
    if (Test-Path -LiteralPath $target) { throw 'A rejected model was installed' }
    & $tool -Folder $target -Source $Source -Zip $Zip
    & $tool -Folder $target
    if (@(Get-ChildItem -LiteralPath $target -File).Count -ne 5) { throw 'Expected model, vocabulary, runtime, licence, notices' }
    $part = Join-Path $target 'sentencepiece.bpe.model'
    [IO.File]::WriteAllText($part, 'replaced')
    Assert-AntonRejected { & $tool -Folder $target } 'sentencepiece.bpe.model'
    Assert-AntonRejected { & $tool -Folder $target -Source $Source -Zip $Zip } 'exists'
    if ([IO.File]::ReadAllText($part) -cne 'replaced') { throw 'Overwrote a previous installation' }
    'PASS missing, invalid, verified, tampered, existing folder'
} finally {
    # Only remove files this test wrote, never a caller-provided directory.
    foreach ($directory in @($target, $corrupt)) {
        if (![IO.Directory]::Exists($directory)) { continue }
        foreach ($name in @('minilm.onnx','sentencepiece.bpe.model','onnxruntime.dll','LICENSE','ThirdPartyNotices.txt')) {
            [IO.File]::Delete((Join-Path $directory $name))
        }
        [IO.Directory]::Delete($directory)
    }
    [IO.Directory]::Delete($area)
}
