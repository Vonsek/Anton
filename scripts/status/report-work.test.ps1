#Requires -Version 7.0
$ErrorActionPreference = 'Stop'
$root = Join-Path ([IO.Path]::GetTempPath()) "anton-peer-$([guid]::NewGuid().ToString('N'))"
$repo = Join-Path $root 'sample checkout'
$share = Join-Path $root 'private reports'
$writer = Join-Path $PSScriptRoot 'Rapportera.ps1'
$options = @{ Repository = $repo; Branch = 'feature/sample'; OutputDirectory = $share }
$file = Join-Path $share 'peer.json'
$schema = ([uri](Resolve-Path -LiteralPath (Join-Path $PSScriptRoot 'status.mjs')).Path).AbsoluteUri

function Test-PartnerRecord([string]$ExpectedTitle, [bool]$Active) {
    $record = Get-Content -LiteralPath $file -Encoding utf8 -Raw | ConvertFrom-Json -AsHashtable
    if ($record.Count -ne 6 -or $record.title -cne $ExpectedTitle -or $record.active -isnot [bool] -or
        $record.active -ne $Active -or $record.ref -cne (git -C $repo rev-parse HEAD)) {
        throw 'Incorrect peer report'
    }
    node --input-type=module --eval 'import {readFileSync} from "node:fs"; const {partner}=await import(process.argv[1]); const p=partner(JSON.parse(readFileSync(process.argv[2],"utf8"))); if(Math.abs(Date.now()-Date.parse(p.at))>30000) throw Error("clock");' $schema $file
    if ($LASTEXITCODE) { throw 'Report was rejected by the page' }
}

function Test-RejectedUpdate([string]$Text) {
    $before = [IO.File]::ReadAllText($file)
    $rejected = $false
    try { & $writer @options -Rubrik 'Kontroll' -Nu $Text -Sedan 'Granska' | Out-Null }
    catch { $rejected = $true }
    if (!$rejected -or $before -cne [IO.File]::ReadAllText($file)) { throw 'Invalid update replaced the last good record' }
}

try {
    New-Item -ItemType Directory -Path $repo, $share | Out-Null
    git -C $repo init --quiet -b feature/sample
    if ($LASTEXITCODE) { throw 'Cannot create private fixture' }
    foreach ($number in 1..3) {
        git -C $repo -c 'user.name=Local test' -c 'user.email=local@example.invalid' commit --quiet --no-gpg-sign --allow-empty -m "test: sample $number"
        if ($LASTEXITCODE) { throw 'Cannot commit fixture' }
        $title = "Öppet prov $number"
        & $writer @options -Rubrik $title -Nu 'Kontrollerar urvalet.' -Sedan 'Mät resultatet.' -Paus:($number -eq 3) | Out-Null
        Test-PartnerRecord $title ($number -ne 3)
    }
    foreach ($text in @('  ', ("rad ett" + [char]10 + 'rad två'), 'Läs R:\filer', 'https://test.invalid/', ('a' * 221))) {
        Test-RejectedUpdate $text
    }
    git -C $repo switch -q -c other
    if ($LASTEXITCODE) { throw 'Cannot switch test branch' }
    Test-RejectedUpdate 'En annan gren'
    if (Get-ChildItem -LiteralPath $share -Filter '*.tmp') { throw 'A partial write remained' }
    'Verified creation, two replacements, current revision, pause and rejected updates with the real status parser.'
} finally {
    $target = [IO.Path]::GetFullPath($root)
    if ([IO.Path]::GetDirectoryName($target) -eq [IO.Path]::TrimEndingDirectorySeparator([IO.Path]::GetTempPath()) -and
        [IO.Path]::GetFileName($target) -match '^anton-peer-[a-f0-9]{32}$' -and (Test-Path -LiteralPath $target)) {
        Remove-Item -LiteralPath $target -Recurse -Force
    }
}
