# Windows-only. Exercise the embedded updater with plain text stand-ins.
# Real copies, a real SQLite profile, sharing violations and failures, and a stop at every
# step. No version of Anton is launched and nothing is added to this computer's sign-in.
# Each part has a folder of its own, so -Only lets several run side by side. Without it, all run.
param([ValidateSet('cases','moved','works','hangs','undo','hangs-by-hand','undo-by-hand','hangs-same','undo-same','spare')][string[]]$Only)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
# Set ANTON_REHEARSAL_ROOT, TEMP and TMP to the same existing local test
# folder, outside the system volume. Only create a fresh child below it.
if ($env:ANTON_REHEARSAL_ROOT -notmatch '^[a-z]:[\\/]') {
    throw 'Set ANTON_REHEARSAL_ROOT to a dedicated local test directory.'
}
$base = [IO.Path]::GetFullPath($env:ANTON_REHEARSAL_ROOT).TrimEnd('\')
if ($base.Length -le 2 -or $base.Substring(0,2) -eq [Environment]::SystemDirectory.Substring(0,2)) {
    throw 'Do not use a drive root or the system drive.'
}
foreach ($where in $env:TEMP,$env:TMP,[IO.Path]::GetTempPath()) {
    if (!$where -or [IO.Path]::GetFullPath($where).TrimEnd('\') -ne $base) {
        throw 'TEMP and TMP must both point to the approved rehearsal directory.'
    }
}
$parent = Get-Item -LiteralPath $base -Force
while ($parent) {
    if (!($parent -is [IO.DirectoryInfo]) -or $parent.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw 'Use an existing directory without links or junctions.'
    }
    $parent = $parent.Parent
}
$template = Get-Content -LiteralPath (Join-Path $PSScriptRoot '..\crates\jarvis-core\src\selfbuild\update.ps1') -Raw -Encoding UTF8
$settings = 'pid','ins','rel','db','backup','first','wait','signin','stamp','notice'
foreach ($name in $settings) {
    if (!$template.Contains("{$name}")) { throw "Updater template changed. It has no {$name}." }
}
# Fills in the template the way the desktop does. Any quotation mark can end a string.
function Expand-Updater([hashtable]$Values) {
    $text = $template
    foreach ($name in $settings) {
        $text = $text.Replace("{$name}", ([string]$Values[$name] -replace "(['\u2018-\u201b])", '$1$1'))
    }
    if ($text -match "\{($($settings -join '|'))\}") { throw 'Unknown updater setting' }
    $text
}
# The profile is a real database. A read uses a copy, so it never changes what is examined.
$sqlite = @'
import os, shutil, sqlite3, sys, tempfile
what, path = sys.argv[1], sys.argv[2]
if what == 'new':
    db = sqlite3.connect(path)
    db.executescript("PRAGMA journal_mode=WAL; CREATE TABLE note(text); INSERT INTO note VALUES('" + sys.argv[3] + "');")
    db.close()
elif what == 'write':
    db = sqlite3.connect(path)
    db.execute('UPDATE note SET text=?', (sys.argv[3],))
    db.commit()
    os._exit(0)
else:
    with tempfile.TemporaryDirectory() as folder:
        copy = os.path.join(folder, 'copy.db')
        for part in ('', '-wal'):
            if os.path.exists(path + part): shutil.copyfile(path + part, copy + part)
        db = sqlite3.connect(copy)
        assert db.execute('PRAGMA integrity_check').fetchone()[0] == 'ok'
        print(db.execute('SELECT text FROM note').fetchone()[0])
        db.close()
'@
function Use-Database {
    $answer = & python -I $tool @args
    if ($LASTEXITCODE) { throw "Database problem: $args" }
    $answer
}
$leaf = 'anton-swap-' + [guid]::NewGuid().ToString('N')
$work = Join-Path $base $leaf
New-Item -ItemType Directory -Path $work | Out-Null
$tool = Join-Path $work 'database.py'
[IO.File]::WriteAllText($tool, $sqlite)

$stamp = '0123456789abcdef0123456789abcdef'

# The end of every interrupted update: one version, its data, and nothing half done.
function Assert-Settled([string]$Install, [string]$Data, [string]$SignIn, [string]$Version, [string]$Text) {
    foreach ($item in 'jarvis.exe','jarvis-mcp.exe') {
        if ([IO.File]::ReadAllText((Join-Path $Install $item)) -ne "$Version $item") { throw "Expected $Version $item" }
    }
    $spare = @(foreach ($item in 'jarvis.exe','jarvis-mcp.exe') { [IO.File]::ReadAllText((Join-Path $Install "$item.rollback")).Split(' ')[0] })
    if ($spare[0] -ne $spare[1]) { throw "The spare programs do not match: $spare" }
    if ((Use-Database read (Join-Path $Data 'jarvis.db')) -ne $Text) { throw "Expected the data '$Text'" }
    $left = @(Get-ChildItem -LiteralPath $Install,$Data,$SignIn -File -Force | Where-Object {
        $_.Name -notmatch '^jarvis(-mcp)?\.exe(\.rollback|\.update-failed)?$|^jarvis-update\.ps1$|^jarvis\.db(-wal|-shm)?$|^jarvis\.db\.replaced-'
    })
    if ($left.Count) { throw "Left behind: $left" }
}

# Cuts the updater off at one step after the other, as a power cut or a sign-out does, and
# lets the next start take over. That one is cut off once too.
# "ByHand": the owner installs a version himself before that. Then it stays, and so does the data.
# "Same": it is the very version that the update was bringing.
# "Spare": he installs before any program was replaced, and that made new recovery copies.
function Test-Interruptions([string]$Behavior, [switch]$ByHand, [switch]$Same, [switch]$Spare) {
    $fixture = Join-Path $work "cut $Behavior $ByHand $Same $Spare"
    $tried = [Collections.Generic.HashSet[string]]::new()
    $clean = Join-Path $fixture 'clean'
    $live = Join-Path $fixture 'live'
    foreach ($folder in 'app\data','release','signin') { [void][IO.Directory]::CreateDirectory((Join-Path $clean $folder)) }
    foreach ($item in 'jarvis.exe','jarvis-mcp.exe') {
        [IO.File]::WriteAllText((Join-Path $clean "app\$item"), "installed $item")
        [IO.File]::WriteAllText((Join-Path $clean "app\$item.rollback"), "previous $item")
        [IO.File]::WriteAllText((Join-Path $clean "release\$item"), "next $item")
        # A program that came from the internet has a note about it beside its bytes. Windows moves
        # that to the file that replaces it, which changes its time.
        if ($Behavior -eq 'hangs' -or $Spare) {
            foreach ($file in $item,"$item.rollback") { Set-Content -LiteralPath (Join-Path $clean "app\$file") -Stream 'Zone.Identifier' -Value "[ZoneTransfer]`r`nZoneId=3" }
        }
    }
    Use-Database new (Join-Path $clean 'app\data\jarvis.db') 'before'
    Use-Database new (Join-Path $clean 'backup.db') 'before'
    Use-Database new (Join-Path $clean 'older.db') 'older'
    $body = Expand-Updater @{
        pid = 47351; ins = (Join-Path $live 'app'); rel = (Join-Path $live 'release'); db = (Join-Path $live 'app\data\jarvis.db')
        backup = (Join-Path $live 'backup.db'); first = $(if ($Behavior -eq 'undo') { Join-Path $live 'older.db' } else { '' })
        wait = 1; signin = (Join-Path $live 'signin'); stamp = $stamp; notice = 'fixture notice'
    }
    # Stop before every statement that changes a file.
    $ast = [Management.Automation.Language.Parser]::ParseInput($body, [ref]$null, [ref]$null)
    $changes = 'Copy','Move','Replace','Delete','WriteAllText','WriteAllLines','Open','Write','Flush','Dispose','SetLastWriteTimeUtc'
    $places = foreach ($call in $ast.FindAll({param($n) $n -is [Management.Automation.Language.InvokeMemberExpressionAst] -and "$($n.Member)" -in $changes},$true)) {
        $at = $call
        while ($at.Parent -and $at.Parent -isnot [Management.Automation.Language.StatementBlockAst] -and $at.Parent -isnot [Management.Automation.Language.NamedBlockAst]) { $at = $at.Parent }
        $at.Extent.StartOffset
    }
    foreach ($at in $places | Sort-Object -Unique -Descending) { $body = $body.Insert($at, 'Stop-Here; ') }
    $prelude = @'
$fixture = Split-Path $PSCommandPath
$steps_taken = @{ n = 0 }
function Stop-Here {
    $steps_taken.n++
    if ($steps_taken.n -eq [int]$env:ANTON_STOP_AT) {
        [IO.File]::WriteAllText("$fixture\stopped", '')
        [Diagnostics.Process]::GetCurrentProcess().Kill()
        [Threading.Thread]::Sleep(60000)
    }
}
function Wait-Process { }
function Get-Process { }
function Start-Sleep { }
function taskkill.exe { }
function New-Object { throw 'The owner was asked for help' }
function Start-Process([string]$FilePath,[switch]$PassThru) {
    $seen = foreach ($item in 'jarvis.exe','jarvis-mcp.exe') { [IO.File]::ReadAllText("$fixture\app\$item").Split(' ')[0] }
    $data = "$fixture\app\data\jarvis.db"
    [IO.File]::AppendAllText("$fixture\starts", "$($seen -join '+') $([IO.File]::Exists($data))`n")
    if (!$PassThru) { return }
    & python -I $env:ANTON_SQLITE write $data 'after'
    if ($env:ANTON_BEHAVIOR -ne 'hangs') { [IO.File]::Move("$FilePath.verifying", "$FilePath.healthy") }
    $child = [pscustomobject]@{ Id = 51733; ExitCode = 17 }
    Add-Member -InputObject $child -MemberType ScriptMethod -Name WaitForExit -Value { $false }
    $child
}
'@
    $shell = [Diagnostics.Process]::GetCurrentProcess().MainModule.FileName
    # Gives true if the updater was cut off.
    function Invoke-Updater([int]$StopAt, [string]$Mode) {
        $env:ANTON_STOP_AT = $StopAt; $env:ANTON_SQLITE = $tool; $env:ANTON_BEHAVIOR = $Behavior
        [IO.File]::Delete("$live\stopped")
        $ErrorActionPreference = 'SilentlyContinue'
        $null = & $shell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$live\updater.ps1" $Mode 2>&1
        [IO.File]::Exists("$live\stopped")
    }
    for ($n = 1; ; $n++) {
        if ([IO.Directory]::Exists($live)) { [IO.Directory]::Delete($live, $true) }
        Copy-Item -LiteralPath $clean -Destination $live -Recurse
        [IO.File]::WriteAllText("$live\updater.ps1", "$prelude`n$body", [Text.UTF8Encoding]::new($true))
        [IO.File]::WriteAllText("$live\starts", '')
        # Without an older recovery pair, the updater makes the first one.
        if ($Spare -and $n % 2) { foreach ($item in 'jarvis.exe','jarvis-mcp.exe') { [IO.File]::Delete("$live\app\$item.rollback") } }
        $cut = Invoke-Updater $n 'install'
        $journal = "$live\app\data\jarvis.db.update-journal"
        if ($Spare) {
            if (!$cut) { break }
            $log = if ([IO.File]::Exists($journal)) { [IO.File]::ReadAllText($journal) } else { '' }
            if ($log -notmatch '(?m)^backups$' -or $log -match '(?m)^programs$') { continue }
            [void]$tried.Add("$n")
            # The same bytes as the running program, but his own copy.
            foreach ($item in 'jarvis.exe','jarvis-mcp.exe') { [IO.File]::WriteAllText("$live\app\$item.rollback", "installed $item") }
            if ($n % 3) { [void](Invoke-Updater ($n % 3 + 1) 'recover') }
            if ([IO.File]::Exists($journal)) { [void](Invoke-Updater 0 'recover') }
            foreach ($item in 'jarvis.exe','jarvis-mcp.exe') {
                foreach ($file in $item,"$item.rollback") {
                    if (![IO.File]::Exists("$live\app\$file") -or [IO.File]::ReadAllText("$live\app\$file") -ne "installed $item") { throw "spare after step ${n}: lost his $file" }
                }
            }
            continue
        }
        if ($ByHand) {
            if (!$cut) { break }
            $log = if ([IO.File]::Exists($journal)) { [IO.File]::ReadAllText($journal) } else { '' }
            if ($log -notmatch '(?m)^programs$') { continue }
            try {
                $data = "$live\app\data\jarvis.db"
                $begun = [IO.File]::ReadAllText("$live\starts")
                # During the wait for the new version, it can also be the old one, or just daily use.
                $waiting = $begun -and $log -match '(?m)^data$' -and $log -notmatch '(?m)^back$' -and ![IO.File]::Exists("$live\app\jarvis.exe.healthy")
                $way = if ($waiting) { @('manual','installed','next')[$tried.Count % 3] } else { 'manual' }
                if ($waiting) { [void]$tried.Add("$way") }
                if ($Same) {
                    $way = 'next'
                    foreach ($item in 'jarvis.exe','jarvis-mcp.exe') { [IO.File]::Copy("$live\release\$item", "$live\app\$item", $true) }
                }
                foreach ($item in 'jarvis.exe','jarvis-mcp.exe') {
                    if ($way -ne 'next') { [IO.File]::WriteAllText("$live\app\$item", "$way $item") }
                    if ($way -eq 'manual' -and $n % 2) {
                        Get-ChildItem "$live\app" -File | Where-Object { $_.Name -match '\.(rollback|prior)$' } | ForEach-Object { [IO.File]::Delete($_.FullName) }
                    }
                }
                if ($way -eq 'next' -and !$Same) { [IO.File]::SetLastWriteTimeUtc($data, [DateTime]::UtcNow.AddDays(1)) }
                $was = if ([IO.File]::Exists($data)) { Use-Database read $data } else { '' }
                $over = [IO.File]::Exists("$live\app\jarvis.exe.healthy") -or $log -match '(?m)^(done|restored)$'
                # Cut off once more at its first steps. The decision must be the same after that.
                if ($n % 3) { [void](Invoke-Updater ($n % 3 + 1) 'recover') }
                if ([IO.File]::Exists($journal)) { [void](Invoke-Updater 0 'recover') }
                foreach ($item in 'jarvis.exe','jarvis-mcp.exe') {
                    $now = [IO.File]::ReadAllText("$live\app\$item")
                    if ($now -ne "$way $item") { throw "Replaced '$way' with '$now'" }
                }
                $now = Use-Database read $data
                if ($was -and $now -ne $was) { throw "Replaced the data '$was' with '$now' under '$way'" }
                if ([IO.File]::Exists($journal) -or [IO.File]::Exists("$live\signin\Anton update.cmd")) { throw 'The record stays' }
                if (!$over -and [IO.File]::ReadAllText("$live\starts") -ne $begun) { throw 'A sign-in started a version installed by hand' }
                $left = @(Get-ChildItem "$live\app" -Recurse -File | Where-Object { $_.Name -match '\.(pending|prior|part|new|first|verifying|healthy|expired)$' })
                if ($left.Count) { throw "Left behind: $left" }
            } catch { throw "by hand after step ${n}: $($_.Exception.Message)" }
            continue
        }
        if ($cut) {
            if ([IO.File]::Exists($journal)) { [void](Invoke-Updater ($n % 17 + 1) 'recover') }
            if ([IO.File]::Exists($journal)) { [void](Invoke-Updater 0 'recover') }
        }
        try {
            $starts = [IO.File]::ReadAllText("$live\starts")
            if ($starts -match 'False|installed\+next|next\+installed') { throw "Started on something half done: $starts" }
            $now = [IO.File]::ReadAllText("$live\app\jarvis.exe").Split(' ')[0]
            # Only an answer from the new version makes it stay.
            if ($Behavior -eq 'hangs' -and $now -eq 'next') { throw 'Kept a version that never answered' }
            if (!$cut -and $Behavior -ne 'hangs' -and $now -ne 'next') { throw 'Lost a version that works' }
            Assert-Settled "$live\app" "$live\app\data" "$live\signin" $now $(if ($now -eq 'next') { 'after' } else { 'before' })
        } catch { throw "cut off at step ${n}: $($_.Exception.Message)" }
        if (!$cut) { break }
    }
    if ($n -lt 40) { throw "Only $n steps were tried" }
    if ($Spare) {
        if ($tried.Count -lt 4) { throw "Only $($tried.Count) steps were tried" }
        Write-Output "PASS $Behavior, own recovery copies after each of $($tried.Count) steps"
        return
    }
    if ($Same) {
        Write-Output "PASS $Behavior, same version by hand after each of $($n - 1) steps"
        return
    }
    if ($ByHand) {
        if ($Behavior -eq 'hangs' -and $tried.Count -ne 3) { throw "Only tried $tried" }
        Write-Output "PASS $Behavior, installed by hand after each of $($n - 1) steps"
        return
    }
    Write-Output "PASS $Behavior, cut off at each of $($n - 1) steps"
}

# The folder was moved after the cut. The script knows only the old place and must do nothing.
function Test-Moved {
    $fixture = Join-Path $work 'moved'
    foreach ($folder in 'app\data','sign in 100%') { [void][IO.Directory]::CreateDirectory((Join-Path $fixture $folder)) }
    $app = Join-Path $fixture 'app'
    $entry = Join-Path $fixture 'sign in 100%\Anton update.cmd'
    foreach ($item in 'jarvis.exe','jarvis-mcp.exe') { [IO.File]::WriteAllText((Join-Path $app $item), "next $item") }
    Use-Database new "$app\data\jarvis.db" 'newest'
    [IO.File]::WriteAllText("$app\data\jarvis.db.update-journal", "start`nprograms`ndata`n")
    $old = Join-Path $fixture '100% gone\Anton'
    $body = Expand-Updater @{ pid = 47351; ins = $old; rel = $old; db = "$old\data\jarvis.db"; backup = "$old\b.db"; first = ''; wait = 1; signin = ''; stamp = $stamp; notice = '' }
    [IO.File]::WriteAllText("$app\jarvis-update.ps1", $body, [Text.UTF8Encoding]::new($true))
    $null = & powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$app\jarvis-update.ps1" recover 2>&1
    foreach ($item in 'jarvis.exe','jarvis-mcp.exe') { if ([IO.File]::ReadAllText((Join-Path $app $item)) -ne "next $item") { throw 'Changed a program' } }
    if ((Use-Database read "$app\data\jarvis.db") -ne 'newest') { throw 'Changed the data' }
    # The sign-in entry removes itself when its script is gone. This is the text the updater writes.
    $line = [regex]::Match($template, 'WriteAllText\(\$entry, (".*")\)').Groups[1].Value
    if (!$line) { throw 'The updater writes no sign-in entry' }
    $self = "$old\jarvis-update.ps1".Replace('%','%%')
    [IO.File]::WriteAllText($entry, (& ([scriptblock]::Create($line))))
    $said = & cmd.exe /d /c "`"$entry`"" 2>&1
    if ([IO.File]::Exists($entry) -or $said) { throw "A dead sign-in entry stays or complains: $said" }
    Write-Output 'PASS moved folder'
}

function Test-UpdateCase([string]$Case) {
    $fixture = Join-Path $work $Case
    $install = Join-Path $fixture "owner's $([char]0x2018)app$([char]0x2019) 100%"
    $release = Join-Path $fixture 'new build'
    $profile = Join-Path $install 'data'
    $signin = Join-Path $fixture 'sign in'
    [void][IO.Directory]::CreateDirectory($signin)
    [void][IO.Directory]::CreateDirectory($profile)
    [void][IO.Directory]::CreateDirectory($release)
    $data = Join-Path $profile 'jarvis.db'
    Use-Database new $data 'fixture: keep history'
    $pair = @('jarvis.exe','jarvis-mcp.exe')
    foreach ($item in $pair) {
        $path = Join-Path $install $item
        $old = if ($Case -eq 'empty-installed' -and $item -eq 'jarvis-mcp.exe') { '' } else { "installed $item" }
        if ($Case -ne 'missing-installed' -or $item -ne 'jarvis-mcp.exe') {
            [IO.File]::WriteAllText($path, $old)
        }
        if ($Case -ne 'first-backup') {
            [IO.File]::WriteAllText("$path.rollback", "previous $item")
        }
        if ($Case -eq 'missing-bridge' -and $item -eq 'jarvis-mcp.exe') { continue }
        # Windows moves the note about a download to the file that replaces it, which changes its time.
        if ($Case -in 'never-ready','backup-blocked') {
            foreach ($file in $path,"$path.rollback") { Set-Content -LiteralPath $file -Stream 'Zone.Identifier' -Value "[ZoneTransfer]`r`nZoneId=3" }
        }
        $contents = if ($Case -eq 'empty-bridge' -and $item -eq 'jarvis-mcp.exe') { '' } else { "next $item" }
        [IO.File]::WriteAllText((Join-Path $release $item), $contents)
    }
    $program = Join-Path $install 'jarvis.exe'
    $calls = [Collections.Generic.List[string]]::new()
    $held = @{ file = $null; journal = $null; recovering = $false }
    $confirms = $Case -in 'confirmed','never-ready','closed-early','older-data','data-busy','late-answer','answered-and-closed','opened-twice'
    $backup = Join-Path $fixture 'before.db'
    Use-Database new $backup 'fixture: keep history'
    $older = Join-Path $fixture 'older.db'
    Use-Database new $older 'fixture: older data'
    function Wait-Process([int]$Id,[int]$Timeout,[string]$ErrorAction) {
        if ($Id -ne 47351 -or $Timeout -ne 600) { throw 'Unexpected wait' }
        if ($held.recovering) {
            # Anton closes only when he sees that the recovery holds the record.
            try { [IO.File]::Open("$data.update-journal", 'Open', 'ReadWrite', 'ReadWrite').Dispose(); $calls.Add('unheld') }
            catch { $calls.Add('waited') }
        } else {
            # An Anton that is opened now must see that his files are about to change.
            $free = try { [IO.File]::Open("$data.update-journal", 'Open', 'ReadWrite', 'ReadWrite').Dispose(); $true }
                catch [IO.FileNotFoundException] { $true } catch { $false }
            if ($free) { $calls.Add('unheld') }
        }
    }
    # The Anton that the owner opened. The updater's own one met it and left.
    $his = [pscustomobject]@{ Id = 51734; Path = $program }
    Add-Member -InputObject $his -MemberType ScriptMethod -Name WaitForExit -Value {
        [IO.File]::Move("$program.verifying", "$program.healthy")
        return $false
    }
    function Get-Process([int]$Id,[string]$Name,[string]$ErrorAction) {
        if ($Name) {
            if ($Name -ne 'jarvis') { throw 'Unexpected process name' }
            [pscustomobject]@{ Id = 51733; Path = $program }
            [pscustomobject]@{ Id = 51735; Path = 'C:\elsewhere\jarvis.exe' }
            if ($Case -eq 'opened-twice') { $his }
            return
        }
        if ($Id -ne 47351) { throw 'Unexpected owner lookup' }
        if ($Case -eq 'owner-open') { return $true }
    }
    function Start-Process([string]$FilePath,[switch]$PassThru) {
        if ($FilePath -ne $program) { throw 'Unexpected launch target' }
        $expected = if ($PassThru) { 'next' } else { 'installed' }
        foreach ($item in $pair) {
            $launched = Join-Path $install $item
            if (![IO.File]::Exists($launched) -or [IO.File]::ReadAllText($launched) -ne "$expected $item") {
                $calls.Add('mixed')
                throw 'Mismatched launch pair'
            }
        }
        $calls.Add($expected)
        if (!$PassThru) {
            if ([IO.File]::Exists("$data.update-journal")) { throw 'The old version would not start: the update is still open' }
            return
        }
        if (![IO.File]::Exists("$data.update-journal")) { throw 'No record of the update' }
        $line = [IO.File]::ReadAllText((Join-Path $signin 'Anton update.cmd'))
        if ($line -notmatch ' recover\s*$' -or !$line.Contains("$([char]0x2019) 100%%\jarvis-update.ps1")) { throw "Unusable sign-in entry: $line" }
        if ($confirms) {
            if (![IO.File]::Exists("$program.verifying")) { throw 'The new version was not asked to confirm' }
            $seen = Use-Database read $data
            if (($seen -eq 'fixture: older data') -ne ($Case -eq 'older-data')) { throw "Started on the wrong data: $seen" }
            Use-Database write $data 'upgraded by the new version'
            if (![IO.File]::Exists("$data-wal")) { throw 'The fixture has no journal' }
            if ($Case -in 'confirmed','older-data') { [IO.File]::Move("$program.verifying", "$program.healthy") }
            if ($Case -eq 'data-busy') { $held.journal = [IO.File]::Open("$data-wal",'Open','Read','Read') }
        }
        if ($Case -eq 'marker-busy') {
            $held.file = [IO.File]::Open("$program.update-failed",'Create','ReadWrite','Read')
            throw 'Synthetic startup failure with locked marker'
        }
        if ($Case -eq 'launch-failure') { throw 'Synthetic startup failure' }
        if ($Case -eq 'restore-blocked') {
            $held.file = [IO.File]::Open($program,'Open','Read','Read')
        }
        $child = [pscustomobject]@{ Id = 51733; ExitCode = 17; Exited = $Case -in 'early-failure','restore-blocked','closed-early','answered-and-closed','opened-twice' }
        Add-Member -InputObject $child -MemberType ScriptMethod -Name WaitForExit -Value {
            param([int]$Timeout)
            if ($Timeout -ne $(if ($confirms) { 500 } else { 8000 }) -and !($calls -contains 'killed' -and $Timeout -eq 10000)) { throw 'Unexpected startup grace period' }
            # He answers and closes within the same half second.
            if ($Case -eq 'answered-and-closed') { [IO.File]::Move("$program.verifying", "$program.healthy") }
            return $this.Exited
        }
        return $child
    }
    function taskkill.exe {
        if (($args -join ' ') -ne '/PID 51733 /T /F') { throw 'Unexpected process to stop' }
        $calls.Add('killed')
        if ($Case -eq 'late-answer') {
            # He answers at the last moment. Then he must learn that it was too late.
            try { [IO.File]::Move("$program.verifying", "$program.healthy") } catch { $calls.Add('late') }
        }
    }
    function New-Object([string]$ComObject) {
        if ($ComObject -ne 'WScript.Shell') { throw 'Unexpected object' }
        $shell = [pscustomobject]@{}
        Add-Member -InputObject $shell -MemberType ScriptMethod -Name Popup -Value {
            # Anton did not close, or the way back is blocked.
            $expected = if ($Case -eq 'owner-open') { 'Anton *' } else { 'fixture notice' }
            if ($args[0] -notlike $expected) { throw 'Unexpected notice' }
            $calls.Add('notice')
        }
        return $shell
    }
    function Start-Sleep([int]$Milliseconds) { }
    $body = Expand-Updater @{
        pid = 47351; ins = $install; rel = $release; db = $data; signin = $signin; stamp = $stamp; notice = 'fixture notice'
        backup = $(if ($confirms) { $backup } else { '' })
        first = $(if ($Case -eq 'older-data') { $older } else { '' })
        wait = $(if ($confirms) { 1 } else { 0 })
    }
    $syntaxErrors = $null
    $ast = [Management.Automation.Language.Parser]::ParseInput($body, [ref]$null, [ref]$syntaxErrors)
    if ($syntaxErrors.Count) { throw 'Cannot parse updater' }
    $allowed = 'Wait-Process','Get-Process','Start-Process','Join-Path','Where-Object','Select-Object','New-Object',
        'Write-Step','Get-Digest','Save-Copy','Move-Into','Set-Data','Restore-Profile','Restore-Programs','Restore-Backups',
        'Start-Sleep','taskkill.exe','Out-Null','Test-Taken','Test-Mine','Undo-Move'
    foreach ($command in $ast.FindAll({param($n) $n -is [Management.Automation.Language.CommandAst]},$true)) {
        if ($command.GetCommandName() -notin $allowed) { throw "Review unexpected updater command $command" }
    }
    $failure = $null
    try {
        if ($Case -eq 'backup-blocked') {
            $held.file = [IO.File]::Open((Join-Path $install 'jarvis-mcp.exe.rollback'),'Open','Read','Read')
        }
        if ($Case -eq 'bridge-busy') {
            $held.file = [IO.File]::Open((Join-Path $install 'jarvis-mcp.exe'),'Open','Read','Read')
        }
        try { & $ast.GetScriptBlock() }
        catch { $failure = $_.Exception.Message }
    } finally {
        if ($held.file) { $held.file.Dispose() }
        if ($held.journal) { $held.journal.Dispose() }
    }

    $expectedCalls = switch ($Case) {
        { $_ -in 'success','first-backup','confirmed','older-data','answered-and-closed','opened-twice' } { 'next' }
        'never-ready' { 'next,killed,installed' }
        'late-answer' { 'next,killed,late,installed' }
        # The old version must not open what the new one has changed.
        'data-busy' { 'next,killed,notice' }
        'owner-open' { 'notice' }
        { $_ -in 'missing-installed','empty-installed' } { '' }
        'restore-blocked' { 'next,notice' }
        { $_ -in 'launch-failure','early-failure','marker-busy','closed-early' } { 'next,installed' }
        default { 'installed' }
    }
    $updated = $Case -in 'success','first-backup','confirmed','older-data','answered-and-closed','opened-twice'
    $stuck = $Case -in 'data-busy','restore-blocked'
    if (($null -eq $failure) -ne $updated) { throw "Unexpected outcome: $failure" }
    if (($calls -join ',') -ne $expectedCalls) { throw "Launches [$calls], expected [$expectedCalls]. $failure" }
    if ($Case -eq 'marker-busy' -and $failure -notlike '*Synthetic startup failure*Cannot write update marker*') {
        throw 'Missing original or marker-write failure'
    }
    if ([IO.File]::Exists("$program.update-failed") -ne (!$updated -and $Case -ne 'owner-open')) {
        throw "Unexpected quarantine state. $failure"
    }
    $kept = if ($confirms -and $updated -or $Case -eq 'data-busy') { 'upgraded by the new version' } else { 'fixture: keep history' }
    if ([IO.File]::Exists("$data.update-journal") -ne $stuck -or [IO.File]::Exists((Join-Path $signin 'Anton update.cmd')) -ne $stuck) {
        throw 'The record of the update does not match its outcome'
    }
    $mixed = [IO.File]::Exists("$data-wal")
    if ((Use-Database read $data) -ne $kept) { throw 'Unexpected data in the profile' }
    $aside = @(Get-ChildItem -LiteralPath $profile -File | Where-Object Name -like 'jarvis.db.replaced-*')
    if ($Case -in 'never-ready','closed-early','late-answer') {
        # The journal of the failed version must never be applied to the restored data.
        if ($aside.Count -ne 3 -or $mixed) { throw "Lost or mixed data: $aside" }
        if ((Use-Database read (Join-Path $profile "jarvis.db.replaced-$stamp-failed")) -ne 'upgraded by the new version') { throw 'Lost what the new version wrote' }
    } elseif ($Case -eq 'older-data') {
        if ($aside.Count -ne 1 -or (Use-Database read $aside[0].FullName) -ne 'fixture: keep history') { throw 'Lost the newer data' }
    } elseif ($aside.Count) { throw "Replaced data without need: $aside" }
    if ($Case -eq 'data-busy' -and $failure -notlike '*data was not restored*') { throw 'Did not report the data' }
    if (@(Get-ChildItem -LiteralPath $profile -Filter '*.new').Count -ne $(if ($Case -eq 'data-busy') { 1 } else { 0 })) { throw 'Unexpected data copy' }
    $previous = $Case -in 'owner-open','missing-installed','empty-installed','missing-bridge','empty-bridge','backup-blocked'
    foreach ($item in $pair) {
        $path = Join-Path $install $item
        $expected = if ($updated -or ($Case -eq 'restore-blocked' -and $path -eq $program)) { 'next' } else { 'installed' }
        if ($Case -eq 'missing-installed' -and $item -eq 'jarvis-mcp.exe') {
            if ([IO.File]::Exists($path)) { throw 'Unexpected replacement of a missing file' }
        } elseif ($Case -eq 'empty-installed' -and $item -eq 'jarvis-mcp.exe') {
            if ([IO.FileInfo]::new($path).Length -ne 0) { throw 'Unexpected change to empty file' }
        } elseif ([IO.File]::ReadAllText($path) -ne "$expected $item") { throw "Unexpected contents of $item" }
        $saved = if ($previous) { 'previous' } else { 'installed' }
        if ([IO.File]::ReadAllText("$path.rollback") -ne "$saved $item") { throw "Lost $saved rollback copy of $item" }
    }
    $extra = @(Get-ChildItem -LiteralPath $install -File -Force | Where-Object {
        $_.Name -notin 'jarvis.exe','jarvis-mcp.exe','jarvis.exe.rollback','jarvis-mcp.exe.rollback','jarvis.exe.update-failed'
    })
    if ($Case -eq 'restore-blocked') {
        if ($extra.Count -ne 1 -or $extra[0].Name -notmatch '^jarvis\.exe\.[0-9a-f]{32}\.prior$' -or
            [IO.File]::ReadAllText($extra[0].FullName) -ne 'installed jarvis.exe') {
            throw 'Lost recovery data when restoring the desktop was blocked'
        }
    } elseif ($extra.Count) { throw "Left staging files $extra" }
    if ($stuck) {
        # What held the file is gone. The next start of Anton finishes the way back.
        $calls.Clear()
        $held.recovering = $true
        try { & $ast.GetScriptBlock() 'recover' 47351 } catch { }
        if (($calls -join ',') -ne 'waited,installed') { throw "Recovery started [$calls]" }
        Assert-Settled $install $profile $signin 'installed' 'fixture: keep history'
    }
    Write-Output "PASS $Case"
}

try {
    $errorsFound = [Collections.Generic.List[string]]::new()
    if (!$Only) { $Only = 'cases','moved','hangs-by-hand','undo-by-hand','hangs-same','undo-same','spare','works','hangs','undo' }
    $cases = 'success','first-backup','owner-open','missing-bridge','empty-bridge','backup-blocked','bridge-busy',
        'launch-failure','early-failure','restore-blocked','missing-installed','empty-installed','marker-busy',
        'confirmed','never-ready','closed-early','older-data','data-busy','late-answer','answered-and-closed','opened-twice'
    foreach ($part in $Only) {
        if ($part -eq 'cases') {
            foreach ($scenario in $cases) {
                try { Test-UpdateCase $scenario }
                catch { $errorsFound.Add("$scenario - $($_.Exception.Message)") }
            }
            continue
        }
        try {
            $behavior = $part.Split('-')[0]
            switch -Wildcard ($part) {
                'moved' { Test-Moved }
                'spare' { Test-Interruptions 'works' -Spare }
                '*-by-hand' { Test-Interruptions $behavior -ByHand }
                '*-same' { Test-Interruptions $behavior -ByHand -Same }
                default { Test-Interruptions $behavior }
            }
        } catch { $errorsFound.Add("$part $($_.Exception.Message)") }
    }
    if ($errorsFound.Count) { throw ($errorsFound -join [Environment]::NewLine) }
} finally {
    $actual = (Resolve-Path -LiteralPath $work).ProviderPath
    if ([IO.Path]::GetDirectoryName($actual) -ne $base -or [IO.Path]::GetFileName($actual) -ne $leaf) {
        throw 'Refusing to remove a folder outside the isolated rehearsal.'
    }
    Remove-Item -LiteralPath $actual -Recurse -Force
}
