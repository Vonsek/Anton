# Dot-source after project setup. All participating shells share this Windows guard.
$env:CARGO_BUILD_JOBS = '4'
$env:RUST_TEST_THREADS = '4'

# Direct cargo.exe and Git Bash bypass this PowerShell guard.
# The machine-wide mutex and FIFO stay shared even for an off-drive build.
# Only the write locations determine which volumes need build space.
function Get-JarvisBuildVolumes([object[]]$Arguments) {
    $target = $env:CARGO_TARGET_DIR
    for ($i = 0; $i -lt $Arguments.Count -and $Arguments[$i] -ne '--'; $i++) {
        $argument = [string]$Arguments[$i]
        if ($argument -ceq '--target-dir') {
            $i++
            if ($i -ge $Arguments.Count) { throw 'Missing --target-dir value' }
            $target = $Arguments[$i]
        } elseif ($argument -cmatch '^--target-dir=(.+)$') {
            $target = $Matches[1]
        }
    }
    if (!$target) { $target = 'target' }
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME '.cargo' }
    $paths = @($target, $cargoHome, [IO.Path]::GetTempPath(), $env:TEMP, $env:TMP)
    if ($env:CARGO_BUILD_BUILD_DIR) { $paths += $env:CARGO_BUILD_BUILD_DIR }
    $volumes = foreach ($path in $paths) {
        if ([string]::IsNullOrWhiteSpace($path)) { continue }
        $absolute = if ($path -match '^[a-zA-Z]:[\\/]') { $path } else {
            $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($path)
        }
        if ($absolute -notmatch '^([a-zA-Z]):[\\/]') { throw "Cannot verify build volume: $path" }
        $Matches[1].ToUpperInvariant()
    }
    $volumes | Sort-Object -Unique
}

function Assert-JarvisBuildSpace([long]$FreeBytes, [string]$Drive) {
    if ($FreeBytes -lt 40GB) {
        throw ('{0}: {1:N1} GB free, minimum 40 GB.' -f $Drive, ($FreeBytes / 1GB))
    }
}

function Get-JarvisFreeRamBytes {
    $os = Get-CimInstance Win32_OperatingSystem -Property FreePhysicalMemory -ErrorAction Stop
    [long]$os.FreePhysicalMemory * 1KB
}

function Assert-JarvisBuildRam([long]$FreeBytes) {
    if ($FreeBytes -ge 8GB) { return }
    throw ('RAM: {0:N1} GB free, minimum 8 GB per Cargo job.' -f ($FreeBytes / 1GB))
}

function Limit-JarvisTestThreads([Collections.Generic.List[object]]$Arguments) {
    $separator = $Arguments.IndexOf('--')
    if ($separator -lt 0) { return }
    for ($i = $separator + 1; $i -lt $Arguments.Count; $i++) {
        if ($Arguments[$i] -cmatch '^--test-threads=(\d+)$') {
            if ([long]$Matches[1] -gt 4) { $Arguments[$i] = '--test-threads=4' }
        } elseif ($Arguments[$i] -ceq '--test-threads' -and $i + 1 -lt $Arguments.Count) {
            $i++
            if ([long]$Arguments[$i] -gt 4) { $Arguments[$i] = '4' }
        }
    }
}

function Select-JarvisBuildProcess([object[]]$Processes) {
    $byId = @{}
    foreach ($p in $Processes) { $byId[$p.ProcessId] = $p }
    foreach ($p in $Processes) {
        if ($p.Name -notin 'cargo.exe','rustc.exe') { continue }
        if ($p.Name -eq 'rustc.exe' -and $p.CommandLine -notmatch '(?:^|\s)--crate-name(?:=|\s)') { continue }
        if ($p.Name -eq 'rustc.exe' -and $p.CommandLine -match '\s--print(?:=|\s)') { continue }
        if ($p.Name -eq 'cargo.exe' -and $p.CommandLine -cmatch '^(?:"[^"]+"|\S+)\s+(metadata|locate-project|version|--version|-V)(\s|$)') { continue }
        $ancestor = $byId[$p.ParentProcessId]
        $analyzer = $false
        for ($depth = 0; $ancestor -and $depth -lt 16; $depth++) {
            if ($ancestor.Name -like 'rust-analyzer*') { $analyzer = $true; break }
            $ancestor = $byId[$ancestor.ParentProcessId]
        }
        if (!$analyzer) { $p }
    }
}

function Count-JarvisActiveBuilds([object[]]$Processes) {
    $active = @(Select-JarvisBuildProcess $Processes)
    if ($active.Count -eq 0) { return 0 }
    $activeIds = @{}
    foreach ($p in $active) { $activeIds[$p.ProcessId] = $true }
    $byId = @{}
    foreach ($p in $Processes) { $byId[$p.ProcessId] = $p }
    $roots = [Collections.Generic.HashSet[int]]::new()
    foreach ($p in $active) {
        $cur = $p
        $rootId = [int]$p.ProcessId
        for ($depth = 0; $depth -lt 16; $depth++) {
            $parentId = $cur.ParentProcessId
            if ($null -eq $parentId -or -not $byId.ContainsKey($parentId)) { break }
            $parent = $byId[$parentId]
            if ($activeIds.ContainsKey($parent.ProcessId)) { $rootId = [int]$parent.ProcessId }
            $cur = $parent
        }
        [void]$roots.Add($rootId)
    }
    $roots.Count
}

function Get-JarvisBuildSnapshot {
    if (Get-Process cargo,rustc -ErrorAction SilentlyContinue) {
        Get-CimInstance Win32_Process -Property Name,ProcessId,ParentProcessId,CreationDate,CommandLine,KernelModeTime,UserModeTime -ErrorAction Stop
    }
}

function Format-JarvisBuildWait([hashtable]$History, [object[]]$Processes, [datetime]$Now, [string]$Reason = '') {
    $active = @(Select-JarvisBuildProcess $Processes)
    $details = @(foreach ($p in $active) {
        $key = "$($p.ProcessId)/$($p.CreationDate)"
        $cpu = [long]$p.KernelModeTime + [long]$p.UserModeTime
        if (!$History.ContainsKey($key) -or $History[$key].Cpu -ne $cpu) {
            $History[$key] = @{ Cpu = $cpu; Since = $Now }
        }
        $label = "$($p.Name) PID $($p.ProcessId)"
        if (($Now - $History[$key].Since).TotalMinutes -ge 5) {
            $children = @($Processes | Where-Object ParentProcessId -eq $p.ProcessId | Select-Object -ExpandProperty Name -Unique)
            $label += " (no CPU increase in 5 minutes, child processes: $($children -join ', '))"
        }
        $label
    })
    $prefix = if ($Reason) { "Waiting ($Reason)" } else { 'Waiting' }
    $suffix = if ($details.Count -gt 0) { ". Active builds: $($details -join '; ')" } else { '' }
    "${prefix}: $PWD (PowerShell PID $PID)$suffix"
}

function Get-JarvisCargoMutexName { 'Global\CargoBuildGuard' }

function Get-JarvisCargoSlotsPath { Join-Path $env:LOCALAPPDATA 'Anton\cargo-slots.txt' }

function Get-JarvisCargoSlotCount {
    $path = Get-JarvisCargoSlotsPath
    if (-not $path -or -not (Test-Path -LiteralPath $path)) { return 1 }
    try {
        $raw = ([IO.File]::ReadAllText($path)).Trim()
        $n = 0
        if ([int]::TryParse($raw, [ref]$n) -and $n -ge 1) {
            if ($n -gt 8) { return 8 }
            return $n
        }
    } catch { Write-Warning $_ }
    1
}

function Get-JarvisCargoSlotMutexName([int]$Slot) {
    $base = Get-JarvisCargoMutexName
    if ($Slot -le 0) { return $base }
    "$base-slot-$Slot"
}

function Get-JarvisCargoQueueDir {
    $base = Get-JarvisCargoMutexName
    if ($base -eq 'Global\CargoBuildGuard') { return Join-Path $env:LOCALAPPDATA 'Anton\cargo-queue' }
    $safe = $base -replace '[^A-Za-z0-9_-]', '_'
    Join-Path ([IO.Path]::GetTempPath()) "jarvis-cargo-queue-$safe"
}

function New-JarvisQueueTicket([string]$QueueDir, [Diagnostics.Process]$Shell) {
    [void][IO.Directory]::CreateDirectory($QueueDir)
    $startTicks = try { $Shell.StartTime.ToFileTimeUtc() } catch { 0L }
    $tag = [guid]::NewGuid().ToString('N').Substring(0, 8)
    $name = '{0:D20}-{1:D8}-{2}.ticket' -f [datetime]::UtcNow.Ticks, $PID, $tag
    $finalPath = Join-Path $QueueDir $name
    $tmpPath = "$finalPath.tmp"
    [IO.File]::WriteAllText($tmpPath, "$PID|$startTicks|$PWD")
    [IO.File]::Move($tmpPath, $finalPath)
    $finalPath
}

function Get-JarvisCargoMaxWaitMinutes {
    $raw = $env:CARGO_GUARD_MAX_WAIT_MIN
    if ([string]::IsNullOrWhiteSpace($raw)) { return 90.0 }
    $val = 0.0
    if ([double]::TryParse($raw.Trim(), [Globalization.NumberStyles]::Float, [Globalization.CultureInfo]::InvariantCulture, [ref]$val)) {
        if ($val -le 0.0) { return 0.0 }
        return $val
    }
    90.0
}

function Read-JarvisSharedText([string]$Path) {
    $fs = [IO.FileStream]::new($Path, [IO.FileMode]::Open, [IO.FileAccess]::Read, ([IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete))
    try {
        $sr = [IO.StreamReader]::new($fs, [Text.Encoding]::UTF8, $true)
        try { $sr.ReadToEnd() } finally { $sr.Dispose() }
    } finally {
        $fs.Dispose()
    }
}

function Test-JarvisPidState([int]$TargetPid, [long]$StartTicks) {
    try {
        $proc = [Diagnostics.Process]::GetProcessById($TargetPid)
    } catch [ArgumentException] {
        return 'Dead'
    } catch {
        return 'Unknown'
    }
    try {
        $exited = $false
        try {
            $exited = $proc.HasExited
        } catch [ComponentModel.Win32Exception] {
            return 'Alive'
        } catch [UnauthorizedAccessException] {
            return 'Alive'
        } catch {
            return 'Unknown'
        }
        if ($exited) { return 'Dead' }
        if ($StartTicks -gt 0) {
            try {
                if ($proc.StartTime.ToFileTimeUtc() -ne $StartTicks) { return 'Dead' }
            } catch {
                return 'Alive'
            }
        }
        return 'Alive'
    } finally {
        $proc.Dispose()
    }
}

function Test-JarvisPidAlive([int]$TargetPid, [long]$StartTicks) {
    (Test-JarvisPidState $TargetPid $StartTicks) -ne 'Dead'
}

function Read-JarvisLeaseInfo([string]$Path) {
    try {
        if (-not (Test-Path -LiteralPath $Path)) { return $null }
        $raw = (Read-JarvisSharedText $Path).Trim()
        if ([string]::IsNullOrEmpty($raw)) {
            return [pscustomobject]@{ Pid = 0; StartTicks = 0L; Cwd = ''; Alive = $true; State = 'Unknown' }
        }
        $parts = $raw -split '\|', 4
        if ($parts.Count -lt 2) {
            return [pscustomobject]@{ Pid = 0; StartTicks = 0L; Cwd = ''; Alive = $false; State = 'Dead' }
        }
        $lpid = 0
        $lstart = 0L
        if (-not [int]::TryParse($parts[0], [ref]$lpid) -or -not [long]::TryParse($parts[1], [ref]$lstart)) {
            return [pscustomobject]@{ Pid = 0; StartTicks = 0L; Cwd = ''; Alive = $false; State = 'Dead' }
        }
        $lcwd = if ($parts.Count -ge 3) { $parts[2] } else { '' }
        $state = Test-JarvisPidState $lpid $lstart
        [pscustomobject]@{
            Pid        = $lpid
            StartTicks = $lstart
            Cwd        = $lcwd
            Alive      = ($state -ne 'Dead')
            State      = $state
        }
    } catch [IO.FileNotFoundException] {
        $null
    } catch [IO.DirectoryNotFoundException] {
        $null
    } catch {
        # Transient sharing/AV lock: never misclassify a live waiter as dead.
        [pscustomobject]@{ Pid = 0; StartTicks = 0L; Cwd = ''; Alive = $true; State = 'Unknown' }
    }
}

function Test-JarvisTicketState([string]$Path) {
    $info = Read-JarvisLeaseInfo $Path
    if ($null -eq $info) { return 'Missing' }
    $info.State
}

function Test-JarvisTicketAlive([string]$Path) {
    $state = Test-JarvisTicketState $Path
    ($state -eq 'Alive' -or $state -eq 'Unknown')
}

function Get-JarvisSlotFilePath([string]$QueueDir, [int]$Slot) {
    Join-Path $QueueDir "slot-$Slot.slot"
}

function Write-JarvisSlotFile([string]$QueueDir, [int]$Slot, [Diagnostics.Process]$Shell) {
    [void][IO.Directory]::CreateDirectory($QueueDir)
    $startTicks = try { $Shell.StartTime.ToFileTimeUtc() } catch { 0L }
    $path = Get-JarvisSlotFilePath $QueueDir $Slot
    $tmp = "$path.$PID.tmp"
    [IO.File]::WriteAllText($tmp, "$PID|$startTicks|$PWD|$([datetime]::UtcNow.Ticks)")
    Move-Item -LiteralPath $tmp -Destination $path -Force
    $path
}

function Clear-JarvisDeadSlotFiles([string]$QueueDir, [int]$Slots) {
    for ($i = 0; $i -lt $Slots; $i++) {
        $path = Get-JarvisSlotFilePath $QueueDir $i
        if (-not (Test-Path -LiteralPath $path)) { continue }
        $info = Read-JarvisLeaseInfo $path
        if ($null -ne $info -and $info.State -eq 'Dead') {
            Remove-Item -LiteralPath $path -Force -ErrorAction SilentlyContinue
        }
    }
}

function Get-JarvisSlotSummary([string]$QueueDir, [int]$Slots) {
    Clear-JarvisDeadSlotFiles $QueueDir $Slots
    for ($i = 0; $i -lt $Slots; $i++) {
        $path = Get-JarvisSlotFilePath $QueueDir $i
        $info = Read-JarvisLeaseInfo $path
        if ($null -ne $info -and $info.State -eq 'Alive' -and $info.Pid -gt 0) {
            $where = if ($info.Cwd) { " ($($info.Cwd))" } else { '' }
            "slot ${i}=PID $($info.Pid)$where"
            continue
        }
        $m = [Threading.Mutex]::new($false, (Get-JarvisCargoSlotMutexName $i))
        try {
            $got = $false
            try { $got = $m.WaitOne(0) } catch [Threading.AbandonedMutexException] { $got = $true }
            if ($got) {
                try { $m.ReleaseMutex() } catch { Write-Warning $_ }
            } else {
                "slot ${i}=external/unknown (locked mutex)"
            }
        } finally {
            $m.Dispose()
        }
    }
}

function Get-JarvisUnknownGraceSeconds {
    $raw = $env:CARGO_GUARD_UNKNOWN_GRACE_SEC
    if ([string]::IsNullOrWhiteSpace($raw)) { return 600.0 }
    $val = 0.0
    if ([double]::TryParse($raw.Trim(), [Globalization.NumberStyles]::Float, [Globalization.CultureInfo]::InvariantCulture, [ref]$val) -and $val -ge 0.0) {
        return $val
    }
    600.0
}

function Test-JarvisTicketFilenamePidAlive([string]$TicketName) {
    if ($TicketName -match '^\d+-(\d+)-') {
        $fpid = 0
        if ([int]::TryParse($Matches[1], [ref]$fpid) -and $fpid -gt 0) {
            return ((Test-JarvisPidState $fpid 0L) -eq 'Alive')
        }
    }
    $false
}

function Get-JarvisQueuePosition([string]$QueueDir, [string]$MyTicketName) {
    $tickets = @(Get-ChildItem -LiteralPath $QueueDir -Filter '*.ticket' -File -ErrorAction SilentlyContinue | Sort-Object Name)
    $live = [Collections.Generic.List[object]]::new()
    $unknownGraceSec = Get-JarvisUnknownGraceSeconds
    $nowUtc = [datetime]::UtcNow
    foreach ($t in $tickets) {
        if ($t.Name -eq $MyTicketName) {
            $live.Add($t)
            continue
        }
        $state = Test-JarvisTicketState $t.FullName
        if ($state -eq 'Dead') {
            Remove-Item -LiteralPath $t.FullName -Force -ErrorAction SilentlyContinue
        } elseif ($state -eq 'Unknown') {
            # Reclaim/skip an Unknown ticket after the grace period unless a live PID owns it.
            $ageSec = ($nowUtc - $t.LastWriteTimeUtc).TotalSeconds
            if ($ageSec -ge $unknownGraceSec -and -not (Test-JarvisTicketFilenamePidAlive $t.Name)) {
                Remove-Item -LiteralPath $t.FullName -Force -ErrorAction SilentlyContinue
            } else {
                $live.Add($t)
            }
        } elseif ($state -ne 'Missing') {
            $live.Add($t)
        }
    }
    $pos = 0
    for ($i = 0; $i -lt $live.Count; $i++) {
        if ($live[$i].Name -eq $MyTicketName) { $pos = $i + 1; break }
    }
    $total = $live.Count
    if ($pos -eq 0) { $pos = 1; if ($total -lt 1) { $total = 1 } }
    $headName = if ($live.Count -gt 0) { $live[0].Name } else { $MyTicketName }
    $headInfo = if ($live.Count -gt 0 -and $headName -ne $MyTicketName) { Read-JarvisLeaseInfo $live[0].FullName } else { $null }
    [pscustomobject]@{
        Position = $pos
        Total    = $total
        Head     = $headName
        HeadInfo = $headInfo
    }
}

function Get-JarvisFifoHead([string]$QueueDir, [string]$MyTicketName) {
    (Get-JarvisQueuePosition $QueueDir $MyTicketName).Head
}

function Try-AcquireJarvisSlot([int]$Slots, [string]$QueueDir, [Diagnostics.Process]$Shell) {
    Clear-JarvisDeadSlotFiles $QueueDir $Slots
    for ($i = 0; $i -lt $Slots; $i++) {
        $m = [Threading.Mutex]::new($false, (Get-JarvisCargoSlotMutexName $i))
        $got = $false
        $slotPath = $null
        try {
            try {
                $got = $m.WaitOne(0)
            } catch [Threading.AbandonedMutexException] {
                # Windows transfers ownership when the previous shell dies.
                $got = $true
            }
            if ($got) {
                $slotPath = Write-JarvisSlotFile $QueueDir $i $Shell
                return [pscustomobject]@{
                    Slot     = $i
                    Mutex    = $m
                    SlotPath = $slotPath
                }
            }
            $m.Dispose()
        } catch {
            if ($slotPath) { Remove-Item -LiteralPath $slotPath -Force -ErrorAction SilentlyContinue }
            if ($got) { try { $m.ReleaseMutex() } catch { Write-Warning $_ } }
            $m.Dispose()
            throw
        }
    }
    $null
}

function Release-JarvisSlot($Lease) {
    if ($null -eq $Lease) { return }
    if ($Lease.SlotPath) {
        Remove-Item -LiteralPath $Lease.SlotPath -Force -ErrorAction SilentlyContinue
    }
    if ($null -ne $Lease.Mutex) {
        try { $Lease.Mutex.ReleaseMutex() } catch { Write-Warning $_ }
        $Lease.Mutex.Dispose()
    }
}

function cargo {
    # PowerShell consumes a bare -- when binding function arguments. Restore
    # Cargo's separator without evaluating the original command a second time.
    $forward = [Collections.Generic.List[object]]::new()
    $forward.AddRange([object[]]$args)
    if ($MyInvocation.Line -like '*--*' -and !$forward.Contains('--')) {
        $line = $MyInvocation.Line.Substring($MyInvocation.OffsetInLine - 1)
        $ast = [Management.Automation.Language.Parser]::ParseInput($line, [ref]$null, [ref]$null)
        $elements = $ast.EndBlock.Statements[0].PipelineElements[0].CommandElements
        for ($i = 1; $i -lt $elements.Count; $i++) {
            if ($elements[$i].Extent.Text -eq '--') {
                $forward.Insert($i - 1, '--')
                break
            }
        }
    }
    for ($i = 0; $i -lt $forward.Count -and $forward[$i] -ne '--'; $i++) {
        if ($forward[$i] -cmatch '^(?:-j|--jobs)(.*)$') {
            $jobs = $Matches[1].TrimStart('=')
            if (!$jobs) { $i++; $jobs = $forward[$i] }
            if ($jobs -notmatch '^[1-4]$') { throw 'Jarvis: maximum 4 Cargo jobs.' }
        }
    }

    Limit-JarvisTestThreads $forward
    $history = @{}
    $shell = [Diagnostics.Process]::GetCurrentProcess()
    $priority = $shell.PriorityClass
    $queueDir = Get-JarvisCargoQueueDir
    $myTicket = New-JarvisQueueTicket $queueDir $shell
    $myTicketName = [IO.Path]::GetFileName($myTicket)
    $lease = $null
    $waitStart = [datetime]::UtcNow
    $maxWaitMin = Get-JarvisCargoMaxWaitMinutes

    try {
        $nextReport = [datetime]::MinValue
        while ($true) {
            $qpos = Get-JarvisQueuePosition $queueDir $myTicketName
            $slots = Get-JarvisCargoSlotCount
            $now = [datetime]::UtcNow
            if ($maxWaitMin -gt 0.0 -and ($now - $waitStart).TotalMinutes -ge $maxWaitMin) {
                $held = @(Get-JarvisSlotSummary $queueDir $slots)
                $heldText = if ($held.Count -gt 0) { $held -join ', ' } else { 'no active slots' }
                Write-Host ("Timeout after {0:N1} min (CARGO_GUARD_MAX_WAIT_MIN={1}, position {2} of {3} in queue). Blocking slots: {4}. Exiting with code 124." -f ($now - $waitStart).TotalMinutes, $maxWaitMin, $qpos.Position, $qpos.Total, $heldText)
                $global:LASTEXITCODE = 124
                return
            }
            if ($qpos.Head -ne $myTicketName) {
                if ($now -ge $nextReport) {
                    $held = @(Get-JarvisSlotSummary $queueDir $slots)
                    $headDesc = if ($qpos.HeadInfo -and $qpos.HeadInfo.Pid -gt 0) { "PID $($qpos.HeadInfo.Pid) ($($qpos.HeadInfo.Cwd))" } else { $qpos.Head }
                    $slotDesc = if ($held.Count -gt 0) { "; $($held -join ', ')" } else { '' }
                    $reason = "position $($qpos.Position) of $($qpos.Total) in queue, waiting for queue head ${headDesc}${slotDesc}"
                    Write-Host (Format-JarvisBuildWait $history @(Get-JarvisBuildSnapshot) $now $reason)
                    $nextReport = $now.AddSeconds(30)
                }
                Start-Sleep -Milliseconds 150
                continue
            }

            $lease = Try-AcquireJarvisSlot $slots $queueDir $shell
            if ($null -eq $lease) {
                if ($now -ge $nextReport) {
                    $held = @(Get-JarvisSlotSummary $queueDir $slots)
                    $heldText = if ($held.Count -gt 0) { $held -join ', ' } else { 'unknown' }
                    $reason = "position $($qpos.Position) of $($qpos.Total) in queue, waiting for slot ($($held.Count)/${slots}: $heldText)"
                    Write-Host (Format-JarvisBuildWait $history @(Get-JarvisBuildSnapshot) $now $reason)
                    $nextReport = $now.AddSeconds(30)
                }
                Start-Sleep -Milliseconds 150
                continue
            }

            # Older worktrees may still run without the lock.
            $snapshot = @(Get-JarvisBuildSnapshot)
            $activeBuilds = Count-JarvisActiveBuilds $snapshot
            if ($activeBuilds -ge $slots) {
                Release-JarvisSlot $lease
                $lease = $null
                if ($now -ge $nextReport) {
                    $reason = "position $($qpos.Position) of $($qpos.Total) in queue, waiting for active builds $activeBuilds/$slots"
                    Write-Host (Format-JarvisBuildWait $history $snapshot $now $reason)
                    $nextReport = $now.AddSeconds(30)
                }
                Start-Sleep -Seconds 2
                continue
            }

            $freeRam = Get-JarvisFreeRamBytes
            if ($freeRam -lt 8GB) {
                if ($activeBuilds -eq 0) { Assert-JarvisBuildRam $freeRam }
                Release-JarvisSlot $lease
                $lease = $null
                if ($now -ge $nextReport) {
                    $reason = "position $($qpos.Position) of $($qpos.Total) in queue, waiting for RAM {0:N1} GB free, minimum 8 GB; active $activeBuilds/$slots" -f ($freeRam / 1GB)
                    Write-Host (Format-JarvisBuildWait $history $snapshot $now $reason)
                    $nextReport = $now.AddSeconds(30)
                }
                Start-Sleep -Seconds 2
                continue
            }

            # Slot claimed and resources ready: leave the wait queue so the next waiter advances.
            Remove-Item -LiteralPath $myTicket -Force -ErrorAction SilentlyContinue
            $myTicket = $null
            break
        }

        foreach ($volume in (Get-JarvisBuildVolumes $forward.ToArray())) {
            Assert-JarvisBuildSpace (Get-PSDrive -Name $volume -PSProvider FileSystem -ErrorAction Stop).Free $volume
        }
        # On Windows the child inherits BelowNormal. Keep native streams and exit status.
        $shell.PriorityClass = 'BelowNormal'
        & cargo.exe @forward
    } finally {
        if ($myTicket) { Remove-Item -LiteralPath $myTicket -Force -ErrorAction SilentlyContinue }
        Release-JarvisSlot $lease
        $shell.PriorityClass = $priority
        $shell.Dispose()
    }
}
