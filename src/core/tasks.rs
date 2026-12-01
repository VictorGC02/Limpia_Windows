use serde::Serialize;
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Power::{
    SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
};
use windows::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_HANDLE,
    SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START_PENDING,
    SERVICE_STATUS,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, SetPriorityClass, BELOW_NORMAL_PRIORITY_CLASS,
    NORMAL_PRIORITY_CLASS, PROCESS_SET_INFORMATION,
};
use windows::Win32::UI::Shell::{
    SHEmptyRecycleBinW, SHQueryRecycleBinW, SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI,
    SHERB_NOSOUND, SHQUERYRBINFO,
};

use crate::core::adaptive::{
    run_preflight, AdaptiveExecutionPlan, AdaptiveLiveContext, AdaptiveTaskTelemetry,
};
use crate::core::cleaner::{
    clean_directories_parallel_with_options, clean_matching_files_parallel,
    default_personal_scan_roots, scan_personal_files_parallel_with_threads, CleanExecOptions,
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
    deduplicate_and_rotate_reg_backup, prune_old_report_logs, AppPaths, OperationalWarnCode,
    OperationalWarningRecord, PersistedCorruptFile, RegBackupOutcome, SystemMetrics,
    MAX_PERSISTED_CORRUPT_PATHS, MAX_REG_BACKUPS_KEEP, MAX_REPORT_LOGS_KEEP,
};
use crate::APP_VERSION;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

struct ServiceHandleGuard(SC_HANDLE);
impl Drop for ServiceHandleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseServiceHandle(self.0);
            }
        }
    }
}

fn reg_key_exists(subkey: PCWSTR) -> bool {
    let mut hkey = HKEY::default();
    let ok = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey, 0, KEY_READ, &mut hkey).is_ok() };
    if ok {
        unsafe {
            let _ = RegCloseKey(hkey);
        }
    }
    ok
}

/// Guardia anti-conflicto con Windows Update activo (Fase 2):
/// comprueba sin añadir features pesadas si `TrustedInstaller` está activo, si CBS reporta
/// `RebootInProgress`/`PackagesPending` o si hay reinicio real pendiente de Windows Update/CBS.
pub fn check_windows_update_conflict(real_reboot_pending: bool) -> Option<&'static str> {
    if real_reboot_pending {
        return Some("pending Windows Update/CBS reboot");
    }
    if reg_key_exists(w!(
        "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Component Based Servicing\\RebootInProgress"
    )) {
        return Some("CBS RebootInProgress");
    }
    if reg_key_exists(w!(
        "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Component Based Servicing\\PackagesPending"
    )) {
        return Some("CBS PackagesPending");
    }
    let scm = unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) }.ok();
    if let Some(scm_h) = scm {
        let _scm_guard = ServiceHandleGuard(scm_h);
        if let Ok(svc_h) =
            unsafe { OpenServiceW(scm_h, w!("TrustedInstaller"), SERVICE_QUERY_STATUS) }
        {
            let _svc_guard = ServiceHandleGuard(svc_h);
            let mut st = SERVICE_STATUS::default();
            if unsafe { QueryServiceStatus(svc_h, &mut st) }.is_ok()
                && (st.dwCurrentState == SERVICE_RUNNING
                    || st.dwCurrentState == SERVICE_START_PENDING)
            {
                return Some("TrustedInstaller active");
            }
        }
    }
    None
}

/// Perfiles progresivos seguros para Windows 11 (v1.3.0 — catálogo de 10 tareas T01..T10):
/// - `Basico`: estrictamente ligero y riesgo cero (`T01` temporales de usuario + `T02` cachés ligeras).
/// - `Estandar`: mantenimiento habitual completo y seguro (`T01..T05` + `T07`: sin tocar Windows Update).
/// - `Profundo`: diagnóstico e integridad no destructiva (`T01..T10`: respaldo Registro, DISM/SFC solo lectura, WMI y escáner personal v2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Basico,
    Estandar,
    Profundo,
}

impl Profile {
    pub fn default_tasks(self) -> [bool; 10] {
        match self {
            Profile::Basico => [true, true, false, false, false, false, false, false, false, false],
            Profile::Estandar => [true, true, true, true, true, false, true, false, false, false],
            Profile::Profundo => [true; 10],
        }
    }
}

pub const TASK_KEYS: [&str; 10] = [
    "T01", "T02", "T03", "T04", "T05", "T06", "T07", "T08", "T09", "T10",
];

/// Determina automáticamente si la configuración seleccionada incluye acciones profundas o de diagnóstico
/// avanzado (perfil Profundo o tareas T08 DISM, T09 SFC/WMI, T10 escáner personal).
/// En modo simulación nunca exige confirmación.
pub fn requires_risk_confirmation(
    profile: Profile,
    tasks: &[bool; 10],
    simulation_mode: bool,
) -> bool {
    if simulation_mode {
        return false;
    }
    profile == Profile::Profundo || tasks[7] || tasks[8] || tasks[9]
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
        tasks: [bool; 10],
    },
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
    pub adaptive_live: AdaptiveLiveContext,
    pub metrics_snapshot: Box<SystemMetrics>,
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
    pub adaptive_plan: Box<AdaptiveExecutionPlan>,
    pub adaptive_task_telemetry: Vec<AdaptiveTaskTelemetry>,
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

/// Decodifica una línea/fragmento emitido por herramientas nativas de consola Windows (`sfc.exe` UTF-16 LE,
/// `dism.exe`/`winmgmt.exe`/`fsutil.exe` OEM CP850 o UTF-8) sin abortar jamás ante caracteres acentuados.
pub(crate) fn decode_windows_console_bytes(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    let slice = bytes.strip_prefix(&[0xFF, 0xFE]).unwrap_or(bytes);
    let has_bom = slice.len() != bytes.len();
    let looks_utf16le = has_bom || looks_like_utf16le_stream(slice);
    if looks_utf16le {
        let units: Vec<u16> = slice
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .collect();
        return String::from_utf16_lossy(&units).replace('\0', "");
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.replace('\0', "");
    }
    // Fallback determinista OEM CP850 (consola Windows español/occidental) -> UTF-8 limpio
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        if b == 0 {
            continue;
        }
        let ch = match b {
            0x00..=0x7F => b as char,
            0x81 => 'ü',
            0x82 => 'é',
            0x84 => 'ä',
            0x87 => 'ç',
            0x8A => 'è',
            0x90 => 'É',
            0x94 => 'ö',
            0x9A => 'Ü',
            0xA0 => 'á',
            0xA1 => 'í',
            0xA2 => 'ó',
            0xA3 => 'ú',
            0xA4 => 'ñ',
            0xA5 => 'Ñ',
            0xA6 => 'ª',
            0xA7 => 'º',
            0xA8 => '¿',
            0xAD => '¡',
            0xB5 => 'Á',
            0xD6 => 'Í',
            0xE0 => 'Ó',
            0xE9 => 'Ú',
            _ => char::from(b),
        };
        out.push(ch);
    }
    out
}

fn looks_like_utf16le_stream(bytes: &[u8]) -> bool {
    if bytes.len() < 4 {
        return false;
    }
    let sample_len = (bytes.len().min(64)) & !1;
    let pairs = sample_len / 2;
    if pairs == 0 {
        return false;
    }
    let mut odd_zero = 0usize;
    let mut even_nonzero = 0usize;
    for chunk in bytes[..sample_len].as_chunks::<2>().0 {
        if chunk[1] == 0 {
            odd_zero += 1;
        }
        if chunk[0] != 0 {
            even_nonzero += 1;
        }
    }
    odd_zero * 2 >= pairs && even_nonzero > 0
}

/// Lee un pipe de consola de Windows dividiendo por `\r` y `\n` (soportando UTF-16 LE y OEM CP850/UTF-8)
/// para emitir en vivo los porcentajes de `DISM` / `SFC` sin interrumpirse ante acentos españoles.
pub(crate) fn read_console_chunks<R: Read>(mut reader: R, mut on_chunk: impl FnMut(String)) {
    let mut raw_buf = [0u8; 4096];
    let mut pending: Vec<u8> = Vec::with_capacity(1024);
    let mut is_utf16le: Option<bool> = None;

    let emit_line = |slice: &[u8], utf16: bool, cb: &mut dyn FnMut(String)| {
        let decoded = if utf16 {
            let units: Vec<u16> = slice
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&c| u16::from_le_bytes(c))
                .collect();
            String::from_utf16_lossy(&units).replace('\0', "")
        } else {
            decode_windows_console_bytes(slice)
        };
        let clean = decoded.trim();
        if !clean.is_empty() {
            cb(clean.to_string());
        }
    };

    loop {
        match reader.read(&mut raw_buf) {
            Ok(0) => break,
            Ok(n) => {
                pending.extend_from_slice(&raw_buf[..n]);
                if is_utf16le.is_none() && pending.len() >= 2 {
                    if pending.starts_with(&[0xFF, 0xFE]) {
                        pending.drain(0..2);
                        is_utf16le = Some(true);
                    } else if pending.len() >= 4 {
                        is_utf16le = Some(looks_like_utf16le_stream(&pending));
                    }
                }
                let utf16 = is_utf16le.unwrap_or(false);
                if utf16 {
                    let mut start = 0usize;
                    let mut i = 0usize;
                    while i + 1 < pending.len() {
                        if (pending[i] == b'\r' || pending[i] == b'\n') && pending[i + 1] == 0 {
                            emit_line(&pending[start..i], true, &mut on_chunk);
                            i += 2;
                            start = i;
                        } else {
                            i += 2;
                        }
                    }
                    if start > 0 {
                        pending.drain(0..start);
                    }
                } else {
                    let mut start = 0usize;
                    for (idx, &b) in pending.iter().enumerate() {
                        if b == b'\r' || b == b'\n' {
                            emit_line(&pending[start..idx], false, &mut on_chunk);
                            start = idx + 1;
                        }
                    }
                    if start > 0 {
                        pending.drain(0..start);
                    }
                }
                if pending.len() > 65_536 {
                    let keep = if utf16 {
                        pending.len() & !1
                    } else {
                        pending.len()
                    };
                    emit_line(&pending[..keep], utf16, &mut on_chunk);
                    pending.drain(0..keep);
                }
            }
            Err(_) => break,
        }
    }

    if !pending.is_empty() {
        let utf16 = is_utf16le.unwrap_or_else(|| looks_like_utf16le_stream(&pending));
        emit_line(&pending, utf16, &mut on_chunk);
    }
}

/// Evalúa la salida de `DISM /ScanHealth` sin falsos positivos sobre frases negativas sanas en ES/EN.
pub(crate) fn dism_output_reports_corruption(output: &str) -> bool {
    let low = output.to_lowercase();
    let healthy_phrases = [
        "no component store corruption",
        "no se detectaron daños en el almacén",
        "no se detectaron danos en el almacen",
        "no se detectó ningún daño",
        "no se detecto ningun dano",
        "no se detectó daño",
        "no se detecto dano",
        "store is healthy",
        "almacén de componentes está en buen estado",
        "almacen de componentes esta en buen estado",
    ];
    if healthy_phrases.iter().any(|p| low.contains(p)) {
        return false;
    }
    let corrupt_phrases = [
        "component store is repairable",
        "store is repairable",
        "is repairable",
        "es reparable",
        "se puede reparar",
        "component store is corrupted",
        "store is corrupted",
        "almacén de componentes está dañado",
        "almacen de componentes esta danado",
        "daños en el almacén de componentes",
        "danos en el almacen de componentes",
        "corruption detected",
    ];
    corrupt_phrases.iter().any(|p| low.contains(p))
}

/// Evalúa la salida de `sfc /verifyonly` sin falsos positivos sobre frases negativas sanas en ES/EN.
pub(crate) fn sfc_output_reports_violations(output: &str) -> bool {
    let low = output.to_lowercase();
    let healthy_phrases = [
        "did not find any integrity violations",
        "no encontró ninguna infracción de integridad",
        "no encontro ninguna infraccion de integridad",
        "no encontró infracciones de integridad",
        "no encontro infracciones de integridad",
    ];
    if healthy_phrases.iter().any(|p| low.contains(p)) {
        return false;
    }
    let violation_phrases = [
        "found integrity violations",
        "encontró infracciones de integridad",
        "encontro infracciones de integridad",
        "found corrupt files",
        "encontró archivos dañados",
        "encontro archivos danados",
    ];
    violation_phrases.iter().any(|p| low.contains(p))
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
            read_console_chunks(out, |clean| {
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
            });
        })
    });

    let stderr_handle = child.stderr.take().map(|err| {
        let buf_ref = Arc::clone(&collected);
        std::thread::spawn(move || {
            read_console_chunks(err, |clean| {
                if let Ok(mut guard) = buf_ref.lock() {
                    if guard.len() < 16_384 {
                        guard.push_str(&clean);
                        guard.push('\n');
                    }
                }
            });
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
/// exactamente con el perfil completo, o `Personalizado (N/10)` / `Custom (N/10)` si es un subconjunto).
pub fn resolve_maintenance_profile_label(
    lang: Language,
    profile: Profile,
    tasks: &[bool; 10],
) -> (String, bool, usize) {
    let selected = tasks.iter().filter(|&&b| b).count();
    let is_custom = *tasks != profile.default_tasks();
    let label = if is_custom {
        fmt_custom_profile_label(lang, selected, 10)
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

fn run_maintenance(ctx: &mut RunContext<'_>, profile: Profile, tasks: [bool; 10]) -> RunOutcome {
    let en = ctx.en();
    let (resolved_label, is_custom, total_steps) =
        resolve_maintenance_profile_label(ctx.cfg.lang, profile, &tasks);
    let mut step_cursor: usize = 0;

    // Pre-flight silencioso (< 15 ms) del motor ligero de IA + guardia Windows Update activo
    let real_reboot_pending = !ctx
        .cfg
        .metrics_snapshot
        .reboot_diagnostics
        .real_pending_reboot_reasons
        .is_empty();
    let wu_conflict = check_windows_update_conflict(real_reboot_pending);
    let mut live_ctx = ctx.cfg.adaptive_live.clone();
    live_ctx.wu_active_conflict = wu_conflict.is_some();
    let adaptive_plan = run_preflight(&ctx.cfg.paths.logs_dir, &ctx.cfg.metrics_snapshot, &live_ctx);
    let clean_opts = CleanExecOptions {
        max_threads_override: Some(adaptive_plan.recommended_threads),
        skip_readonly_retry_subpaths: &adaptive_plan.fast_skip_subpaths,
        prioritize_subpaths: adaptive_plan.prioritize_subpaths,
    };
    let mut adaptive_task_telemetry: Vec<AdaptiveTaskTelemetry> = Vec::with_capacity(10);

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
        let stats = clean_directories_parallel_with_options(
            &wl,
            12,
            ctx.cfg.simulation_mode,
            ctx.cfg.cpu_load_pct,
            ctx.cancel,
            ctx.background_mode,
            Some(&cb),
            &clean_opts,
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
                    recent: stats.skipped_recent,
                    protected: stats.skipped_protected,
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
                    locked: stats.skipped_locked,
                    recent: stats.skipped_recent,
                    protected: stats.skipped_protected,
                },
            );
            ctx.add_result(
                "01_User_Temp",
                "OK",
                &format!("{} ({mb:.2} MB)", stats.affected_files),
                "No (>12h)",
            );
        }
        let sec = st.elapsed().as_secs_f64().max(MIN_STAGE_SEC);
        adaptive_task_telemetry.push(AdaptiveTaskTelemetry {
            id: "T01".to_string(),
            sec,
            files: stats.affected_files,
            mb,
            locked: stats.skipped_locked,
            prot: stats.skipped_non_locked(),
        });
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
        let mut total_recent = 0usize;
        let mut total_protected = 0usize;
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
            total_protected += s_thumb.skipped_protected;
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
        let s_dirs = clean_directories_parallel_with_options(
            &dir_wl,
            24,
            ctx.cfg.simulation_mode,
            ctx.cfg.cpu_load_pct,
            ctx.cancel,
            ctx.background_mode,
            Some(&cb),
            &clean_opts,
        );
        if s_dirs.cancelled {
            return cancelled_outcome(ctx);
        }
        total_files += s_dirs.affected_files;
        total_dirs += s_dirs.affected_dirs;
        total_bytes += s_dirs.bytes_total;
        total_recent += s_dirs.skipped_recent;
        total_protected += s_dirs.skipped_protected;
        total_locked += s_dirs.skipped_locked;

        let mb = (total_bytes as f64) / 1_048_576.0;
        if ctx.cfg.simulation_mode {
            ctx.log(
                LogLevel::Info,
                LogMessage::T02Sim {
                    files: total_files,
                    mb,
                    recent: total_recent,
                    protected: total_protected,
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
                    locked: total_locked,
                    recent: total_recent,
                    protected: total_protected,
                },
            );
            ctx.add_result(
                "02_User_Light_Caches",
                "OK",
                &format!("{total_files} ({mb:.2} MB)"),
                "Auto",
            );
        }
        let sec = st.elapsed().as_secs_f64().max(MIN_STAGE_SEC);
        adaptive_task_telemetry.push(AdaptiveTaskTelemetry {
            id: "T02".to_string(),
            sec,
            files: total_files,
            mb,
            locked: total_locked,
            prot: total_recent + total_protected,
        });
        ctx.complete_stage(StageId::T02, st);
    }
    if ctx.is_cancelled() {
        return cancelled_outcome(ctx);
    }

    // =========================================================================
    // T03: Temporales de sistema (%WINDIR%\Temp >12h) y reportes WER (>24h, sin DO) [Estándar+]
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
        let s1 = if adaptive_plan.skip_sensitive_system_caches || wu_conflict.is_some() {
            let reason = if let Some(r) = wu_conflict {
                r.to_string()
            } else if en {
                "DefensiveLowImpact (adaptive protection)".to_string()
            } else {
                "DefensiveLowImpact (protección adaptativa)".to_string()
            };
            ctx.log(
                LogLevel::Info,
                LogMessage::WindowsUpdateGuardSkipped {
                    task: "T03 (%WINDIR%\\Temp)",
                    reason,
                },
            );
            crate::core::cleaner::CleanStats::default()
        } else {
            let sys_temp_wl = SafeWhitelist::system_temp_whitelist();
            let tx_p1 = ctx.tx.clone();
            let cb1 = move |f: f64| {
                let _ = tx_p1.send(WorkerEvent::StageSubProgress {
                    tool: String::new(),
                    fraction_01: f * 0.5,
                    display: String::new(),
                });
            };
            clean_directories_parallel_with_options(
                &sys_temp_wl,
                12,
                ctx.cfg.simulation_mode,
                ctx.cfg.cpu_load_pct,
                ctx.cancel,
                ctx.background_mode,
                Some(&cb1),
                &clean_opts,
            )
        };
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
        let s2 = clean_directories_parallel_with_options(
            &sys_cache_wl,
            24,
            ctx.cfg.simulation_mode,
            ctx.cfg.cpu_load_pct,
            ctx.cancel,
            ctx.background_mode,
            Some(&cb2),
            &clean_opts,
        );
        if s2.cancelled {
            return cancelled_outcome(ctx);
        }

        let files = s1.affected_files + s2.affected_files;
        let dirs = s1.affected_dirs + s2.affected_dirs;
        let bytes = s1.bytes_total + s2.bytes_total;
        let locked = s1.skipped_locked + s2.skipped_locked;
        let recent = s1.skipped_recent + s2.skipped_recent;
        let protected = s1.skipped_protected + s2.skipped_protected;
        let mb = (bytes as f64) / 1_048_576.0;

        if ctx.cfg.simulation_mode {
            ctx.log(
                LogLevel::Info,
                LogMessage::T03Sim {
                    files,
                    mb,
                    recent,
                    protected,
                },
            );
            ctx.add_result(
                "03_System_Temp_WER",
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
                    locked,
                    recent,
                    protected,
                },
            );
            ctx.add_result(
                "03_System_Temp_WER",
                "OK",
                &format!("{files} ({mb:.2} MB)"),
                "No (>12h/24h)",
            );
        }
        let sec = st.elapsed().as_secs_f64().max(MIN_STAGE_SEC);
        adaptive_task_telemetry.push(AdaptiveTaskTelemetry {
            id: "T03".to_string(),
            sec,
            files,
            mb,
            locked,
            prot: recent + protected,
        });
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
        let sec = st.elapsed().as_secs_f64().max(MIN_STAGE_SEC);
        adaptive_task_telemetry.push(AdaptiveTaskTelemetry {
            id: "T04".to_string(),
            sec,
            files: bin_items as usize,
            mb: bin_mb,
            locked: 0,
            prot: 0,
        });
        ctx.complete_stage(StageId::T04, st);
    }
    if ctx.is_cancelled() {
        return cancelled_outcome(ctx);
    }

    // =========================================================================
    // T05: Optimización SSD (TRIM) y salud SMART NVMe [Estándar+]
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
                ctx.log(LogLevel::Info, LogMessage::T05TrimSim { letter });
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
                        ctx.log(LogLevel::Ok, LogMessage::T05TrimOk { letter });
                        trim_notes.push(format!("{letter}:TRIM_OK"));
                    }
                    ChildOutcome::Exited { code, .. } => {
                        ctx.log(LogLevel::Info, LogMessage::T05TrimSkipped { letter, code });
                        trim_notes.push(format!("{letter}:{status_skip}"));
                    }
                    ChildOutcome::Failed(e) => {
                        ctx.log(
                            LogLevel::Warn,
                            LogMessage::T05TrimWarn {
                                letter,
                                err: e.clone(),
                            },
                        );
                        ctx.push_operational_warning(
                            OperationalWarnCode::T05TrimWarn,
                            "T05",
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
            "05_SSD_TRIM_SMART",
            if ctx.cfg.simulation_mode { status_sim } else { "OK" },
            &trim_notes.join(", "),
            "No",
        );
        let sec = st.elapsed().as_secs_f64().max(MIN_STAGE_SEC);
        adaptive_task_telemetry.push(AdaptiveTaskTelemetry {
            id: "T05".to_string(),
            sec,
            files: 0,
            mb: 0.0,
            locked: 0,
            prot: 0,
        });
        ctx.complete_stage(StageId::T05, st);
    }
    if ctx.is_cancelled() {
        return cancelled_outcome(ctx);
    }

    // =========================================================================
    // T06: Respaldo preventivo del Registro (FirewallPolicy) [Profundo]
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
        if ctx.cfg.simulation_mode {
            ctx.log(LogLevel::Info, LogMessage::T06Sim);
            ctx.add_result("06_Registry_Backup", status_sim, "FirewallPolicy", ".reg");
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
                            ctx.log(LogLevel::Ok, LogMessage::T06AlreadyUpToDate);
                            ctx.add_result(
                                "06_Registry_Backup",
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
                            ctx.log(LogLevel::Ok, LogMessage::T06Ok);
                            ctx.add_result(
                                "06_Registry_Backup",
                                "OK",
                                "FirewallPolicy (.reg)",
                                ".reg",
                            );
                        }
                        Err(e) => {
                            let _ = fs::remove_file(&reg_tmp);
                            let err = e.to_string();
                            ctx.log(LogLevel::Warn, LogMessage::T06WarnErr { err: err.clone() });
                            ctx.push_operational_warning(
                                OperationalWarnCode::T06RegBackupWarn,
                                "T06",
                                err.clone(),
                            );
                            ctx.add_result("06_Registry_Backup", "WARN", &err, ".reg");
                        }
                    }
                }
                ChildOutcome::Exited { code, .. } => {
                    let _ = fs::remove_file(&reg_tmp);
                    ctx.log(LogLevel::Warn, LogMessage::T06WarnCode { code });
                    ctx.push_operational_warning(
                        OperationalWarnCode::T06RegBackupWarn,
                        "T06",
                        format!("reg.exe code={code}"),
                    );
                    ctx.add_result(
                        "06_Registry_Backup",
                        "WARN",
                        &format!("code={code}"),
                        ".reg",
                    );
                }
                ChildOutcome::Failed(e) => {
                    let _ = fs::remove_file(&reg_tmp);
                    ctx.log(LogLevel::Warn, LogMessage::T06WarnErr { err: e.clone() });
                    ctx.push_operational_warning(
                        OperationalWarnCode::T06RegBackupWarn,
                        "T06",
                        e.clone(),
                    );
                    ctx.add_result("06_Registry_Backup", "WARN", &e, ".reg");
                }
            }
        } else {
            ctx.log(LogLevel::Warn, LogMessage::AdminRequiredSkipped);
            ctx.push_operational_warning(
                OperationalWarnCode::AdminRequiredSkipped,
                "T06",
                no_admin_txt,
            );
            ctx.add_result("06_Registry_Backup", status_skip, no_admin_txt, "N/A");
        }
        let sec = st.elapsed().as_secs_f64().max(MIN_STAGE_SEC);
        adaptive_task_telemetry.push(AdaptiveTaskTelemetry {
            id: "T06".to_string(),
            sec,
            files: 0,
            mb: 0.0,
            locked: 0,
            prot: 0,
        });
        ctx.complete_stage(StageId::T06, st);
    }
    if ctx.is_cancelled() {
        return cancelled_outcome(ctx);
    }

    // =========================================================================
    // T07: Comprobación NTFS, triaje de Minidumps (solo lectura) y Firewall [Estándar+]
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
                        LogMessage::T07DriveResult {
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
                        LogMessage::T07DriveErr {
                            letter,
                            err: e.clone(),
                        },
                    );
                    ctx.push_operational_warning(
                        OperationalWarnCode::T07DriveQueryWarn,
                        "T07",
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
            LogMessage::T07Minidumps {
                total: dumps.total,
                recent_7d: dumps.recent_7d,
            },
        );
        if ctx.cfg.simulation_mode {
            ctx.log(LogLevel::Info, LogMessage::T07FirewallSim);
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
                        ctx.log(LogLevel::Ok, LogMessage::T07FirewallOk);
                    } else {
                        ctx.log(LogLevel::Warn, LogMessage::T07FirewallWarn);
                    }
                }
                ChildOutcome::Exited { .. } | ChildOutcome::Failed(_) => {
                    ctx.firewall_service_ok = Some(false);
                    ctx.log(LogLevel::Warn, LogMessage::T07FirewallWarn);
                }
            }
        }
        ctx.add_result(
            "07_NTFS_Dumps_Firewall",
            if ctx.cfg.simulation_mode { status_sim } else { "OK" },
            &format!(
                "{} | Minidumps={}/{} (7d)",
                summary.join(", "),
                dumps.recent_7d,
                dumps.total
            ),
            if en { "Read-only" } else { "Solo lectura" },
        );
        let sec = st.elapsed().as_secs_f64().max(MIN_STAGE_SEC);
        adaptive_task_telemetry.push(AdaptiveTaskTelemetry {
            id: "T07".to_string(),
            sec,
            files: 0,
            mb: 0.0,
            locked: 0,
            prot: 0,
        });
        ctx.complete_stage(StageId::T07, st);
    }
    if ctx.is_cancelled() {
        return cancelled_outcome(ctx);
    }

    // =========================================================================
    // T08: Verificación solo lectura de imagen Windows (DISM /CheckHealth + /ScanHealth) [Profundo]
    //      Jamás detiene servicios de Windows Update ni modifica el almacén de componentes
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
        if ctx.cfg.simulation_mode {
            ctx.log(LogLevel::Info, LogMessage::T08DismSim);
            ctx.add_result(
                "08_DISM_ScanHealth_RO",
                status_sim,
                "DISM /CheckHealth + /ScanHealth",
                if en { "Read-only" } else { "Solo lectura" },
            );
        } else if let Some(reason) = wu_conflict {
            ctx.log(
                LogLevel::Info,
                LogMessage::WindowsUpdateGuardSkipped {
                    task: "T08 (DISM /ScanHealth)",
                    reason: reason.to_string(),
                },
            );
            ctx.push_operational_warning(
                OperationalWarnCode::WindowsUpdateActiveSkipped,
                "T08",
                reason,
            );
            ctx.add_result("08_DISM_ScanHealth_RO", status_skip, reason, "N/A");
        } else if ctx.is_admin {
            let dism = sys_tool("dism.exe");
            // Paso rápido /CheckHealth (solo lectura)
            if let ChildOutcome::Cancelled = run_child_tool(
                &dism,
                &["/Online", "/Cleanup-Image", "/CheckHealth"],
                120,
                false,
                ctx.tx,
                ctx.cancel,
                ctx.background_mode,
                ctx.cfg.lang,
            ) {
                return cancelled_outcome(ctx);
            }
            // Paso completo /ScanHealth (100 % solo lectura, sin modificar WinSxS ni CBS)
            match run_child_tool(
                &dism,
                &["/Online", "/Cleanup-Image", "/ScanHealth"],
                900,
                true,
                ctx.tx,
                ctx.cancel,
                ctx.background_mode,
                ctx.cfg.lang,
            ) {
                ChildOutcome::Cancelled => return cancelled_outcome(ctx),
                ChildOutcome::Exited { code, output } => {
                    let reports_corruption = dism_output_reports_corruption(&output);
                    if code == 0 && !reports_corruption {
                        ctx.log(LogLevel::Ok, LogMessage::T08DismOk);
                        ctx.add_result(
                            "08_DISM_ScanHealth_RO",
                            "OK",
                            "code=0 (read-only)",
                            if en { "Read-only" } else { "Solo lectura" },
                        );
                    } else {
                        ctx.log(LogLevel::Warn, LogMessage::T08DismRepairableWarn { code });
                        ctx.push_operational_warning(
                            OperationalWarnCode::T08DismWarn,
                            "T08",
                            if reports_corruption {
                                format!("DISM /ScanHealth repairable (code={code})")
                            } else {
                                format!("DISM /ScanHealth code={code}")
                            },
                        );
                        ctx.add_result(
                            "08_DISM_ScanHealth_RO",
                            "WARN",
                            &format!("code={code}"),
                            if en { "Read-only" } else { "Solo lectura" },
                        );
                    }
                }
                ChildOutcome::Failed(e) => {
                    ctx.log(LogLevel::Error, LogMessage::T08DismErrExec { err: e.clone() });
                    ctx.add_result("08_DISM_ScanHealth_RO", "ERROR", &e, "N/A");
                }
            }
        } else {
            ctx.log(LogLevel::Warn, LogMessage::AdminRequiredSkipped);
            ctx.add_result("08_DISM_ScanHealth_RO", status_skip, no_admin_txt, "N/A");
        }
        let sec = st.elapsed().as_secs_f64().max(MIN_STAGE_SEC);
        adaptive_task_telemetry.push(AdaptiveTaskTelemetry {
            id: "T08".to_string(),
            sec,
            files: 0,
            mb: 0.0,
            locked: 0,
            prot: 0,
        });
        ctx.complete_stage(StageId::T08, st);
    }
    if ctx.is_cancelled() {
        return cancelled_outcome(ctx);
    }

    // =========================================================================
    // T09: Verificación solo lectura SFC (/verifyonly) y repositorio WMI [Profundo]
    //      Sin reconstrucciones de contadores ni reinicios destructivos de pila de red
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
            ctx.log(LogLevel::Info, LogMessage::T09SfcSim);
            ctx.add_result(
                "09_SFC_VerifyOnly_WMI",
                status_sim,
                "SFC /verifyonly + WMI",
                if en { "Read-only" } else { "Solo lectura" },
            );
        } else if ctx.is_admin {
            let mut sfc_status = "OK";
            if let Some(reason) = wu_conflict {
                ctx.log(
                    LogLevel::Info,
                    LogMessage::WindowsUpdateGuardSkipped {
                        task: "T09 (sfc /verifyonly)",
                        reason: reason.to_string(),
                    },
                );
                ctx.push_operational_warning(
                    OperationalWarnCode::WindowsUpdateActiveSkipped,
                    "T09",
                    reason,
                );
                sfc_status = status_skip;
            } else {
                let sfc = sys_tool("sfc.exe");
                match run_child_tool(
                    &sfc,
                    &["/verifyonly"],
                    900,
                    true,
                    ctx.tx,
                    ctx.cancel,
                    ctx.background_mode,
                    ctx.cfg.lang,
                ) {
                    ChildOutcome::Cancelled => return cancelled_outcome(ctx),
                    ChildOutcome::Exited { code, output } => {
                        let reports_violation = sfc_output_reports_violations(&output);
                        if code == 0 && !reports_violation {
                            ctx.log(LogLevel::Ok, LogMessage::T09SfcOk);
                        } else {
                            sfc_status = "WARN";
                            ctx.log(LogLevel::Warn, LogMessage::T09SfcWarnCode { code });
                            ctx.push_operational_warning(
                                OperationalWarnCode::T09SfcWarn,
                                "T09",
                                if reports_violation {
                                    format!("sfc /verifyonly integrity violations (code={code})")
                                } else {
                                    format!("sfc /verifyonly code={code}")
                                },
                            );
                        }
                    }
                    ChildOutcome::Failed(e) => {
                        sfc_status = "ERROR";
                        ctx.log(LogLevel::Error, LogMessage::T09SfcErrExec { err: e });
                    }
                }
            }
            if ctx.is_cancelled() {
                return cancelled_outcome(ctx);
            }

            // Verificación WMI: repara únicamente si reporta inconsistencia real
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
                    let wmi_inconsistent =
                        lower.contains("inconsistent") || lower.contains("incoherente");
                    ctx.log(
                        if wmi_inconsistent {
                            LogLevel::Warn
                        } else {
                            LogLevel::Ok
                        },
                        LogMessage::T09WmiStatus { output: clean },
                    );
                    if wmi_inconsistent {
                        if let ChildOutcome::Cancelled = run_child_tool(
                            &winmgmt,
                            &["/salvagerepository"],
                            120,
                            false,
                            ctx.tx,
                            ctx.cancel,
                            ctx.background_mode,
                            ctx.cfg.lang,
                        ) {
                            return cancelled_outcome(ctx);
                        }
                        ctx.log(LogLevel::Ok, LogMessage::T09WmiSalvaged);
                    }
                }
                ChildOutcome::Failed(e) => {
                    ctx.log(LogLevel::Warn, LogMessage::T09WmiWarnErr { err: e.clone() });
                    ctx.push_operational_warning(OperationalWarnCode::T09WmiWarn, "T09", e);
                }
            }
            ctx.add_result(
                "09_SFC_VerifyOnly_WMI",
                sfc_status,
                "SFC /verifyonly + WMI verify",
                if en { "Read-only" } else { "Solo lectura" },
            );
        } else {
            ctx.log(LogLevel::Warn, LogMessage::AdminRequiredSkipped);
            ctx.add_result("09_SFC_VerifyOnly_WMI", status_skip, no_admin_txt, "N/A");
        }
        let sec = st.elapsed().as_secs_f64().max(MIN_STAGE_SEC);
        adaptive_task_telemetry.push(AdaptiveTaskTelemetry {
            id: "T09".to_string(),
            sec,
            files: 0,
            mb: 0.0,
            locked: 0,
            prot: 0,
        });
        ctx.complete_stage(StageId::T09, st);
    }
    if ctx.is_cancelled() {
        return cancelled_outcome(ctx);
    }

    // =========================================================================
    // T10: Escáner paralelo de integridad de archivos personales v2 [Profundo]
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
        let scan_roots = default_personal_scan_roots();
        let tx_scan = ctx.tx.clone();
        let cb_scan = move |f: f64| {
            let _ = tx_scan.send(WorkerEvent::StageSubProgress {
                tool: String::new(),
                fraction_01: f,
                display: String::new(),
            });
        };
        let summary = scan_personal_files_parallel_with_threads(
            &scan_roots,
            &ctx.cfg.integrity_exclude_dirs,
            ctx.cfg.cpu_load_pct,
            ctx.cancel,
            ctx.background_mode,
            Some(adaptive_plan.recommended_threads),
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
                LogMessage::T10CorruptFile {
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
            LogMessage::T10Summary {
                corrupt: corrupt_count,
                scanned: summary.total_scanned,
            },
        );
        ctx.add_result(
            "10_Personal_Integrity",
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
        let sec = st.elapsed().as_secs_f64().max(MIN_STAGE_SEC);
        adaptive_task_telemetry.push(AdaptiveTaskTelemetry {
            id: "T10".to_string(),
            sec,
            files: summary.total_scanned,
            mb: 0.0,
            locked: summary.skipped_locked,
            prot: summary.excluded_dirs,
        });
        ctx.complete_stage(StageId::T10, st);
    }
    if ctx.is_cancelled() {
        return cancelled_outcome(ctx);
    }

    // =========================================================================
    // RPT: Informe localizado, retención de 20 logs y cierre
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
    let _ = prune_old_report_logs(&ctx.cfg.paths.logs_dir, MAX_REPORT_LOGS_KEEP);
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
            total_profile_tasks: Some(10),
            initial_eta_sec: ctx.cfg.initial_eta_sec,
            actual_sec,
            errors: ctx.error_count,
            operational_warnings: ctx.operational_warnings.clone(),
            dirty_ntfs_volumes: ctx.dirty_ntfs_volumes.clone(),
            firewall_service_ok: ctx.firewall_service_ok,
            corrupt_files_count: corrupt_count,
            corrupt_file_paths: corrupt_paths,
            adaptive_plan: Box::new(adaptive_plan),
            adaptive_task_telemetry,
        }),
        primary_ssd: Box::new(primary_ssd),
        specs: Box::new(specs),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v130_profiles_are_strictly_progressive_and_safe_for_windows_update() {
        let basic = Profile::Basico.default_tasks();
        let standard = Profile::Estandar.default_tasks();
        let deep = Profile::Profundo.default_tasks();

        // Básico: estrictamente T01 + T02 (2 tareas, riesgo cero)
        assert_eq!(basic.iter().filter(|&&b| b).count(), 2);
        assert!(basic[0] && basic[1]);
        for &heavy in &basic[2..] {
            assert!(!heavy, "Basic profile must not include heavy/system tasks");
        }

        // Estándar: 6 tareas seguras (sin Windows Update, sin DISM/SFC/escáner)
        assert_eq!(standard.iter().filter(|&&b| b).count(), 6);
        for i in 0..10 {
            if basic[i] {
                assert!(standard[i], "Standard must include all Basic tasks");
            }
        }
        assert!(!standard[5] && !standard[7] && !standard[8] && !standard[9]);

        // Profundo: todas las 10 tareas seguras
        assert_eq!(deep.iter().filter(|&&b| b).count(), 10);
        assert_eq!(TASK_KEYS.len(), 10);
        assert!(!TASK_KEYS.iter().any(|k| k.starts_with("OPT")));

        // Verificar que ninguna tarea activa usa comandos destructivos de Windows Update o red
        let src = include_str!("tasks.rs");
        let prod_code = src.split("#[cfg(test)]").next().unwrap_or(src);
        for forbidden in [
            "/ResetBase",
            "/StartComponentCleanup",
            "/RestoreHealth",
            "SoftwareDistribution",
            "winsock",
            "lodctr",
            "cryptsvc",
            "run_general_optimization",
        ] {
            assert!(
                !prod_code.contains(forbidden),
                "Active tasks.rs must never invoke forbidden Windows Update/destructive token: {forbidden}"
            );
        }
    }

    #[test]
    fn risk_confirmation_triggers_only_for_deep_or_advanced_diagnostic_tasks() {
        let basic = Profile::Basico.default_tasks();
        let standard = Profile::Estandar.default_tasks();
        let deep = Profile::Profundo.default_tasks();

        assert!(!requires_risk_confirmation(Profile::Basico, &basic, false));
        assert!(!requires_risk_confirmation(Profile::Estandar, &standard, false));
        assert!(requires_risk_confirmation(Profile::Profundo, &deep, false));

        // En Estándar, activar T08 (DISM RO), T09 (SFC RO/WMI) o T10 (escáner personal) dispara confirmación
        for adv_idx in [7usize, 8, 9] {
            let mut custom = standard;
            custom[adv_idx] = true;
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
            ("Profundo".to_string(), false, 10)
        );
        assert_eq!(
            resolve_maintenance_profile_label(Language::En, Profile::Profundo, &deep_all),
            ("Deep".to_string(), false, 10)
        );
        assert_eq!(
            resolve_maintenance_profile_label(Language::Es, Profile::Estandar, &std_all),
            ("Estándar".to_string(), false, 6)
        );
        assert_eq!(
            resolve_maintenance_profile_label(Language::En, Profile::Basico, &basic_all),
            ("Basic".to_string(), false, 2)
        );

        let mut only_t10 = [false; 10];
        only_t10[9] = true;
        assert_eq!(
            resolve_maintenance_profile_label(Language::Es, Profile::Profundo, &only_t10),
            ("Personalizado (1/10)".to_string(), true, 1)
        );
        assert_eq!(
            resolve_maintenance_profile_label(Language::En, Profile::Estandar, &only_t10),
            ("Custom (1/10)".to_string(), true, 1)
        );
    }

    #[test]
    fn dism_and_sfc_parsers_reject_healthy_es_en_and_detect_real_corruption() {
        // DISM sano en inglés y español jamás debe dar falso positivo
        assert!(!dism_output_reports_corruption(
            "Deployment Image Servicing and Management tool\nNo component store corruption detected.\nThe operation completed successfully."
        ));
        assert!(!dism_output_reports_corruption(
            "Herramienta Administración y mantenimiento de imágenes de implementación\nNo se detectaron daños en el almacén de componentes.\nLa operación se completó correctamente."
        ));
        assert!(!dism_output_reports_corruption(
            "No se detectó ningún daño en el almacén de componentes."
        ));

        // DISM realmente dañado/reparable sí dispara alerta
        assert!(dism_output_reports_corruption(
            "The component store is repairable.\nThe operation completed successfully."
        ));
        assert!(dism_output_reports_corruption(
            "El almacén de componentes es reparable.\nLa operación se completó correctamente."
        ));

        // SFC sano en inglés y español jamás debe dar falso positivo
        assert!(!sfc_output_reports_violations(
            "Windows Resource Protection did not find any integrity violations."
        ));
        assert!(!sfc_output_reports_violations(
            "Protección de recursos de Windows no encontró ninguna infracción de integridad."
        ));
        assert!(!sfc_output_reports_violations(
            "Protección de recursos de Windows no encontró infracciones de integridad."
        ));

        // SFC con infracciones reales sí dispara alerta
        assert!(sfc_output_reports_violations(
            "Windows Resource Protection found integrity violations. Details are included in the CBS.Log."
        ));
        assert!(sfc_output_reports_violations(
            "Protección de recursos de Windows encontró infracciones de integridad."
        ));
    }

    #[test]
    fn console_decoder_handles_utf16le_utf8_and_cp850_spanish_with_cr_progress() {
        // 1. Stream UTF-16 LE con \r intermedios (como sfc.exe real en español)
        let sfc_text =
            "Comprobación 35% completada.\rComprobación 100% completada.\r\nProtección de recursos de Windows no encontró ninguna infracción de integridad.\r\n";
        let mut utf16_bytes = vec![0xFFu8, 0xFEu8];
        for u in sfc_text.encode_utf16() {
            utf16_bytes.extend_from_slice(&u.to_le_bytes());
        }
        let mut chunks = Vec::new();
        read_console_chunks(std::io::Cursor::new(utf16_bytes), |c| chunks.push(c));
        assert_eq!(chunks.len(), 3);
        assert_eq!(parse_live_percent(&chunks[0]), Some(35.0));
        assert_eq!(parse_live_percent(&chunks[1]), Some(100.0));
        assert!(chunks[2].contains("encontró") && chunks[2].contains("infracción"));
        assert!(!sfc_output_reports_violations(&chunks.join("\n")));

        // 2. Stream OEM CP850 con acentos (como dism.exe en español: ó=0xA2, ñ=0xA4, é=0x82) y \r
        let mut cp850 = Vec::new();
        cp850.extend_from_slice(b"[=== 42.0% ===]\rNo se detectaron da\xA4os en el almac\x82n de componentes.\r\nLa operaci\xA2n se complet\xA2 correctamente.\r\n");
        let mut dism_chunks = Vec::new();
        read_console_chunks(std::io::Cursor::new(cp850), |c| dism_chunks.push(c));
        assert_eq!(dism_chunks.len(), 3);
        assert_eq!(parse_live_percent(&dism_chunks[0]), Some(42.0));
        assert!(dism_chunks[1].contains("daños") && dism_chunks[1].contains("almacén"));
        assert!(!dism_output_reports_corruption(&dism_chunks.join("\n")));
    }
}
