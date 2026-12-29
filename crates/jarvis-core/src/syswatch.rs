//! Computer check: free disk per drive, RAM, GPU and the heaviest or hung processes,
//! plus a few clean-ups the owner (or an agent) can run.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::{Duration, SystemTime};

pub(crate) mod live;
pub mod watch;
pub use watch::Notice;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Drive {
    pub letter: String,
    pub free_gb: f64,
    pub total_gb: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Proc {
    #[serde(rename = "Id")]
    pub pid: u32,
    #[serde(rename = "Name")]
    pub name: String,
    /// Working set in MB.
    #[serde(rename = "Mb", default)]
    pub mb: f64,
    #[serde(rename = "Responding", default = "yes")]
    pub responding: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Gpu {
    pub name: String,
    pub util_pct: f64,
    pub mem_used_mb: f64,
    pub mem_total_mb: f64,
    pub temp_c: f64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Snapshot {
    pub drives: Vec<Drive>,
    pub ram_used_gb: f64,
    pub ram_total_gb: f64,
    pub gpus: Vec<Gpu>,
    /// Heaviest first.
    pub top: Vec<Proc>,
    pub hung: Vec<Proc>,
    /// Told once, when the sample is new. Agents never see them.
    pub notices: Vec<Notice>,
    pub taken_ms: i64,
}

/// Warning values for owner interfaces. Drive and process names come from the snapshot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Warning<'a> {
    LowDisk { drive: &'a str, free_gb: f64 },
    HighMemory { percent: f64 },
    Unresponsive { name: &'a str },
    Crashed { name: &'a str, at_ms: i64 },
    Busy { name: &'a str, gpu: bool, minutes: i64 },
}

impl Snapshot {
    pub fn ram_pct(&self) -> f64 {
        if self.ram_total_gb > 0.0 { self.ram_used_gb / self.ram_total_gb * 100.0 } else { 0.0 }
    }

    pub fn warning_details(&self, disk_warn_gb: u32, ram_warn_pct: u32) -> impl Iterator<Item = Warning<'_>> {
        let disks = self.drives.iter()
            .filter(move |drive| drive.total_gb > 1.0 && drive.free_gb < f64::from(disk_warn_gb))
            .map(|drive| Warning::LowDisk { drive: &drive.letter, free_gb: drive.free_gb });
        let percent = self.ram_pct();
        let memory = (ram_warn_pct > 0 && percent > f64::from(ram_warn_pct))
            .then_some(Warning::HighMemory { percent });
        let processes = self.hung.iter().map(|process| Warning::Unresponsive { name: &process.name });
        let notices = self.notices.iter().map(|notice| match notice {
            Notice::Crashed { name, at_ms } => Warning::Crashed { name, at_ms: *at_ms },
            Notice::Busy { name, gpu, minutes } => Warning::Busy { name, gpu: *gpu, minutes: *minutes },
        });
        disks.chain(memory).chain(processes).chain(notices)
    }

    /// Keep the existing Swedish strings used as notification keys.
    pub fn warnings(&self, disk_warn_gb: u32, ram_warn_pct: u32) -> Vec<String> {
        self.warning_details(disk_warn_gb, ram_warn_pct).map(|warning| match warning {
            Warning::LowDisk { drive, free_gb } => format!("{drive} har bara {free_gb:.0} GB ledigt"),
            Warning::HighMemory { percent } => format!("Minnet är {percent:.0} % fullt"),
            Warning::Unresponsive { name } => format!("{name} svarar inte"),
            Warning::Crashed { name, at_ms } => format!("{name} kraschade klockan {}", watch::clock(at_ms)),
            Warning::Busy { name, gpu: false, minutes } => format!("{name} har använt mycket av processorn i {minutes} minuter"),
            Warning::Busy { name, gpu: true, minutes } => format!("{name} har använt mycket av grafikkortet i {minutes} minuter"),
        }).collect()
    }

    /// One block of text for agents (`system_status`).
    pub fn report(&self) -> String {
        let mut out = String::new();
        for d in &self.drives {
            out.push_str(&format!("Disk {} {:.0} GB free of {:.0} GB\n", d.letter, d.free_gb, d.total_gb));
        }
        out.push_str(&format!("RAM: {:.1} of {:.1} GB used ({:.0} %)\n", self.ram_used_gb, self.ram_total_gb, self.ram_pct()));
        for g in &self.gpus {
            out.push_str(&format!("GPU {}: {:.0} % busy, {:.0}/{:.0} MB, {:.0} °C\n", g.name, g.util_pct, g.mem_used_mb, g.mem_total_mb, g.temp_c));
        }
        out.push_str("Heaviest processes:\n");
        for p in self.top.iter().take(10) {
            out.push_str(&format!("  {} (pid {}) {:.0} MB\n", p.name, p.pid, p.mb));
        }
        if !self.hung.is_empty() {
            out.push_str("Not responding:\n");
            for p in &self.hung {
                out.push_str(&format!("  {} (pid {})\n", p.name, p.pid));
            }
        }
        out
    }
}

/// Without this PowerShell writes å, ä and ö in the console's own alphabet.
const UTF8: &str = "[Console]::OutputEncoding = New-Object Text.UTF8Encoding $false; ";

fn procs(json: &str) -> Vec<Proc> {
    let v: serde_json::Value = serde_json::from_str(json.trim()).unwrap_or(serde_json::Value::Null);
    let items = match v {
        serde_json::Value::Array(a) => a,
        serde_json::Value::Null => vec![],
        one => vec![one],
    };
    items.into_iter().filter_map(|i| serde_json::from_value(i).ok()).collect()
}

#[cfg(windows)]
fn drives_and_ram() -> (Vec<Drive>, f64, f64) {
    use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetLogicalDrives};
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let gb = |b: u64| b as f64 / 1_073_741_824.0;
    let mut drives = vec![];
    let mask = unsafe { GetLogicalDrives() };
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let letter = format!("{}:", (b'A' + i as u8) as char);
        let wide: Vec<u16> = format!("{letter}\\").encode_utf16().chain(Some(0)).collect();
        let (mut free, mut total, mut _all) = (0u64, 0u64, 0u64);
        if unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, &mut total, &mut _all) } != 0 && total > 0 {
            drives.push(Drive { letter, free_gb: gb(free), total_gb: gb(total) });
        }
    }
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    let (used, total) = if unsafe { GlobalMemoryStatusEx(&mut m) } != 0 {
        (gb(m.ullTotalPhys - m.ullAvailPhys), gb(m.ullTotalPhys))
    } else {
        (0.0, 0.0)
    };
    (drives, used, total)
}

#[cfg(not(windows))]
fn drives_and_ram() -> (Vec<Drive>, f64, f64) {
    (vec![], 0.0, 0.0)
}

fn gpus() -> Vec<Gpu> {
    gpus_from(&crate::providers::CliCommand::plain("nvidia-smi"))
}

fn gpus_from(cli: &crate::providers::CliCommand) -> Vec<Gpu> {
    let Some(output) = crate::resources::gpu_output(
        cli, "--query-gpu=name,utilization.gpu,memory.used,memory.total,temperature.gpu",
    ) else { return vec![] };
    output
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(',').map(str::trim).collect();
            let n = |i: usize| f.get(i).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
            (f.len() >= 5).then(|| Gpu { name: f[0].to_string(), util_pct: n(1), mem_used_mb: n(2), mem_total_mb: n(3), temp_c: n(4) })
        })
        .collect()
}

fn process_snapshot(script: &str) -> (Vec<Proc>, Vec<Proc>) {
    // Only the read-only poll has a short deadline. A stalled list must not
    // hold the other sensors or publish stale process IDs.
    let Some((true, output)) = crate::readiness::run_capture(
        &crate::providers::CliCommand::plain("powershell"),
        &["-NoProfile", "-NonInteractive", "-Command", &format!("{UTF8}{script}")],
        &[],
        std::time::Duration::from_secs(2),
    ) else { return (vec![], vec![]) };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(output.trim()) else {
        return (vec![], vec![]);
    };
    (procs(&v["top"].to_string()), procs(&v["hung"].to_string()))
}

/// Takes a full snapshot. Slow (about a second): call it off the UI thread.
pub fn snapshot() -> Snapshot {
    let (drives, ram_used_gb, ram_total_gb) = drives_and_ram();
    let script = "$p = Get-Process | Sort-Object WorkingSet64 -Descending; \
        $top = $p | Select-Object -First 12 Id,Name,@{n='Mb';e={[math]::Round($_.WorkingSet64/1MB)}},Responding; \
        $hung = $p | Where-Object { $_.MainWindowHandle -ne 0 -and -not $_.Responding } | Select-Object Id,Name,@{n='Mb';e={[math]::Round($_.WorkingSet64/1MB)}},Responding; \
        @{top=@($top);hung=@($hung)} | ConvertTo-Json -Depth 3 -Compress";
    let (top, hung) = process_snapshot(script);
    Snapshot { drives, ram_used_gb, ram_total_gb, gpus: gpus(), top, hung, notices: watch::collect(crate::model::now_ms()), taken_ms: crate::model::now_ms() }
}

/// Ends a process. Anton itself and Windows' own processes are refused.
pub fn kill(pid: u32, name: &str) -> Result<()> {
    let n = name.to_lowercase();
    if pid == std::process::id() || ["system", "csrss", "wininit", "winlogon", "lsass", "services", "smss", "explorer", "dwm"].contains(&n.trim_end_matches(".exe")) {
        bail!("{name} är en del av Windows eller Anton och stängs inte.");
    }
    // Windows gives a closed program's number to the next one that starts.
    let found = crate::launch::powershell(
        "$p = Get-Process -Id $d.pid -ErrorAction SilentlyContinue; \
         if ($p -and $p.ProcessName -eq $d.name) { Stop-Process -InputObject $p -Force; 'closed' }",
        &serde_json::json!({"pid": pid, "name": name}), Duration::from_secs(30))?;
    if found != "closed" {
        bail!("{name} är redan stängt.");
    }
    Ok(())
}

/// Files that were made or changed later than this may still be in use.
const KEEP_FILES: Duration = Duration::from_secs(2 * 24 * 60 * 60);

/// Removes what nobody has touched since `before` from a folder's contents. A folder goes only
/// when everything in it is that old. Links and files in use are left alone. Returns freed GB.
pub fn clear_folder(dir: &Path, before: SystemTime) -> f64 {
    let mut freed = 0u64;
    let Ok(rd) = std::fs::read_dir(dir) else { return 0.0 };
    for e in rd.flatten() {
        let p = e.path();
        let Some(size) = old_size(&p, before) else { continue };
        let ok = if p.is_dir() {
            // Windows refuses to rename a folder with an open file, so no program loses half its files.
            let doomed = p.with_file_name(format!("{}.anton-old", e.file_name().to_string_lossy()));
            !doomed.exists() && std::fs::rename(&p, &doomed).is_ok() && std::fs::remove_dir_all(&doomed).is_ok()
        } else {
            std::fs::remove_file(&p).is_ok()
        };
        if ok {
            freed += size;
        }
    }
    freed as f64 / 1_073_741_824.0
}

/// The size of a file or folder where everything is older than `before`, otherwise nothing.
fn old_size(p: &Path, before: SystemTime) -> Option<u64> {
    let meta = p.symlink_metadata().ok()?;
    // An unpacked file keeps its old change time, so the time it was made counts too.
    let touched = meta.modified().ok()?.max(meta.created().unwrap_or(SystemTime::UNIX_EPOCH));
    if meta.file_type().is_symlink() || touched >= before {
        return None;
    }
    if !meta.is_dir() {
        return Some(meta.len());
    }
    std::fs::read_dir(p).ok()?.map(|e| old_size(&e.ok()?.path(), before)).sum()
}

/// The clean-ups offered in the app: (label, what it does).
pub const CLEANUPS: [(&str, &str); 3] = [
    ("Tillfälliga filer", "Tar bort filer i din Temp-mapp som är äldre än två dygn. Filer som används hoppas över."),
    ("Papperskorgen", "Tömmer papperskorgen på alla diskar. Det går inte att ångra."),
    ("Windows uppdateringscache", "Tar bort nedladdade uppdateringsfiler som är äldre än två dygn."),
];

/// Runs clean-up number `i` from [`CLEANUPS`]. Returns a Swedish result line.
/// Slow: call it off the UI thread.
pub fn cleanup(i: usize) -> Result<String> {
    let before = SystemTime::now() - KEEP_FILES;
    match i {
        0 => {
            let gb = clear_folder(&std::env::temp_dir(), before);
            Ok(format!("Tillfälliga filer: {gb:.1} GB frigjort"))
        }
        1 => {
            crate::launch::powershell("Clear-RecycleBin -Force -ErrorAction SilentlyContinue", &serde_json::Value::Null, Duration::from_secs(300))?;
            Ok("Papperskorgen är tömd".into())
        }
        2 => {
            let gb = clear_folder(Path::new(r"C:\Windows\SoftwareDistribution\Download"), before);
            Ok(format!("Uppdateringscachen: {gb:.1} GB frigjort"))
        }
        _ => bail!("Okänd städning"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn process_snapshot_discards_a_stalled_list_and_accepts_the_next_reading() {
        use std::time::{Duration, Instant};

        // Simulate the output contract without reading this computer's process list.
        let records = "$worker = @{Id=22;Name='Worker';Mb=512;Responding=$true}; \
            $held = @{Id=33;Name='Held';Mb=256;Responding=$false}; \
            @{top=@($worker,$held);hung=@($held)} | ConvertTo-Json -Depth 3 -Compress";
        let check_records = || {
            let (top, hung) = process_snapshot(records);
            assert_eq!(top.iter().map(|p| p.pid).collect::<Vec<_>>(), [22, 33]);
            assert_eq!(hung.len(), 1);
            assert_eq!(hung[0].name, "Held");
            assert!(!hung[0].responding);
        };
        check_records();
        let now = Instant::now();
        let (top, hung) = process_snapshot(&format!("Start-Sleep -Seconds 5; {records}"));
        let elapsed = now.elapsed();
        println!("System process probe with five-second fixture: {elapsed:?}, {} rows", top.len());
        assert!(top.is_empty() && hung.is_empty(), "snapshot accepted a stale process list");
        assert!(elapsed < Duration::from_secs(4), "snapshot waited for the stalled process list");
        check_records();
    }

    #[cfg(windows)]
    #[test]
    fn gpu_probe_ignores_failed_command_output_and_preserves_multiple_gpus() {
        let command = |suffix: &str| crate::providers::CliCommand {
            program: "cmd.exe".into(),
            prefix_args: vec![
                "/D".into(), "/C".into(),
                format!("echo Device A,41,90,1000,56 & echo Device B,37,44,300,49 & {suffix}rem"),
            ],
        };
        let rows = gpus_from(&command(""));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "Device A");
        assert_eq!(rows[1].temp_c, 49.0);
        assert!(gpus_from(&command("exit /B 2 & ")).is_empty(), "failed probe published partial CSV");
    }

    #[cfg(windows)]
    #[test]
    fn gpu_probe_does_not_hold_the_system_snapshot_open_for_a_stalled_driver() {
        use std::time::{Duration, Instant};

        let stalled = crate::providers::CliCommand {
            program: "powershell.exe".into(),
            prefix_args: vec![
                "-NoProfile".into(), "-NonInteractive".into(), "-Command".into(),
                "Start-Sleep -Seconds 5; Write-Output 'Device A,41,90,1000,56'; exit 0 #".into(),
            ],
        };
        let now = Instant::now();
        let rows = gpus_from(&stalled);
        let elapsed = now.elapsed();
        println!("System GPU probe with five-second fixture: {elapsed:?}, {} readings", rows.len());
        assert!(rows.is_empty(), "late GPU output was treated as a current reading");
        assert!(elapsed < Duration::from_secs(4), "the system snapshot waited for the driver");
    }

    #[cfg(windows)]
    #[test]
    fn a_program_name_survives_powershell_and_cannot_become_a_command() {
        for name in ["Räksmörgås", "it's ’; 'closed'; ’"] {
            let back = crate::launch::powershell("$d.name", &serde_json::json!({"name": name}), Duration::from_secs(60)).unwrap();
            assert_eq!(back, name);
        }
    }

    #[test]
    fn warning_details_preserve_limits_priority_and_notification_keys() {
        let snapshot = Snapshot {
            drives: vec![
                Drive { letter: "Small".into(), free_gb: 0.1, total_gb: 1.0 },
                Drive { letter: "At limit".into(), free_gb: 20.0, total_gb: 80.0 },
                Drive { letter: "Archive".into(), free_gb: 4.2, total_gb: 80.0 },
            ],
            ram_used_gb: 19.0, ram_total_gb: 20.0,
            hung: vec![Proc { name: "Editor".into(), ..Default::default() }],
            ..Default::default()
        };
        assert_eq!(snapshot.warning_details(20, 90).collect::<Vec<_>>(), vec![
            Warning::LowDisk { drive: "Archive", free_gb: 4.2 },
            Warning::HighMemory { percent: 95.0 },
            Warning::Unresponsive { name: "Editor" },
        ]);
        assert_eq!(snapshot.warnings(20, 90), ["Archive har bara 4 GB ledigt", "Minnet är 95 % fullt", "Editor svarar inte"]);
        assert_eq!(snapshot.warnings(0, 95), ["Editor svarar inte"]);
        assert_eq!(snapshot.warnings(0, 0), ["Editor svarar inte"]);
    }

    #[test]
    fn parses_processes_and_warns() {
        let p = procs(r#"[{"Id":4,"Name":"a","Mb":12,"Responding":true},{"Id":5,"Name":"b","Mb":900,"Responding":false}]"#);
        assert_eq!(p.len(), 2);
        assert_eq!(procs(r#"{"Id":4,"Name":"a","Mb":1}"#).len(), 1, "one object is not an array");
        let s = Snapshot {
            drives: vec![Drive { letter: "C:".into(), free_gb: 5.0, total_gb: 500.0 }],
            ram_used_gb: 30.0,
            ram_total_gb: 32.0,
            hung: vec![p[1].clone()],
            ..Default::default()
        };
        let w = s.warnings(20, 90);
        assert_eq!(w.len(), 3, "{w:?}");
        assert!(s.report().contains("C: 5 GB free"));
        assert!(kill(std::process::id(), "jarvis.exe").is_err());
    }

    #[test]
    fn clears_only_what_is_old_and_keeps_a_folder_with_something_new() {
        let d = tempfile::tempdir().unwrap();
        let at = |path: &str| d.path().join(path);
        for dir in ["old", "mixed/deep"] {
            std::fs::create_dir_all(at(dir)).unwrap();
        }
        for file in ["old.tmp", "old/a.tmp", "mixed/deep/old.tmp"] {
            std::fs::write(at(file), vec![0u8; 2048]).unwrap();
        }
        std::thread::sleep(Duration::from_millis(50));
        let before = SystemTime::now();
        std::thread::sleep(Duration::from_millis(50));
        for file in ["new.tmp", "mixed/deep/new.tmp"] {
            std::fs::write(at(file), b"x").unwrap();
        }
        assert!(clear_folder(d.path(), before) > 0.0);
        assert!(!at("old.tmp").exists() && !at("old").exists());
        assert!(at("new.tmp").exists() && at("mixed/deep/old.tmp").exists() && at("mixed/deep/new.tmp").exists());
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 2, "a half removed folder was left behind");
        // An unpacked file with an old date was still made just now.
        let unpacked = std::fs::File::create(at("unpacked.txt")).unwrap();
        unpacked.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000)).unwrap();
        drop(unpacked);
        if at("unpacked.txt").metadata().unwrap().created().is_ok() {
            clear_folder(d.path(), before);
            assert!(at("unpacked.txt").exists());
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_with_an_open_file_stays_whole() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("in-use");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("a.tmp"), b"a").unwrap();
        let open = std::fs::File::create(dir.join("b.tmp")).unwrap();
        clear_folder(d.path(), SystemTime::now() + Duration::from_secs(60));
        assert!(dir.join("a.tmp").exists() && dir.join("b.tmp").exists());
        drop(open);
        clear_folder(d.path(), SystemTime::now() + Duration::from_secs(60));
        assert!(!dir.exists());
    }

    #[cfg(windows)]
    #[test]
    fn a_reused_process_number_never_closes_another_program() {
        let mut child = std::process::Command::new("ping").args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null()).spawn().unwrap();
        let wrong = kill(child.id(), "Another program");
        let alive = child.try_wait().unwrap().is_none();
        let right = kill(child.id(), "ping");
        let _ = child.kill();
        child.wait().unwrap();
        assert!(wrong.unwrap_err().to_string().contains("redan stängt"));
        assert!(alive);
        right.unwrap();
    }
}
