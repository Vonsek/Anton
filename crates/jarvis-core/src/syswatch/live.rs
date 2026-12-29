//! Reads what `watch` needs straight from Windows, without starting a program.
//! Each look takes a few milliseconds. A reading that fails is left out until the next look.

use super::watch::{Reading, Watch, CHECK_MS};
use crate::resources::ProcessJob;

#[derive(Default)]
pub(crate) struct Live {
    pub(crate) watch: Watch,
    pub(crate) checked_ms: i64,
    #[cfg(windows)]
    windows: windows::Sources,
}

impl Live {
    /// Looks at the computer at most every tenth second. True while the owner has a game in use.
    pub fn playing(&mut self, now: i64, job: Option<&ProcessJob>) -> bool {
        if !(0..CHECK_MS).contains(&(now - self.checked_ms)) {
            self.checked_ms = now;
            #[cfg(windows)]
            let notices = {
                let reading = self.windows.read(job);
                self.watch.step(now, &reading, &mut |pid| self.windows.known_game(pid, now))
            };
            #[cfg(not(windows))]
            let notices = {
                let _ = job;
                self.watch.step(now, &Reading::default(), &mut |_| false)
            };
            super::watch::post(now, notices);
        }
        self.watch.playing()
    }
}

#[cfg(windows)]
mod windows {
    use super::Reading;
    use crate::resources::ProcessJob;
    use crate::syswatch::watch::{crash_from, plain_name, Crash, Gpu, Process};
    use std::collections::HashMap;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_NO_MORE_ITEMS, RECT, WAIT_OBJECT_0};
    use windows_sys::Win32::System::EventLog::{
        EvtClose, EvtNext, EvtRender, EvtRenderEventXml, EvtSubscribe, EvtSubscribeToFutureEvents,
    };
    use windows_sys::Win32::System::Performance::{
        PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
        PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE,
    };
    use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    #[derive(Default)]
    pub(super) struct Sources {
        gpu: Option<GpuQuery>,
        crashes: Option<CrashLog>,
        /// The latest program looked up in Windows' list, the answer and when.
        known: Option<(u32, bool, i64)>,
    }

    impl Sources {
        pub fn read(&mut self, job: Option<&ProcessJob>) -> Reading {
            use windows_sys::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN};
            let mut state = 0;
            if unsafe { SHQueryUserNotificationState(&mut state) } < 0 {
                state = 0;
            }
            if self.gpu.is_none() {
                self.gpu = GpuQuery::open();
            }
            if self.crashes.is_none() {
                self.crashes = CrashLog::open(EvtSubscribeToFutureEvents);
            }
            let crashes = self.crashes.as_ref().map(CrashLog::next).unwrap_or_default();
            if crashes.is_none() {
                self.crashes = None;
            }
            Reading {
                me: std::process::id(),
                cores: std::thread::available_parallelism().map_or(1, |n| n.get() as u32),
                front: front(),
                owns_screen: state == QUNS_RUNNING_D3D_FULL_SCREEN,
                presenting: state == QUNS_PRESENTATION_MODE,
                processes: processes(),
                gpu: self.gpu.as_ref().and_then(GpuQuery::read),
                job: job.map(ProcessJob::pids).unwrap_or_default(),
                crashes: crashes.unwrap_or_default(),
            }
        }

        /// Windows keeps its own list of games it has recognised. It is only read here.
        pub fn known_game(&mut self, pid: u32, now: i64) -> bool {
            // A new game can be added to the list a while after it starts.
            if let Some((_, yes, _)) = self.known.filter(|(p, yes, at)| *p == pid && (*yes || (0..60_000).contains(&(now - at)))) {
                return yes;
            }
            let yes = program_path(pid).is_some_and(|path| on_game_list(&path));
            self.known = Some((pid, yes, now));
            yes
        }
    }

    fn front() -> Option<(u32, bool)> {
        use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetForegroundWindow, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, GWL_STYLE, WS_CAPTION,
        };
        let empty = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        let mut pid = 0;
        let mut at = empty;
        let mut screen = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, rcMonitor: empty, rcWork: empty, dwFlags: 0 };
        unsafe {
            let window = GetForegroundWindow();
            if window.is_null() || GetWindowThreadProcessId(window, &mut pid) == 0 || GetWindowRect(window, &mut at) == 0
                || GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut screen) == 0 {
                return None;
            }
            let s = screen.rcMonitor;
            let covers = at.left <= s.left && at.top <= s.top && at.right >= s.right && at.bottom >= s.bottom;
            // A maximized window covers the screen too when the taskbar hides itself.
            let framed = GetWindowLongW(window, GWL_STYLE) as u32 & WS_CAPTION == WS_CAPTION;
            Some((pid, covers && !framed))
        }
    }

    /// Every program with its processor time, in one call. Also those Anton may not open.
    pub(super) fn processes() -> Option<Vec<Process>> {
        use windows_sys::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
        use windows_sys::Win32::System::WindowsProgramming::SYSTEM_PROCESS_INFORMATION;
        let mut buffer: Vec<u64> = vec![0; 192 * 1024];
        let mut used = 0u32;
        for _ in 0..4 {
            let bytes = (buffer.len() * 8) as u32;
            let status = unsafe { NtQuerySystemInformation(SystemProcessInformation, buffer.as_mut_ptr().cast(), bytes, &mut used) };
            if status == 0 {
                break;
            }
            // Programs start all the time, so leave room for more than Windows asked for.
            if used <= bytes {
                return None;
            }
            used += 128 * 1024;
            buffer = vec![0; used.div_ceil(8) as usize];
            used = 0;
        }
        if used == 0 {
            return None;
        }
        let mut all = vec![];
        let mut at = 0usize;
        loop {
            // SAFETY: Windows filled the buffer with a chain of these records, aligned to 8 bytes.
            // Names point into the same buffer.
            let p = unsafe { &*buffer.as_ptr().cast::<u8>().add(at).cast::<SYSTEM_PROCESS_INFORMATION>() };
            // The public type hides the times. They have had this place in every version of Windows.
            let time = |i: usize| i64::from_le_bytes(p.Reserved1[i..i + 8].try_into().unwrap());
            let name = if p.ImageName.Buffer.is_null() { String::new() } else {
                String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p.ImageName.Buffer, usize::from(p.ImageName.Length) / 2) })
            };
            all.push(Process {
                id: (p.UniqueProcessId as usize as u32, time(24)),
                parent: p.Reserved2 as usize as u32,
                name: plain_name(&name),
                session: p.SessionId,
                cpu_100ns: time(32).saturating_add(time(40)).max(0) as u64,
            });
            if p.NextEntryOffset == 0 {
                return Some(all);
            }
            at += p.NextEntryOffset as usize;
        }
    }

    /// Windows' own counters for the graphics card, the same as Task Manager shows for every make.
    pub(super) struct GpuQuery {
        query: isize,
        counter: isize,
    }

    impl GpuQuery {
        pub fn open() -> Option<Self> {
            let (mut query, mut counter) = (null_mut(), null_mut());
            if unsafe { PdhOpenQueryW(null(), 0, &mut query) } != 0 {
                return None;
            }
            let path = wide(r"\GPU Engine(*)\Utilization Percentage");
            let added = unsafe { PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut counter) };
            let opened = Self { query: query as isize, counter: counter as isize };
            (added == 0).then_some(opened)
        }

        /// The average since the look before. The first look has nothing to compare with.
        pub fn read(&self) -> Option<HashMap<u32, Gpu>> {
            let (mut bytes, mut count) = (0u32, 0u32);
            let mut items: Vec<PDH_FMT_COUNTERVALUE_ITEM_W> = vec![];
            unsafe {
                if PdhCollectQueryData(self.query as _) != 0 {
                    return None;
                }
                PdhGetFormattedCounterArrayW(self.counter as _, PDH_FMT_DOUBLE, &mut bytes, &mut count, null_mut());
                // The texts follow the numbers in the same buffer.
                items.resize_with((bytes as usize).div_ceil(size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>()), Default::default);
                if items.is_empty() || PdhGetFormattedCounterArrayW(self.counter as _, PDH_FMT_DOUBLE, &mut bytes, &mut count, items.as_mut_ptr()) != 0 {
                    return None;
                }
            }
            let mut all: HashMap<u32, Gpu> = HashMap::new();
            for item in items.iter().take(count as usize).filter(|i| i.FmtValue.CStatus <= 1 && !i.szName.is_null()) {
                let value = unsafe { item.FmtValue.Anonymous.doubleValue };
                // Most of the thousand parts are idle.
                if value < 0.5 {
                    continue;
                }
                let name = unsafe {
                    let length = (0..).take_while(|i| *item.szName.add(*i) != 0).count();
                    String::from_utf16_lossy(std::slice::from_raw_parts(item.szName, length))
                };
                super::add_gpu(&mut all, &name, value);
            }
            Some(all)
        }
    }

    impl Drop for GpuQuery {
        fn drop(&mut self) {
            unsafe { PdhCloseQuery(self.query as _) };
        }
    }

    /// Windows hands over new error records by itself. Nothing old is read or searched.
    pub(super) struct CrashLog {
        records: isize,
        signal: isize,
    }

    impl CrashLog {
        pub fn open(from: u32) -> Option<Self> {
            let signal = unsafe { CreateEventW(null(), 0, 1, null()) };
            if signal.is_null() {
                return None;
            }
            let (channel, query) = (wide("Application"), wide("*[System[Provider[@Name='Application Error'] and EventID=1000]]"));
            let records = unsafe { EvtSubscribe(0, signal, channel.as_ptr(), query.as_ptr(), 0, null(), None, from) };
            let opened = Self { records, signal: signal as isize };
            (records != 0).then_some(opened)
        }

        /// The records since the look before. `None` when the log has to be opened again.
        pub fn next(&self) -> Option<Vec<Crash>> {
            let mut crashes = vec![];
            // Windows sets the signal when there is something new. Asking without it is an error.
            if unsafe { WaitForSingleObject(self.signal as _, 0) } != WAIT_OBJECT_0 {
                return Some(crashes);
            }
            loop {
                let mut events = [0isize; 32];
                let mut count = 0;
                if unsafe { EvtNext(self.records, events.len() as u32, events.as_mut_ptr(), 0, 0, &mut count) } == 0 {
                    return (unsafe { GetLastError() } == ERROR_NO_MORE_ITEMS).then_some(crashes);
                }
                for event in &events[..count as usize] {
                    let (mut used, mut properties) = (0, 0);
                    let mut text = vec![0u16; 8 * 1024];
                    let ok = unsafe {
                        EvtRender(0, *event, EvtRenderEventXml, (text.len() * 2) as u32, text.as_mut_ptr().cast(), &mut used, &mut properties)
                    };
                    unsafe { EvtClose(*event) };
                    if ok != 0 {
                        crashes.extend(crash_from(&String::from_utf16_lossy(&text[..used as usize / 2])));
                    }
                }
            }
        }
    }

    impl Drop for CrashLog {
        fn drop(&mut self) {
            unsafe {
                if self.records != 0 {
                    EvtClose(self.records);
                }
                CloseHandle(self.signal as _);
            }
        }
    }

    pub(super) fn program_path(pid: u32) -> Option<String> {
        use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
        let mut path = [0u16; 1024];
        let mut length = path.len() as u32;
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            let ok = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut length);
            CloseHandle(process);
            (ok != 0).then(|| String::from_utf16_lossy(&path[..length as usize]))
        }
    }

    pub(super) fn on_game_list(path: &str) -> bool {
        use windows_sys::Win32::System::Registry::{
            RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_SZ,
        };
        let (key, value) = (wide(r"System\GameConfigStore\Children"), wide("MatchedExeFullPath"));
        let path = path.to_lowercase();
        let mut games = null_mut();
        if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, KEY_READ, &mut games) } != 0 {
            return false;
        }
        let found = (0..).map_while(|i| {
            let mut name = [0u16; 256];
            let mut length = name.len() as u32;
            (unsafe { RegEnumKeyExW(games, i, name.as_mut_ptr(), &mut length, null(), null_mut(), null_mut(), null_mut()) } == 0).then_some(name)
        }).any(|name| {
            let mut text = [0u16; 1024];
            let mut bytes = size_of_val(&text) as u32;
            let ok = unsafe { RegGetValueW(games, name.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, null_mut(), text.as_mut_ptr().cast(), &mut bytes) } == 0;
            ok && String::from_utf16_lossy(&text[..(bytes as usize / 2).saturating_sub(1)]).to_lowercase() == path
        });
        unsafe { RegCloseKey(games) };
        found
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn windows_lists_this_program_with_its_parent_and_a_growing_processor_time() {
            let me = std::process::id();
            let find = || processes().unwrap().into_iter().find(|p| p.id.0 == me).unwrap();
            let before = find();
            let start = std::time::Instant::now();
            while start.elapsed().as_millis() < 60 {
                std::hint::black_box(start);
            }
            let after = find();
            let path = program_path(me).unwrap().to_lowercase();
            assert!(path.ends_with(&format!("{}.exe", after.name.to_lowercase())), "{}", after.name);
            assert_eq!(before.id, after.id);
            assert!(after.cpu_100ns > before.cpu_100ns, "the processor time is read from the wrong place");
            let started = after.id.1 / 10_000 - 11_644_473_600_000;
            assert!((0..86_400_000).contains(&(crate::model::now_ms() - started)), "the start time is read from the wrong place");
            assert_ne!(after.parent, 0);
            assert!(!on_game_list(&path), "this test is not a game");
        }

        /// Run by hand: cargo test -p jarvis-core --lib -- --ignored --nocapture one_look
        #[test]
        #[ignore = "measures this computer"]
        fn one_look_costs_almost_nothing() {
            use windows_sys::Win32::Foundation::FILETIME;
            use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
            const LOOKS: u32 = 200;
            let cpu = || unsafe {
                let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
                let (mut a, mut b, mut kernel, mut user) = (zero, zero, zero, zero);
                GetThreadTimes(GetCurrentThread(), &mut a, &mut b, &mut kernel, &mut user);
                f64::from(kernel.dwLowDateTime) / 10_000.0 + f64::from(user.dwLowDateTime) / 10_000.0
            };
            let mut live = super::super::Live::default();
            let mut times = vec![];
            let before = cpu();
            for i in 0..LOOKS {
                let start = std::time::Instant::now();
                live.playing(i64::from(i + 1) * 10_000, None);
                times.push(start.elapsed().as_secs_f64() * 1000.0);
            }
            let used = (cpu() - before) / f64::from(LOOKS);
            let first = times[0];
            times.sort_by(f64::total_cmp);
            println!("One look: first {first:.1} ms, median {:.1} ms, p95 {:.1} ms, processor {used:.2} ms = {:.3} % of one core every tenth second",
                times[100], times[190], used / 100.0);
            let start = std::time::Instant::now();
            on_game_list("a path that no game has");
            println!("Windows' list of games: {:.1} ms", start.elapsed().as_secs_f64() * 1000.0);
            assert!(used < 50.0);
        }

        /// Reads the records that are already in the log, without telling what they say.
        #[test]
        #[ignore = "needs an old crash in this computer's log"]
        fn real_error_records_can_be_read() {
            const FROM_THE_OLDEST: u32 = 2;
            let log = CrashLog::open(FROM_THE_OLDEST).unwrap();
            let read = log.next().unwrap();
            for _ in 0..5 {
                assert!(log.next().unwrap().is_empty(), "an ordinary look closed the log or read a record twice");
            }
            println!("Error records read: {}, with a process number: {}", read.len(), read.iter().filter(|c| c.pid != 0).count());
            assert!(!read.is_empty());
            assert!(read.iter().all(|c| !c.name.is_empty() && !c.name.contains(['\\', '/']) && c.at_ms > 1_500_000_000_000));
        }
    }
}

/// `name` looks like `pid_1234_luid_0x0_0x1_phys_0_eng_0_engtype_3D`.
#[cfg(any(windows, test))]
fn add_gpu(all: &mut std::collections::HashMap<u32, super::watch::Gpu>, name: &str, value: f64) {
    let Some((pid, rest)) = name.strip_prefix("pid_").and_then(|n| n.split_once('_')) else { return };
    let (Ok(pid), Some((_, part))) = (pid.parse(), rest.rsplit_once("engtype_")) else { return };
    let gpu = all.entry(pid).or_default();
    gpu.most = gpu.most.max(value);
    if part.contains("3D") || part.contains("Graphics") {
        gpu.drawing = gpu.drawing.max(value);
    } else if part.contains("Video") && !part.contains("Encode") {
        gpu.video = gpu.video.max(value);
    }
}

#[cfg(test)]
#[test]
fn graphics_use_is_added_up_for_each_program() {
    let mut all = Default::default();
    for (name, value) in [
        ("pid_7_luid_0x00000000_0x0000D3F1_phys_0_eng_0_engtype_3D", 31.0),
        ("pid_7_luid_0x00000000_0x0000D3F1_phys_0_eng_9_engtype_3D", 12.0),
        ("pid_7_luid_0x00000000_0x0000D3F1_phys_0_eng_3_engtype_VideoDecode", 4.0),
        ("pid_7_luid_0x00000000_0x0000D3F1_phys_0_eng_4_engtype_VideoEncode", 9.0),
        ("pid_8_luid_0x00000000_0x0000D3F1_phys_0_eng_5_engtype_Compute 0", 88.0),
        ("_Total", 99.0),
    ] {
        add_gpu(&mut all, name, value);
    }
    assert_eq!(all.len(), 2);
    assert_eq!((all[&7].most, all[&7].drawing, all[&7].video), (31.0, 31.0, 4.0));
    assert_eq!((all[&8].most, all[&8].drawing), (88.0, 0.0));
}
