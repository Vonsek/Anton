# Swaps in another version of Anton once he has closed. Embedded in the running program.
# Every step is recorded before it is taken. After a power cut or a sign-out, Anton's next
# start or the next sign-in runs this file again with "recover", which finishes or reverses it.
$ErrorActionPreference = 'Stop'
$recover = $args -contains 'recover'
$hold = $null
$root = '{ins}'
$exe = Join-Path $root 'jarvis.exe'
$files = 'jarvis.exe','jarvis-mcp.exe'
$database = '{db}'
$stamp = '{stamp}'
$backup = '{backup}'
$wait = {wait}
$journal = if ($database) { "$database.update-journal" } else { "$exe.update-journal" }
$folder = '{signin}'
if ($folder -eq 'startup') { $folder = [Environment]::GetFolderPath('Startup') }
$entry = if ($folder) { Join-Path $folder 'Anton update.cmd' } else { '' }
if ($recover) {
    if (![IO.File]::Exists($journal)) {
        if ($entry) { [IO.File]::Delete($entry) }
        return
    }
}
# Held open to the end. Anton sees by that whether someone watches over his start, so
# one that is opened between two versions closes again.
for ($try = 0; !$hold; $try++) {
    try { $hold = [IO.File]::Open($journal, $(if ($recover) { 'Open' } else { 'CreateNew' }), 'ReadWrite', 'Read') }
    catch {
        if (!$recover) { throw }
        # Anton looks at the file for a moment. Another recovery keeps it.
        if ($try -ge 10) { return }
        Start-Sleep -Milliseconds 300
    }
}
if (!$recover) {
    # Agents may need minutes to stop. Nobody sees this script, so say so if Anton never closes.
    Wait-Process -Id {pid} -Timeout 600 -ErrorAction SilentlyContinue
    if (Get-Process -Id {pid} -ErrorAction SilentlyContinue) {
        $hold.Dispose()
        [IO.File]::Delete($journal)
        $text = if ([Globalization.CultureInfo]::CurrentUICulture.Name -like 'sv*') {
            'Anton stängdes inte, så uppdateringen är inte installerad. Starta om datorn och öppna sedan Anton igen.'
        } else { 'Anton did not close, so the update is not installed. Restart the computer and then open Anton again.' }
        [void](New-Object -ComObject WScript.Shell).Popup($text, 0, 'Anton', 48)
        throw 'Anton is still running'
    }
}
# Anton closes when he sees that the file is held, so this comes after it.
if ($recover) { foreach ($id in @($args) -ne 'recover') { Wait-Process -Id $id -Timeout 600 -ErrorAction SilentlyContinue } }

$steps = [Collections.Generic.List[string]]::new()
function Write-Step([string]$Line) {
    $bytes = [Text.Encoding]::UTF8.GetBytes("$Line`n")
    $hold.Write($bytes, 0, $bytes.Length)
    $hold.Flush($true)
    $steps.Add($Line)
}
function Get-Digest([string]$Path) {
    if (![IO.File]::Exists($Path) -or [IO.FileInfo]::new($Path).Length -eq 0) { return '' }
    $stream = [IO.File]::OpenRead($Path)
    $hash = [Security.Cryptography.SHA256]::Create()
    try { [BitConverter]::ToString($hash.ComputeHash($stream)) } finally { $stream.Dispose(); $hash.Dispose() }
}
# The finished copy appears in one step and is on the disk before anything depends on it.
function Save-Copy([string]$From, [string]$To, $Mark) {
    [IO.File]::Copy($From, "$To.part", $true)
    if ($Mark) { [IO.File]::SetLastWriteTimeUtc("$To.part", $Mark) }
    $copy = [IO.File]::Open("$To.part", 'Open', 'ReadWrite')
    try {
        if ($copy.Length -eq 0) { throw "Empty file $From" }
        $copy.Flush($true)
    } finally { $copy.Dispose() }
    [IO.File]::Delete($To)
    [IO.File]::Move("$To.part", $To)
}
function Move-Into([string]$From, [string]$To) {
    if ([IO.File]::Exists($To)) { [IO.File]::Replace($From, $To, [NullString]::Value) }
    else { [IO.File]::Move($From, $To) }
}
# The data that is replaced stays beside the profile. Its journal belongs to it.
function Set-Data([string]$Fresh, [string]$Aside) {
    $moved = @()
    try {
        foreach ($part in '','-wal','-shm') {
            # A closing agent can hold the journal for a moment.
            for ($try = 0; [IO.File]::Exists("$database$part"); $try++) {
                try { [IO.File]::Move("$database$part", "$Aside$part"); $moved += $part }
                catch { if ($try -ge 40) { throw }; Start-Sleep -Milliseconds 500 }
            }
        }
        [IO.File]::Move($Fresh, $database)
    } catch {
        # The database itself comes last. While it is missing, the rest is known to be missing too.
        [array]::Reverse($moved)
        foreach ($part in $moved) { [IO.File]::Move("$Aside$part", "$database$part") }
        throw
    }
}
# Files that were put in place here carry this time. One that somebody else copied does not.
function Test-Mine([string]$Path) { $mark -and [IO.File]::GetLastWriteTimeUtc($Path) -eq $mark }
# Someone has installed a version, or used the data, since this was cut off. Then the
# programs and the data are his, and nothing here may replace them.
function Test-Taken {
    if (!$steps.Contains('programs')) { return $false }
    # Nothing was cut off: a file without the time is one that could not be given it.
    if (!$recover -and !$steps.Contains('time')) { return $false }
    $same = $true
    $changed = $false
    $arrived = $true
    $mine = $false
    foreach ($name in $files) {
        $now = Get-Digest (Join-Path $root $name)
        if ($now -and $now -ne $old[$name] -and $now -ne $new[$name]) { return $true }
        if ($now -ne $old[$name]) { $same = $false }
        if ($now -ne $new[$name]) { $arrived = $false }
        if ($new[$name] -ne $old[$name]) {
            $changed = $true
            if (Test-Mine (Join-Path $root $name)) { $mine = $true }
        }
    }
    # The new version is whole, and none of it was put there here. One file alone can lack the
    # time, if this was cut off right after the swap.
    if ($arrived -and $changed -and !$mine) { return $true }
    if (!$steps.Contains('data') -or $steps.Contains('back')) { return $false }
    # The old programs are back, and it was not done here.
    if ($same -and $changed) { return $true }
    if ($at) {
        foreach ($part in '','-wal') {
            if ([IO.File]::Exists("$database$part") -and [IO.File]::GetLastWriteTimeUtc("$database$part") -gt $at.AddSeconds($wait + 60)) { return $true }
        }
    }
    $false
}
# The data as it was, if it was being moved when this was cut off.
function Undo-Move {
    if (!$database -or [IO.File]::Exists($database)) { return }
    foreach ($from in $aside,"$database.replaced-$stamp") {
        if (![IO.File]::Exists($from)) { continue }
        foreach ($part in '-wal','-shm','') {
            if ([IO.File]::Exists("$from$part") -and ![IO.File]::Exists("$database$part")) { [IO.File]::Move("$from$part", "$database$part") }
        }
        return
    }
}
function Restore-Profile {
    $fresh = "$database.$stamp.new"
    if (![IO.File]::Exists($fresh)) {
        # In place already, if the last try was cut off right after its final step.
        if ([IO.File]::Exists($aside) -and [IO.File]::Exists($database)) { return }
        Save-Copy $backup $fresh
    }
    Set-Data $fresh $aside
}
# Puts back every program that is not the old one. Gives the reasons for those it could not.
function Restore-Programs {
    foreach ($name in $files) {
        $dest = Join-Path $root $name
        try {
            if ((Get-Digest $dest) -eq $old[$name]) { continue }
            $copies = @("$dest.$stamp.prior","$dest.rollback")
            if ($backup) { $copies += Join-Path ([IO.Path]::GetDirectoryName($backup)) $name }
            $good = $copies | Where-Object { (Get-Digest $_) -eq $old[$name] } | Select-Object -First 1
            if (!$good) { throw "Missing recovery file for $dest" }
            Save-Copy $good "$dest.$stamp.pending"
            Move-Into "$dest.$stamp.pending" $dest
        } catch { $_.Exception.Message }
    }
}
# The older recovery pair, if the new one was not finished.
function Restore-Backups {
    foreach ($name in $files) {
        $dest = Join-Path $root "$name.rollback"
        try {
            # One that was made by hand since this was cut off stays.
            if ($recover -and [IO.File]::Exists($dest) -and !(Test-Mine $dest)) { continue }
            if ([IO.File]::Exists("$dest.$stamp.prior")) { Move-Into "$dest.$stamp.prior" $dest }
            elseif (![IO.File]::Exists("$dest.$stamp.pending") -and (Get-Digest $dest) -eq $old[$name]) { [IO.File]::Delete($dest) }
        } catch { }
    }
}

$old = @{}
$new = @{}
$at = $null
$mark = $null
if ($recover) {
    # A line without its end was never acted on.
    foreach ($line in [IO.StreamReader]::new($hold).ReadToEnd().Split("`n") | Select-Object -SkipLast 1) {
        $steps.Add($line)
        $words = $line.Split(' ')
        if ($words[0] -eq 'old') { $old[$words[1]] = $words[2] }
        if ($words[0] -eq 'time') { $at = [DateTime]::new([long]$words[1], [DateTimeKind]::Utc) }
        if ($words[0] -eq 'mark') { $mark = [DateTime]::new([long]$words[1], [DateTimeKind]::Utc) }
        if ($words[0] -eq 'new') { $new[$words[1]] = $words[2] }
    }
    Write-Step ''
}
$aside = "$database.replaced-$stamp-failed"
$signals = "$exe.healthy","$exe.verifying","$exe.expired"
$temporary = @("$database.$stamp.new","$database.$stamp.first")
foreach ($name in $files) {
    foreach ($suffix in '.rollback','') {
        foreach ($kind in 'pending','prior') { $temporary += Join-Path $root "$name$suffix.$stamp.$kind" }
    }
}
$failure = $null
$stuck = $false
$taken = $steps.Contains('left')
try {
    if ($recover) {
        if (![IO.File]::Exists("$exe.healthy") -and !$steps.Contains('done') -and !$steps.Contains('restored') -and !$taken) {
            throw 'The update was interrupted'
        }
    } else {
        foreach ($path in $signals) { [IO.File]::Delete($path) }
        # A folder that was moved or copied must not follow a record from another place.
        Write-Step "root $root"
        Write-Step "database $database"
        Write-Step 'start'
        if ($entry) {
            $self = (Join-Path $root 'jarvis-update.ps1').Replace('%','%%')
            [IO.File]::WriteAllText($entry, "@echo off`r`nchcp 65001 >nul`r`nif not exist `"$self`" ((goto) 2>nul & del `"%~f0`")`r`nstart `"`" /min powershell -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$self`" recover`r`n")
        }
        # Whole even seconds, which every file system can hold.
        $ticks = [DateTime]::UtcNow.Ticks
        $mark = [DateTime]::new($ticks - $ticks % 20000000, [DateTimeKind]::Utc)
        Write-Step "mark $($mark.Ticks)"
        # Finish every copy before touching the last known recovery pair.
        foreach ($name in $files) {
            $dest = Join-Path $root $name
            $old[$name] = Get-Digest $dest
            Write-Step "old $name $($old[$name])"
            Save-Copy $dest "$dest.rollback.$stamp.pending" $mark
            Save-Copy (Join-Path '{rel}' $name) "$dest.$stamp.pending" $mark
            $new[$name] = Get-Digest "$dest.$stamp.pending"
            Write-Step "new $name $($new[$name])"
        }
        if ($backup) { Save-Copy $backup "$database.$stamp.new" }
        if ('{first}') { Save-Copy '{first}' "$database.$stamp.first" }
        # Publish the backup pair first.
        foreach ($suffix in '.rollback','') {
            Write-Step $(if ($suffix) { 'backups' } else { 'programs' })
            foreach ($name in $files) {
                $dest = Join-Path $root "$name$suffix"
                if ([IO.File]::Exists($dest)) { [IO.File]::Replace("$dest.$stamp.pending", $dest, "$dest.$stamp.prior") }
                elseif ($suffix) { [IO.File]::Move("$dest.$stamp.pending", $dest) }
                else { throw "Missing $dest" }
                # Windows gives the new file the notes of the old one, such as where it was
                # downloaded from, and that changes its time. A virus scanner can hold the file.
                for ($try = 0; !(Test-Mine $dest); $try++) {
                    try { [IO.File]::SetLastWriteTimeUtc($dest, $mark); break }
                    catch { if ($try -ge 40) { throw }; Start-Sleep -Milliseconds 500 }
                }
            }
        }
        Write-Step "time $([DateTime]::UtcNow.Ticks)"
        Write-Step 'data'
        if ('{first}') { Set-Data "$database.$stamp.first" "$database.replaced-$stamp" }
        if ($wait) { [IO.File]::WriteAllText("$exe.verifying", $stamp) }
        $child = Start-Process -FilePath $exe -PassThru
        if ($wait) {
            # The new version renames the file to "healthy" once it works.
            for ($i = 0; ![IO.File]::Exists("$exe.healthy"); $i++) {
                $closed = $child.WaitForExit(500)
                if ($closed) {
                    # The owner opened Anton at the same moment, so this one left and that one goes on.
                    $his = Get-Process -Name jarvis -ErrorAction SilentlyContinue |
                        Where-Object { $_.Id -ne $child.Id -and $_.Path -eq $exe } | Select-Object -First 1
                    if ($his) { $child = $his; $closed = $false }
                }
                if (!$closed -and $i -lt $wait * 2) { continue }
                # Only one of the two can take the file, so a late answer cannot count for both.
                try { [IO.File]::Move("$exe.verifying", "$exe.expired") }
                catch {
                    if ([IO.File]::Exists("$exe.healthy")) { break }
                    if (!$closed -and $i -lt $wait * 2 + 20) { continue }
                }
                if ($closed) { throw 'Anton closed before it had started' }
                taskkill.exe /PID $child.Id /T /F | Out-Null
                [void]$child.WaitForExit(10000)
                throw 'Anton did not finish starting in time'
            }
        } elseif ($child.WaitForExit(8000) -and $child.ExitCode -ne 0) { throw 'Anton crashed on startup' }
        Write-Step 'done'
    }
} catch {
    $failure = "$_"
    $errors = @()
    $taken = Test-Taken
    if ($taken) {
        try { Undo-Move } catch { $errors += "The data was not put back: $($_.Exception.Message)" }
    } else {
        if ($steps.Contains('programs')) { Write-Step 'back'; $errors += @(Restore-Programs) }
        elseif ($steps.Contains('backups')) { Restore-Backups }
        # The new version may have changed the data before it failed.
        if ($backup -and $steps.Contains('data')) {
            try { Restore-Profile } catch { $errors += "The data was not restored: $($_.Exception.Message)" }
        }
    }
    $stuck = $errors.Count -gt 0
    $report = @($failure) + $errors
    # A busy marker must not prevent a restored pair from restarting.
    try { if (!$taken) { [IO.File]::WriteAllLines("$exe.update-failed", [string[]]$report) } }
    catch { $errors += "Cannot write update marker: $($_.Exception.Message)" }
    if ($errors.Count) { $failure = (@($failure) + $errors) -join '. ' }
    if (!$stuck) { Write-Step $(if ($taken) { 'left' } else { 'restored' }) }
}
foreach ($path in $signals + $temporary) {
    # What the next try needs stays: the original of a program that is not back, and the data.
    if ($stuck) {
        if ($path -eq "$database.$stamp.new") { continue }
        $dest = $path.Replace(".$stamp.prior", '')
        if ($old.ContainsKey([IO.Path]::GetFileName($dest)) -and (Get-Digest $dest) -ne $old[[IO.Path]::GetFileName($dest)]) { continue }
    }
    foreach ($rest in $path,"$path.part") { try { [IO.File]::Delete($rest) } catch { } }
}
if ($stuck) {
    # Nothing is started on data or programs that do not belong together. The next start of
    # Anton and the next sign-in try again.
    $hold.Dispose()
    if ('{notice}') { [void](New-Object -ComObject WScript.Shell).Popup('{notice}', 0, 'Anton', 48) }
    throw $failure
}
try { if ($entry) { [IO.File]::Delete($entry) } } catch { }
$hold.Dispose()
[IO.File]::Delete($journal)
# A version that the owner installed is started only if he has just opened it.
$start = if ($taken) { @($args).Count -gt 1 } else { $failure -or $recover }
if ($start) {
    # A missing original may itself be the reason staging failed.
    foreach ($name in $files) {
        $original = Join-Path $root $name
        if (![IO.File]::Exists($original) -or [IO.FileInfo]::new($original).Length -eq 0) { throw $failure }
    }
    Start-Process -FilePath $exe
}
if ($failure) { throw $failure }
