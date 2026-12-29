//! Machine-wide resource allocator, local control loop, telemetry and Windows Job Objects.
//!
//! Zero model calls: every admission, back-off, pause and recovery decision runs locally in Rust.
//! Integrates directly with the existing `Global\CargoBuildGuard` mutex (no second queue, no
//! parent/child deadlocks) and touches ONLY Jarvis's own spawned child processes — never other
//! programs' processes.

use crate::model::now_ms;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;

/// Maximum bounded, rotated history entries kept in memory.
pub const MAX_HISTORY: usize = 256;

/// Minimum free space on the data volume before heavy jobs (compile/test/archive) are blocked.
pub const MIN_K_FREE_GB: f64 = 15.0;

/// Named Windows mutex shared by cooperating local Cargo jobs.
pub const CARGO_GUARD_MUTEX: &str = r"Global\CargoBuildGuard";

/// CPU rate cap (%) applied to Jarvis's Job Object while "Pausa allt tungt" is active.
pub const PAUSED_CPU_CAP_PCT: u32 = 20;

/// How long an auto-promoted lease may stay unclaimed before expiring so it cannot leak a slot.
pub const UNCLAIMED_LEASE_TTL_MS: i64 = 60_000;

const PLAYING: &str = "Ett spel är igång";

/// Owner-selectable resource modes. Default is `Balanced` (`Balanserat`); `Quiet` (`Tyst`) is
/// explicitly chosen by the owner when they want a hard 45 % cap on Jarvis's own build/test work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResourceMode {
    Quiet,
    #[default]
    Balanced,
    Performance,
}

impl ResourceMode {
    pub const ALL: [ResourceMode; 3] = [
        ResourceMode::Quiet,
        ResourceMode::Balanced,
        ResourceMode::Performance,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ResourceMode::Quiet => "quiet",
            ResourceMode::Balanced => "balanced",
            ResourceMode::Performance => "performance",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "quiet" | "tyst" => Some(ResourceMode::Quiet),
            "balanced" | "balanserat" => Some(ResourceMode::Balanced),
            "performance" | "prestanda" => Some(ResourceMode::Performance),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ResourceMode::Quiet => "Tyst",
            ResourceMode::Balanced => "Balanserat",
            ResourceMode::Performance => "Prestanda",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            ResourceMode::Quiet => "Håller datorn sval och rapp: 1 tungt jobb, 2 lätta, reserverad chattplats, 2 byggtrådar, 2 testtrådar och max 45 % CPU + låg prioritet för Antons egna bygg- och testprocesser (aldrig spel eller andra program).",
            ResourceMode::Balanced => "Standardläge: bra fart i bakgrunden utan att störa (1 tungt jobb, 4 lätta, 4 byggtrådar, 4 testtrådar, max 70 % CPU för Antons egna processer).",
            ResourceMode::Performance => "Full kraft när du inte sitter vid datorn: upp till 2 tunga jobb, 6 byggtrådar och 4 testtrådar (max 90 % CPU för Antons egna processer).",
        }
    }

    pub fn budget(self) -> ModeBudget {
        match self {
            ResourceMode::Quiet => ModeBudget {
                max_heavy: 1,
                max_light: 2,
                reserved_chat: 1,
                build_threads: 2,
                test_threads: 2,
                cpu_cap_pct: 45,
            },
            ResourceMode::Balanced => ModeBudget {
                max_heavy: 1,
                max_light: 4,
                reserved_chat: 1,
                build_threads: 4,
                test_threads: 4,
                cpu_cap_pct: 70,
            },
            ResourceMode::Performance => ModeBudget {
                max_heavy: 2,
                max_light: 6,
                reserved_chat: 1,
                build_threads: 6,
                test_threads: 4,
                cpu_cap_pct: 90,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModeBudget {
    pub max_heavy: usize,
    pub max_light: usize,
    /// Minimum chat slots guaranteed against heavy/light contention (chat turns are never refused).
    pub reserved_chat: usize,
    pub build_threads: u32,
    pub test_threads: u32,
    /// Hard CPU rate cap applied to Jarvis's Windows Job Object (1..=100).
    pub cpu_cap_pct: u32,
}

/// All nine workload classes managed by the central resource queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobClass {
    Chat,
    NetworkWait,
    Indexing,
    LocalModel,
    Whisper,
    CompileLink,
    Tests,
    Browser,
    Archiving,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotKind {
    Chat,
    /// Turning the owner's speech into text. One at a time, and never behind a build or a game.
    Voice,
    Light,
    Heavy,
}

impl JobClass {
    pub const ALL: [JobClass; 9] = [
        JobClass::Chat,
        JobClass::NetworkWait,
        JobClass::Indexing,
        JobClass::LocalModel,
        JobClass::Whisper,
        JobClass::CompileLink,
        JobClass::Tests,
        JobClass::Browser,
        JobClass::Archiving,
    ];

    pub fn slot_kind(self) -> SlotKind {
        match self {
            JobClass::Chat => SlotKind::Chat,
            JobClass::Whisper => SlotKind::Voice,
            JobClass::NetworkWait | JobClass::Browser => SlotKind::Light,
            JobClass::Indexing
            | JobClass::LocalModel
            | JobClass::CompileLink
            | JobClass::Tests
            | JobClass::Archiving => SlotKind::Heavy,
        }
    }

    pub fn uses_cargo_guard(self) -> bool {
        matches!(self, JobClass::CompileLink | JobClass::Tests)
    }

    pub fn label(self) -> &'static str {
        match self {
            JobClass::Chat => "Chatt",
            JobClass::NetworkWait => "Nätverk",
            JobClass::Indexing => "Indexering",
            JobClass::LocalModel => "Lokal modell",
            JobClass::Whisper => "Whisper",
            JobClass::CompileLink => "Bygge",
            JobClass::Tests => "Tester",
            JobClass::Browser => "Webbläsare",
            JobClass::Archiving => "Arkivering",
        }
    }
}

/// Machine telemetry measured locally without spawning PowerShell or calling models.
/// Optional fields degrade cleanly to `None` ("saknar mätvärde") when a sensor is unavailable.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TelemetrySnapshot {
    pub taken_ms: i64,
    pub total_cpu_pct: Option<f32>,
    pub jarvis_cpu_pct: Option<f32>,
    pub free_ram_mb: Option<u64>,
    pub total_ram_mb: Option<u64>,
    pub gpu_util_pct: Option<f32>,
    pub vram_free_mb: Option<u64>,
    pub vram_total_mb: Option<u64>,
    pub disk_busy_pct: Option<f32>,
    pub k_free_gb: Option<f64>,
    pub c_free_gb: Option<f64>,
    pub queue_wait_ms: u64,
    pub ui_latency_ms: Option<u32>,
    /// Reliable CPU temperature only; `None` when no trustworthy unprivileged sensor exists.
    pub cpu_temp_c: Option<f32>,
    /// Reliable GPU temperature only (e.g. NVIDIA NVML/smi); `None` when unavailable.
    pub gpu_temp_c: Option<f32>,
    pub game_lock_active: bool,
    /// The owner has a game in use. Heavy work starts again by itself afterwards.
    #[serde(default)]
    pub playing: bool,
    pub owner_active: bool,
    /// True when another shell holds `Global\CargoBuildGuard` (e.g. `cargo-guard.ps1`).
    pub external_cargo_guard_held: bool,
}

/// Formats an optional temperature sensor in plain Swedish. Never invents values.
pub fn format_temp(temp_c: Option<f32>) -> String {
    match temp_c {
        Some(t) if t.is_finite() && (5.0..=125.0).contains(&t) => format!("{t:.0} °C"),
        _ => "saknar mätvärde".into(),
    }
}

/// Back-off pressure level in strict order:
/// `Normal` -> `Elevated` (stop new heavy) -> `High` (lower parallelism) -> `Critical` (pause heavy at safe points).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PressureLevel {
    #[default]
    Normal,
    Elevated,
    High,
    Critical,
}

impl PressureLevel {
    pub fn label(self) -> &'static str {
        match self {
            PressureLevel::Normal => "Lugnt",
            PressureLevel::Elevated => "Hög last (inga nya tunga jobb)",
            PressureLevel::High => "Tryck (sänkt parallellitet)",
            PressureLevel::Critical => "Överbelastat (pausar tunga jobb)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobRequest {
    pub id: String,
    pub team: String,
    pub member: String,
    pub class: JobClass,
    pub label: String,
    pub requested_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobLease {
    pub id: String,
    pub team: String,
    pub member: String,
    pub class: JobClass,
    pub label: String,
    pub granted_at_ms: i64,
    pub build_threads: u32,
    pub test_threads: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AcquireOutcome {
    Granted(JobLease),
    Queued { id: String, position: usize, reason: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub at_ms: i64,
    pub kind: String,
    pub detail: String,
    pub pressure: PressureLevel,
    pub active_heavy: usize,
    pub queued: usize,
}

/// Current snapshot exposed to desktop UI, phone API and status checks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResourceStatus {
    pub mode: ResourceMode,
    pub paused_heavy: bool,
    pub pressure: PressureLevel,
    pub admit_heavy: bool,
    pub pause_heavy_requested: bool,
    pub effective_build_threads: u32,
    pub effective_test_threads: u32,
    pub reason: String,
    pub active: Vec<JobLease>,
    pub queued: Vec<JobRequest>,
    pub telemetry: TelemetrySnapshot,
    pub job_object_active: bool,
    pub cpu_temp_label: String,
    pub gpu_temp_label: String,
    pub history_len: usize,
}

/// Read-only measurements and counts shown on the Computer settings page.
#[derive(Debug, Clone, PartialEq)]
pub struct ResourceStats {
    pub paused_heavy: bool,
    pub pressure: PressureLevel,
    pub effective_build_threads: u32,
    pub effective_test_threads: u32,
    pub reason: String,
    pub active_count: usize,
    pub queued_count: usize,
    pub telemetry: TelemetrySnapshot,
    pub job_object_active: bool,
    pub cpu_temp_label: String,
    pub gpu_temp_label: String,
}

/// Central local resource allocator and control loop (zero model calls).
pub struct ResourceAllocator {
    mode: ResourceMode,
    paused_heavy: bool,
    pressure: PressureLevel,
    calm_streak: u8,
    reason: String,
    effective_build_threads: u32,
    effective_test_threads: u32,
    active: HashMap<String, JobLease>,
    /// Reservation ID -> original queue time. The lease's grant time starts its expiry clock.
    unclaimed: HashMap<String, i64>,
    queued: VecDeque<JobRequest>,
    priority: Option<(String, i64)>,
    telemetry: TelemetrySnapshot,
    history: VecDeque<HistoryEntry>,
    next_seq: u64,
    job_object_active: bool,
    #[cfg(test)]
    admission_checks: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    status_snapshots: std::sync::atomic::AtomicUsize,
}

impl Default for ResourceAllocator {
    fn default() -> Self {
        Self::new(ResourceMode::default())
    }
}

impl ResourceAllocator {
    pub fn new(mode: ResourceMode) -> Self {
        let b = mode.budget();
        Self {
            mode,
            paused_heavy: false,
            pressure: PressureLevel::Normal,
            calm_streak: 0,
            reason: "Allt lugnt".into(),
            effective_build_threads: b.build_threads,
            effective_test_threads: b.test_threads,
            active: HashMap::new(),
            unclaimed: HashMap::new(),
            queued: VecDeque::new(),
            priority: None,
            telemetry: TelemetrySnapshot::default(),
            history: VecDeque::with_capacity(MAX_HISTORY),
            next_seq: 1,
            job_object_active: false,
            #[cfg(test)]
            admission_checks: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            status_snapshots: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    pub fn mode(&self) -> ResourceMode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: ResourceMode) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        self.recompute_threads();
        let now = now_ms();
        self.record("mode", format!("Läge ändrat till {}", mode.label()), now);
        // Reserve any newly available slots before a later request can skip the queue.
        self.remove_expired_reservations(now);
        self.requeue_excess_reservations(now);
        self.drain_queue(now);
    }

    /// A smaller budget keeps running work and the highest-ranked reservations.
    /// The rest return to their place in the queue.
    fn requeue_excess_reservations(&mut self, now: i64) {
        let budget = self.mode.budget();
        for (kind, max) in [(SlotKind::Light, budget.max_light), (SlotKind::Heavy, budget.max_heavy)] {
            let used = if kind == SlotKind::Heavy { self.heavy_occupied() } else { self.active_count(kind) };
            let mut reserved: Vec<JobRequest> = self.unclaimed.iter()
                .filter_map(|(id, requested_at_ms)| {
                    let lease = self.active.get(id).filter(|lease| lease.class.slot_kind() == kind)?;
                    Some(JobRequest {
                        id: id.clone(), team: lease.team.clone(), member: lease.member.clone(),
                        class: lease.class, label: lease.label.clone(), requested_at_ms: *requested_at_ms,
                    })
                }).collect();
            reserved.sort_by_key(|job| self.rank(job, now));
            for job in reserved.into_iter().rev().take(used.saturating_sub(max)) {
                self.unclaimed.remove(&job.id);
                self.active.remove(&job.id);
                self.queued.push_back(job);
            }
        }
        self.rank_queue(now);
    }

    pub fn set_job_object_active(&mut self, active: bool) {
        self.job_object_active = active;
    }

    /// Owner button: "Pausa allt tungt". Blocks new heavy jobs, drops build/test threads to 1/1,
    /// and signals safe-point throttling.
    pub fn pause_heavy(&mut self) {
        self.paused_heavy = true;
        self.recompute_threads();
        self.record("pause", "Pausa allt tungt aktiverat".into(), now_ms());
    }

    /// Owner button: "Återuppta". Re-enables heavy work, restores mode threads, and drains queued jobs.
    pub fn resume_heavy(&mut self, now: i64) -> Vec<JobLease> {
        self.paused_heavy = false;
        self.recompute_threads();
        self.record("resume", "Tungt arbete återupptaget".into(), now);
        self.remove_expired_reservations(now);
        self.drain_queue(now)
    }

    pub fn is_heavy_paused(&self) -> bool {
        self.paused_heavy || self.pressure == PressureLevel::Critical || self.telemetry.game_lock_active || self.telemetry.playing
    }

    pub fn admit_heavy(&self) -> bool {
        !self.paused_heavy
            && self.pressure == PressureLevel::Normal
            && !self.telemetry.game_lock_active
            && !self.telemetry.playing
            && self.telemetry.k_free_gb.map(|g| g >= MIN_K_FREE_GB).unwrap_or(true)
    }

    pub fn effective_build_threads(&self) -> u32 {
        self.effective_build_threads
    }

    pub fn effective_test_threads(&self) -> u32 {
        self.effective_test_threads
    }

    /// Environment variables to attach to a child process spawned under a granted lease.
    /// Prevents nested shells from spawning unbounded threads or deadlocking on `Global\CargoBuildGuard`.
    pub fn child_env(&self, lease: Option<&JobLease>) -> Vec<(String, String)> {
        let mut env = vec![
            ("CARGO_BUILD_JOBS".into(), self.effective_build_threads.to_string()),
            ("RUST_TEST_THREADS".into(), self.effective_test_threads.to_string()),
            ("JARVIS_RESOURCE_MODE".into(), self.mode.as_str().into()),
        ];
        if let Some(l) = lease {
            env.push(("JARVIS_RESOURCE_LEASE".into(), l.id.clone()));
        }
        env
    }

    /// Feeds a fresh telemetry sample into the local control loop (zero model calls) and drains
    /// queued requests that can now run.
    pub fn update_telemetry(&mut self, mut snap: TelemetrySnapshot) -> Vec<JobLease> {
        let now = if snap.taken_ms > 0 { snap.taken_ms } else { now_ms() };
        snap.taken_ms = now;
        snap.queue_wait_ms = self
            .queued
            .iter()
            .map(|q| (now - q.requested_at_ms).max(0) as u64)
            .max()
            .unwrap_or(0);

        let (raw_level, raw_reason) = self.evaluate_pressure(&snap);
        let prev = self.pressure;
        if raw_level >= self.pressure {
            self.pressure = raw_level;
            self.calm_streak = 0;
        } else {
            // Hysteresis: step down only after 2 consecutive calmer samples so we never thrash.
            self.calm_streak = self.calm_streak.saturating_add(1);
            if self.calm_streak >= 2 {
                self.pressure = match self.pressure {
                    PressureLevel::Critical => raw_level.max(PressureLevel::High),
                    PressureLevel::High => raw_level.max(PressureLevel::Elevated),
                    PressureLevel::Elevated => raw_level,
                    PressureLevel::Normal => PressureLevel::Normal,
                };
                self.calm_streak = 0;
            }
        }
        // Keep tracking the actual blocker even while a manual pause masks it in the UI.
        self.reason = if raw_level == PressureLevel::Normal && self.pressure != PressureLevel::Normal {
            "Väntar in lägre belastning".into()
        } else {
            raw_reason
        };
        self.telemetry = snap;
        self.recompute_threads();
        if self.pressure != prev {
            self.record(
                "pressure",
                format!("{} -> {} ({})", prev.label(), self.pressure.label(), self.reason),
                now,
            );
        }
        // Expiry can promote a waiting job. It must see the new game lock and pressure.
        self.remove_expired_reservations(now);
        self.drain_queue(now)
    }

    fn evaluate_pressure(&self, s: &TelemetrySnapshot) -> (PressureLevel, String) {
        if s.game_lock_active {
            return (PressureLevel::Critical, "Spellåset är aktivt".into());
        }
        if s.playing {
            return (PressureLevel::Critical, PLAYING.into());
        }
        if let Some(k) = s.k_free_gb {
            if k < MIN_K_FREE_GB {
                return (PressureLevel::Critical, format!("Lite plats på datadisken ({k:.1} GB ledigt)"));
            }
        }
        let cpu = s.total_cpu_pct;
        let free_ram = s.free_ram_mb;
        let gpu = s.gpu_util_pct;
        let ui_ms = s.ui_latency_ms;
        let gpu_temp = s.gpu_temp_c;
        let cpu_temp = s.cpu_temp_c;

        // Step 3: Critical -> pause heavy at safe points.
        if cpu.is_some_and(|c| c >= 94.0)
            || free_ram.is_some_and(|r| r < 2048)
            || ui_ms.is_some_and(|u| u >= 180)
            || gpu_temp.is_some_and(|t| t >= 88.0)
            || cpu_temp.is_some_and(|t| t >= 92.0)
        {
            return (PressureLevel::Critical, "Datorn är tungt belastad".into());
        }
        // Step 2: High -> lower build/test parallelism.
        if cpu.is_some_and(|c| c >= 85.0)
            || free_ram.is_some_and(|r| r < 3072)
            || gpu.is_some_and(|g| g >= 92.0)
            || ui_ms.is_some_and(|u| u >= 110)
            || gpu_temp.is_some_and(|t| t >= 82.0)
        {
            return (PressureLevel::High, "Hög belastning, sänker parallellitet".into());
        }
        // Step 1: Elevated -> stop new heavy starts.
        let owner_quiet = self.mode == ResourceMode::Quiet && s.owner_active && cpu.is_some_and(|c| c >= 55.0);
        if cpu.is_some_and(|c| c >= 75.0)
            || free_ram.is_some_and(|r| r < 4096)
            || gpu.is_some_and(|g| g >= 85.0)
            || ui_ms.is_some_and(|u| u >= 70)
            || owner_quiet
        {
            let why = if owner_quiet {
                "Du använder datorn i Tyst läge"
            } else {
                "Väntar in lägre belastning"
            };
            return (PressureLevel::Elevated, why.into());
        }
        (PressureLevel::Normal, "Allt lugnt".into())
    }

    fn recompute_threads(&mut self) {
        if self.paused_heavy {
            self.effective_build_threads = 1;
            self.effective_test_threads = 1;
            return;
        }
        let b = self.mode.budget();
        let (bt, tt) = match self.pressure {
            PressureLevel::Normal | PressureLevel::Elevated => (b.build_threads, b.test_threads),
            PressureLevel::High => ((b.build_threads / 2).max(1), (b.test_threads / 2).max(1)),
            PressureLevel::Critical => (1, 1),
        };
        self.effective_build_threads = bt;
        self.effective_test_threads = tt;
    }

    fn active_count(&self, kind: SlotKind) -> usize {
        self.active.values().filter(|l| l.class.slot_kind() == kind).count()
    }

    fn heavy_occupied(&self) -> usize {
        let local = self.active_count(SlotKind::Heavy);
        // External `cargo-guard.ps1` holder counts as occupying a heavy slot unless we already hold
        // a local cargo-guarded heavy job.
        let local_cargo = self.active.values().any(|l| l.class.uses_cargo_guard());
        let ext = usize::from(self.telemetry.external_cargo_guard_held && !local_cargo);
        local + ext
    }

    fn can_admit(&self, kind: SlotKind) -> Result<(), String> {
        #[cfg(test)]
        self.admission_checks.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let b = self.mode.budget();
        match kind {
            SlotKind::Chat => {
                // Reserved chat is a guaranteed minimum, never a cap: lead turns and quick answers
                // across all teams are never refused or queued.
                Ok(())
            }
            SlotKind::Voice => {
                if self.active_count(SlotKind::Voice) == 0 {
                    Ok(())
                } else {
                    Err("En annan inspelning skrivs ut".into())
                }
            }
            SlotKind::Light => {
                if self.active_count(SlotKind::Light) < b.max_light {
                    Ok(())
                } else {
                    Err(format!("Max {} lätta jobb i {} läge", b.max_light, self.mode.label()))
                }
            }
            SlotKind::Heavy => {
                if self.paused_heavy {
                    return Err("Tungt arbete är pausat".into());
                }
                if self.telemetry.game_lock_active {
                    return Err("Spellåset är aktivt".into());
                }
                if self.telemetry.playing {
                    return Err(PLAYING.into());
                }
                if let Some(k) = self.telemetry.k_free_gb {
                    if k < MIN_K_FREE_GB {
                        return Err(format!("Minst {MIN_K_FREE_GB:.0} GB krävs på datadisken ({k:.1} GB ledigt)"));
                    }
                }
                if self.pressure != PressureLevel::Normal {
                    return Err(self.reason.clone());
                }
                if self.heavy_occupied() >= b.max_heavy {
                    return Err(if self.telemetry.external_cargo_guard_held {
                        "Väntar på externt Cargo-bygge (CargoBuildGuard)".into()
                    } else {
                        format!("Max {} tunga jobb samtidigt i {} läge", b.max_heavy, self.mode.label())
                    });
                }
                Ok(())
            }
        }
    }

    /// Expires auto-promoted leases that were never claimed within `UNCLAIMED_LEASE_TTL_MS`,
    /// returning any newly promoted leases that take their freed slots.
    pub fn expire_unclaimed(&mut self, now: i64) -> Vec<JobLease> {
        if self.remove_expired_reservations(now) {
            self.drain_queue(now)
        } else {
            Vec::new()
        }
    }

    fn remove_expired_reservations(&mut self, now: i64) -> bool {
        let stale: Vec<String> = self
            .unclaimed
            .keys()
            .filter_map(|id| {
                let promoted_at = self.active.get(id)?.granted_at_ms;
                (now.saturating_sub(promoted_at) >= UNCLAIMED_LEASE_TTL_MS).then(|| id.clone())
            })
            .collect();
        if stale.is_empty() {
            return false;
        }
        for id in stale {
            self.unclaimed.remove(&id);
            if let Some(old) = self.active.remove(&id) {
                self.record(
                    "expire",
                    format!("Oanvänd plats löpte ut för {} ({})", old.class.label(), old.team),
                    now,
                );
            }
        }
        true
    }

    /// Grants an immediate non-blocking lease for an agent model turn (`Chat` or `NetworkWait`)
    /// so model turns and quick answers are tracked in `active` but never wait on the queue.
    pub fn acquire_turn(
        &mut self,
        team: impl Into<String>,
        member: impl Into<String>,
        class: JobClass,
        label: impl Into<String>,
        now: i64,
    ) -> JobLease {
        debug_assert!(
            matches!(class, JobClass::Chat | JobClass::NetworkWait),
            "acquire_turn is only for non-heavy model turns"
        );
        self.expire_unclaimed(now);
        let id = format!("job-{}", self.next_seq);
        self.next_seq += 1;
        let req = JobRequest {
            id,
            team: team.into(),
            member: member.into(),
            class,
            label: label.into(),
            requested_at_ms: now,
        };
        self.grant(req, now, true)
    }

    /// Polling-safe acquisition for queued heavy/light work:
    /// - Expires stale unclaimed leases first.
    /// - Claims an unclaimed promoted lease for `(team, member, class)` if `drain_queue` already
    ///   promoted it.
    /// - Reuses an existing queued entry for `(team, member, class)` instead of pushing duplicates.
    /// - Otherwise requests a new lease immediately or queues it.
    pub fn claim_or_request(
        &mut self,
        team: &str,
        member: &str,
        class: JobClass,
        label: &str,
        now: i64,
    ) -> AcquireOutcome {
        self.expire_unclaimed(now);
        if self.priority.is_some() { self.rank_queue(now); }
        if let Some(id) = self
            .active
            .values()
            .find(|l| l.team == team && l.member == member && l.class == class && self.unclaimed.contains_key(&l.id))
            .map(|l| l.id.clone())
        {
            // A pause, new pressure or a smaller budget may have arrived after promotion.
            // Exclude the reservation itself when rechecking the available slots.
            let requested_at_ms = self.unclaimed.remove(&id).expect("reserved job");
            let mut lease = self.active.remove(&id).expect("reserved lease");
            lease.label = label.to_string();
            if let Err(reason) = self.can_admit(class.slot_kind()) {
                self.queued.push_back(JobRequest {
                    id: id.clone(),
                    team: lease.team,
                    member: lease.member,
                    class,
                    label: lease.label,
                    requested_at_ms,
                });
                self.rank_queue(now);
                let position = self.queued.iter().position(|q| q.id == id).expect("requeued reservation") + 1;
                return AcquireOutcome::Queued { id, position, reason };
            }
            lease.build_threads = self.effective_build_threads;
            lease.test_threads = self.effective_test_threads;
            self.active.insert(id, lease.clone());
            return AcquireOutcome::Granted(lease);
        }
        if let Some(pos) = self
            .queued
            .iter()
            .position(|q| q.team == team && q.member == member && q.class == class)
        {
            self.queued[pos].label = label.to_string();
            match self.can_admit(class.slot_kind()) {
                Ok(()) => {
                    let req = self.queued.remove(pos).unwrap();
                    let lease = self.grant(req, now, true);
                    return AcquireOutcome::Granted(lease);
                }
                Err(reason) => {
                    let id = self.queued[pos].id.clone();
                    return AcquireOutcome::Queued { id, position: pos + 1, reason };
                }
            }
        }
        self.request(team, member, class, label, now)
    }

    /// Requests a slot for a team/member workload. Grants immediately if within budget, else queues.
    pub fn request(
        &mut self,
        team: impl Into<String>,
        member: impl Into<String>,
        class: JobClass,
        label: impl Into<String>,
        now: i64,
    ) -> AcquireOutcome {
        self.expire_unclaimed(now);
        let id = format!("job-{}", self.next_seq);
        self.next_seq += 1;
        let req = JobRequest {
            id: id.clone(),
            team: team.into(),
            member: member.into(),
            class,
            label: label.into(),
            requested_at_ms: now,
        };
        match self.can_admit(class.slot_kind()) {
            Ok(()) => {
                let lease = self.grant(req, now, true);
                AcquireOutcome::Granted(lease)
            }
            Err(reason) => {
                self.queued.push_back(req);
                let pos = if self.priority.is_some() {
                    self.rank_queue(now);
                    self.queued.iter().position(|q| q.id == id).expect("just queued") + 1
                } else {
                    self.queued.len()
                };
                self.record("queue", format!("Köad ({}) — {}", class.label(), reason), now);
                AcquireOutcome::Queued { id, position: pos, reason }
            }
        }
    }

    fn grant(&mut self, req: JobRequest, now: i64, claimed: bool) -> JobLease {
        let lease = JobLease {
            id: req.id.clone(),
            team: req.team,
            member: req.member,
            class: req.class,
            label: req.label,
            granted_at_ms: now,
            build_threads: self.effective_build_threads,
            test_threads: self.effective_test_threads,
        };
        self.active.insert(lease.id.clone(), lease.clone());
        if !claimed {
            self.unclaimed.insert(lease.id.clone(), req.requested_at_ms);
        }
        self.record("grant", format!("Startade {} ({})", lease.class.label(), lease.team), now);
        lease
    }

    /// Releases an active lease (or cancels a queued request) and promotes queued work that fits.
    pub fn release(&mut self, id: &str, now: i64) -> Vec<JobLease> {
        self.unclaimed.remove(id);
        if let Some(old) = self.active.remove(id) {
            self.record("release", format!("Klar med {} ({})", old.class.label(), old.team), now);
        } else if let Some(pos) = self.queued.iter().position(|q| q.id == id) {
            self.queued.remove(pos);
            self.record("cancel", format!("Avbröt köat jobb {id}"), now);
        }
        self.remove_expired_reservations(now);
        self.drain_queue(now)
    }

    /// Releases every active/queued job belonging to one member (for "Stoppa agent").
    pub fn release_member(&mut self, team: &str, member: &str, now: i64) -> Vec<JobLease> {
        let ids: Vec<String> = self
            .active
            .values()
            .filter(|l| l.team == team && l.member == member)
            .map(|l| l.id.clone())
            .collect();
        for id in ids {
            self.unclaimed.remove(&id);
            self.active.remove(&id);
        }
        self.queued.retain(|q| !(q.team == team && q.member == member));
        self.record("stop_agent", format!("Stoppade agent {member} i {team}"), now);
        self.drain_queue(now)
    }

    /// Releases every active/queued job belonging to a stopped team.
    pub fn release_team(&mut self, team: &str, now: i64) -> Vec<JobLease> {
        let ids: Vec<String> = self
            .active
            .values()
            .filter(|l| l.team == team)
            .map(|l| l.id.clone())
            .collect();
        for id in ids {
            self.unclaimed.remove(&id);
            self.active.remove(&id);
        }
        self.queued.retain(|q| q.team != team);
        self.drain_queue(now)
    }

    /// Only changes waiting jobs. Queue IDs retain the original FIFO order even if
    /// the wall clock changes, several submissions coincide or a preference is cleared.
    pub(crate) fn set_priority(&mut self, preference: Option<(String, i64)>, now: i64) {
        if self.priority != preference {
            self.priority = preference;
            self.rank_queue(now);
        }
    }

    fn rank_queue(&mut self, now: i64) {
        if self.priority.as_ref().is_some_and(|(_, until)| *until <= now) {
            self.priority = None;
        }
        let mut queued = std::mem::take(&mut self.queued);
        queued.make_contiguous().sort_by_key(|job| self.rank(job, now));
        self.queued = queued;
    }

    fn rank(&self, job: &JobRequest, now: i64) -> (bool, u64) {
        let waiting = now.saturating_sub(job.requested_at_ms);
        let behind = self.priority.as_ref()
            .is_some_and(|(name, until)| *until > now && job.team != *name && waiting < 15 * 60_000);
        let sequence = job.id.strip_prefix("job-").and_then(|n| n.parse::<u64>().ok()).expect("allocator job ID");
        (behind, sequence)
    }

    /// Chat, voice, light and heavy retain separate budgets. Owner preference applies
    /// within each class, until expiry or a fifteen-minute wait.
    fn drain_queue(&mut self, now: i64) -> Vec<JobLease> {
        if self.priority.is_some() { self.rank_queue(now); }
        let mut granted = Vec::new();
        for target_kind in [SlotKind::Chat, SlotKind::Voice, SlotKind::Light, SlotKind::Heavy] {
            let mut i = 0;
            while i < self.queued.len() {
                if self.queued[i].class.slot_kind() != target_kind {
                    i += 1;
                    continue;
                }
                // Every request for the same kind shares the same budget and blockers.
                // Once blocked, move on to the next independent kind.
                if self.can_admit(target_kind).is_err() {
                    break;
                }
                let req = self.queued.remove(i).unwrap();
                granted.push(self.grant(req, now, false));
            }
        }
        granted
    }

    fn record(&mut self, kind: &str, detail: String, at_ms: i64) {
        if self.history.len() >= MAX_HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(HistoryEntry {
            at_ms,
            kind: kind.to_string(),
            detail,
            pressure: self.pressure,
            active_heavy: self.active_count(SlotKind::Heavy),
            queued: self.queued.len(),
        });
    }

    pub fn history(&self) -> &VecDeque<HistoryEntry> {
        &self.history
    }

    /// Turn accounting needs only the latest measurement while holding the allocator lock.
    pub(crate) fn telemetry_snapshot(&self) -> TelemetrySnapshot {
        self.telemetry.clone()
    }

    pub(crate) fn stats(&self) -> ResourceStats {
        // Keep frame reads independent of the number of active and waiting jobs.
        ResourceStats {
            paused_heavy: self.paused_heavy,
            pressure: self.pressure,
            effective_build_threads: self.effective_build_threads,
            effective_test_threads: self.effective_test_threads,
            reason: if self.paused_heavy { "Pausad av dig".into() } else { self.reason.clone() },
            active_count: self.active.len(),
            queued_count: self.queued.len(),
            telemetry: self.telemetry_snapshot(),
            job_object_active: self.job_object_active,
            cpu_temp_label: format_temp(self.telemetry.cpu_temp_c),
            gpu_temp_label: format_temp(self.telemetry.gpu_temp_c),
        }
    }

    pub fn status(&self) -> ResourceStatus {
        #[cfg(test)]
        self.status_snapshots.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let stats = self.stats();
        let mut active: Vec<JobLease> = self.active.values().cloned().collect();
        active.sort_by_key(|a| a.granted_at_ms);
        ResourceStatus {
            mode: self.mode,
            paused_heavy: stats.paused_heavy,
            pressure: stats.pressure,
            admit_heavy: self.admit_heavy(),
            pause_heavy_requested: self.is_heavy_paused(),
            effective_build_threads: stats.effective_build_threads,
            effective_test_threads: stats.effective_test_threads,
            reason: stats.reason,
            active,
            queued: self.queued.iter().cloned().collect(),
            telemetry: stats.telemetry,
            job_object_active: stats.job_object_active,
            cpu_temp_label: stats.cpu_temp_label,
            gpu_temp_label: stats.gpu_temp_label,
            history_len: self.history.len(),
        }
    }
}

// ---------- Telemetry source trait + Windows implementation ----------

pub trait TelemetrySource: Send {
    fn sample(&mut self, game_lock_path: Option<&std::path::Path>, job: Option<&ProcessJob>) -> TelemetrySnapshot;
}

type GpuReading = (f32, u64, u64, Option<f32>);
const GPU_PERIOD_MS: i64 = 8_000;

/// Real Windows telemetry reader using `windows-sys` (zero PowerShell, zero new crates).
pub struct WindowsTelemetry {
    #[cfg(windows)]
    prev_sys: Option<(u64, u64, u64)>,
    #[cfg(windows)]
    prev_job: Option<(u64, u64, i64)>,
    last_gpu_ms: i64,
    cached_gpu: Option<GpuReading>,
    pending_gpu: Option<std::sync::mpsc::Receiver<Option<GpuReading>>>,
    pub(crate) live: crate::syswatch::live::Live,
}

impl Default for WindowsTelemetry {
    fn default() -> Self {
        Self {
            #[cfg(windows)]
            prev_sys: None,
            #[cfg(windows)]
            prev_job: None,
            last_gpu_ms: 0,
            cached_gpu: None,
            pending_gpu: None,
            live: Default::default(),
        }
    }
}

impl TelemetrySource for WindowsTelemetry {
    fn sample(&mut self, game_lock_path: Option<&std::path::Path>, job: Option<&ProcessJob>) -> TelemetrySnapshot {
        let now = now_ms();
        let mut snap = TelemetrySnapshot {
            taken_ms: now,
            game_lock_active: game_lock_path.is_some_and(crate::connect::game_lock_is_active),
            playing: self.live.playing(now, job),
            external_cargo_guard_held: is_external_cargo_guard_held(),
            // No reliable unprivileged CPU temperature sensor on Windows desktops.
            cpu_temp_c: None,
            ..Default::default()
        };

        #[cfg(windows)]
        {
            snap.total_cpu_pct = self.sample_total_cpu();
            if let Some((jcpu, disk_pct)) = self.sample_job_cpu_and_io(job, now) {
                snap.jarvis_cpu_pct = Some(jcpu);
                snap.disk_busy_pct = Some(disk_pct);
            }
            if let Some((free_mb, total_mb)) = sample_ram_mb() {
                snap.free_ram_mb = Some(free_mb);
                snap.total_ram_mb = Some(total_mb);
            }
            snap.k_free_gb = sample_drive_free_gb(&crate::paths::data_dir().to_string_lossy());
            snap.c_free_gb = sample_drive_free_gb("C:\\");
            snap.owner_active = sample_owner_active_within_ms(30_000);
        }
        #[cfg(not(windows))]
        let _ = job;

        if let Some((util, free_mb, total_mb, temp)) = self.refresh_gpu(now, sample_nvidia_gpu) {
            snap.gpu_util_pct = Some(util);
            snap.vram_free_mb = Some(free_mb);
            snap.vram_total_mb = Some(total_mb);
            snap.gpu_temp_c = temp;
        }
        snap
    }
}

impl WindowsTelemetry {
    fn refresh_gpu(
        &mut self,
        now: i64,
        read: impl FnOnce() -> Option<GpuReading> + Send + 'static,
    ) -> Option<GpuReading> {
        use std::sync::mpsc::TryRecvError;

        // The supervisor holds the process job lock while sampling. Never wait here
        // for the driver, and never start another probe while one is outstanding.
        let elapsed = now.saturating_sub(self.last_gpu_ms);
        let stale = !(0..2 * GPU_PERIOD_MS).contains(&elapsed);
        if let Some(pending) = &self.pending_gpu {
            match pending.try_recv() {
                Ok(reading) => self.cached_gpu = reading,
                Err(TryRecvError::Empty) => return if stale { None } else { self.cached_gpu },
                Err(TryRecvError::Disconnected) => self.cached_gpu = None,
            }
            self.pending_gpu = None;
        }
        // A reading queued before sleep must not throttle work on wake.
        if stale {
            self.cached_gpu = None;
        }
        if !(0..GPU_PERIOD_MS).contains(&elapsed) {
            self.last_gpu_ms = now;
            match crate::background::result(read) {
                Ok(receive) => self.pending_gpu = Some(receive),
                Err(error) => {
                    self.cached_gpu = None;
                    eprintln!("Could not start GPU telemetry: {error}");
                }
            }
        }
        self.cached_gpu
    }
}

fn sample_nvidia_gpu() -> Option<GpuReading> {
    read_gpu_metrics(&crate::providers::CliCommand::plain("nvidia-smi"))
}

/// Both telemetry and the system snapshot must discard late or failed driver output.
pub(crate) fn gpu_output(cli: &crate::providers::CliCommand, query: &str) -> Option<String> {
    let (success, output) = crate::readiness::run_capture(
        cli,
        &[query, "--format=csv,noheader,nounits"],
        &[],
        std::time::Duration::from_secs(2),
    )?;
    success.then_some(output)
}

fn read_gpu_metrics(cli: &crate::providers::CliCommand) -> Option<GpuReading> {
    let line = gpu_output(cli, "--query-gpu=utilization.gpu,memory.free,memory.total,temperature.gpu")?;
    let first = line.lines().next()?;
    let cols: Vec<&str> = first.split(',').map(str::trim).collect();
    if cols.len() < 4 {
        return None;
    }
    let util = cols[0].parse::<f32>().ok()?;
    let free = cols[1].parse::<u64>().ok()?;
    let total = cols[2].parse::<u64>().ok()?;
    let temp = cols[3].parse::<f32>().ok().filter(|t| (5.0..=125.0).contains(t));
    Some((util, free, total, temp))
}

#[cfg(windows)]
impl WindowsTelemetry {
    fn sample_total_cpu(&mut self) -> Option<f32> {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::GetSystemTimes;
        let to_u64 = |ft: FILETIME| ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64);
        let (mut idle, mut kernel, mut user) = (
            FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 },
            FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 },
            FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 },
        );
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
            return None;
        }
        let cur = (to_u64(idle), to_u64(kernel), to_u64(user));
        let prev = self.prev_sys.replace(cur)?;
        let d_idle = cur.0.saturating_sub(prev.0);
        let d_kernel = cur.1.saturating_sub(prev.1);
        let d_user = cur.2.saturating_sub(prev.2);
        let total = d_kernel.saturating_add(d_user);
        if total == 0 {
            return None;
        }
        let busy = total.saturating_sub(d_idle);
        Some((busy as f64 / total as f64 * 100.0).clamp(0.0, 100.0) as f32)
    }

    fn sample_job_cpu_and_io(&mut self, job: Option<&ProcessJob>, now: i64) -> Option<(f32, f32)> {
        let acc = job?.accounting()?;
        let cur = (acc.total_cpu_100ns, acc.io_bytes, now);
        let prev = self.prev_job.replace(cur)?;
        let dt_ms = cur.2.saturating_sub(prev.2).max(1) as u64;
        let cpus = std::thread::available_parallelism().map(|n| n.get() as u64).unwrap_or(1);
        let d_cpu_100ns = cur.0.saturating_sub(prev.0);
        let avail_100ns = dt_ms * 10_000 * cpus;
        let cpu_pct = if avail_100ns == 0 {
            0.0
        } else {
            (d_cpu_100ns as f64 / avail_100ns as f64 * 100.0).clamp(0.0, 100.0) as f32
        };
        // Express Jarvis job-tree I/O rate against a 250 MB/s heavy-activity baseline.
        let d_bytes = cur.1.saturating_sub(prev.1) as f64;
        let bytes_per_sec = d_bytes / (dt_ms as f64 / 1000.0);
        let disk_pct = ((bytes_per_sec / (250.0 * 1024.0 * 1024.0)) * 100.0).clamp(0.0, 100.0) as f32;
        Some((cpu_pct, disk_pct))
    }
}

#[cfg(windows)]
fn sample_ram_mb() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 {
        return None;
    }
    Some((m.ullAvailPhys / (1024 * 1024), m.ullTotalPhys / (1024 * 1024)))
}

/// Free and total memory in MB, when Windows tells.
pub fn memory_mb() -> Option<(u64, u64)> {
    #[cfg(windows)]
    return sample_ram_mb();
    #[cfg(not(windows))]
    None
}

/// Free space where this folder is, when Windows tells.
pub fn free_gb(folder: &std::path::Path) -> Option<f64> {
    sample_drive_free_gb(folder.to_str()?)
}

#[cfg(not(windows))]
pub(crate) fn sample_drive_free_gb(_: &str) -> Option<f64> {
    None
}

/// `root` is any folder on the drive.
#[cfg(windows)]
pub(crate) fn sample_drive_free_gb(root: &str) -> Option<f64> {
    drive_free_bytes(std::path::Path::new(root)).map(|free| free as f64 / 1_073_741_824.0)
}

#[cfg(not(windows))]
pub fn drive_free_bytes(_: &std::path::Path) -> Option<u64> { None }

/// What is left on the disk that a folder is on.
#[cfg(windows)]
pub fn drive_free_bytes(folder: &std::path::Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = folder.as_os_str().encode_wide().chain(Some(0)).collect();
    let (mut free, mut total, mut _all) = (0u64, 0u64, 0u64);
    if unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, &mut total, &mut _all) } == 0 || total == 0 {
        return None;
    }
    Some(free)
}

#[cfg(windows)]
fn sample_owner_active_within_ms(window_ms: u32) -> bool {
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    if unsafe { GetLastInputInfo(&mut info) } == 0 {
        return false;
    }
    let now_ticks = unsafe { GetTickCount() };
    now_ticks.wrapping_sub(info.dwTime) <= window_ms
}

/// Non-blocking check of whether another shell currently holds `Global\CargoBuildGuard`.
/// Never blocks and immediately releases if it happened to acquire the mutex, so it never deadlocks.
pub fn is_external_cargo_guard_held() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT};
        use windows_sys::Win32::System::Threading::{OpenMutexW, ReleaseMutex, WaitForSingleObject, SYNCHRONIZATION_ACCESS_RIGHTS};
        const SYNCHRONIZE_FLAG: SYNCHRONIZATION_ACCESS_RIGHTS = 0x0010_0000;
        let name: Vec<u16> = CARGO_GUARD_MUTEX.encode_utf16().chain(Some(0)).collect();
        let h = unsafe { OpenMutexW(SYNCHRONIZE_FLAG, 0, name.as_ptr()) };
        if h.is_null() {
            return false;
        }
        let w = unsafe { WaitForSingleObject(h, 0) };
        let held = w == WAIT_TIMEOUT;
        if w == WAIT_OBJECT_0 || w == WAIT_ABANDONED {
            unsafe { ReleaseMutex(h) };
        }
        unsafe { CloseHandle(h) };
        held
    }
    #[cfg(not(windows))]
    {
        false
    }
}

// ---------- Windows Job Object wrapper (Jarvis's own child processes ONLY) ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobAccounting {
    pub total_cpu_100ns: u64,
    pub io_bytes: u64,
    pub active_processes: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobVerification {
    pub active: bool,
    pub kill_on_close: bool,
    pub below_normal_priority: bool,
    pub cpu_cap_pct: u32,
    pub active_processes: u32,
}

/// Safe RAII wrapper around a Windows Job Object enforcing process-tree containment,
/// `BelowNormal` priority, and CPU rate capping strictly on Jarvis's own child processes.
pub struct ProcessJob {
    #[cfg(windows)]
    handle: windows_sys::Win32::Foundation::HANDLE,
    mode: ResourceMode,
}

#[cfg(windows)]
unsafe impl Send for ProcessJob {}
#[cfg(windows)]
unsafe impl Sync for ProcessJob {}

impl ProcessJob {
    pub fn create_for_mode(mode: ResourceMode) -> anyhow::Result<Self> {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::JobObjects::CreateJobObjectW;
            let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            anyhow::ensure!(!handle.is_null(), "CreateJobObjectW failed");
            let mut job = Self { handle, mode };
            job.apply_limits(mode.budget().cpu_cap_pct)?;
            Ok(job)
        }
        #[cfg(not(windows))]
        {
            Ok(Self { mode })
        }
    }

    /// A job that only remembers which programs are left. It lies inside the one above.
    pub fn without_limits() -> anyhow::Result<Self> {
        #[cfg(windows)]
        {
            let handle = unsafe { windows_sys::Win32::System::JobObjects::CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            anyhow::ensure!(!handle.is_null(), "CreateJobObjectW failed");
            Ok(Self { handle, mode: ResourceMode::default() })
        }
        #[cfg(not(windows))]
        {
            Ok(Self { mode: ResourceMode::default() })
        }
    }

    pub fn update_mode(&mut self, mode: ResourceMode) -> anyhow::Result<()> {
        self.mode = mode;
        #[cfg(windows)]
        self.apply_limits(mode.budget().cpu_cap_pct)?;
        Ok(())
    }

    /// Adjusts the live Job Object hard CPU cap (e.g. drops to `PAUSED_CPU_CAP_PCT` on
    /// "Pausa allt tungt" without killing active processes, and restores on "Återuppta").
    pub fn set_cpu_cap_pct(&mut self, cap_pct: u32) -> anyhow::Result<()> {
        #[cfg(windows)]
        self.apply_limits(cap_pct)?;
        #[cfg(not(windows))]
        let _ = cap_pct;
        Ok(())
    }

    #[cfg(windows)]
    fn apply_limits(&mut self, cap_pct: u32) -> anyhow::Result<()> {
        use windows_sys::Win32::System::JobObjects::{
            JobObjectCpuRateControlInformation, JobObjectExtendedLimitInformation,
            SetInformationJobObject, JOBOBJECT_CPU_RATE_CONTROL_INFORMATION,
            JOBOBJECT_CPU_RATE_CONTROL_INFORMATION_0, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_CPU_RATE_CONTROL_ENABLE, JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
            JOB_OBJECT_LIMIT_PRIORITY_CLASS,
        };
        use windows_sys::Win32::System::Threading::BELOW_NORMAL_PRIORITY_CLASS;

        // Deliberately omit JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: a crash or restart of Jarvis must
        // never abruptly kill an in-flight git merge, push, or release build (which can leave
        // index.lock or a half-applied merge). Normal app exit stops turns gracefully via stop_all.
        let mut ext: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        ext.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_PRIORITY_CLASS;
        ext.BasicLimitInformation.PriorityClass = BELOW_NORMAL_PRIORITY_CLASS;
        let ok = unsafe {
            SetInformationJobObject(
                self.handle,
                JobObjectExtendedLimitInformation,
                &ext as *const _ as *const _,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        anyhow::ensure!(ok != 0, "SetInformationJobObject(ExtendedLimit) failed");

        let cap = (cap_pct.clamp(10, 100)) * 100;
        let cpu = JOBOBJECT_CPU_RATE_CONTROL_INFORMATION {
            ControlFlags: JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
            Anonymous: JOBOBJECT_CPU_RATE_CONTROL_INFORMATION_0 { CpuRate: cap },
        };
        let ok = unsafe {
            SetInformationJobObject(
                self.handle,
                JobObjectCpuRateControlInformation,
                &cpu as *const _ as *const _,
                std::mem::size_of::<JOBOBJECT_CPU_RATE_CONTROL_INFORMATION>() as u32,
            )
        };
        anyhow::ensure!(ok != 0, "SetInformationJobObject(CpuRateControl) failed");
        Ok(())
    }

    /// Assigns one of Jarvis's own spawned child processes (by PID) to this Job Object.
    pub fn assign_pid(&self, pid: u32) -> anyhow::Result<()> {
        #[cfg(windows)]
        {
            use windows_sys::Win32::Foundation::CloseHandle;
            use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
            use windows_sys::Win32::System::Threading::{
                OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
            };
            let proc = unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid) };
            anyhow::ensure!(!proc.is_null(), "OpenProcess({pid}) failed");
            let ok = unsafe { AssignProcessToJobObject(self.handle, proc) };
            unsafe { CloseHandle(proc) };
            anyhow::ensure!(ok != 0, "AssignProcessToJobObject({pid}) failed");
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let _ = pid;
            Ok(())
        }
    }

    /// Reads O(1) process-tree CPU time, I/O bytes, and active process count from Windows.
    pub fn accounting(&self) -> Option<JobAccounting> {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::JobObjects::{
                JobObjectBasicAndIoAccountingInformation, QueryInformationJobObject,
                JOBOBJECT_BASIC_AND_IO_ACCOUNTING_INFORMATION,
            };
            let mut info: JOBOBJECT_BASIC_AND_IO_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
            let mut written = 0u32;
            let ok = unsafe {
                QueryInformationJobObject(
                    self.handle,
                    JobObjectBasicAndIoAccountingInformation,
                    &mut info as *mut _ as *mut _,
                    std::mem::size_of::<JOBOBJECT_BASIC_AND_IO_ACCOUNTING_INFORMATION>() as u32,
                    &mut written,
                )
            };
            if ok == 0 {
                return None;
            }
            Some(JobAccounting {
                total_cpu_100ns: (info.BasicInfo.TotalUserTime.max(0) as u64)
                    .saturating_add(info.BasicInfo.TotalKernelTime.max(0) as u64),
                io_bytes: info
                    .IoInfo
                    .ReadTransferCount
                    .saturating_add(info.IoInfo.WriteTransferCount),
                active_processes: info.BasicInfo.ActiveProcesses,
            })
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    /// The programs in the group right now, also those whose own starter is gone.
    pub fn pids(&self) -> Vec<u32> {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::JobObjects::{JobObjectBasicProcessIdList, QueryInformationJobObject};
            // Two 32-bit counts, then the numbers. The first 1023 are more than Anton ever starts.
            let mut list = [0usize; 1024];
            // With more than that Windows fills the list and says that it failed. Otherwise a failure leaves it empty.
            unsafe {
                QueryInformationJobObject(self.handle, JobObjectBasicProcessIdList, list.as_mut_ptr().cast(), size_of_val(&list) as u32, std::ptr::null_mut());
            }
            let count = list[0] >> 32;
            list[1..].iter().take(count).map(|pid| *pid as u32).collect()
        }
        #[cfg(not(windows))]
        {
            vec![]
        }
    }

    /// Ends every program in the group at once, so none of their numbers can belong to another by then.
    pub fn end(&self) -> anyhow::Result<()> {
        #[cfg(windows)]
        anyhow::ensure!(unsafe { windows_sys::Win32::System::JobObjects::TerminateJobObject(self.handle, 1) } != 0,
            "TerminateJobObject failed: {}", std::io::Error::last_os_error());
        Ok(())
    }

    /// Queries Windows directly to verify the Job Object limits are active (used at startup/restart).
    pub fn verify_active(&self) -> JobVerification {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::JobObjects::{
                JobObjectCpuRateControlInformation, JobObjectExtendedLimitInformation,
                QueryInformationJobObject, JOBOBJECT_CPU_RATE_CONTROL_INFORMATION,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_CPU_RATE_CONTROL_ENABLE,
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PRIORITY_CLASS,
            };
            use windows_sys::Win32::System::Threading::BELOW_NORMAL_PRIORITY_CLASS;

            let mut ext: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            let mut written = 0u32;
            let ok_ext = unsafe {
                QueryInformationJobObject(
                    self.handle,
                    JobObjectExtendedLimitInformation,
                    &mut ext as *mut _ as *mut _,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                    &mut written,
                )
            } != 0;

            let mut cpu: JOBOBJECT_CPU_RATE_CONTROL_INFORMATION = unsafe { std::mem::zeroed() };
            let ok_cpu = unsafe {
                QueryInformationJobObject(
                    self.handle,
                    JobObjectCpuRateControlInformation,
                    &mut cpu as *mut _ as *mut _,
                    std::mem::size_of::<JOBOBJECT_CPU_RATE_CONTROL_INFORMATION>() as u32,
                    &mut written,
                )
            } != 0;

            let flags = ext.BasicLimitInformation.LimitFlags;
            let kill_on_close = ok_ext && (flags & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE) != 0;
            let below_normal = ok_ext
                && (flags & JOB_OBJECT_LIMIT_PRIORITY_CLASS) != 0
                && ext.BasicLimitInformation.PriorityClass == BELOW_NORMAL_PRIORITY_CLASS;
            let cpu_cap_pct = if ok_cpu && (cpu.ControlFlags & JOB_OBJECT_CPU_RATE_CONTROL_ENABLE) != 0 {
                unsafe { cpu.Anonymous.CpuRate / 100 }
            } else {
                0
            };
            let active_processes = self.accounting().map(|a| a.active_processes).unwrap_or(0);
            JobVerification {
                active: ok_ext && ok_cpu && below_normal && cpu_cap_pct > 0,
                kill_on_close,
                below_normal_priority: below_normal,
                cpu_cap_pct,
                active_processes,
            }
        }
        #[cfg(not(windows))]
        {
            JobVerification {
                active: true,
                kill_on_close: false,
                below_normal_priority: true,
                cpu_cap_pct: self.mode.budget().cpu_cap_pct,
                active_processes: 0,
            }
        }
    }
}

#[cfg(windows)]
impl Drop for ProcessJob {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::CloseHandle;
        if !self.handle.is_null() {
            unsafe { CloseHandle(self.handle) };
        }
    }
}

/// Persisted snapshot path helper for verifying post-restart mode restoration.
pub fn mode_from_prefs(store: &crate::store::Store) -> ResourceMode {
    crate::prefs::Prefs::load(store).resource_mode
}

#[allow(dead_code)]
pub fn default_game_lock_path(store: &crate::store::Store) -> Option<PathBuf> {
    let p = crate::prefs::Prefs::load(store).game_lock_file;
    (!p.trim().is_empty()).then(|| PathBuf::from(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calm_telemetry(now: i64) -> TelemetrySnapshot {
        TelemetrySnapshot {
            taken_ms: now,
            total_cpu_pct: Some(25.0),
            jarvis_cpu_pct: Some(5.0),
            free_ram_mb: Some(16_384),
            total_ram_mb: Some(32_768),
            gpu_util_pct: Some(10.0),
            vram_free_mb: Some(12_000),
            vram_total_mb: Some(16_000),
            disk_busy_pct: Some(5.0),
            k_free_gb: Some(80.0),
            c_free_gb: Some(200.0),
            queue_wait_ms: 0,
            ui_latency_ms: Some(12),
            cpu_temp_c: None,
            gpu_temp_c: Some(48.0),
            game_lock_active: false,
            playing: false,
            owner_active: false,
            external_cargo_guard_held: false,
        }
    }

    #[test]
    fn priority_restores_fifo_when_expired_and_limits_waiting_without_preemption() {
        for (until,release,first) in [(1_100,1_099,"b"), (1_100,1_100,"a"), (2_000_000,901_001,"a")] {
            let mut queue = ResourceAllocator::new(ResourceMode::Quiet);
            let AcquireOutcome::Granted(running) = queue.request("c","dev",JobClass::Tests,"build",1_000)
                else { panic!("initial job") };
            queue.request("a","dev",JobClass::Tests,"test",1_001);
            queue.set_priority(Some(("b".into(),until)),1_002);
            assert!(matches!(queue.request("b","qa",JobClass::Tests,"test",1_003),
                AcquireOutcome::Queued { position: 1, .. }));
            assert_eq!(queue.status().active[0].team,"c");
            assert!(matches!(queue.request("a","lead",JobClass::Chat,"chat",1_004),
                AcquireOutcome::Granted(_)));
            let promoted = queue.release(&running.id,release);
            assert_eq!(promoted[0].team,first);
        }
    }

    #[test]
    fn many_team_releases_bound_admission_checks_for_saturated_slots() {
        use std::sync::atomic::Ordering;

        let mut alloc = ResourceAllocator::new(ResourceMode::Balanced);
        let AcquireOutcome::Granted(running) = alloc.request("existing", "qa", JobClass::Tests, "test", 1_000)
            else { panic!("initial heavy job") };
        let mut browsing = Vec::new();
        for i in 0..alloc.mode().budget().max_light {
            let AcquireOutcome::Granted(job) =
                alloc.request("existing", format!("web-{i}"), JobClass::Browser, "browse", 1_000)
                else { panic!("initial light job") };
            browsing.push(job.id);
        }
        let mut turns = Vec::new();
        for team in 0..16 {
            let name = format!("team-{team}");
            for worker in 0..16 {
                for class in [JobClass::Indexing, JobClass::Browser] {
                    let result = alloc.request(&name, format!("worker-{worker}"), class, "work", 1_001);
                    assert!(matches!(result, AcquireOutcome::Queued { .. }));
                }
            }
            for lead in 0..4 {
                turns.push(alloc.acquire_turn(&name, format!("chat-{lead}"), JobClass::Chat, "reply", 1_002));
            }
        }
        let count = turns.len();
        alloc.admission_checks.store(0, Ordering::Relaxed);
        let start = std::time::Instant::now();
        for turn in turns {
            assert!(alloc.release(&turn.id, 1_003).is_empty());
        }
        let elapsed = start.elapsed();
        let checks = alloc.admission_checks.load(Ordering::Relaxed);
        println!("16 teams, 512 waiting jobs, {count} turn releases: {checks} admission checks in {elapsed:?}");
        assert_eq!(alloc.queued.len(), 512);
        assert!(checks <= 2 * count, "every blocked job repeated the same budget check");
        let heavy = alloc.release(&running.id, 1_004);
        let light = alloc.release(&browsing[0], 1_005);
        for (promoted, class) in [(heavy, JobClass::Indexing), (light, JobClass::Browser)] {
            assert_eq!(promoted.len(), 1);
            assert_eq!(promoted[0].class, class);
            assert_eq!(promoted[0].team, "team-0");
            assert_eq!(promoted[0].member, "worker-0");
        }
    }

    #[test]
    fn many_team_mode_expansion_gives_new_slots_to_waiting_jobs_first() {
        let mut alloc = ResourceAllocator::new(ResourceMode::Balanced);
        let now = now_ms();
        assert!(matches!(alloc.request("existing", "dev", JobClass::Tests, "run", now),
            AcquireOutcome::Granted(_)));
        for team in 0..16 {
            let reply = alloc.request(format!("team-{team}"), "worker", JobClass::Tests, "test", now);
            assert!(matches!(reply, AcquireOutcome::Queued { .. }));
        }
        let first = alloc.queued[0].id.clone();
        alloc.set_mode(ResourceMode::Performance);
        let late = alloc.claim_or_request("new", "worker", JobClass::Tests, "test", now_ms());
        assert!(matches!(late, AcquireOutcome::Queued { position: 16, .. }),
            "a newcomer took the extra slot ahead of the waiting teams: {late:?}");
        let AcquireOutcome::Granted(claimed) =
            alloc.claim_or_request("team-0", "worker", JobClass::Tests, "test", now_ms())
            else { panic!("oldest request did not get the new slot") };
        assert_eq!(claimed.id, first);
        assert_eq!(claimed.build_threads, ResourceMode::Performance.budget().build_threads);
        assert_eq!(alloc.active.len(), 2);
        assert_eq!(alloc.queued.len(), 16);
    }

    #[test]
    fn smaller_mode_keeps_owner_priority_in_both_claim_orders() {
        for winner_first in [true, false] {
            check_smaller_mode_claims(Some("team-15"), winner_first);
        }
    }

    #[test]
    fn smaller_mode_keeps_fifo_with_equal_priority_in_both_claim_orders() {
        for winner_first in [true, false] {
            check_smaller_mode_claims(None, winner_first);
        }
    }

    fn paused_teams(alloc: &mut ResourceAllocator, preferred: Option<&str>, now: i64) -> Vec<JobRequest> {
        alloc.pause_heavy();
        alloc.set_priority(preferred.map(|team| (team.to_owned(), now + 60_000)), now);
        for team in 0..16 {
            let reply = alloc.request(format!("team-{team}"), "worker", JobClass::Indexing, "index", now);
            assert!(matches!(reply, AcquireOutcome::Queued { .. }));
        }
        let queue = alloc.status().queued;
        assert_eq!(queue[0].team, preferred.unwrap_or("team-0"));
        queue
    }

    fn check_smaller_mode_claims(preferred: Option<&str>, winner_first: bool) {
        let mut alloc = ResourceAllocator::new(ResourceMode::Performance);
        let now = now_ms() - 1_000;
        let waiting = paused_teams(&mut alloc, preferred, now);
        let reserved = alloc.resume_heavy(now + 100);
        assert_eq!(reserved.len(), 2);
        alloc.set_mode(ResourceMode::Quiet);
        let after_switch = alloc.status();
        for index in if winner_first { [0, 1] } else { [1, 0] } {
            let job = &waiting[index];
            let response = alloc.claim_or_request(&job.team, &job.member, job.class, &job.label, now_ms());
            if index == 0 {
                let AcquireOutcome::Granted(lease) = response else {
                    panic!("highest-ranked reservation was denied: {response:?}");
                };
                assert_eq!(lease.id, job.id);
                assert_eq!(lease.granted_at_ms, reserved[0].granted_at_ms, "mode change reset the lease clock");
                assert_eq!(lease.build_threads, ResourceMode::Quiet.budget().build_threads);
            } else {
                assert!(matches!(response, AcquireOutcome::Queued { id, position: 1, .. } if id == job.id));
            }
        }
        assert_eq!(after_switch.active.len(), 1);
        assert_eq!(after_switch.active[0].id, waiting[0].id);
        assert_eq!(after_switch.queued, waiting[1..]);
        assert_eq!(alloc.status().queued, waiting[1..]);
        assert_eq!(alloc.release(&waiting[0].id, now_ms())[0].id, waiting[1].id);
    }

    #[test]
    fn smaller_mode_preserves_a_running_worker_ahead_of_priority_reservations() {
        let mut alloc = ResourceAllocator::new(ResourceMode::Performance);
        let now = now_ms() - 1_000;
        let AcquireOutcome::Granted(running) = alloc.request("existing", "qa", JobClass::Tests, "test", now)
            else { panic!("initial running job") };
        let waiting = paused_teams(&mut alloc, Some("team-15"), now);
        assert_eq!(alloc.resume_heavy(now + 100)[0].id, waiting[0].id);
        alloc.set_mode(ResourceMode::Quiet);
        assert_eq!(alloc.status().active, [running.clone()], "only the running job fits");
        assert_eq!(alloc.status().queued, waiting);
        assert_eq!(alloc.release(&running.id, now_ms())[0].id, waiting[0].id);
    }

    #[test]
    fn smaller_mode_counts_running_model_turns_before_light_reservations() {
        let mut alloc = ResourceAllocator::new(ResourceMode::Performance);
        let now = now_ms() - 1_000;
        let turn = alloc.acquire_turn("worker", "dev", JobClass::NetworkWait, "model", now);
        let mut browsers = Vec::new();
        for id in 1..alloc.mode().budget().max_light {
            let AcquireOutcome::Granted(lease) =
                alloc.request("existing", format!("web-{id}"), JobClass::Browser, "browse", now)
                else { panic!("initial browser") };
            browsers.push(lease);
        }
        for team in 0..16 {
            alloc.request(format!("team-{team}"), "web", JobClass::Browser, "browse", now);
        }
        let waiting = alloc.status().queued;
        for lease in browsers {
            alloc.release(&lease.id, now + 100);
        }
        alloc.set_mode(ResourceMode::Quiet);
        let status = alloc.status();
        assert_eq!(status.active.len(), 2);
        assert!(status.active.contains(&turn));
        assert!(status.active.iter().any(|lease| lease.id == waiting[0].id));
        assert_eq!(status.queued, waiting[1..]);
    }

    #[test]
    fn turn_telemetry_avoids_full_status_snapshots_across_parallel_teams() {
        use std::sync::{atomic::Ordering, Mutex};

        let mut alloc = ResourceAllocator::new(ResourceMode::Balanced);
        let expected = calm_telemetry(1_000);
        alloc.update_telemetry(expected.clone());
        alloc.request("existing", "job", JobClass::Tests, "test", 1_000);
        for team in 0..16 {
            let name = format!("team-{team}");
            for worker in 0..8 {
                alloc.acquire_turn(&name, format!("worker-{worker}"), JobClass::NetworkWait, "model", 1_001);
            }
            for job in 0..32 {
                alloc.request(&name, format!("test-{job}"), JobClass::Tests, "test", 1_002);
            }
        }
        assert_eq!(alloc.active.len(), 129);
        assert_eq!(alloc.queued.len(), 512);

        let resources = Mutex::new(alloc);
        let start = std::time::Instant::now();
        std::thread::scope(|scope| {
            for _team in 0..16 {
                scope.spawn(|| {
                    // Eight workers per team read telemetry at turn start and finish.
                    for _ in 0..16 {
                        let sample = resources.lock().unwrap().telemetry_snapshot();
                        assert_eq!(sample, expected);
                    }
                });
            }
        });
        let elapsed = start.elapsed();
        let alloc = resources.into_inner().unwrap();
        let snapshots = alloc.status_snapshots.load(Ordering::Relaxed);
        println!("16 parallel teams, 256 telemetry reads: {snapshots} full status snapshots in {elapsed:?}");
        assert_eq!(snapshots, 0, "telemetry readers cloned and sorted unrelated work");
    }

    #[test]
    fn computer_stats_do_not_copy_the_job_lists_on_every_draw() {
        use std::sync::atomic::Ordering;

        let mut alloc = ResourceAllocator::new(ResourceMode::Balanced);
        alloc.update_telemetry(calm_telemetry(1_000));
        alloc.set_job_object_active(true);
        let AcquireOutcome::Granted(running) = alloc.request("existing", "job", JobClass::Tests, "test", 1_000)
            else { panic!("first heavy job") };
        for team in 0..16 {
            let name = format!("team-{team}");
            for worker in 0..8 {
                alloc.acquire_turn(&name, format!("worker-{worker}"), JobClass::NetworkWait, "model", 1_001);
            }
            for job in 0..32 {
                alloc.request(&name, format!("test-{job}"), JobClass::Tests, "test", 1_002);
            }
        }
        alloc.pause_heavy();
        let full = alloc.status();
        assert_eq!((full.active.len(), full.queued.len()), (129, 512));
        let before = alloc.status_snapshots.load(Ordering::Relaxed);
        let start = std::time::Instant::now();
        for _ in 0..120 {
            let stats = alloc.stats();
            assert_eq!(stats.active_count, full.active.len());
            assert_eq!(stats.queued_count, full.queued.len());
            assert_eq!(stats.paused_heavy, full.paused_heavy);
            assert_eq!(stats.pressure, full.pressure);
            assert_eq!(stats.reason, full.reason);
            assert_eq!(stats.effective_build_threads, full.effective_build_threads);
            assert_eq!(stats.effective_test_threads, full.effective_test_threads);
            assert_eq!(stats.telemetry, full.telemetry);
            assert_eq!(stats.job_object_active, full.job_object_active);
            assert_eq!(stats.cpu_temp_label, full.cpu_temp_label);
            assert_eq!(stats.gpu_temp_label, full.gpu_temp_label);
        }
        let elapsed = start.elapsed();
        let snapshots = alloc.status_snapshots.load(Ordering::Relaxed) - before;
        // Every full snapshot clones both vectors. The queue stays fixed throughout the loop.
        let copied = snapshots * (full.active.len() + full.queued.len());
        println!("120 Computer readings: {snapshots} full snapshots, {copied} copied job rows in {elapsed:?}");
        assert_eq!(copied, 0, "Computer settings requested every active and queued job");

        alloc.resume_heavy(1_003);
        alloc.release(&running.id, 1_004);
        let fresh = alloc.stats();
        assert!(!fresh.paused_heavy);
        assert_eq!((fresh.active_count, fresh.queued_count), (129, 511));
    }

    #[test]
    fn speech_has_its_own_place_beside_builds_pauses_and_games() {
        let mut alloc = ResourceAllocator::new(ResourceMode::Quiet);
        alloc.update_telemetry(calm_telemetry(1_000));
        assert!(matches!(alloc.request("t1", "dev", JobClass::Tests, "cargo test", 1_000), AcquireOutcome::Granted(_)));
        alloc.pause_heavy();
        alloc.update_telemetry(TelemetrySnapshot { playing: true, total_cpu_pct: Some(99.0), ..calm_telemetry(2_000) });
        let AcquireOutcome::Granted(first) = alloc.request("jarvis", "whisper", JobClass::Whisper, "speech", 2_100) else {
            panic!("speech waited for a build")
        };
        // Two recordings at once would slow each other down.
        assert!(matches!(alloc.request("jarvis", "whisper", JobClass::Whisper, "speech", 2_200), AcquireOutcome::Queued { .. }));
        assert_eq!(alloc.release(&first.id, 2_300)[0].class, JobClass::Whisper);
        // It never takes the heavy place either.
        assert_eq!(alloc.active_count(SlotKind::Heavy), 1);
    }

    #[test]
    fn two_teams_request_build_test_indexing_and_model_budget_holds() {
        let mut alloc = ResourceAllocator::new(ResourceMode::Quiet);
        alloc.update_telemetry(calm_telemetry(1_000));

        // Team A starts a build (takes the single heavy slot in Quiet mode).
        let a_build = alloc.request("team-a", "dev", JobClass::CompileLink, "cargo build", 1_000);
        let lease_build = match a_build {
            AcquireOutcome::Granted(l) => l,
            other => panic!("expected first heavy job granted, got {other:?}"),
        };
        assert_eq!(lease_build.build_threads, 2, "Quiet mode uses 2 build threads");
        assert_eq!(lease_build.test_threads, 2, "Quiet mode uses 2 test threads");

        // Simultaneously: Team B requests Tests, Team A requests Indexing, Team B requests a local model.
        // Every extra heavy job must queue — budget holds at 1 heavy job total.
        assert!(matches!(
            alloc.request("team-b", "qa", JobClass::Tests, "cargo test", 1_010),
            AcquireOutcome::Queued { .. }
        ));
        assert!(matches!(
            alloc.request("team-a", "indexer", JobClass::Indexing, "index repo", 1_020),
            AcquireOutcome::Queued { .. }
        ));
        assert!(matches!(
            alloc.request("team-b", "voice", JobClass::LocalModel, "local model", 1_030),
            AcquireOutcome::Queued { .. }
        ));

        // Meanwhile, Chat gets its reserved slot immediately and 2 light jobs also fit!
        assert!(matches!(
            alloc.request("team-a", "lead", JobClass::Chat, "reply to owner", 1_040),
            AcquireOutcome::Granted(_)
        ));
        assert!(matches!(
            alloc.request("team-a", "net", JobClass::NetworkWait, "api call", 1_045),
            AcquireOutcome::Granted(_)
        ));
        assert!(matches!(
            alloc.request("team-b", "web", JobClass::Browser, "check docs", 1_050),
            AcquireOutcome::Granted(_)
        ));
        // 3rd light job queues in Quiet mode (max 2 light).
        assert!(matches!(
            alloc.request("team-b", "net2", JobClass::NetworkWait, "api call 2", 1_055),
            AcquireOutcome::Queued { .. }
        ));

        let st = alloc.status();
        assert_eq!(
            st.active.iter().filter(|l| l.class.slot_kind() == SlotKind::Heavy).count(),
            1,
            "at most 1 heavy job active in Quiet mode"
        );
        assert_eq!(st.queued.len(), 4);

        // Releasing Team A's build promotes Team B's Tests (FIFO), still keeping 1 heavy total.
        let promoted = alloc.release(&lease_build.id, 2_000);
        assert_eq!(promoted.len(), 1);
        assert_eq!(promoted[0].team, "team-b");
        assert_eq!(promoted[0].class, JobClass::Tests);
        let next = alloc.release(&promoted[0].id, 3_000);
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].class, JobClass::Indexing);
        let last = alloc.release(&next[0].id, 4_000);
        assert_eq!(last.len(), 1);
        assert_eq!(last[0].class, JobClass::LocalModel);
    }

    #[test]
    fn backoff_order_under_pressure_and_recovery_with_hysteresis() {
        let mut alloc = ResourceAllocator::new(ResourceMode::Balanced);
        alloc.update_telemetry(calm_telemetry(1_000));
        assert_eq!(alloc.effective_build_threads(), 4);
        assert!(alloc.admit_heavy());
        assert!(!alloc.is_heavy_paused());

        // Step 1: Elevated pressure -> stops new heavy starts, parallelism still at base.
        let mut s = calm_telemetry(2_000);
        s.total_cpu_pct = Some(78.0);
        alloc.update_telemetry(s);
        assert_eq!(alloc.status().pressure, PressureLevel::Elevated);
        assert!(!alloc.admit_heavy(), "step 1 stops new heavy starts");
        assert_eq!(alloc.effective_build_threads(), 4);
        assert!(!alloc.is_heavy_paused());

        // Step 2: High pressure -> lowers parallelism.
        let mut s = calm_telemetry(3_000);
        s.total_cpu_pct = Some(88.0);
        alloc.update_telemetry(s);
        assert_eq!(alloc.status().pressure, PressureLevel::High);
        assert!(!alloc.admit_heavy());
        assert_eq!(alloc.effective_build_threads(), 2, "step 2 lowers build threads");
        assert_eq!(alloc.effective_test_threads(), 2, "step 2 lowers test threads");
        assert!(!alloc.is_heavy_paused());

        // Step 3: Critical pressure -> requests safe-point pause and minimum threads.
        let mut s = calm_telemetry(4_000);
        s.total_cpu_pct = Some(96.0);
        alloc.update_telemetry(s);
        assert_eq!(alloc.status().pressure, PressureLevel::Critical);
        assert_eq!(alloc.effective_build_threads(), 1);
        assert!(alloc.is_heavy_paused(), "step 3 pauses heavy work at safe points");

        // Recovery with hysteresis: one calm tick does NOT immediately snap back to Normal.
        alloc.update_telemetry(calm_telemetry(5_000));
        assert_eq!(alloc.status().pressure, PressureLevel::Critical);
        // Step down gradually over consecutive calm ticks.
        alloc.update_telemetry(calm_telemetry(6_000));
        assert_eq!(alloc.status().pressure, PressureLevel::High);
        alloc.update_telemetry(calm_telemetry(7_000));
        alloc.update_telemetry(calm_telemetry(8_000));
        assert_eq!(alloc.status().pressure, PressureLevel::Elevated);
        alloc.update_telemetry(calm_telemetry(9_000));
        alloc.update_telemetry(calm_telemetry(10_000));
        assert_eq!(alloc.status().pressure, PressureLevel::Normal);
        assert!(alloc.admit_heavy());
        assert_eq!(alloc.effective_build_threads(), 4);
    }

    #[test]
    fn game_lock_and_manual_pause_resume_block_and_unblock_heavy_work() {
        let mut alloc = ResourceAllocator::new(ResourceMode::Quiet);
        alloc.update_telemetry(calm_telemetry(1_000));

        // Manual "Pausa allt tungt" blocks heavy jobs but preserves Chat.
        alloc.pause_heavy();
        assert!(alloc.is_heavy_paused());
        assert!(matches!(
            alloc.request("t1", "dev", JobClass::CompileLink, "build", 1_100),
            AcquireOutcome::Queued { .. }
        ));
        assert!(matches!(
            alloc.request("t1", "lead", JobClass::Chat, "reply", 1_110),
            AcquireOutcome::Granted(_)
        ));

        // "Återuppta" drains the queued heavy job.
        let promoted = alloc.resume_heavy(1_200);
        assert_eq!(promoted.len(), 1);
        assert_eq!(promoted[0].class, JobClass::CompileLink);

        // game_lock forces Critical pause on heavy work.
        let mut locked = calm_telemetry(1_300);
        locked.game_lock_active = true;
        alloc.update_telemetry(locked);
        assert!(alloc.is_heavy_paused());
        assert!(!alloc.admit_heavy());
    }

    #[test]
    fn a_game_holds_new_heavy_work_and_it_goes_on_by_itself_afterwards() {
        for mode in ResourceMode::ALL {
            let mut alloc = ResourceAllocator::new(mode);
            alloc.update_telemetry(calm_telemetry(1_000));
            let AcquireOutcome::Granted(running) = alloc.request("t1", "dev", JobClass::Tests, "test", 1_100) else { panic!() };
            // A light game leaves the processor and the graphics card calm.
            let now = std::cell::Cell::new(10_000);
            let look = |alloc: &mut ResourceAllocator, playing: bool| {
                now.set(now.get() + 10_000);
                alloc.update_telemetry(TelemetrySnapshot { playing, ..calm_telemetry(now.get()) })
            };
            look(&mut alloc, true);
            assert!(!alloc.admit_heavy() && alloc.is_heavy_paused());
            assert!(alloc.status().active.iter().any(|l| l.id == running.id), "running work was stopped");
            alloc.release(&running.id, 20_100);
            for class in [JobClass::CompileLink, JobClass::LocalModel, JobClass::Indexing] {
                match alloc.request("t1", "dev", class, "work", 20_200) {
                    AcquireOutcome::Queued { reason, .. } => assert_eq!(reason, "Ett spel är igång"),
                    other => panic!("{other:?}"),
                }
            }
            for class in [JobClass::Chat, JobClass::NetworkWait] {
                assert!(matches!(alloc.request("t1", "lead", class, "reply", 20_300), AcquireOutcome::Granted(_)));
            }
            // The owner's own pause is still there after the game.
            alloc.pause_heavy();
            for _ in 0..8 {
                assert!(look(&mut alloc, false).is_empty());
            }
            assert!(alloc.is_heavy_paused());
            assert_eq!(alloc.resume_heavy(now.get())[0].class, JobClass::CompileLink);
            assert_eq!(alloc.mode(), mode);

            // Without that pause, nobody has to do anything.
            look(&mut alloc, true);
            let first = alloc.status().active.iter().find(|l| l.class == JobClass::CompileLink).unwrap().id.clone();
            assert!(alloc.release(&first, now.get()).is_empty(), "the next job started during the game");
            let started = (0..8).find_map(|_| look(&mut alloc, false).into_iter().next());
            assert!(started.is_some(), "waiting work never started after the game");
        }
    }

    #[cfg(windows)]
    #[test]
    fn the_group_lists_a_program_that_was_started_in_it() {
        let job = ProcessJob::create_for_mode(ResourceMode::Balanced).unwrap();
        assert!(job.pids().is_empty());
        let mut child = std::process::Command::new("cmd.exe").args(["/D", "/C", "pause"])
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).spawn().unwrap();
        job.assign_pid(child.id()).unwrap();
        let listed = job.pids();
        let _ = child.kill();
        let _ = child.wait();
        assert!(listed.contains(&child.id()), "{listed:?}");
    }

    #[test]
    fn pending_heavy_reservation_respects_pause_and_keeps_its_place_on_resume() {
        let mut alloc = ResourceAllocator::new(ResourceMode::Balanced);
        let AcquireOutcome::Granted(running) = alloc.request("a", "dev", JobClass::Tests, "test", 1_000)
            else { panic!("first job") };
        let AcquireOutcome::Queued { id, .. } = alloc.request("b", "qa", JobClass::Tests, "review", 1_100)
            else { panic!("waiting review") };
        alloc.request("c", "dev", JobClass::Indexing, "index", 1_200);
        assert_eq!(alloc.release(&running.id, 1_300)[0].id, id);

        // A reservation is not a running child. The owner pauses before the next poll.
        alloc.pause_heavy();
        let reply = alloc.claim_or_request("b", "qa", JobClass::Tests, "review", 1_400);
        assert!(matches!(&reply, AcquireOutcome::Queued { id: queued, position: 1, .. }
            if queued == &id), "manual pause admitted work: {reply:?}");
        let paused = alloc.status();
        assert!(paused.active.is_empty());
        assert_eq!(paused.queued.len(), 2);
        assert_eq!(paused.queued[0].id, id);
        assert_eq!(paused.queued[0].requested_at_ms, 1_100);
        assert!(matches!(alloc.request("a", "lead", JobClass::Chat, "chat", 1_500),
            AcquireOutcome::Granted(_)));

        let promoted = alloc.resume_heavy(1_600);
        assert_eq!(promoted.len(), 1);
        assert_eq!(promoted[0].id, id);
        let AcquireOutcome::Granted(lease) =
            alloc.claim_or_request("b", "qa", JobClass::Tests, "review", 1_700)
            else { panic!("resume did not restore the reservation") };
        assert_eq!(lease.id, id);
        assert_eq!(lease.test_threads, ResourceMode::Balanced.budget().test_threads);
        assert_eq!(alloc.release(&id, 1_800)[0].team, "c");
    }

    #[test]
    fn pending_heavy_expiry_uses_incoming_game_lock_before_promoting_work() {
        let mut alloc = ResourceAllocator::new(ResourceMode::Balanced);
        let AcquireOutcome::Granted(running) = alloc.request("a", "dev", JobClass::Tests, "test", 1_000)
            else { panic!("first job") };
        alloc.request("b", "qa", JobClass::Tests, "review", 1_100);
        alloc.request("c", "dev", JobClass::Indexing, "index", 1_200);
        assert_eq!(alloc.release(&running.id, 1_300)[0].team, "b");
        let at = 1_300 + UNCLAIMED_LEASE_TTL_MS;
        let mut locked = calm_telemetry(at);
        locked.game_lock_active = true;

        let promoted = alloc.update_telemetry(locked);
        assert!(promoted.is_empty(), "new game lock promoted work: {promoted:?}");
        assert!(alloc.status().active.is_empty());
        assert_eq!(alloc.status().queued.len(), 1);
        assert_eq!(alloc.status().queued[0].team, "c");
        for sample in 1..6 {
            assert!(alloc.update_telemetry(calm_telemetry(at + sample)).is_empty());
        }
        let resumed = alloc.update_telemetry(calm_telemetry(at + 6));
        assert_eq!(resumed.len(), 1);
        assert_eq!(resumed[0].team, "c");
    }

    #[test]
    fn pending_heavy_resume_keeps_the_current_blocker_visible_until_clear() {
        let mut alloc = ResourceAllocator::new(ResourceMode::Balanced);
        alloc.update_telemetry(calm_telemetry(1_000));
        let calm = alloc.status().reason;
        let mut locked = calm_telemetry(2_000);
        locked.game_lock_active = true;
        alloc.update_telemetry(locked.clone());
        let game = alloc.status().reason;
        alloc.pause_heavy();
        let manual = alloc.status().reason;
        locked.taken_ms = 3_000;
        alloc.update_telemetry(locked);
        assert_eq!(alloc.status().reason, manual);
        alloc.resume_heavy(3_100);
        assert!(!alloc.status().paused_heavy);
        assert_eq!(alloc.status().reason, game, "resume still blames an owner pause");

        for sample in 1..6 {
            alloc.update_telemetry(calm_telemetry(3_100 + sample));
            let recovering = alloc.status();
            assert!(!recovering.admit_heavy);
            assert_ne!(recovering.reason, game, "the game lock is no longer active");
            assert_ne!(recovering.reason, manual);
            assert_ne!(recovering.reason, calm, "admission is not open yet");
        }
        alloc.update_telemetry(calm_telemetry(3_106));
        assert!(alloc.admit_heavy());
        assert_eq!(alloc.status().reason, calm);
    }

    #[test]
    fn gpu_probe_returns_without_waiting_for_a_slow_sensor() {
        use std::sync::mpsc::channel;
        use std::time::{Duration, Instant};

        let mut telemetry = WindowsTelemetry::default();
        let reading = (41.0, 900, 1_000, Some(56.0));
        let (ready, started) = channel();
        let (release, gate) = channel();
        // This is the refresh called with the supervisor's job mutex held.
        // Hold only a synthetic reader; no OS sensors are queried here.
        let now = Instant::now();
        let first = telemetry.refresh_gpu(10_000, move || {
            ready.send(()).unwrap();
            gate.recv_timeout(Duration::from_secs(2)).ok()?;
            Some(reading)
        });
        let elapsed = now.elapsed();
        println!("GPU poll with a blocked reader returned after {elapsed:?}");
        assert!(elapsed < Duration::from_millis(500), "job controls waited on the GPU reader");
        assert!(first.is_none());
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(telemetry.refresh_gpu(10_001, || None), None);
        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while telemetry.refresh_gpu(10_002, || None).is_none() {
            assert!(Instant::now() < deadline, "the completed reading was never published");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(telemetry.refresh_gpu(10_003, || None), Some(reading));
    }

    #[cfg(windows)]
    #[test]
    fn gpu_probe_discards_late_output_and_accepts_the_next_reading() {
        use crate::providers::CliCommand;
        use std::time::{Duration, Instant};

        let fast = CliCommand {
            program: "cmd.exe".into(),
            prefix_args: vec!["/D".into(), "/C".into(), "echo 41,900,1000,56 & rem".into()],
        };
        let reading = (41.0, 900, 1_000, Some(56.0));
        assert_eq!(read_gpu_metrics(&fast), Some(reading));
        let stalled = CliCommand {
            program: "powershell.exe".into(),
            prefix_args: vec![
                "-NoProfile".into(), "-NonInteractive".into(), "-Command".into(),
                "Start-Sleep -Seconds 5; Write-Output '41,900,1000,56'; exit 0 #".into(),
            ],
        };
        let now = Instant::now();
        let late = read_gpu_metrics(&stalled);
        let elapsed = now.elapsed();
        println!("GPU probe using a five-second fixture returned after {elapsed:?} with {late:?}");
        assert_eq!(late, None, "a stalled reader must not report a stale measurement");
        assert!(elapsed < Duration::from_secs(4), "GPU child did not time out");
        assert_eq!(read_gpu_metrics(&fast), Some(reading));
    }

    #[test]
    fn sensor_dropout_degrades_gracefully_and_shows_missing_reading() {
        assert_eq!(format_temp(None), "saknar mätvärde");
        assert_eq!(format_temp(Some(f32::NAN)), "saknar mätvärde");
        assert_eq!(format_temp(Some(0.0)), "saknar mätvärde");
        assert_eq!(format_temp(Some(52.4)), "52 °C");

        let mut alloc = ResourceAllocator::new(ResourceMode::Quiet);
        // Every optional sensor drops out at once.
        alloc.update_telemetry(TelemetrySnapshot {
            taken_ms: 5_000,
            ..Default::default()
        });
        let st = alloc.status();
        assert_eq!(st.cpu_temp_label, "saknar mätvärde");
        assert_eq!(st.gpu_temp_label, "saknar mätvärde");
        // Budget enforcement still works cleanly despite missing sensors.
        assert!(matches!(
            alloc.request("t1", "dev", JobClass::LocalModel, "model", 5_100),
            AcquireOutcome::Granted(_)
        ));
        assert!(matches!(
            alloc.request("t2", "dev", JobClass::Indexing, "index", 5_110),
            AcquireOutcome::Queued { .. }
        ));
    }

    #[test]
    fn external_cargo_guard_counts_as_heavy_slot_and_history_rotates() {
        let mut alloc = ResourceAllocator::new(ResourceMode::Quiet);
        let mut s = calm_telemetry(1_000);
        s.external_cargo_guard_held = true;
        alloc.update_telemetry(s);

        // External PowerShell cargo-guard.ps1 holds Global\CargoBuildGuard -> blocks a second heavy job.
        assert!(matches!(
            alloc.request("t1", "voice", JobClass::LocalModel, "model", 1_100),
            AcquireOutcome::Queued { .. }
        ));

        // When external cargo guard releases, the queued job is promoted automatically.
        let promoted = alloc.update_telemetry(calm_telemetry(2_000));
        assert_eq!(promoted.len(), 1);
        assert_eq!(promoted[0].class, JobClass::LocalModel);

        // Bounded history rotation check.
        for i in 0..(MAX_HISTORY + 100) {
            alloc.record("tick", format!("event {i}"), 3_000 + i as i64);
        }
        assert_eq!(alloc.history().len(), MAX_HISTORY);
    }

    #[cfg(windows)]
    #[test]
    fn windows_job_object_attaches_own_child_and_verifies_limits_after_recreate() {
        assert_eq!(ResourceMode::default(), ResourceMode::Balanced, "default mode must be Balanserat");

        let mut job = ProcessJob::create_for_mode(ResourceMode::Quiet).unwrap();
        let v = job.verify_active();
        assert!(v.active);
        assert!(!v.kill_on_close, "KILL_ON_JOB_CLOSE must stay off so crashes never kill in-flight merges");
        assert!(v.below_normal_priority);
        assert_eq!(v.cpu_cap_pct, 45);

        // Spawn a short-lived benign child owned by this test and assign it to the Job Object.
        let mut child = std::process::Command::new("cmd")
            .args(["/C", "ping -n 4 127.0.0.1 >nul"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        job.assign_pid(child.id()).unwrap();
        let v2 = job.verify_active();
        assert!(v2.active);
        assert!(v2.active_processes >= 1, "assigned child must appear in Job Object accounting");

        // Dynamic mode update raises CPU rate cap on the live Job Object, and pause throttling drops it.
        job.update_mode(ResourceMode::Balanced).unwrap();
        assert_eq!(job.verify_active().cpu_cap_pct, 70);
        job.set_cpu_cap_pct(PAUSED_CPU_CAP_PCT).unwrap();
        assert_eq!(job.verify_active().cpu_cap_pct, PAUSED_CPU_CAP_PCT);

        let _ = child.kill();
        let _ = child.wait();
        drop(job);

        // Simulate restart: recreate Job Object from persisted mode and verify limits stay active.
        let reopened = ProcessJob::create_for_mode(ResourceMode::Quiet).unwrap();
        let vr = reopened.verify_active();
        assert!(vr.active && !vr.kill_on_close && vr.below_normal_priority && vr.cpu_cap_pct == 45);
    }

    #[test]
    fn unclaimed_promoted_lease_expires_and_promotes_next_queued_job() {
        let mut alloc = ResourceAllocator::new(ResourceMode::Balanced); // max_heavy = 1
        alloc.update_telemetry(calm_telemetry(1_000));

        // First heavy job holds the single heavy slot.
        let first = match alloc.request("t1", "dev1", JobClass::CompileLink, "build 1", 1_000) {
            AcquireOutcome::Granted(l) => l,
            other => panic!("expected granted, got {other:?}"),
        };
        // Two more heavy jobs queue behind it.
        assert!(matches!(
            alloc.request("t1", "dev2", JobClass::Tests, "test 2", 1_100),
            AcquireOutcome::Queued { .. }
        ));
        assert!(matches!(
            alloc.request("t2", "voice", JobClass::LocalModel, "model 3", 1_200),
            AcquireOutcome::Queued { .. }
        ));

        // Releasing first promotes dev2 into `unclaimed` at t=2_000.
        let promoted = alloc.release(&first.id, 2_000);
        assert_eq!(promoted.len(), 1);
        assert_eq!(promoted[0].member, "dev2");
        assert_eq!(alloc.status().active.len(), 1);
        assert_eq!(alloc.status().queued.len(), 1);

        // Before TTL (t=30_000), dev2's promoted slot is still reserved.
        assert!(alloc.expire_unclaimed(30_000).is_empty());
        assert_eq!(alloc.status().active.len(), 1);
        assert_eq!(alloc.status().active[0].member, "dev2");

        // Once TTL elapses (t=2_000 + UNCLAIMED_LEASE_TTL_MS), the phantom lease expires
        // and the next queued heavy job (the local model) is promoted automatically!
        let next = alloc.expire_unclaimed(2_000 + UNCLAIMED_LEASE_TTL_MS);
        assert_eq!(next.len(), 1, "expired unclaimed slot must promote next queued job");
        assert_eq!(next[0].member, "voice");
        assert_eq!(next[0].class, JobClass::LocalModel);
        assert_eq!(alloc.status().active.len(), 1);
        assert_eq!(alloc.status().active[0].member, "voice");
        assert!(alloc.status().queued.is_empty());

        // Also verify Chat has no upper cap (reserved_chat is a guaranteed minimum, never a limit).
        for i in 0..10 {
            assert!(matches!(
                alloc.request(format!("team-{i}"), "lead", JobClass::Chat, "chat", 70_000 + i),
                AcquireOutcome::Granted(_)
            ));
        }
    }
}
