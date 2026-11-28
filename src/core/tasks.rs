use serde::Serialize;
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Power::{
    SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, SetPriorityClass, BELOW_NORMAL_PRIORITY_CLASS,
    NORMAL_PRIORITY_CLASS, PROCESS_SET_INFORMATION,
};
use windows::Win32::UI::Shell::{
    SHEmptyRecycleBinW, SHQueryRecycleBinW, SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI,
    SHERB_NOSOUND, SHQUERYRBINFO,
};

use crate::core::cleaner::{
    clean_directories_parallel_with_progress, clean_matching_files_parallel,
    default_personal_scan_roots, scan_personal_files_parallel,
};
use crate::core::safety::SafeWhitelist;
use crate::eta::{format_eta_vs_actual_line, MIN_STAGE_SEC};
use crate::hardware::nvme::{
    scan_all_disks_smart_localized, select_primary_ssd, DiskSmartSummary,
};
use crate::hardware::telemetry::{
    collect_system_specs_localized, get_fixed_ntfs_drives, inspect_minidumps, is_process_elevated,
    SpecsThermalContext, SystemSpecs,
};
use crate::i18n::{
    corrupt_reason_label, fmt_custom_profile_label, fmt_timeout_msg, log_level_tag, profile_short,
    Language, LogMessage, StageId,
};
use crate::metrics::{
    current_time_hms, current_timestamp_compact, current_timestamp_display, current_timestamp_iso,
    deduplicate_and_rotate_reg_backup, AppPaths, OperationalWarnCode, OperationalWarningRecord,
    PersistedCorruptFile, RegBackupOutcome, MAX_PERSISTED_CORRUPT_PATHS, MAX_REG_BACKUPS_KEEP,
};
use crate::APP_VERSION;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Perfiles progresivos de limpieza para Windows 11 (v1.0.0):
/// - `Basico`: estrictamente ligero y riesgo cero (solo T01 temporales de usuario + T02 cachés ligeras).
/// - `Estandar`: mantenimiento habitual completo y seguro (T01..T06 + T08: incluye temporales de sistema,
///   cachés seguras Windows, Papelera/DNS, caché Windows Update, TRIM/SMART y comprobación NTFS/Firewall).
/// - `Profundo`: mantenimiento integral (T01..T12: añade respaldo Registro, DISM, WinSxS, SFC/WMI y escáner personal).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Basico,
    Estandar,
    Profundo,
}

impl Profile {
    pub fn default_tasks(self) -> [bool; 12] {
        match self {
            Profile::Basico => [
                true, true, false, false, false, false, false, false, false, false, false, false,
            ],
            Profile::Estandar => [
                true, true, true, true, true, true, false, true, false, false, false, false,
            ],
            Profile::Profundo => [true; 12],
        }
    }
}

pub const TASK_KEYS: [&str; 12] = [
    "T01", "T02", "T03", "T04", "T05", "T06", "T07", "T08", "T09", "T10", "T11", "T12",
];

/// Determina automáticamente si la configuración seleccionada incluye acciones profundas o de riesgo
/// (perfil Profundo o tareas avanzadas de sistema: T09 DISM, T10 WinSxS, T11 SFC/WMI/Winsock).
/// En modo simulación nunca exige confirmación.
pub fn requires_risk_confirmation(
    profile: Profile,
    tasks: &[bool; 12],
    simulation_mode: bool,
) -> bool {
    if simulation_mode {
        return false;
    }
    profile == Profile::Profundo || tasks[8] || tasks[9] || tasks[10]
}

/// Ajusta la clase de prioridad del proceso actual para modo segundo plano (`BELOW_NORMAL`)
/// o primer plano (`NORMAL`).
pub fn set_current_process_background_priority(background: bool) {
    let class = if background {
        BELOW_NORMAL_PRIORITY_CLASS
    } else {
        NORMAL_PRIORITY_CLASS
    };
    unsafe {
        let _ = SetPriorityClass(GetCurrentProcess(), class);
    }
}

fn set_child_process_priority(pid: u32, background: bool) {
    let class = if background {
        BELOW_NORMAL_PRIORITY_CLASS
    } else {
        NORMAL_PRIORITY_CLASS
    };
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SET_INFORMATION, false, pid) {
            let _ = SetPriorityClass(h, class);
            let _ = CloseHandle(h);
        }
    }
}

/// Consulta de solo lectura (sin borrar) el número de elementos y bytes en la Papelera de reciclaje.
fn query_recycle_bin_stats() -> (u64, u64) {
    let mut info = SHQUERYRBINFO {
        cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
        i64Size: 0,
        i64NumItems: 0,
    };
    let res = unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut info) };
    if res.is_ok() {
        (info.i64NumItems.max(0) as u64, info.i64Size.max(0) as u64)
    } else {
        (0, 0)
    }
}

/// Vacía la Papelera de reciclaje de forma silenciosa mediante API Win32 nativa (`SHEmptyRecycleBinW`).
fn empty_recycle_bin_silent() -> Result<(), String> {
    let flags = SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND;
    unsafe { SHEmptyRecycleBinW(HWND::default(), PCWSTR::null(), flags) }
        .map_err(|e| e.message())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Ok,
    Warn,
    Error,
    Section,
}

#[derive(Debug, Clone)]
pub enum JobKind {
    Maintenance {
        profile: Profile,
        tasks: [bool; 12],
    },
    GeneralOpt,
}

#[derive(Debug, Clone)]
pub struct JobConfig {
    pub kind: JobKind,
    pub simulation_mode: bool,
    pub verbose: bool,
    pub cpu_load_pct: f32,
    pub initial_eta_sec: f64,
    pub thermal_ctx: SpecsThermalContext,
    pub integrity_exclude_dirs: Vec<String>,
    pub lang: Language,
    pub paths: AppPaths,
}

#[derive(Debug, Clone)]
pub struct RunMetricsUpdate {
    pub timestamp: String,
    pub mode: String,
    pub profile_label: String,
    pub selected_tasks: Option<usize>,
    pub total_profile_tasks: Option<usize>,
    pub initial_eta_sec: f64,
    pub actual_sec: f64,
    pub errors: i32,
    pub operational_warnings: Vec<OperationalWarningRecord>,
    pub dirty_ntfs_volumes: Vec<String>,
    pub firewall_service_ok: Option<bool>,
    pub corrupt_files_count: i32,
    pub corrupt_file_paths: Vec<PersistedCorruptFile>,
    pub ran_t11_counters: bool,
}

#[derive(Debug, Clone)]
pub enum RunOutcome {
    Completed {
        had_errors: bool,
        elapsed_label: String,
        report_path: Option<PathBuf>,
        metrics_update: Box<RunMetricsUpdate>,
        primary_ssd: Box<Option<DiskSmartSummary>>,
        specs: Box<SystemSpecs>,
    },
    Cancelled {
        elapsed_label: String,
    },
}

#[derive(Debug, Clone)]
pub enum WorkerEvent {
    Log {
        ts: String,
        level: LogLevel,
        message: LogMessage,
    },
    StageBegin {
        stage: StageId,
        step_idx: usize,
        total_steps: usize,
    },
    StageSubProgress {
        tool: String,
        fraction_01: f64,
        display: String,
    },
    StageComplete {
        key: String,
        actual_sec: f64,
    },
    HasError,
    Finished(Box<RunOutcome>),
}

#[derive(Debug, Serialize)]
struct JournalEntry {
    timestamp: String,
    version: String,
    perfil: String,
    modo: String,
    tarea: String,
    estado: String,
    detalle: String,
    reversible: String,
}

struct SleepGuard;
impl SleepGuard {
    fn acquire() -> Self {
        unsafe {
            let _ = SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED);
        }
        Self
    }
}
impl Drop for SleepGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = SetThreadExecutionState(ES_CONTINUOUS);
        }
    }
}

struct ProcessPriorityGuard;
impl ProcessPriorityGuard {
    fn acquire(background: bool) -> Self {
        set_current_process_background_priority(background);
        Self
    }
}
impl Drop for ProcessPriorityGuard {
    fn drop(&mut self) {
        set_current_process_background_priority(false);
    }
}

enum ChildOutcome {
    Exited { code: i32, output: String },
    Cancelled,
    Failed(String),
}

struct RunContext<'a> {
    cfg: &'a JobConfig,
    tx: &'a Sender<WorkerEvent>,
    cancel: &'a AtomicBool,
    background_mode: &'a AtomicBool,
    is_admin: bool,
    started_at: Instant,
    timeline: Vec<String>,
    task_results: Vec<String>,
    journal: Vec<JournalEntry>,
    task_durations: HashMap<String, f64>,
    error_count: i32,
    operational_warnings: Vec<OperationalWarningRecord>,
    dirty_ntfs_volumes: Vec<String>,
    firewall_service_ok: Option<bool>,
    profile_name: String,
}

impl<'a> RunContext<'a> {
    fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn en(&self) -> bool {
        self.cfg.lang == Language::En
    }

    fn log(&mut self, level: LogLevel, message: LogMessage) {
        let ts = current_time_hms();
        let tag = log_level_tag(self.cfg.lang, level);
        if level == LogLevel::Error {
            self.error_count += 1;
            let _ = self.tx.send(WorkerEvent::HasError);
        }
        let text = message.render(self.cfg.lang);
        self.timeline.push(format!("[{ts}] [{tag}] {text}"));
        let _ = self.tx.send(WorkerEvent::Log { ts, level, message });
    }

    fn push_operational_warning(
        &mut self,
        code: OperationalWarnCode,
        stage: &str,
        detail: impl Into<String>,
    ) {
        self.operational_warnings.push(OperationalWarningRecord {
            code,
            stage: stage.to_string(),
            detail: detail.into(),
        });
    }

    fn emit_sub_progress(&self, tool: &str, fraction_01: f64, display: String) {
        let _ = self.tx.send(WorkerEvent::StageSubProgress {
            tool: tool.to_string(),
            fraction_01: fraction_01.clamp(0.0, 0.99),
            display,
        });
    }

    fn log_verbose(&mut self, message: LogMessage) {
        if self.cfg.verbose {
            self.log(LogLevel::Info, message);
        }
    }

    fn add_result(&mut self, task: &str, status: &str, detail: &str, reversible: &str) {
        self.task_results
            .push(format!("{task:<34} | {status:<10} | {detail}"));
        self.journal.push(JournalEntry {
            timestamp: current_timestamp_iso(),
            version: APP_VERSION.to_string(),
            perfil: self.profile_name.clone(),
            modo: if self.cfg.simulation_mode {
                if self.en() { "Simulated" } else { "Simulado" }.to_string()
            } else {
                if self.en() { "Standard" } else { "Estándar" }.to_string()
            },
            tarea: task.to_string(),
            estado: status.to_string(),
            detalle: detail.to_string(),
            reversible: reversible.to_string(),
        });
    }

    fn begin_stage(&self, stage: StageId, step_idx: usize, total_steps: usize) -> Instant {
        let _ = self.tx.send(WorkerEvent::StageBegin {
            stage,
            step_idx,
            total_steps,
        });
        Instant::now()
    }

    fn complete_stage(&mut self, stage: StageId, stage_start: Instant) {
        let sec = stage_start.elapsed().as_secs_f64().max(MIN_STAGE_SEC);
        let key = stage.key().to_string();
        self.task_durations.insert(key.clone(), sec);
        let _ = self.tx.send(WorkerEvent::StageComplete {
            key,
            actual_sec: sec,
        });
    }
}

pub fn format_duration_short(d: Duration) -> String {
    let secs = d.as_secs_f64();
    if secs < 1.0 {
        return "<1s".to_string();
    }
    let total = d.as_secs();
    let mins = total / 60;
    let rem_s = total % 60;
    format!("{mins:02}:{rem_s:02}")
}

fn sys_tool(name: &str) -> PathBuf {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".to_string());
    let candidate = PathBuf::from(&windir).join("System32").join(name);
    if candidate.is_file() {
        candidate
    } else {
        PathBuf::from(name)
    }
}

fn kill_process_tree(pid: u32) {
    let tk = sys_tool("taskkill.exe");
    let _ = Command::new(tk)
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
}

fn parse_live_percent(line: &str) -> Option<f64> {
    let pct_idx = line.find('%')?;
    let prefix = &line[..pct_idx];
    let mut start = prefix.len();
    for (i, ch) in prefix.char_indices().rev() {
        if ch.is_ascii_digit() || ch == '.' || ch == ',' {
            start = i;
        } else {
            break;
        }
    }
    let num_str = prefix[start..].replace(',', ".");
    let val: f64 = num_str.parse().ok()?;
    if (0.0..=100.0).contains(&val) {
        Some(val)
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn run_child_tool(
    exe: &Path,
    args: &[&str],
    timeout_sec: u64,
    stream_pct: bool,
    tx: &Sender<WorkerEvent>,
    cancel: &AtomicBool,
    background_mode: &AtomicBool,
    lang: Language,
) -> ChildOutcome {
    if cancel.load(Ordering::Relaxed) {
        return ChildOutcome::Cancelled;
    }
    let tool_name = exe
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "tool".to_string());

    let mut child = match Command::new(exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return ChildOutcome::Failed(e.to_string()),
    };

    let pid = child.id();
    let mut last_bg = background_mode.load(Ordering::Relaxed);
    if last_bg {
        set_child_process_priority(pid, true);
    }
    let collected = Arc::new(Mutex::new(String::new()));

    let stdout_handle = child.stdout.take().map(|out| {
        let buf_ref = Arc::clone(&collected);
        let tx_clone = tx.clone();
        let tname = tool_name.clone();
        std::thread::spawn(move || {
            let reader = BufReader::new(out);
            for line in reader.lines().map_while(Result::ok) {
                let clean = line.replace('\0', "").trim().to_string();
                if clean.is_empty() {
                    continue;
                }
                if stream_pct {
                    if let Some(pct) = parse_live_percent(&clean) {
                        let _ = tx_clone.send(WorkerEvent::StageSubProgress {
                            tool: tname.clone(),
                            fraction_01: (pct / 100.0).clamp(0.0, 0.99),
                            display: format!("{pct:.0}%"),
                        });
                    }
                }
                if let Ok(mut guard) = buf_ref.lock() {
                    if guard.len() < 16_384 {
                        guard.push_str(&clean);
                        guard.push('\n');
                    }
                }
            }
        })
    });

    let stderr_handle = child.stderr.take().map(|err| {
        let buf_ref = Arc::clone(&collected);
        std::thread::spawn(move || {
            let reader = BufReader::new(err);
            for line in reader.lines().map_while(Result::ok) {
                let clean = line.replace('\0', "").trim().to_string();
                if clean.is_empty() {
                    continue;
                }
                if let Ok(mut guard) = buf_ref.lock() {
                    if guard.len() < 16_384 {
                        guard.push_str(&clean);
                        guard.push('\n');
                    }
                }
            }
        })
    });

    let deadline = Instant::now() + Duration::from_secs(timeout_sec);
    let mut exit_code: Option<i32> = None;

    loop {
        if cancel.load(Ordering::Relaxed) {
            kill_process_tree(pid);
            let _ = child.kill();
            let _ = child.wait();
            if let Some(h) = stdout_handle {
                let _ = h.join();
            }
            if let Some(h) = stderr_handle {
                let _ = h.join();
            }
            return ChildOutcome::Cancelled;
        }
        let cur_bg = background_mode.load(Ordering::Relaxed);
        if cur_bg != last_bg {
            last_bg = cur_bg;
            set_current_process_background_priority(cur_bg);
            set_child_process_priority(pid, cur_bg);
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                exit_code = Some(status.code().unwrap_or(-1));
                break;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    kill_process_tree(pid);
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                std::thread::sleep(Duration::from_millis(45));
            }
            Err(e) => {
                return ChildOutcome::Failed(e.to_string());
            }
        }
    }

    if let Some(h) = stdout_handle {
        let _ = h.join();
    }
    if let Some(h) = stderr_handle {
        let _ = h.join();
    }
    let output = collected.lock().map(|g| g.clone()).unwrap_or_default();

    match exit_code {
        Some(code) => ChildOutcome::Exited { code, output },
        None => ChildOutcome::Exited {
            code: -2,
            output: format!("{}\n{output}", fmt_timeout_msg(lang, timeout_sec)),
        },
    }
}

fn sc_service_action(
    action: &str,
    service: &str,
    tx: &Sender<WorkerEvent>,
    cancel: &AtomicBool,
    background_mode: &AtomicBool,
    lang: Language,
) {
    let sc = sys_tool("sc.exe");
    let _ = run_child_tool(
        &sc,
        &[action, service],
        20,
        false,
        tx,
        cancel,
        background_mode,
        lang,
    );
}

fn save_journal_entries(path: &Path, new_entries: &[JournalEntry]) {
    if new_entries.is_empty() {
        return;
    }
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut existing: Vec<serde_json::Value> = fs::read_to_string(path)
        .ok()
        .and_then(|raw| {
            serde_json::from_str::<Vec<serde_json::Value>>(raw.trim_start_matches('\u{feff}')).ok()
        })
        .unwrap_or_default();

    for e in new_entries {
        if let Ok(v) = serde_json::to_value(e) {
            existing.push(v);
        }
    }
    if existing.len() > 250 {
        let drain_n = existing.len() - 250;
        existing.drain(0..drain_n);
    }
    if let Ok(json) = serde_json::to_string_pretty(&existing) {
        let _ = fs::write(path, json);
    }
}

/// Punto de entrada del hilo de trabajo en segundo plano.
/// Devuelve la etiqueta honesta del perfil ejecutado (`Básico`/`Estándar`/`Profundo` si coincide
/// exactamente con el perfil completo, o `Personalizado (N/12)` / `Custom (N/12)` si es un subconjunto).
pub fn resolve_maintenance_profile_label(
    lang: Language,
    profile: Profile,
    tasks: &[bool; 12],
) -> (String, bool, usize) {
    let selected = tasks.iter().filter(|&&b| b).count();
    let is_custom = *tasks != profile.default_tasks();
    let label = if is_custom {
        fmt_custom_profile_label(lang, selected, 12)
    } else {
        profile_short(lang, profile).to_string()
    };
    (label, is_custom, selected)
}

pub fn execute_job(
    cfg: JobConfig,
    tx: Sender<WorkerEvent>,
    cancel: Arc<AtomicBool>,
    background_mode: Arc<AtomicBool>,
) {
    let _sleep_guard = SleepGuard::acquire();
    let _priority_guard = ProcessPriorityGuard::acquire(background_mode.load(Ordering::Relaxed));
    let is_admin = is_process_elevated();
    let profile_name = match &cfg.kind {
        JobKind::Maintenance { profile, tasks } => {
            resolve_maintenance_profile_label(cfg.lang, *profile, tasks).0
        }
        JobKind::GeneralOpt => {
            if cfg.lang == Language::En {
                "GeneralOptimization".to_string()
            } else {
                "OptimizacionGeneral".to_string()
            }
        }
    };

    let mut ctx = RunContext {
        cfg: &cfg,
        tx: &tx,
        cancel: &cancel,
        background_mode: &background_mode,
        is_admin,
        started_at: Instant::now(),
        timeline: Vec::new(),
        task_results: Vec::new(),
        journal: Vec::new(),
        task_durations: HashMap::new(),
        error_count: 0,
        operational_warnings: Vec::new(),
        dirty_ntfs_volumes: Vec::new(),
        firewall_service_ok: None,
        profile_name,
    };

    let _ = fs::create_dir_all(&cfg.paths.logs_dir);

    let outcome = match cfg.kind {
        JobKind::Maintenance { profile, tasks } => run_maintenance(&mut ctx, profile, tasks),
        JobKind::GeneralOpt => run_general_optimization(&mut ctx),
    };

    let _ = tx.send(WorkerEvent::Finished(Box::new(outcome)));
}

fn cancelled_outcome(ctx: &mut RunContext<'_>) -> RunOutcome {
    let elapsed = format_duration_short(ctx.started_at.elapsed());
    ctx.log(
        LogLevel::Warn,
        LogMessage::Cancelled {
            elapsed: elapsed.clone(),
        },
    );
    RunOutcome::Cancelled {
        elapsed_label: elapsed,
    }
}

fn run_maintenance(ctx: &mut RunContext<'_>, profile: Profile, tasks: [bool; 12]) -> RunOutcome {
    let en = ctx.en();
    let (resolved_label, is_custom, total_steps) =
        resolve_maintenance_profile_label(ctx.cfg.lang, profile, &tasks);
    let mut step_cursor: usize = 0;

    if is_custom {
        ctx.log(
            LogLevel::Section,
            LogMessage::MaintenanceStartCustom {
                version: APP_VERSION,
                profile_label: resolved_label.clone(),
                simulation: ctx.cfg.simulation_mode,
            },
        );
    } else {
        ctx.log(
            LogLevel::Section,
            LogMessage::MaintenanceStart {
                version: APP_VERSION,
                profile,
                simulation: ctx.cfg.simulation_mode,
            },
        );
    }

    let mut smart_lines: Vec<String> = Vec::new();
    let mut primary_ssd: Option<DiskSmartSummary> = None;
    let mut corrupt_count: i32 = -1;
    let mut corrupt_paths: Vec<PersistedCorruptFile> = Vec::new();

    let status_sim = if en { "SIMULATED" } else { "SIMULADO" };
    let status_skip = if en { "SKIPPED" } else { "OMITIDO" };
    let no_admin_txt = if en {
        "No Admin privileges"
    } else {
        "Sin permisos Admin"
    };

    // =========================================================================
    // T01: Temporales de usuario (%TEMP%, %LOCALAPPDATA%\Temp >12h) [Básico+]
    // =========================================================================
    if tasks[0] {
        step_cursor += 1;
        let st = ctx.begin_stage(StageId::T01, step_cursor, total_steps);
        ctx.log(
            LogLevel::Section,
            LogMessage::Section {
                stage: StageId::T01,
                step_idx: step_cursor,
                total_steps,
            },
        );
        let wl = SafeWhitelist::user_temp_whitelist();
        ctx.log_verbose(LogMessage::T01VerboseRoots {
            count: wl.roots().len(),
        });
        let tx_prog = ctx.tx.clone();
        let cb = move |f: f64| {
            let _ = tx_prog.send(WorkerEvent::StageSubProgress {
                tool: String::new(),
                fraction_01: f,
                display: String::new(),
            });
        };
        let stats = clean_directories_parallel_with_progress(
            &wl,
            12,
            ctx.cfg.simulation_mode,
            ctx.cfg.cpu_load_pct,
            ctx.cancel,
            ctx.background_mode,
            Some(&cb),
        );
        if stats.cancelled {
            return cancelled_outcome(ctx);
        }
        let mb = (stats.bytes_total as f64) / 1_048_576.0;
        if ctx.cfg.simulation_mode {
            ctx.log(
                LogLevel::Info,
                LogMessage::T01Sim {
                    files: stats.affected_files,
                    mb,
                    skipped: stats.skipped_protected_or_recent,
                },
            );
            ctx.add_result(
                "01_User_Temp",
                status_sim,
                &format!("{} ({mb:.2} MB)", stats.affected_files),
                status_sim,
            );
        } else {
            ctx.log(
                LogLevel::Ok,
                LogMessage::T01Ok {
                    files: stats.affected_files,
                    dirs: stats.affected_dirs,
                    mb,
                    skipped: stats.skipped_protected_or_recent,
                },
            );
            ctx.add_result(
                "01_User_Temp",
                "OK",
                &format!("{} ({mb:.2} MB)", stats.affected_files),
                "No (>12h)",
            );
        }
        ctx.complete_stage(StageId::T01, st);
    }
    if ctx.is_cancelled() {
        return cancelled_outcome(ctx);
    }

    // =========================================================================
    // T02: Cachés ligeras de usuario (miniaturas, INetCache, TempState UWP) [Básico+]
    // =========================================================================
    if tasks[1] {
        step_cursor += 1;
        let st = ctx.begin_stage(StageId::T02, step_cursor, total_steps);
        ctx.log(
            LogLevel::Section,
            LogMessage::Section {
                stage: StageId::T02,
                step_idx: step_cursor,
                total_steps,
            },
        );
        let user_cache_wl = SafeWhitelist::user_light_cache_whitelist();
        let mut total_files = 0usize;
        let mut total_dirs = 0usize;
        let mut total_bytes = 0u64;
        let mut total_skipped = 0usize;
        let mut total_locked = 0usize;

        if let Ok(la) = std::env::var("LOCALAPPDATA") {
            let exp_dir = PathBuf::from(la).join("Microsoft\\Windows\\Explorer");
            let s_thumb = clean_matching_files_parallel(
                &exp_dir,
                &["thumbcache_", "iconcache_"],
                ".db",
                &user_cache_wl,
                ctx.cfg.simulation_mode,
                ctx.cancel,
                ctx.background_mode,
            );
            if s_thumb.cancelled {
                return cancelled_outcome(ctx);
            }
            total_files += s_thumb.affected_files;
            total_bytes += s_thumb.bytes_total;
            total_locked += s_thumb.skipped_locked;
        }

        let dir_roots: Vec<PathBuf> = user_cache_wl
            .roots()
            .iter()
            .filter(|r| {
                !r.to_string_lossy()
                    .to_ascii_lowercase()
                    .ends_with("\\explorer")
            })
            .cloned()
            .collect();
        let dir_wl = SafeWhitelist::from_roots(&dir_roots);
        let tx_prog = ctx.tx.clone();
        let cb = move |f: f64| {
            let _ = tx_prog.send(WorkerEvent::StageSubProgress {
                tool: String::new(),
                fraction_01: f,
                display: String::new(),
            });
        };
        let s_dirs = clean_directories_parallel_with_progress(
            &dir_wl,
            24,
            ctx.cfg.simulation_mode,
            ctx.cfg.cpu_load_pct,
            ctx.cancel,
            ctx.background_mode,
            Some(&cb),
        );
        if s_dirs.cancelled {
            return cancelled_outcome(ctx);
        }
        total_files += s_dirs.affected_files;
        total_dirs += s_dirs.affected_dirs;
        total_bytes += s_dirs.bytes_total;
        total_skipped += s_dirs.skipped_protected_or_recent;
        total_locked += s_dirs.skipped_locked;

        let mb = (total_bytes as f64) / 1_048_576.0;
        if ctx.cfg.simulation_mode {
            ctx.log(
                LogLevel::Info,
                LogMessage::T02Sim {
                    files: total_files,
                    mb,
                    skipped: total_skipped,
                },
            );
            ctx.add_result(
                "02_User_Light_Caches",
                status_sim,
                &format!("{total_files} ({mb:.2} MB)"),
                "Auto",
            );
        } else {
            ctx.log(
                LogLevel::Ok,
                LogMessage::T02Ok {
                    files: total_files,
                    dirs: total_dirs,
                    mb,
                    skipped: total_skipped,
                    locked: total_locked,
                },
            );
            ctx.add_result(
                "02_User_Light_Caches",
                "OK",
                &format!("{total_files} ({mb:.2} MB)"),
                "Auto",
            );
        }
        ctx.complete_stage(StageId::T02, st);
    }
    if ctx.is_cancelled() {
        return cancelled_outcome(ctx);
    }

    // =========================================================================
    // T03: Temporales de sistema (%WINDIR%\Temp) y cachés seguras Windows [Estándar+]
    // =========================================================================
    if tasks[2] {
        step_cursor += 1;
        let st = ctx.begin_stage(StageId::T03, step_cursor, total_steps);
        ctx.log(
            LogLevel::Section,
            LogMessage::Section {
                stage: StageId::T03,
                step_idx: step_cursor,
                total_steps,
            },
        );
        let sys_temp_wl = SafeWhitelist::system_temp_whitelist();
        let tx_p1 = ctx.tx.clone();
        let cb1 = move |f: f64| {
            let _ = tx_p1.send(WorkerEvent::StageSubProgress {
                tool: String::new(),
                fraction_01: f * 0.5,
                display: String::new(),
            });
        };
        let s1 = clean_directories_parallel_with_progress(
            &sys_temp_wl,
            12,
            ctx.cfg.simulation_mode,
            ctx.cfg.cpu_load_pct,
            ctx.cancel,
            ctx.background_mode,
            Some(&cb1),
        );
        if s1.cancelled {
            return cancelled_outcome(ctx);
        }
        let sys_cache_wl = SafeWhitelist::system_safe_cache_whitelist();
        let tx_p2 = ctx.tx.clone();
        let cb2 = move |f: f64| {
            let _ = tx_p2.send(WorkerEvent::StageSubProgress {
                tool: String::new(),
                fraction_01: 0.5 + f * 0.5,
                display: String::new(),
            });
        };
        let s2 = clean_directories_parallel_with_progress(
            &sys_cache_wl,
            24,
            ctx.cfg.simulation_mode,
            ctx.cfg.cpu_load_pct,
            ctx.cancel,
            ctx.background_mode,
            Some(&cb2),
        );
        if s2.cancelled {
            return cancelled_outcome(ctx);
        }

        let files = s1.affected_files + s2.affected_files;
        let dirs = s1.affected_dirs + s2.affected_dirs;
        let bytes = s1.bytes_total + s2.bytes_total;
        let skipped = s1.skipped_protected_or_recent + s2.skipped_protected_or_recent;
        let mb = (bytes as f64) / 1_048_576.0;

        if ctx.cfg.simulation_mode {
            ctx.log(LogLevel::Info, LogMessage::T03Sim { files, mb, skipped });
            ctx.add_result(
                "03_System_Temp_Caches",
                status_sim,
                &format!("{files} ({mb:.2} MB)"),
                status_sim,
            );
        } else {
            ctx.log(
                LogLevel::Ok,
                LogMessage::T03Ok {
                    files,
                    dirs,
                    mb,
                    skipped,
                },
            );
            ctx.add_result(
                "03_System_Temp_Caches",
                "OK",
                &format!("{files} ({mb:.2} MB)"),
                "No (>12h/24h)",
            );
        }
        ctx.complete_stage(StageId::T03, st);
    }
    if ctx.is_cancelled() {
        return cancelled_outcome(ctx);
    }

    // =========================================================================
    // T04: Papelera de reciclaje y caché DNS [Estándar+]
    // =========================================================================
    if tasks[3] {
        step_cursor += 1;
        let st = ctx.begin_stage(StageId::T04, step_cursor, total_steps);
        ctx.log(
            LogLevel::Section,
            LogMessage::Section {
                stage: StageId::T04,
                step_idx: step_cursor,
                total_steps,
            },
        );
        let (bin_items, bin_bytes) = query_recycle_bin_stats();
        let bin_mb = (bin_bytes as f64) / 1_048_576.0;
        if ctx.cfg.simulation_mode {
            ctx.log(LogLevel::Info, LogMessage::T04Sim { bin_items, bin_mb });
            ctx.add_result(
                "04_RecycleBin_DNS",
                status_sim,
                &format!("{bin_items} ({bin_mb:.2} MB) + DNS"),
                status_sim,
            );
        } else {
            let bin_err = if bin_items > 0 || bin_bytes > 0 {
                empty_recycle_bin_silent().err()
            } else {
                None
            };
            if ctx.is_cancelled() {
                return cancelled_outcome(ctx);
            }
            let ipcfg = sys_tool("ipconfig.exe");
            let dns_warn = match run_child_tool(
                &ipcfg,
                &["/flushdns"],
                25,
                false,
                ctx.tx,
                ctx.cancel,
                ctx.background_mode,
                ctx.cfg.lang,
            ) {
                ChildOutcome::Cancelled => return cancelled_outcome(ctx),
                ChildOutcome::Exited { code: 0, .. } => None,
                ChildOutcome::Exited { code, .. } => Some(format!("ipconfig /flushdns code={code}")),
                ChildOutcome::Failed(e) => Some(e),
            };
            if let Some(ref derr) = dns_warn {
                ctx.log(LogLevel::Warn, LogMessage::T04DnsWarn { err: derr.clone() });
                ctx.push_operational_warning(
                    OperationalWarnCode::T04DnsFlushWarn,
                    "T04",
                    derr.clone(),
                );
            }
            match bin_err {
                Some(err) => {
                    ctx.log(LogLevel::Warn, LogMessage::T04BinWarn { err: err.clone() });
                    ctx.push_operational_warning(
                        OperationalWarnCode::T04RecycleBinWarn,
                        "T04",
                        err.clone(),
                    );
                    ctx.add_result("04_RecycleBin_DNS", "WARN", &err, "No");
                }
                None if dns_warn.is_some() => {
                    let derr = dns_warn.unwrap_or_default();
                    ctx.add_result("04_RecycleBin_DNS", "WARN", &derr, "No");
                }
                None if bin_items == 0 && bin_bytes == 0 => {
                    ctx.log(LogLevel::Ok, LogMessage::T04BinEmptyDnsOk);
                    ctx.add_result("04_RecycleBin_DNS", "OK", "0 (0.00 MB) + DNS", "No");
                }
                None => {
                    ctx.log(LogLevel::Ok, LogMessage::T04Ok { bin_items, bin_mb });
                    ctx.add_result(
                        "04_RecycleBin_DNS",
                        "OK",
                        &format!("{bin_items} ({bin_mb:.2} MB) + DNS"),
                        "No",
                    );
                }
            }
        }
        ctx.complete_stage(StageId::T04, st);
    }
    if ctx.is_cancelled() {
        return cancelled_outcome(ctx);
    }

    // =========================================================================
    // T05: Caché de Windows Update (SoftwareDistribution -> .bak) [Estándar+]
    // =========================================================================
    if tasks[4] {
        step_cursor += 1;
        let st = ctx.begin_stage(StageId::T05, step_cursor, total_steps);
        ctx.log(
            LogLevel::Section,
            LogMessage::Section {
                stage: StageId::T05,
                step_idx: step_cursor,
                total_steps,
            },
        );
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".to_string());
        let sd_path = PathBuf::from(&windir).join("SoftwareDistribution");
        let sd_mb = compute_dir_size_bytes(&sd_path, ctx.cancel) as f64 / 1_048_576.0;
        if ctx.is_cancelled() {
            return cancelled_outcome(ctx);
        }
        if ctx.cfg.simulation_mode {
            ctx.log(LogLevel::Info, LogMessage::T05Sim { mb: sd_mb });
            ctx.add_result(
                "05_WindowsUpdate_Cache",
                status_sim,
                &format!("{sd_mb:.1} MB"),
                ".bak",
            );
        } else if ctx.is_admin {
            for svc in ["wuauserv", "bits", "UsoSvc", "dosvc"] {
                sc_service_action(
                    "stop",
                    svc,
                    ctx.tx,
                    ctx.cancel,
                    ctx.background_mode,
                    ctx.cfg.lang,
                );
            }
            let ts_tag = current_timestamp_compact();
            let bak_path = PathBuf::from(&windir).join(format!("SoftwareDistribution.bak_{ts_tag}"));
            let renamed_ok =
                sd_path.is_dir() && fs::rename(&sd_path, &bak_path).is_ok() && bak_path.is_dir();
            for svc in ["bits", "wuauserv"] {
                sc_service_action(
                    "start",
                    svc,
                    ctx.tx,
                    ctx.cancel,
                    ctx.background_mode,
                    ctx.cfg.lang,
                );
            }
            if renamed_ok {
                ctx.log(
                    LogLevel::Ok,
                    LogMessage::T05Ok {
                        mb: sd_mb,
                        tag: ts_tag.clone(),
                    },
                );
                ctx.add_result(
                    "05_WindowsUpdate_Cache",
                    "OK",
                    &format!("{sd_mb:.1} MB -> .bak_{ts_tag}"),
                    ".bak",
                );
            } else {
                ctx.log(LogLevel::Warn, LogMessage::T05Locked);
                ctx.push_operational_warning(
                    OperationalWarnCode::T05SoftwareDistributionLocked,
                    "T05",
                    if en {
                        "SoftwareDistribution in use"
                    } else {
                        "SoftwareDistribution en uso"
                    },
                );
                ctx.add_result(
                    "05_WindowsUpdate_Cache",
                    "WARN",
                    if en { "In use" } else { "En uso" },
                    ".bak",
                );
            }
        } else {
            ctx.log(LogLevel::Warn, LogMessage::AdminRequiredSkipped);
            ctx.push_operational_warning(
                OperationalWarnCode::AdminRequiredSkipped,
                "T05",
                no_admin_txt,
            );
            ctx.add_result("05_WindowsUpdate_Cache", status_skip, no_admin_txt, "N/A");
        }
        ctx.complete_stage(StageId::T05, st);
    }
    if ctx.is_cancelled() {
        return cancelled_outcome(ctx);
    }

    // =========================================================================
    // T06: Optimización SSD (TRIM) y salud SMART NVMe [Estándar+]
    // =========================================================================
    if tasks[5] {
        step_cursor += 1;
        let st = ctx.begin_stage(StageId::T06, step_cursor, total_steps);
        ctx.log(
            LogLevel::Section,
            LogMessage::Section {
                stage: StageId::T06,
                step_idx: step_cursor,
                total_steps,
            },
        );
        let disks = scan_all_disks_smart_localized(ctx.cfg.lang);
        for d in &disks {
            smart_lines.push(d.summary_line.clone());
            ctx.log(
                LogLevel::Info,
                LogMessage::SmartLine {
                    summary: d.summary_line.clone(),
                },
            );
        }
        primary_ssd = select_primary_ssd(&disks);

        let defrag = sys_tool("defrag.exe");
        let drives = get_fixed_ntfs_drives();
        let total_drives = drives.len().max(1);
        let mut trim_notes = Vec::new();
        for (idx, (letter, _, _, _)) in drives.into_iter().enumerate() {
            if ctx.is_cancelled() {
                return cancelled_outcome(ctx);
            }
            ctx.emit_sub_progress(
                "TRIM",
                ((idx as f64) + 0.15) / (total_drives as f64),
                format!("{letter}: {}/{}", idx + 1, total_drives),
            );
            if ctx.cfg.simulation_mode {
                ctx.log(LogLevel::Info, LogMessage::T06TrimSim { letter });
                trim_notes.push(format!("{letter}:{status_sim}"));
            } else if ctx.is_admin {
                let vol = format!("{letter}:");
                match run_child_tool(
                    &defrag,
                    &[&vol, "/L"],
                    180,
                    false,
                    ctx.tx,
                    ctx.cancel,
                    ctx.background_mode,
                    ctx.cfg.lang,
                ) {
                    ChildOutcome::Cancelled => return cancelled_outcome(ctx),
                    ChildOutcome::Exited { code: 0, .. } => {
                        ctx.log(LogLevel::Ok, LogMessage::T06TrimOk { letter });
                        trim_notes.push(format!("{letter}:TRIM_OK"));
                    }
                    ChildOutcome::Exited { code, .. } => {
                        ctx.log(LogLevel::Info, LogMessage::T06TrimSkipped { letter, code });
                        trim_notes.push(format!("{letter}:{status_skip}"));
                    }
                    ChildOutcome::Failed(e) => {
                        ctx.log(
                            LogLevel::Warn,
                            LogMessage::T06TrimWarn {
                                letter,
                                err: e.clone(),
                            },
                        );
                        ctx.push_operational_warning(
                            OperationalWarnCode::T06TrimWarn,
                            "T06",
                            format!("{letter}: {e}"),
                        );
                    }
                }
            }
            ctx.emit_sub_progress(
                "TRIM",
                ((idx + 1) as f64 / total_drives as f64).min(0.98),
                format!("{letter}: {}/{}", idx + 1, total_drives),
            );
        }
        ctx.add_result(
            "06_SSD_TRIM_SMART",
            if ctx.cfg.simulation_mode { status_sim } else { "OK" },
            &trim_notes.join(", "),
            "No",
        );
        ctx.complete_stage(StageId::T06, st);
    }
    if ctx.is_cancelled() {
        return cancelled_outcome(ctx);
    }

    // =========================================================================
    // T07: Respaldo preventivo del Registro (FirewallPolicy) [Profundo]
    // =========================================================================
    if tasks[6] {
        step_cursor += 1;
        let st = ctx.begin_stage(StageId::T07, step_cursor, total_steps);
        ctx.log(
            LogLevel::Section,
            LogMessage::Section {
                stage: StageId::T07,
                step_idx: step_cursor,
                total_steps,
            },
        );
        if ctx.cfg.simulation_mode {
            ctx.log(LogLevel::Info, LogMessage::T07Sim);
            ctx.add_result("07_Registry_Backup", status_sim, "FirewallPolicy", ".reg");
        } else if ctx.is_admin {
            let ts_tag = current_timestamp_compact();
            let reg_bak = ctx
                .cfg
                .paths
                .logs_dir
                .join(format!("Backup_Reg_{ts_tag}.reg"));
            let reg_tmp = ctx
                .cfg
                .paths
                .logs_dir
                .join(format!("Backup_Reg_{ts_tag}.reg.tmp"));
            let reg_exe = sys_tool("reg.exe");
            let tmp_str = reg_tmp.to_string_lossy().to_string();
            match run_child_tool(
                &reg_exe,
                &[
                    "export",
                    "HKLM\\SYSTEM\\CurrentControlSet\\Services\\SharedAccess\\Parameters\\FirewallPolicy",
                    &tmp_str,
                    "/y",
                ],
                30,
                false,
                ctx.tx,
                ctx.cancel,
                ctx.background_mode,
                ctx.cfg.lang,
            ) {
                ChildOutcome::Cancelled => {
                    let _ = fs::remove_file(&reg_tmp);
                    return cancelled_outcome(ctx);
                }
                ChildOutcome::Exited { code: 0, .. }
                    if reg_tmp.is_file()
                        && fs::metadata(&reg_tmp).map(|m| m.len() > 0).unwrap_or(false) =>
                {
                    match deduplicate_and_rotate_reg_backup(
                        &ctx.cfg.paths.logs_dir,
                        &reg_tmp,
                        &reg_bak,
                        MAX_REG_BACKUPS_KEEP,
                    ) {
                        Ok(RegBackupOutcome::UnchangedDuplicate) => {
                            ctx.log(LogLevel::Ok, LogMessage::T07AlreadyUpToDate);
                            ctx.add_result(
                                "07_Registry_Backup",
                                "OK",
                                if en {
                                    "FirewallPolicy (unchanged)"
                                } else {
                                    "FirewallPolicy (sin cambios)"
                                },
                                ".reg",
                            );
                        }
                        Ok(RegBackupOutcome::SavedNew { .. }) => {
                            ctx.log(LogLevel::Ok, LogMessage::T07Ok);
                            ctx.add_result(
                                "07_Registry_Backup",
                                "OK",
                                "FirewallPolicy (.reg)",
                                ".reg",
                            );
                        }
                        Err(e) => {
                            let _ = fs::remove_file(&reg_tmp);
                            let err = e.to_string();
                            ctx.log(LogLevel::Warn, LogMessage::T07WarnErr { err: err.clone() });
                            ctx.push_operational_warning(
                                OperationalWarnCode::T07RegBackupWarn,
                                "T07",
                                err.clone(),
                            );
                            ctx.add_result("07_Registry_Backup", "WARN", &err, ".reg");
                        }
                    }
                }
                ChildOutcome::Exited { code, .. } => {
                    let _ = fs::remove_file(&reg_tmp);
                    ctx.log(LogLevel::Warn, LogMessage::T07WarnCode { code });
                    ctx.push_operational_warning(
                        OperationalWarnCode::T07RegBackupWarn,
                        "T07",
                        format!("reg.exe code={code}"),
                    );
                    ctx.add_result(
                        "07_Registry_Backup",
                        "WARN",
                        &format!("code={code}"),
                        ".reg",
                    );
                }
                ChildOutcome::Failed(e) => {
                    let _ = fs::remove_file(&reg_tmp);
                    ctx.log(LogLevel::Warn, LogMessage::T07WarnErr { err: e.clone() });
                    ctx.push_operational_warning(
                        OperationalWarnCode::T07RegBackupWarn,
                        "T07",
                        e.clone(),
                    );
                    ctx.add_result("07_Registry_Backup", "WARN", &e, ".reg");
                }
            }
        } else {
            ctx.log(LogLevel::Warn, LogMessage::AdminRequiredSkipped);
            ctx.push_operational_warning(
                OperationalWarnCode::AdminRequiredSkipped,
                "T07",
                no_admin_txt,
            );
            ctx.add_result("07_Registry_Backup", status_skip, no_admin_txt, "N/A");
        }
        ctx.complete_stage(StageId::T07, st);
    }
    if ctx.is_cancelled() {
        return cancelled_outcome(ctx);
    }

    // =========================================================================
    // T08: Comprobación NTFS, triaje de Minidumps (solo lectura) y Firewall [Estándar+]
    // =========================================================================
    if tasks[7] {
        step_cursor += 1;
        let st = ctx.begin_stage(StageId::T08, step_cursor, total_steps);
        ctx.log(
            LogLevel::Section,
            LogMessage::Section {
                stage: StageId::T08,
                step_idx: step_cursor,
                total_steps,
            },
        );
        let fsutil = sys_tool("fsutil.exe");
        let drives = get_fixed_ntfs_drives();
        let mut summary = Vec::new();
        for (letter, fs_name, _, _) in drives {
            if ctx.is_cancelled() {
                return cancelled_outcome(ctx);
            }
            if !fs_name.eq_ignore_ascii_case("NTFS") {
                continue;
            }
            let vol = format!("{letter}:");
            match run_child_tool(
                &fsutil,
                &["dirty", "query", &vol],
                20,
                false,
                ctx.tx,
                ctx.cancel,
                ctx.background_mode,
                ctx.cfg.lang,
            ) {
                ChildOutcome::Cancelled => return cancelled_outcome(ctx),
                ChildOutcome::Exited { output, .. } => {
                    let clean = output.replace(['\r', '\n'], " ").trim().to_string();
                    let lower = clean.to_ascii_lowercase();
                    let explicit_clean = lower.contains("no contiene errores")
                        || lower.contains("no está desfasado")
                        || lower.contains("no esta desfasado")
                        || lower.contains("is not dirty")
                        || lower.contains("is clean");
                    let is_dirty = !explicit_clean
                        && (lower.contains("desfasado")
                            || lower.contains("is dirty")
                            || lower.contains("contiene errores"));
                    if is_dirty {
                        ctx.dirty_ntfs_volumes.push(format!("{letter}:"));
                    }
                    ctx.log(
                        if is_dirty { LogLevel::Warn } else { LogLevel::Ok },
                        LogMessage::T08DriveResult {
                            letter,
                            output: clean,
                        },
                    );
                    summary.push(format!(
                        "{letter}:{}",
                        if is_dirty { "Dirty" } else { "OK" }
                    ));
                }
                ChildOutcome::Failed(e) => {
                    ctx.log(
                        LogLevel::Warn,
                        LogMessage::T08DriveErr {
                            letter,
                            err: e.clone(),
                        },
                    );
                    ctx.push_operational_warning(
                        OperationalWarnCode::T08DriveQueryWarn,
                        "T08",
                        format!("{letter}: {e}"),
                    );
                }
            }
        }

        let dumps = inspect_minidumps();
        let dump_level = if dumps.recent_7d > 0 {
            LogLevel::Warn
        } else if dumps.total > 0 {
            LogLevel::Info
        } else {
            LogLevel::Ok
        };
        ctx.log(
            dump_level,
            LogMessage::T08Minidumps {
                total: dumps.total,
                recent_7d: dumps.recent_7d,
            },
        );
        if ctx.cfg.simulation_mode {
            ctx.log(LogLevel::Info, LogMessage::T08FirewallSim);
        } else if ctx.is_admin {
            let sc = sys_tool("sc.exe");
            match run_child_tool(
                &sc,
                &["query", "mpssvc"],
                15,
                false,
                ctx.tx,
                ctx.cancel,
                ctx.background_mode,
                ctx.cfg.lang,
            ) {
                ChildOutcome::Cancelled => return cancelled_outcome(ctx),
                ChildOutcome::Exited { code: 0, output } => {
                    let up = output.to_ascii_uppercase();
                    let running = up.contains("RUNNING") || up.contains("4  ");
                    ctx.firewall_service_ok = Some(running);
                    if running {
                        ctx.log(LogLevel::Ok, LogMessage::T08FirewallOk);
                    } else {
                        ctx.log(LogLevel::Warn, LogMessage::T08FirewallWarn);
                    }
                }
                ChildOutcome::Exited { .. } | ChildOutcome::Failed(_) => {
                    ctx.firewall_service_ok = Some(false);
                    ctx.log(LogLevel::Warn, LogMessage::T08FirewallWarn);
                }
            }
        }
        ctx.add_result(
            "08_NTFS_Dumps_Firewall",
            if ctx.cfg.simulation_mode { status_sim } else { "OK" },
            &format!(
                "{} | Minidumps={}/{} (7d)",
                summary.join(", "),
                dumps.recent_7d,
                dumps.total
            ),
            if en { "Read-only" } else { "Solo lectura" },
        );
        ctx.complete_stage(StageId::T08, st);
    }
    if ctx.is_cancelled() {
        return cancelled_outcome(ctx);
    }

    // =========================================================================
    // T09: Reparación de imagen de Windows (DISM /RestoreHealth) [Profundo]
    // =========================================================================
    if tasks[8] {
        step_cursor += 1;
        let st = ctx.begin_stage(StageId::T09, step_cursor, total_steps);
        ctx.log(
            LogLevel::Section,
            LogMessage::Section {
                stage: StageId::T09,
                step_idx: step_cursor,
                total_steps,
            },
        );
        if ctx.cfg.simulation_mode {
            ctx.log(LogLevel::Info, LogMessage::T09Sim);
            ctx.add_result("09_DISM_RestoreHealth", status_sim, "DISM /RestoreHealth", "N/A");
        } else if ctx.is_admin {
            for svc in ["wuauserv", "bits", "cryptsvc"] {
                sc_service_action(
                    "stop",
                    svc,
                    ctx.tx,
                    ctx.cancel,
                    ctx.background_mode,
                    ctx.cfg.lang,
                );
            }
            for svc in ["cryptsvc", "bits", "wuauserv"] {
                sc_service_action(
                    "start",
                    svc,
                    ctx.tx,
                    ctx.cancel,
                    ctx.background_mode,
                    ctx.cfg.lang,
                );
            }
            let dism = sys_tool("dism.exe");
            match run_child_tool(
                &dism,
                &["/Online", "/Cleanup-Image", "/RestoreHealth"],
                1500,
                true,
                ctx.tx,
                ctx.cancel,
                ctx.background_mode,
                ctx.cfg.lang,
            ) {
                ChildOutcome::Cancelled => return cancelled_outcome(ctx),
                ChildOutcome::Exited { code: 0, .. } => {
                    ctx.log(LogLevel::Ok, LogMessage::T09Ok);
                    ctx.add_result("09_DISM_RestoreHealth", "OK", "code=0", "No");
                }
                ChildOutcome::Exited { code, .. } => {
                    ctx.log(LogLevel::Error, LogMessage::T09ErrCode { code });
                    ctx.add_result("09_DISM_RestoreHealth", "ERROR", &format!("code={code}"), "N/A");
                }
                ChildOutcome::Failed(e) => {
                    ctx.log(LogLevel::Error, LogMessage::T09ErrExec { err: e.clone() });
                    ctx.add_result("09_DISM_RestoreHealth", "ERROR", &e, "N/A");
                }
            }
        } else {
            ctx.log(LogLevel::Warn, LogMessage::AdminRequiredSkipped);
            ctx.add_result("09_DISM_RestoreHealth", status_skip, no_admin_txt, "N/A");
        }
        ctx.complete_stage(StageId::T09, st);
    }
    if ctx.is_cancelled() {
        return cancelled_outcome(ctx);
    }

    // =========================================================================
    // T10: Limpieza de componentes WinSxS (/StartComponentCleanup) [Profundo]
    // =========================================================================
    if tasks[9] {
        step_cursor += 1;
        let st = ctx.begin_stage(StageId::T10, step_cursor, total_steps);
        ctx.log(
            LogLevel::Section,
            LogMessage::Section {
                stage: StageId::T10,
                step_idx: step_cursor,
                total_steps,
            },
        );
        if ctx.cfg.simulation_mode {
            ctx.log(LogLevel::Info, LogMessage::T10Sim);
            ctx.add_result("10_WinSxS_Cleanup", status_sim, "WinSxS", "N/A");
        } else if ctx.is_admin {
            let dism = sys_tool("dism.exe");
            match run_child_tool(
                &dism,
                &["/Online", "/Cleanup-Image", "/StartComponentCleanup"],
                1200,
                true,
                ctx.tx,
                ctx.cancel,
                ctx.background_mode,
                ctx.cfg.lang,
            ) {
                ChildOutcome::Cancelled => return cancelled_outcome(ctx),
                ChildOutcome::Exited { code: 0, .. } => {
                    ctx.log(LogLevel::Ok, LogMessage::T10Ok);
                    ctx.add_result("10_WinSxS_Cleanup", "OK", "code=0", "No");
                }
                ChildOutcome::Exited { code, .. } => {
                    ctx.log(LogLevel::Error, LogMessage::T10ErrCode { code });
                    ctx.add_result("10_WinSxS_Cleanup", "ERROR", &format!("code={code}"), "N/A");
                }
                ChildOutcome::Failed(e) => {
                    ctx.log(LogLevel::Error, LogMessage::T10ErrExec { err: e.clone() });
                    ctx.add_result("10_WinSxS_Cleanup", "ERROR", &e, "N/A");
                }
            }
        } else {
            ctx.log(LogLevel::Warn, LogMessage::AdminRequiredSkipped);
            ctx.add_result("10_WinSxS_Cleanup", status_skip, no_admin_txt, "N/A");
        }
        ctx.complete_stage(StageId::T10, st);
    }
    if ctx.is_cancelled() {
        return cancelled_outcome(ctx);
    }

    // =========================================================================
    // T11: Archivos protegidos (SFC /scannow), repositorio WMI y Winsock [Profundo]
    // =========================================================================
    if tasks[10] {
        step_cursor += 1;
        let st = ctx.begin_stage(StageId::T11, step_cursor, total_steps);
        ctx.log(
            LogLevel::Section,
            LogMessage::Section {
                stage: StageId::T11,
                step_idx: step_cursor,
                total_steps,
            },
        );
        if ctx.cfg.simulation_mode {
            ctx.log(LogLevel::Info, LogMessage::T11SfcSim);
            ctx.log(LogLevel::Info, LogMessage::T11WinsockSim);
            ctx.add_result("11_SFC_WMI_Winsock", status_sim, "SFC + WMI + Winsock", "N/A");
        } else if ctx.is_admin {
            // 11a. SFC /scannow
            let sfc = sys_tool("sfc.exe");
            let mut sfc_status = "OK";
            match run_child_tool(
                &sfc,
                &["/scannow"],
                1200,
                true,
                ctx.tx,
                ctx.cancel,
                ctx.background_mode,
                ctx.cfg.lang,
            ) {
                ChildOutcome::Cancelled => return cancelled_outcome(ctx),
                ChildOutcome::Exited { code: 0, .. } => {
                    ctx.log(LogLevel::Ok, LogMessage::T11SfcOk);
                }
                ChildOutcome::Exited { code, .. } => {
                    sfc_status = "WARN";
                    ctx.log(LogLevel::Warn, LogMessage::T11SfcWarnCode { code });
                    ctx.push_operational_warning(
                        OperationalWarnCode::T11SfcWarn,
                        "T11",
                        format!("sfc.exe code={code}"),
                    );
                }
                ChildOutcome::Failed(e) => {
                    sfc_status = "ERROR";
                    ctx.log(LogLevel::Error, LogMessage::T11SfcErrExec { err: e });
                }
            }
            if ctx.is_cancelled() {
                return cancelled_outcome(ctx);
            }

            // 11b. WMI & contadores de rendimiento
            let winmgmt = sys_tool("winmgmt.exe");
            match run_child_tool(
                &winmgmt,
                &["/verifyrepository"],
                60,
                false,
                ctx.tx,
                ctx.cancel,
                ctx.background_mode,
                ctx.cfg.lang,
            ) {
                ChildOutcome::Cancelled => return cancelled_outcome(ctx),
                ChildOutcome::Exited { output, .. } => {
                    let clean = output.replace(['\r', '\n'], " ").trim().to_string();
                    let lower = clean.to_ascii_lowercase();
                    let wmi_ok = !lower.contains("inconsistent")
                        && !lower.contains("incoherente")
                        && (lower.contains("consistent") || lower.contains("coherente"));
                    ctx.log(
                        if wmi_ok { LogLevel::Ok } else { LogLevel::Warn },
                        LogMessage::T11WmiStatus { output: clean },
                    );
                    if !wmi_ok {
                        let _ = run_child_tool(
                            &winmgmt,
                            &["/salvagerepository"],
                            120,
                            false,
                            ctx.tx,
                            ctx.cancel,
                            ctx.background_mode,
                            ctx.cfg.lang,
                        );
                    }
                    let lodctr = sys_tool("lodctr.exe");
                    let _ = run_child_tool(
                        &lodctr,
                        &["/r"],
                        60,
                        false,
                        ctx.tx,
                        ctx.cancel,
                        ctx.background_mode,
                        ctx.cfg.lang,
                    );
                    ctx.log(LogLevel::Ok, LogMessage::T11WmiCountersOk);
                }
                ChildOutcome::Failed(e) => {
                    ctx.log(LogLevel::Warn, LogMessage::T11WmiWarnErr { err: e.clone() });
                    ctx.push_operational_warning(
                        OperationalWarnCode::T11WmiWarn,
                        "T11",
                        e,
                    );
                }
            }
            if ctx.is_cancelled() {
                return cancelled_outcome(ctx);
            }

            // 11c. Catálogo Winsock
            let netsh = sys_tool("netsh.exe");
            if let ChildOutcome::Cancelled = run_child_tool(
                &netsh,
                &["winsock", "reset"],
                30,
                false,
                ctx.tx,
                ctx.cancel,
                ctx.background_mode,
                ctx.cfg.lang,
            ) {
                return cancelled_outcome(ctx);
            }
            ctx.log(LogLevel::Ok, LogMessage::T11WinsockOk);
            ctx.add_result("11_SFC_WMI_Winsock", sfc_status, "SFC + WMI + Winsock", "No");
        } else {
            ctx.log(LogLevel::Warn, LogMessage::AdminRequiredSkipped);
            ctx.add_result("11_SFC_WMI_Winsock", status_skip, no_admin_txt, "N/A");
        }
        ctx.complete_stage(StageId::T11, st);
    }
    if ctx.is_cancelled() {
        return cancelled_outcome(ctx);
    }

    // =========================================================================
    // T12: Escáner paralelo de integridad de archivos personales [Profundo]
    // =========================================================================
    if tasks[11] {
        step_cursor += 1;
        let st = ctx.begin_stage(StageId::T12, step_cursor, total_steps);
        ctx.log(
            LogLevel::Section,
            LogMessage::Section {
                stage: StageId::T12,
                step_idx: step_cursor,
                total_steps,
            },
        );
        let scan_roots = default_personal_scan_roots();
        let tx_scan = ctx.tx.clone();
        let cb_scan = move |f: f64| {
            let _ = tx_scan.send(WorkerEvent::StageSubProgress {
                tool: String::new(),
                fraction_01: f,
                display: String::new(),
            });
        };
        let summary = scan_personal_files_parallel(
            &scan_roots,
            &ctx.cfg.integrity_exclude_dirs,
            ctx.cfg.cpu_load_pct,
            ctx.cancel,
            ctx.background_mode,
            Some(&cb_scan),
        );
        if summary.cancelled {
            return cancelled_outcome(ctx);
        }
        corrupt_count = summary.corrupt_files.len() as i32;
        corrupt_paths = summary
            .corrupt_files
            .iter()
            .take(MAX_PERSISTED_CORRUPT_PATHS)
            .map(|c| PersistedCorruptFile {
                path: c.path.display().to_string(),
                reason_code: c.reason.as_code().to_string(),
                reason_detail: corrupt_reason_label(ctx.cfg.lang, c.reason).to_string(),
            })
            .collect();
        for c in summary.corrupt_files.iter().take(25) {
            ctx.log(
                LogLevel::Warn,
                LogMessage::T12CorruptFile {
                    path: c.path.display().to_string(),
                    reason: c.reason,
                },
            );
        }
        ctx.log(
            if corrupt_count == 0 {
                LogLevel::Ok
            } else {
                LogLevel::Warn
            },
            LogMessage::T12Summary {
                corrupt: corrupt_count,
                scanned: summary.total_scanned,
            },
        );
        ctx.add_result(
            "12_Personal_Integrity",
            if corrupt_count == 0 { "OK" } else { "WARN" },
            &if en {
                format!(
                    "{corrupt_count}/{} (excluded dirs: {}, in-use skipped: {})",
                    summary.total_scanned, summary.excluded_dirs, summary.skipped_locked
                )
            } else {
                format!(
                    "{corrupt_count}/{} (carpetas excluidas: {}, en uso omitidos: {})",
                    summary.total_scanned, summary.excluded_dirs, summary.skipped_locked
                )
            },
            if en { "Read-only" } else { "Solo lectura" },
        );
        ctx.complete_stage(StageId::T12, st);
    }
    if ctx.is_cancelled() {
        return cancelled_outcome(ctx);
    }

    // =========================================================================
    // RPT: Informe localizado y cierre
    // =========================================================================
    let st_rpt = ctx.begin_stage(StageId::Rpt, 0, 0);
    if primary_ssd.is_none() {
        let disks = scan_all_disks_smart_localized(ctx.cfg.lang);
        for d in &disks {
            smart_lines.push(d.summary_line.clone());
        }
        primary_ssd = select_primary_ssd(&disks);
    }
    let specs = collect_system_specs_localized(
        primary_ssd.as_ref().map(|d| d.summary_line.as_str()),
        &ctx.cfg.thermal_ctx,
        ctx.cfg.lang,
    );
    let actual_sec = ctx.started_at.elapsed().as_secs_f64().max(MIN_STAGE_SEC);
    let elapsed_label = format_duration_short(ctx.started_at.elapsed());
    let eta_vs_actual =
        format_eta_vs_actual_line(ctx.cfg.lang, ctx.cfg.initial_eta_sec, actual_sec);

    let report_path = ctx
        .cfg
        .paths
        .logs_dir
        .join(format!("Informe_{}.log", current_timestamp_compact()));
    let sim_suffix = if ctx.cfg.simulation_mode {
        if en {
            " (simulation mode)"
        } else {
            " (modo simulado)"
        }
    } else {
        ""
    };
    let mut report = String::new();
    report.push_str(
        "================================================================================\r\n",
    );
    if en {
        report.push_str(&format!(
            " LIMPIA WINDOWS {APP_VERSION} · MAINTENANCE REPORT{sim_suffix}\r\n"
        ));
    } else {
        report.push_str(&format!(
            " LIMPIA WINDOWS {APP_VERSION} · INFORME DE MANTENIMIENTO{sim_suffix}\r\n"
        ));
    }
    report.push_str(
        "================================================================================\r\n",
    );
    report.push_str(&format!(
        "{}: {} | {}: {elapsed_label} | {}: {}{sim_suffix}\r\n",
        if en { "Date" } else { "Fecha" },
        current_timestamp_display(),
        if en { "Duration" } else { "Duración" },
        if en { "Profile" } else { "Perfil" },
        resolved_label
    ));
    report.push_str(&format!("{eta_vs_actual}\r\n"));
    report.push_str(&format!("{}: {}\r\n", if en { "OS" } else { "SO" }, specs.os_line));
    report.push_str(&format!("CPU: {}\r\n", specs.cpu_line));
    report.push_str(&format!("GPU: {}\r\n", specs.gpu_line));
    report.push_str(&format!(
        "{}: {}\r\n",
        if en { "RAM/Board" } else { "RAM/Placa" },
        specs.ram_mobo_line
    ));
    report.push_str(&format!(
        "{}: {}\r\n",
        if en { "Storage" } else { "Almacenamiento" },
        specs.storage_line
    ));
    report.push_str(&format!(
        "{}: {}\r\n\r\n",
        if en { "System" } else { "Sistema" },
        specs.firmware_reboot_line
    ));
    report.push_str(if en {
        "--- [1] TASK SUMMARY ---\r\n"
    } else {
        "--- [1] RESUMEN DE TAREAS ---\r\n"
    });
    for line in &ctx.task_results {
        report.push_str(line);
        report.push_str("\r\n");
    }
    report.push_str(if en {
        "\r\n--- [2] DISK HEALTH (NATIVE NVMe SMART) ---\r\n"
    } else {
        "\r\n--- [2] SALUD DE DISCOS (SMART NVMe NATIVO) ---\r\n"
    });
    for s in &smart_lines {
        report.push_str(s);
        report.push_str("\r\n");
    }
    report.push_str(if en {
        "\r\n--- [3] DETAILED ACTIVITY LOG ---\r\n"
    } else {
        "\r\n--- [3] REGISTRO DETALLADO ---\r\n"
    });
    for tl in &ctx.timeline {
        report.push_str(tl);
        report.push_str("\r\n");
    }
    let saved_report = if fs::write(&report_path, report).is_ok() {
        Some(report_path)
    } else {
        None
    };
    save_journal_entries(&ctx.cfg.paths.diario_path, &ctx.journal);
    if !ctx.cfg.simulation_mode {
        let _ = crate::metrics::smart_purge_artifacts(&ctx.cfg.paths.logs_dir);
    }
    ctx.complete_stage(StageId::Rpt, st_rpt);

    let had_errors = ctx.error_count > 0;
    ctx.log(
        if had_errors {
            LogLevel::Error
        } else {
            LogLevel::Ok
        },
        LogMessage::MaintenanceFinished {
            simulation: ctx.cfg.simulation_mode,
            had_errors,
            elapsed: elapsed_label.clone(),
        },
    );

    RunOutcome::Completed {
        had_errors,
        elapsed_label,
        report_path: saved_report,
        metrics_update: Box::new(RunMetricsUpdate {
            timestamp: current_timestamp_iso(),
            mode: if ctx.cfg.simulation_mode {
                if en { "Simulated" } else { "Simulado" }.to_string()
            } else {
                if en { "Standard" } else { "Estándar" }.to_string()
            },
            profile_label: resolved_label,
            selected_tasks: Some(total_steps),
            total_profile_tasks: Some(12),
            initial_eta_sec: ctx.cfg.initial_eta_sec,
            actual_sec,
            errors: ctx.error_count,
            operational_warnings: ctx.operational_warnings.clone(),
            dirty_ntfs_volumes: ctx.dirty_ntfs_volumes.clone(),
            firewall_service_ok: ctx.firewall_service_ok,
            corrupt_files_count: corrupt_count,
            corrupt_file_paths: corrupt_paths,
            ran_t11_counters: tasks[10] && !ctx.cfg.simulation_mode && ctx.is_admin,
        }),
        primary_ssd: Box::new(primary_ssd),
        specs: Box::new(specs),
    }
}

fn run_general_optimization(ctx: &mut RunContext<'_>) -> RunOutcome {
    let en = ctx.en();
    let status_sim = if en { "SIMULATED" } else { "SIMULADO" };

    ctx.log(
        LogLevel::Section,
        LogMessage::GeneralOptStart {
            version: APP_VERSION,
            simulation: ctx.cfg.simulation_mode,
        },
    );

    let cache_wl = SafeWhitelist::default_general_cache_whitelist();

    // OPT01: Miniaturas e iconos sin cerrar Explorer
    let st1 = ctx.begin_stage(StageId::Opt01, 1, 4);
    ctx.log(
        LogLevel::Section,
        LogMessage::Section {
            stage: StageId::Opt01,
            step_idx: 1,
            total_steps: 4,
        },
    );
    if let Ok(la) = std::env::var("LOCALAPPDATA") {
        let exp_dir = PathBuf::from(la).join("Microsoft\\Windows\\Explorer");
        let s = clean_matching_files_parallel(
            &exp_dir,
            &["thumbcache_", "iconcache_"],
            ".db",
            &cache_wl,
            ctx.cfg.simulation_mode,
            ctx.cancel,
            ctx.background_mode,
        );
        if s.cancelled {
            return cancelled_outcome(ctx);
        }
        let mb = (s.bytes_total as f64) / 1_048_576.0;
        ctx.log(
            LogLevel::Ok,
            LogMessage::Opt01Summary {
                simulation: ctx.cfg.simulation_mode,
                files: s.affected_files,
                mb,
                locked: s.skipped_locked,
            },
        );
        ctx.add_result(
            "OPT_01_Thumbnails_Icons",
            if ctx.cfg.simulation_mode { status_sim } else { "OK" },
            &format!("{} ({mb:.2} MB)", s.affected_files),
            "Auto",
        );
    }
    ctx.complete_stage(StageId::Opt01, st1);
    if ctx.is_cancelled() {
        return cancelled_outcome(ctx);
    }

    // OPT02: Cachés generales seguras con Rayon (>24h, sin tocar shaders GPU)
    let st2 = ctx.begin_stage(StageId::Opt02, 2, 4);
    ctx.log(
        LogLevel::Section,
        LogMessage::Section {
            stage: StageId::Opt02,
            step_idx: 2,
            total_steps: 4,
        },
    );
    let gen_roots: Vec<PathBuf> = cache_wl
        .roots()
        .iter()
        .filter(|r| {
            !r.to_string_lossy()
                .to_ascii_lowercase()
                .ends_with("\\explorer")
        })
        .cloned()
        .collect();
    let gen_wl = SafeWhitelist::from_roots(&gen_roots);
    let tx_opt2 = ctx.tx.clone();
    let cb_opt2 = move |f: f64| {
        let _ = tx_opt2.send(WorkerEvent::StageSubProgress {
            tool: String::new(),
            fraction_01: f,
            display: String::new(),
        });
    };
    let g_stats = clean_directories_parallel_with_progress(
        &gen_wl,
        24,
        ctx.cfg.simulation_mode,
        ctx.cfg.cpu_load_pct,
        ctx.cancel,
        ctx.background_mode,
        Some(&cb_opt2),
    );
    if g_stats.cancelled {
        return cancelled_outcome(ctx);
    }
    let mb = (g_stats.bytes_total as f64) / 1_048_576.0;
    ctx.log(
        LogLevel::Ok,
        LogMessage::Opt02Summary {
            simulation: ctx.cfg.simulation_mode,
            files: g_stats.affected_files,
            mb,
            skipped: g_stats.skipped_protected_or_recent,
        },
    );
    ctx.add_result(
        "OPT_02_General_Caches",
        if ctx.cfg.simulation_mode { status_sim } else { "OK" },
        &format!("{} ({mb:.2} MB)", g_stats.affected_files),
        "Auto",
    );
    ctx.complete_stage(StageId::Opt02, st2);
    if ctx.is_cancelled() {
        return cancelled_outcome(ctx);
    }

    // OPT03: DNS e iconos
    let st3 = ctx.begin_stage(StageId::Opt03, 3, 4);
    ctx.log(
        LogLevel::Section,
        LogMessage::Section {
            stage: StageId::Opt03,
            step_idx: 3,
            total_steps: 4,
        },
    );
    if ctx.cfg.simulation_mode {
        ctx.log(LogLevel::Info, LogMessage::Opt03Sim);
        ctx.add_result("OPT_03_DNS_Icons", status_sim, status_sim, "OK");
    } else {
        let ipcfg = sys_tool("ipconfig.exe");
        if let ChildOutcome::Cancelled = run_child_tool(
            &ipcfg,
            &["/flushdns"],
            20,
            false,
            ctx.tx,
            ctx.cancel,
            ctx.background_mode,
            ctx.cfg.lang,
        ) {
            return cancelled_outcome(ctx);
        }
        let ie4u = sys_tool("ie4uinit.exe");
        if ie4u.is_file() {
            let _ = run_child_tool(
                &ie4u,
                &["-show"],
                15,
                false,
                ctx.tx,
                ctx.cancel,
                ctx.background_mode,
                ctx.cfg.lang,
            );
        }
        ctx.log(LogLevel::Ok, LogMessage::Opt03Ok);
        ctx.add_result("OPT_03_DNS_Icons", "OK", "DNS + Icons", "OK");
    }
    ctx.complete_stage(StageId::Opt03, st3);
    if ctx.is_cancelled() {
        return cancelled_outcome(ctx);
    }

    // OPT04: Ajustes reversibles de rendimiento + informe
    let st4 = ctx.begin_stage(StageId::Opt04, 4, 4);
    ctx.log(
        LogLevel::Section,
        LogMessage::Section {
            stage: StageId::Opt04,
            step_idx: 4,
            total_steps: 4,
        },
    );
    let reg = sys_tool("reg.exe");
    if !ctx.cfg.simulation_mode {
        let _ = run_child_tool(
            &reg,
            &[
                "add",
                "HKCU\\Control Panel\\Desktop",
                "/v",
                "MenuShowDelay",
                "/t",
                "REG_SZ",
                "/d",
                "100",
                "/f",
            ],
            15,
            false,
            ctx.tx,
            ctx.cancel,
            ctx.background_mode,
            ctx.cfg.lang,
        );
        let _ = run_child_tool(
            &reg,
            &[
                "add",
                "HKCU\\Control Panel\\Mouse",
                "/v",
                "MouseHoverTime",
                "/t",
                "REG_SZ",
                "/d",
                "150",
                "/f",
            ],
            15,
            false,
            ctx.tx,
            ctx.cancel,
            ctx.background_mode,
            ctx.cfg.lang,
        );
        ctx.log(LogLevel::Ok, LogMessage::Opt04Ok);
    } else {
        ctx.log(LogLevel::Info, LogMessage::Opt04Sim);
    }
    ctx.add_result(
        "OPT_04_Safe_Tweaks",
        if ctx.cfg.simulation_mode { status_sim } else { "OK" },
        "MenuShowDelay=100ms | MouseHoverTime=150ms",
        "OK",
    );

    let disks = scan_all_disks_smart_localized(ctx.cfg.lang);
    let primary_ssd = select_primary_ssd(&disks);
    let specs = collect_system_specs_localized(
        primary_ssd.as_ref().map(|d| d.summary_line.as_str()),
        &ctx.cfg.thermal_ctx,
        ctx.cfg.lang,
    );
    let actual_sec = ctx.started_at.elapsed().as_secs_f64().max(MIN_STAGE_SEC);
    let elapsed_label = format_duration_short(ctx.started_at.elapsed());
    let eta_vs_actual =
        format_eta_vs_actual_line(ctx.cfg.lang, ctx.cfg.initial_eta_sec, actual_sec);

    let report_path = ctx.cfg.paths.logs_dir.join(format!(
        "Informe_Optimizacion_{}.log",
        current_timestamp_compact()
    ));
    let sim_suffix = if ctx.cfg.simulation_mode {
        if en {
            " (simulation mode)"
        } else {
            " (modo simulado)"
        }
    } else {
        ""
    };
    let mut report = String::new();
    report.push_str(
        "================================================================================\r\n",
    );
    if en {
        report.push_str(&format!(
            " LIMPIA WINDOWS {APP_VERSION} · GENERAL OPTIMIZATION REPORT{sim_suffix}\r\n"
        ));
    } else {
        report.push_str(&format!(
            " LIMPIA WINDOWS {APP_VERSION} · INFORME DE OPTIMIZACIÓN GENERAL{sim_suffix}\r\n"
        ));
    }
    report.push_str(
        "================================================================================\r\n",
    );
    report.push_str(&format!(
        "{}: {} | {}: {elapsed_label}{sim_suffix}\r\n",
        if en { "Date" } else { "Fecha" },
        current_timestamp_display(),
        if en { "Duration" } else { "Duración" },
    ));
    report.push_str(&format!("{eta_vs_actual}\r\n"));
    report.push_str(&format!("CPU: {}\r\n", specs.cpu_line));
    report.push_str(&format!("GPU: {}\r\n", specs.gpu_line));
    report.push_str(&format!(
        "{}: {}\r\n\r\n",
        if en { "RAM/Board" } else { "RAM/Placa" },
        specs.ram_mobo_line
    ));
    for line in &ctx.task_results {
        report.push_str(line);
        report.push_str("\r\n");
    }
    report.push_str(if en {
        "\r\n--- DETAILED ACTIVITY LOG ---\r\n"
    } else {
        "\r\n--- REGISTRO DETALLADO ---\r\n"
    });
    for tl in &ctx.timeline {
        report.push_str(tl);
        report.push_str("\r\n");
    }
    let saved_report = if fs::write(&report_path, report).is_ok() {
        Some(report_path)
    } else {
        None
    };
    save_journal_entries(&ctx.cfg.paths.diario_path, &ctx.journal);
    if !ctx.cfg.simulation_mode {
        let _ = crate::metrics::smart_purge_artifacts(&ctx.cfg.paths.logs_dir);
    }
    ctx.complete_stage(StageId::Opt04, st4);

    let had_errors = ctx.error_count > 0;
    RunOutcome::Completed {
        had_errors,
        elapsed_label,
        report_path: saved_report,
        metrics_update: Box::new(RunMetricsUpdate {
            timestamp: current_timestamp_iso(),
            mode: if ctx.cfg.simulation_mode {
                if en { "Simulated" } else { "Simulado" }.to_string()
            } else {
                if en { "Standard" } else { "Estándar" }.to_string()
            },
            profile_label: ctx.profile_name.clone(),
            selected_tasks: Some(4),
            total_profile_tasks: Some(4),
            initial_eta_sec: ctx.cfg.initial_eta_sec,
            actual_sec,
            errors: ctx.error_count,
            operational_warnings: ctx.operational_warnings.clone(),
            dirty_ntfs_volumes: Vec::new(),
            firewall_service_ok: None,
            corrupt_files_count: -1,
            corrupt_file_paths: Vec::new(),
            ran_t11_counters: false,
        }),
        primary_ssd: Box::new(primary_ssd),
        specs: Box::new(specs),
    }
}

fn compute_dir_size_bytes(dir: &Path, cancel: &AtomicBool) -> u64 {
    if !dir.is_dir() || crate::core::safety::is_reparse_point(dir) {
        return 0;
    }
    let mut total = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return total;
        }
        let Ok(rd) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if crate::core::safety::is_reparse_point(&p) {
                continue;
            }
            if let Ok(md) = entry.metadata() {
                if md.is_dir() {
                    stack.push(p);
                } else {
                    total = total.saturating_add(md.len());
                }
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v100_profiles_are_strictly_progressive_and_basic_is_ultra_light() {
        let basic = Profile::Basico.default_tasks();
        let standard = Profile::Estandar.default_tasks();
        let deep = Profile::Profundo.default_tasks();

        // Básico: estrictamente T01 + T02 (2 tareas, riesgo cero, sin comandos largos de sistema)
        assert_eq!(basic.iter().filter(|&&b| b).count(), 2);
        assert!(basic[0] && basic[1]);
        for &heavy in &basic[2..] {
            assert!(!heavy, "Basic profile must not include heavy/system tasks");
        }

        // Estándar: superconjunto de Básico (7 tareas seguras, sin DISM/WinSxS/SFC/WMI/escáner)
        assert_eq!(standard.iter().filter(|&&b| b).count(), 7);
        for i in 0..12 {
            if basic[i] {
                assert!(standard[i], "Standard must include all Basic tasks");
            }
        }
        assert!(!standard[8] && !standard[9] && !standard[10] && !standard[11]);

        // Profundo: todas las 12 tareas
        assert_eq!(deep.iter().filter(|&&b| b).count(), 12);
    }

    #[test]
    fn risk_confirmation_triggers_only_for_deep_or_system_repair_tasks() {
        let basic = Profile::Basico.default_tasks();
        let standard = Profile::Estandar.default_tasks();
        let deep = Profile::Profundo.default_tasks();

        assert!(!requires_risk_confirmation(Profile::Basico, &basic, false));
        assert!(!requires_risk_confirmation(Profile::Estandar, &standard, false));
        assert!(requires_risk_confirmation(Profile::Profundo, &deep, false));

        // En Estándar, activar T09 (DISM), T10 (WinSxS) o T11 (SFC/WMI) dispara confirmación
        for risky_idx in [8usize, 9, 10] {
            let mut custom = standard;
            custom[risky_idx] = true;
            assert!(requires_risk_confirmation(Profile::Estandar, &custom, false));
            assert!(!requires_risk_confirmation(Profile::Estandar, &custom, true));
        }

        assert!(!requires_risk_confirmation(Profile::Profundo, &deep, true));
    }

    #[test]
    fn custom_partial_task_selection_labels_honestly_in_es_and_en() {
        let deep_all = Profile::Profundo.default_tasks();
        let std_all = Profile::Estandar.default_tasks();
        let basic_all = Profile::Basico.default_tasks();

        assert_eq!(
            resolve_maintenance_profile_label(Language::Es, Profile::Profundo, &deep_all),
            ("Profundo".to_string(), false, 12)
        );
        assert_eq!(
            resolve_maintenance_profile_label(Language::En, Profile::Profundo, &deep_all),
            ("Deep".to_string(), false, 12)
        );
        assert_eq!(
            resolve_maintenance_profile_label(Language::Es, Profile::Estandar, &std_all),
            ("Estándar".to_string(), false, 7)
        );
        assert_eq!(
            resolve_maintenance_profile_label(Language::En, Profile::Basico, &basic_all),
            ("Basic".to_string(), false, 2)
        );

        // Solo T12 marcada bajo Profundo o Estándar -> jamás debe etiquetarse como "Profundo"/"Estándar"
        let mut only_t12 = [false; 12];
        only_t12[11] = true;
        assert_eq!(
            resolve_maintenance_profile_label(Language::Es, Profile::Profundo, &only_t12),
            ("Personalizado (1/12)".to_string(), true, 1)
        );
        assert_eq!(
            resolve_maintenance_profile_label(Language::En, Profile::Estandar, &only_t12),
            ("Custom (1/12)".to_string(), true, 1)
        );
    }
}
