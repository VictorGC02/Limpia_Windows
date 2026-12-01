use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::core::adaptive::AdaptiveStateSummary;
use crate::hardware::VolumeSpaceInfo;
use crate::i18n::{
    health_reason_corrupt_files, health_reason_cpu_temp_crit, health_reason_cpu_temp_high,
    health_reason_critical_events_low_info, health_reason_critical_events_summary,
    health_reason_disk_free_crit, health_reason_disk_free_low, health_reason_disk_health_crit,
    health_reason_disk_health_wear, health_reason_disk_media_errors,
    health_reason_disk_smart_alert, health_reason_disk_temp_crit, health_reason_disk_temp_high,
    health_reason_firewall_inactive, health_reason_gpu_temp_crit, health_reason_gpu_temp_high,
    health_reason_last_run_errors, health_reason_minidumps_isolated_info,
    health_reason_minidumps_recent, health_reason_ntfs_dirty,
    health_reason_operational_warnings_info, health_reason_pending_file_renames_info,
    health_reason_pending_reboot, health_reason_ram_temp_crit, health_reason_ram_temp_high,
    state_label, theme_mode_label, Language, LanguagePreference,
};
use crate::APP_VERSION;

pub const METRICS_SCHEMA_VERSION: u32 = 2;
pub const TASK_CATALOG_VERSION: u32 = 3;
pub const INTEGRITY_SCANNER_VERSION: u32 = 2;
pub const MAX_PERSISTED_CORRUPT_PATHS: usize = 25;
pub const MAX_REG_BACKUPS_KEEP: usize = 3;
pub const MAX_REPORT_LOGS_KEEP: usize = 20;
pub const MIN_STORED_STAGE_SEC: f64 = 0.05;
pub const MAX_ETA_RECENT_RUNS: usize = 10;

// Umbrales térmicos conservadores (cero falsos positivos bajo carga normal/gaming)
pub const NVME_TEMP_WARN_C: i32 = 70;
pub const NVME_TEMP_CRIT_C: i32 = 80;
pub const GPU_TEMP_WARN_C: i32 = 85;
pub const GPU_TEMP_CRIT_C: i32 = 92;
pub const CPU_TEMP_WARN_C: i32 = 90;
pub const CPU_TEMP_CRIT_C: i32 = 95;
pub const RAM_TEMP_WARN_C: i32 = 58;
pub const RAM_TEMP_CRIT_C: i32 = 65;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    Auto,
    Dark,
    Light,
}

impl ThemeMode {
    pub fn label_for(self, lang: Language) -> &'static str {
        theme_mode_label(lang, self)
    }
}

const fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    pub theme_mode: ThemeMode,
    pub language: LanguagePreference,
    pub notify_on_complete: bool,
    pub pawnio_prompt_dismissed: bool,
    /// Exclusiones adicionales opcionales para el escáner personal T10 (nombre de carpeta o subruta).
    pub integrity_exclude_dirs: Vec<String>,
    /// Comprobar actualizaciones oficiales en GitHub al iniciar (con cooldown de 6 h).
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    /// Versión omitida explícitamente por el usuario ("Omitir esta versión").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_update_version: Option<String>,
    /// Última marca temporal UNIX (segundos) en que se consultó GitHub Releases.
    #[serde(default)]
    pub last_update_check_epoch: u64,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme_mode: ThemeMode::Auto,
            language: LanguagePreference::Auto,
            notify_on_complete: true,
            pawnio_prompt_dismissed: false,
            integrity_exclude_dirs: Vec::new(),
            auto_check_updates: true,
            skipped_update_version: None,
            last_update_check_epoch: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemHealthState {
    Optimo,
    Advertencia,
    NoOptimo,
    Critico,
}

impl SystemHealthState {
    /// Correspondencia biyectiva estricta puntuación ↔ estado:
    /// - `85..=100` -> `Óptimo`
    /// - `65..=84`  -> `Advertencia`
    /// - `40..=64`  -> `No Óptimo`
    /// - `0..=39`   -> `Crítico`
    pub const fn from_score(score: u8) -> Self {
        if score >= 85 {
            SystemHealthState::Optimo
        } else if score >= 65 {
            SystemHealthState::Advertencia
        } else if score >= 40 {
            SystemHealthState::NoOptimo
        } else {
            SystemHealthState::Critico
        }
    }

    pub fn label_for(self, lang: Language) -> &'static str {
        state_label(lang, self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HealthRuleSeverity {
    Info,
    Warning,
    Suboptimal,
    Critical,
}

impl HealthRuleSeverity {
    pub const fn as_str(self) -> &'static str {
        match self {
            HealthRuleSeverity::Info => "info",
            HealthRuleSeverity::Warning => "warning",
            HealthRuleSeverity::Suboptimal => "suboptimal",
            HealthRuleSeverity::Critical => "critical",
        }
    }
}

/// Identificador tipado de guías resolutivas mostradas en el desplegable `⋮`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActionGuideId {
    SsdSmartCritical,
    SsdHealthCritical,
    SsdMediaErrors,
    SsdHealthWear,
    SsdTempHigh,
    GpuTempHigh,
    CpuTempHigh,
    RamTempHigh,
    DiskSpaceLow,
    RealPendingReboot,
    RecentMinidumps,
    CriticalEvents7d,
    NtfsDirtyVolume,
    FirewallInactive,
    CorruptFiles,
    LastRunErrors,
    OperationalRecycleBin,
    OperationalDns,
    OperationalTrim,
    OperationalRegBackup,
    OperationalDriveQuery,
    OperationalDism,
    OperationalSfc,
    OperationalWmi,
    OperationalWindowsUpdateGuard,
    OperationalAdminRequired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum OperationalWarnCode {
    #[default]
    T04RecycleBinWarn,
    T04DnsFlushWarn,
    #[serde(alias = "T06_TRIM_WARN")]
    T05TrimWarn,
    #[serde(alias = "T07_REG_BACKUP_WARN")]
    T06RegBackupWarn,
    #[serde(alias = "T08_DRIVE_QUERY_WARN")]
    T07DriveQueryWarn,
    T08DismWarn,
    #[serde(alias = "T11_SFC_WARN")]
    T09SfcWarn,
    #[serde(alias = "T11_WMI_WARN")]
    T09WmiWarn,
    WindowsUpdateActiveSkipped,
    AdminRequiredSkipped,
    #[serde(other)]
    LegacyObsolete,
}

impl OperationalWarnCode {
    pub const fn guide_id(self) -> ActionGuideId {
        match self {
            OperationalWarnCode::T04RecycleBinWarn => ActionGuideId::OperationalRecycleBin,
            OperationalWarnCode::T04DnsFlushWarn => ActionGuideId::OperationalDns,
            OperationalWarnCode::T05TrimWarn => ActionGuideId::OperationalTrim,
            OperationalWarnCode::T06RegBackupWarn => ActionGuideId::OperationalRegBackup,
            OperationalWarnCode::T07DriveQueryWarn => ActionGuideId::OperationalDriveQuery,
            OperationalWarnCode::T08DismWarn => ActionGuideId::OperationalDism,
            OperationalWarnCode::T09SfcWarn => ActionGuideId::OperationalSfc,
            OperationalWarnCode::T09WmiWarn => ActionGuideId::OperationalWmi,
            OperationalWarnCode::WindowsUpdateActiveSkipped => {
                ActionGuideId::OperationalWindowsUpdateGuard
            }
            OperationalWarnCode::AdminRequiredSkipped | OperationalWarnCode::LegacyObsolete => {
                ActionGuideId::OperationalAdminRequired
            }
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OperationalWarningRecord {
    pub code: OperationalWarnCode,
    pub stage: String,
    pub detail: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HealthRuleBreakdown {
    pub rule_id: String,
    pub severity: String,
    pub penalty: i32,
    pub measured_value: String,
    pub threshold: String,
    pub degrades_global_state: bool,
    pub detail: String,
}

#[derive(Debug, Clone)]
pub struct HealthFinding {
    pub rule_id: &'static str,
    pub severity: HealthRuleSeverity,
    pub guide: Option<ActionGuideId>,
    pub penalty: i32,
    pub measured_value: String,
    pub threshold: String,
    pub traceability: String,
    pub degrades_global_state: bool,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub struct HealthAssessment {
    pub state: SystemHealthState,
    pub score: u8,
    pub reasons: Vec<String>,
    pub findings: Vec<HealthFinding>,
    pub breakdown: Vec<HealthRuleBreakdown>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ThermalSnapshot {
    pub pawn_io_available: bool,
    pub cpu_temp_c: Option<i32>,
    pub cpu_temp_source: Option<String>,
    pub cpu_temp_peak_session_c: Option<i32>,
    pub ram_temp_avg_c: Option<i32>,
    pub ram_dimms_temp_c: Vec<i32>,
    pub ram_temp_source: Option<String>,
    pub ram_temp_peak_session_c: Option<i32>,
    pub gpu_temp_c: Option<i32>,
    pub gpu_temp_source: Option<String>,
    pub gpu_temp_peak_session_c: Option<i32>,
    pub ssd_temp_c: Option<i32>,
    pub ssd_temp_source: Option<String>,
    pub ssd_temp_peak_session_c: Option<i32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NvmeLifetimeSnapshot {
    pub model: String,
    pub power_on_hours: Option<u64>,
    pub tb_written: Option<f64>,
    pub wear_pct: Option<u8>,
    pub available_spare_pct: Option<u8>,
    pub media_errors: u64,
    pub critical_warning: u8,
    pub source_method: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HardwareSnapshot {
    pub cpu_avg_session_pct: Option<f32>,
    pub cpu_peak_session_pct: Option<f32>,
    pub ram_avg_session_pct: Option<f32>,
    pub ram_peak_session_pct: Option<f32>,
    pub gpu_avg_session_pct: Option<f32>,
    pub gpu_peak_session_pct: Option<f32>,
    pub session_samples: u64,
    pub volumes: Vec<VolumeSpaceInfo>,
    pub nvme_lifetime: Option<NvmeLifetimeSnapshot>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RebootDiagnostics {
    pub real_pending_reboot_reasons: Vec<String>,
    pub real_pending_reboot_keys: Vec<String>,
    pub informational_pending_file_renames_count: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PersistedCorruptFile {
    pub path: String,
    pub reason_code: String,
    pub reason_detail: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StabilityDiagnostics {
    pub minidumps_total: i32,
    pub minidumps_recent48h: i32,
    pub minidumps_recent7d: i32,
    pub latest_minidump_age_days: Option<f64>,
    pub recent_critical_events48h: Option<i32>,
    pub recent_critical_events7d: Option<i32>,
    pub top_critical_event_source: Option<String>,
    pub recent_app_crashes7d: Option<i32>,
    pub dirty_ntfs_volumes: Vec<String>,
    pub firewall_service_ok: Option<bool>,
    pub last_run_real_errors: i32,
    pub last_run_operational_warnings: Vec<OperationalWarningRecord>,
    pub integrity_scanner_version: u32,
    pub corrupt_file_paths: Vec<PersistedCorruptFile>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TaskEtaStats {
    pub ema_sec: f64,
    pub sample_count: u32,
    pub last_actual_sec: f64,
    pub rel_error_ewma: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EtaRunRecord {
    pub timestamp: String,
    pub profile: String,
    pub eta_initial_sec: f64,
    pub actual_sec: f64,
    pub abs_error_sec: f64,
    pub rel_error_pct: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_tasks: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_profile_tasks: Option<usize>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EtaCalibrationMetrics {
    pub per_task: HashMap<String, TaskEtaStats>,
    pub recent_runs: Vec<EtaRunRecord>,
}

impl EtaCalibrationMetrics {
    pub fn record_run(&mut self, rec: EtaRunRecord) {
        self.recent_runs.push(rec);
        if self.recent_runs.len() > MAX_ETA_RECENT_RUNS {
            let excess = self.recent_runs.len() - MAX_ETA_RECENT_RUNS;
            self.recent_runs.drain(0..excess);
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct PurgeReport {
    pub files_removed: usize,
    pub duplicates_removed: usize,
    pub bytes_freed: u64,
    pub kept_relevant: usize,
}

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub logs_dir: PathBuf,
    pub assets_dir: PathBuf,
    pub metrics_path: PathBuf,
    pub settings_path: PathBuf,
    pub diario_path: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Self {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."));

        Self::from_exe_dir(&exe_dir)
    }

    pub fn from_exe_dir(exe_dir: &Path) -> Self {
        let base_root = detect_portable_root(exe_dir);
        let logs_dir = base_root.join("logs");
        let assets_dir = base_root.join("assets");

        Self {
            metrics_path: logs_dir.join("system_metrics.json"),
            settings_path: logs_dir.join("settings.json"),
            diario_path: logs_dir.join("Diario_Cambios.json"),
            logs_dir,
            assets_dir,
        }
    }
}

fn detect_portable_root(exe_dir: &Path) -> PathBuf {
    let mut cur = exe_dir;
    for _ in 0..3 {
        let is_target_dir = cur
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.eq_ignore_ascii_case("target"))
            .unwrap_or(false);
        if is_target_dir {
            if let Some(parent) = cur.parent() {
                if parent.join("Cargo.toml").is_file() {
                    return parent.to_path_buf();
                }
            }
        }
        match cur.parent() {
            Some(p) => cur = p,
            None => break,
        }
    }
    exe_dir.to_path_buf()
}

/// Pesos iniciales calibrados (segundos) para Limpia Windows v1.3.0 (catálogo seguro de 10 tareas):
/// - Básico (`T01`, `T02`, `RPT`): ~2.15 s
/// - Estándar (`T01..T05`, `T07`, `RPT`): ~11.65 s
/// - Profundo (`T01..T10`, `RPT`): ~59.75 s (DISM/SFC en solo lectura, sin tocar Windows Update)
pub fn default_task_durations() -> HashMap<String, f64> {
    let entries = [
        ("T01", 1.2),
        ("T02", 0.8),
        ("T03", 1.0),
        ("T04", 1.2),
        ("T05", 6.5),
        ("T06", 0.6),
        ("T07", 0.8),
        ("T08", 18.0),
        ("T09", 25.0),
        ("T10", 4.5),
        ("RPT", 0.15),
    ];
    entries
        .iter()
        .map(|(k, v)| ((*k).to_string(), *v))
        .collect()
}

fn is_valid_v130_task_key(key: &str) -> bool {
    matches!(
        key,
        "T01" | "T02" | "T03" | "T04" | "T05" | "T06" | "T07" | "T08" | "T09" | "T10" | "RPT"
    )
}

const fn default_legacy_schema_version() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SystemMetrics {
    #[serde(default = "default_legacy_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub task_catalog_version: u32,
    pub app_version: String,
    pub last_updated: String,
    // Campos planos conservados para retrocompatibilidad 1.0.x
    pub ssd_health_pct: i32,
    pub ssd_temp_c: i32,
    pub ssd_wear_pct: i32,
    pub ssd_critical_warning: i32,
    pub ssd_media_errors: i64,
    pub ssd_model: String,
    pub system_drive_free_pct: i32,
    pub pending_reboot_count: i32,
    pub pending_reboot_reasons: Vec<String>,
    pub minidump_count: i32,
    pub corrupt_files_count: i32,
    pub recent_critical_events7d: i32,
    pub recent_app_crashes7d: i32,
    pub last_run_timestamp: String,
    pub last_run_mode: String,
    pub last_run_errors: i32,
    pub last_run_warnings: i32,
    pub evaluated_score: u8,
    pub evaluated_state: String,
    pub evaluated_reasons: Vec<String>,
    pub task_durations_ema: HashMap<String, f64>,
    // Bloques estructurados v2 (diagnóstico determinista, térmicas y calibración ETA)
    pub health_breakdown: Vec<HealthRuleBreakdown>,
    pub thermal: ThermalSnapshot,
    pub hardware_snapshot: HardwareSnapshot,
    pub reboot_diagnostics: RebootDiagnostics,
    #[serde(default)]
    pub stability_diagnostics: StabilityDiagnostics,
    pub eta_metrics: EtaCalibrationMetrics,
    #[serde(default)]
    pub adaptive_state: AdaptiveStateSummary,
}

impl Default for SystemMetrics {
    fn default() -> Self {
        Self {
            schema_version: METRICS_SCHEMA_VERSION,
            task_catalog_version: TASK_CATALOG_VERSION,
            app_version: APP_VERSION.to_string(),
            last_updated: current_timestamp_iso(),
            ssd_health_pct: -1,
            ssd_temp_c: -1,
            ssd_wear_pct: -1,
            ssd_critical_warning: 0,
            ssd_media_errors: 0,
            ssd_model: String::new(),
            system_drive_free_pct: -1,
            pending_reboot_count: 0,
            pending_reboot_reasons: Vec::new(),
            minidump_count: 0,
            corrupt_files_count: 0,
            recent_critical_events7d: 0,
            recent_app_crashes7d: 0,
            last_run_timestamp: String::new(),
            last_run_mode: String::new(),
            last_run_errors: 0,
            last_run_warnings: 0,
            evaluated_score: 100,
            evaluated_state: state_label(Language::Es, SystemHealthState::Optimo).to_string(),
            evaluated_reasons: Vec::new(),
            task_durations_ema: default_task_durations(),
            health_breakdown: Vec::new(),
            thermal: ThermalSnapshot::default(),
            hardware_snapshot: HardwareSnapshot::default(),
            reboot_diagnostics: RebootDiagnostics::default(),
            stability_diagnostics: StabilityDiagnostics {
                integrity_scanner_version: INTEGRITY_SCANNER_VERSION,
                ..StabilityDiagnostics::default()
            },
            eta_metrics: EtaCalibrationMetrics::default(),
            adaptive_state: AdaptiveStateSummary::default(),
        }
    }
}

/// Función pura 100 % determinista — fuente única de verdad para puntuación, estado y advertencias.
/// Garantiza correspondencia biyectiva estricta `score` ↔ `state` y cero falsos positivos.
pub fn evaluate_system_health(metrics: &SystemMetrics, lang: Language) -> HealthAssessment {
    let mut score: i32 = 100;
    let mut has_critical = false;
    let mut has_suboptimal = false;
    let mut has_warning = false;
    let mut findings: Vec<HealthFinding> = Vec::new();

    let mut push_finding = |rule_id: &'static str,
                            severity: HealthRuleSeverity,
                            guide: Option<ActionGuideId>,
                            penalty: i32,
                            measured_value: String,
                            threshold: String,
                            traceability: String,
                            reason: String| {
        let degrades = !matches!(severity, HealthRuleSeverity::Info);
        if degrades {
            score -= penalty;
            match severity {
                HealthRuleSeverity::Critical => has_critical = true,
                HealthRuleSeverity::Suboptimal => has_suboptimal = true,
                HealthRuleSeverity::Warning => has_warning = true,
                HealthRuleSeverity::Info => {}
            }
        }
        findings.push(HealthFinding {
            rule_id,
            severity,
            guide,
            penalty: if degrades { penalty } else { 0 },
            measured_value,
            threshold,
            traceability,
            degrades_global_state: degrades,
            reason,
        });
    };

    // 1. NVMe SMART salud, critical_warning y media_errors
    let ssd_src = metrics
        .thermal
        .ssd_temp_source
        .as_deref()
        .unwrap_or("NVMe Log 0x02");
    if metrics.ssd_critical_warning != 0 {
        push_finding(
            "SSD_CRITICAL_WARNING",
            HealthRuleSeverity::Critical,
            Some(ActionGuideId::SsdSmartCritical),
            65,
            format!("0x{:02X}", metrics.ssd_critical_warning),
            "!= 0".to_string(),
            format!("critical_warning=0x{:02X} [{ssd_src}]", metrics.ssd_critical_warning),
            health_reason_disk_smart_alert(lang),
        );
    }
    if metrics.ssd_health_pct >= 0 && metrics.ssd_health_pct < 50 {
        push_finding(
            "SSD_HEALTH_CRITICAL",
            HealthRuleSeverity::Critical,
            Some(ActionGuideId::SsdHealthCritical),
            65,
            format!("{}%", metrics.ssd_health_pct),
            "< 50%".to_string(),
            format!("{}% [{ssd_src}]", metrics.ssd_health_pct),
            health_reason_disk_health_crit(lang, metrics.ssd_health_pct),
        );
    } else if metrics.ssd_health_pct >= 50 && metrics.ssd_health_pct < 80 {
        let pen = (80 - metrics.ssd_health_pct).clamp(20, 36);
        push_finding(
            "SSD_HEALTH_WEAR",
            HealthRuleSeverity::Suboptimal,
            Some(ActionGuideId::SsdHealthWear),
            pen,
            format!("{}%", metrics.ssd_health_pct),
            "< 80%".to_string(),
            format!("{}% [{ssd_src}]", metrics.ssd_health_pct),
            health_reason_disk_health_wear(lang, metrics.ssd_health_pct),
        );
    }
    if metrics.ssd_media_errors > 0 {
        push_finding(
            "SSD_MEDIA_ERRORS",
            HealthRuleSeverity::Critical,
            Some(ActionGuideId::SsdMediaErrors),
            65,
            metrics.ssd_media_errors.to_string(),
            "> 0".to_string(),
            format!("media_errors={} [{ssd_src}]", metrics.ssd_media_errors),
            health_reason_disk_media_errors(lang, metrics.ssd_media_errors),
        );
    }

    // 2. Temperaturas conservadoras (NVMe 70/80, GPU 85/92, CPU 90/95, RAM 58/65; None/N/A = 0 penalización)
    let ssd_temp = metrics
        .thermal
        .ssd_temp_c
        .or_else(|| (metrics.ssd_temp_c > 0).then_some(metrics.ssd_temp_c));
    if let Some(t) = ssd_temp {
        if t >= NVME_TEMP_CRIT_C {
            push_finding(
                "SSD_TEMP_CRITICAL",
                HealthRuleSeverity::Critical,
                Some(ActionGuideId::SsdTempHigh),
                65,
                format!("{t} °C"),
                format!(">= {NVME_TEMP_CRIT_C} °C"),
                format!("{t} °C [{ssd_src}]"),
                health_reason_disk_temp_crit(lang, t),
            );
        } else if t >= NVME_TEMP_WARN_C {
            push_finding(
                "SSD_TEMP_HIGH",
                HealthRuleSeverity::Warning,
                Some(ActionGuideId::SsdTempHigh),
                12,
                format!("{t} °C"),
                format!(">= {NVME_TEMP_WARN_C} °C"),
                format!("{t} °C [{ssd_src}]"),
                health_reason_disk_temp_high(lang, t),
            );
        }
    }

    if let Some(t) = metrics.thermal.gpu_temp_c {
        let gsrc = metrics.thermal.gpu_temp_source.as_deref().unwrap_or("GPU");
        if t >= GPU_TEMP_CRIT_C {
            push_finding(
                "GPU_TEMP_CRITICAL",
                HealthRuleSeverity::Critical,
                Some(ActionGuideId::GpuTempHigh),
                65,
                format!("{t} °C"),
                format!(">= {GPU_TEMP_CRIT_C} °C"),
                format!("{t} °C [{gsrc}]"),
                health_reason_gpu_temp_crit(lang, t),
            );
        } else if t >= GPU_TEMP_WARN_C {
            push_finding(
                "GPU_TEMP_HIGH",
                HealthRuleSeverity::Warning,
                Some(ActionGuideId::GpuTempHigh),
                12,
                format!("{t} °C"),
                format!(">= {GPU_TEMP_WARN_C} °C"),
                format!("{t} °C [{gsrc}]"),
                health_reason_gpu_temp_high(lang, t),
            );
        }
    }

    if let Some(t) = metrics.thermal.cpu_temp_c {
        let csrc = metrics
            .thermal
            .cpu_temp_source
            .as_deref()
            .unwrap_or("PawnIO");
        if t >= CPU_TEMP_CRIT_C {
            push_finding(
                "CPU_TEMP_CRITICAL",
                HealthRuleSeverity::Critical,
                Some(ActionGuideId::CpuTempHigh),
                65,
                format!("{t} °C"),
                format!(">= {CPU_TEMP_CRIT_C} °C"),
                format!("{t} °C [{csrc}]"),
                health_reason_cpu_temp_crit(lang, t),
            );
        } else if t >= CPU_TEMP_WARN_C {
            push_finding(
                "CPU_TEMP_HIGH",
                HealthRuleSeverity::Warning,
                Some(ActionGuideId::CpuTempHigh),
                12,
                format!("{t} °C"),
                format!(">= {CPU_TEMP_WARN_C} °C"),
                format!("{t} °C [{csrc}]"),
                health_reason_cpu_temp_high(lang, t),
            );
        }
    }

    if let Some(t) = metrics.thermal.ram_temp_avg_c {
        let rsrc = metrics
            .thermal
            .ram_temp_source
            .as_deref()
            .unwrap_or("PawnIO SMBus");
        let dimm_note = if metrics.thermal.ram_dimms_temp_c.len() > 1 {
            let list: Vec<String> = metrics
                .thermal
                .ram_dimms_temp_c
                .iter()
                .map(|d| format!("{d}°C"))
                .collect();
            format!("{t} °C ({}) [{rsrc}]", list.join("/"))
        } else {
            format!("{t} °C [{rsrc}]")
        };
        if t >= RAM_TEMP_CRIT_C {
            push_finding(
                "RAM_TEMP_CRITICAL",
                HealthRuleSeverity::Critical,
                Some(ActionGuideId::RamTempHigh),
                65,
                format!("{t} °C"),
                format!(">= {RAM_TEMP_CRIT_C} °C"),
                dimm_note,
                health_reason_ram_temp_crit(lang, t),
            );
        } else if t >= RAM_TEMP_WARN_C {
            push_finding(
                "RAM_TEMP_HIGH",
                HealthRuleSeverity::Warning,
                Some(ActionGuideId::RamTempHigh),
                12,
                format!("{t} °C"),
                format!(">= {RAM_TEMP_WARN_C} °C"),
                dimm_note,
                health_reason_ram_temp_high(lang, t),
            );
        }
    }

    // 3. Espacio libre en disco del sistema
    if metrics.system_drive_free_pct >= 0 && metrics.system_drive_free_pct < 5 {
        push_finding(
            "DISK_FREE_CRITICAL",
            HealthRuleSeverity::Critical,
            Some(ActionGuideId::DiskSpaceLow),
            65,
            format!("{}%", metrics.system_drive_free_pct),
            "< 5%".to_string(),
            format!("SystemDrive={} %", metrics.system_drive_free_pct),
            health_reason_disk_free_crit(lang, metrics.system_drive_free_pct),
        );
    } else if metrics.system_drive_free_pct >= 5 && metrics.system_drive_free_pct < 12 {
        push_finding(
            "DISK_FREE_LOW",
            HealthRuleSeverity::Suboptimal,
            Some(ActionGuideId::DiskSpaceLow),
            36,
            format!("{}%", metrics.system_drive_free_pct),
            "< 12%".to_string(),
            format!("SystemDrive={} %", metrics.system_drive_free_pct),
            health_reason_disk_free_low(lang, metrics.system_drive_free_pct),
        );
    }

    // 4. Errores reales en la última ejecución (separados de avisos operativos benignos)
    let real_errors = metrics
        .stability_diagnostics
        .last_run_real_errors
        .max(metrics.last_run_errors);
    if real_errors > 0 {
        push_finding(
            "LAST_RUN_ERRORS",
            HealthRuleSeverity::Critical,
            Some(ActionGuideId::LastRunErrors),
            (60 + real_errors).min(65),
            real_errors.to_string(),
            "> 0".to_string(),
            format!("errors={real_errors}"),
            health_reason_last_run_errors(lang, real_errors),
        );
    }

    // 5. Reinicios reales del SO (mantenimiento rutinario Windows -> Advertencia suave -10)
    //    vs PendingFileRenameOperations genérico (solo informativo)
    let real_reboots = &metrics.reboot_diagnostics.real_pending_reboot_reasons;
    if !real_reboots.is_empty() {
        let trace = if !metrics.reboot_diagnostics.real_pending_reboot_keys.is_empty() {
            metrics.reboot_diagnostics.real_pending_reboot_keys.join(", ")
        } else {
            real_reboots.join(", ")
        };
        push_finding(
            "REAL_PENDING_REBOOT",
            HealthRuleSeverity::Warning,
            Some(ActionGuideId::RealPendingReboot),
            10,
            real_reboots.len().to_string(),
            ">= 1".to_string(),
            trace,
            health_reason_pending_reboot(lang, real_reboots),
        );
    }
    if metrics
        .reboot_diagnostics
        .informational_pending_file_renames_count
        > 0
    {
        let cnt = metrics
            .reboot_diagnostics
            .informational_pending_file_renames_count;
        push_finding(
            "PENDING_FILE_RENAMES_INFO",
            HealthRuleSeverity::Info,
            None,
            0,
            cnt.to_string(),
            "info".to_string(),
            format!("PendingFileRenameOperations={cnt}"),
            health_reason_pending_file_renames_info(lang, cnt),
        );
    }

    // 6. Volúmenes NTFS con bit sucio y archivos corruptos
    if !metrics.stability_diagnostics.dirty_ntfs_volumes.is_empty() {
        let vols = metrics.stability_diagnostics.dirty_ntfs_volumes.join(", ");
        push_finding(
            "NTFS_DIRTY_VOLUME",
            HealthRuleSeverity::Suboptimal,
            Some(ActionGuideId::NtfsDirtyVolume),
            36,
            vols.clone(),
            ">= 1".to_string(),
            format!("NTFS dirty={vols}"),
            health_reason_ntfs_dirty(lang, &vols),
        );
    }
    if metrics.corrupt_files_count > 0 {
        let pen = (metrics.corrupt_files_count * 8).clamp(20, 36);
        let trace = if metrics.stability_diagnostics.corrupt_file_paths.is_empty() {
            format!("corrupt_files={}", metrics.corrupt_files_count)
        } else {
            let preview: Vec<String> = metrics
                .stability_diagnostics
                .corrupt_file_paths
                .iter()
                .take(3)
                .map(|entry| {
                    let fname = Path::new(&entry.path)
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| entry.path.clone());
                    let detail = crate::core::cleaner::CorruptReason::from_code(&entry.reason_code)
                        .map(|r| crate::i18n::corrupt_reason_label(lang, r).to_string())
                        .unwrap_or_else(|| entry.reason_detail.clone());
                    format!("{fname} — {detail}")
                })
                .collect();
            let extra = (metrics.corrupt_files_count as usize).saturating_sub(preview.len());
            if extra > 0 {
                format!(
                    "{} (+{extra})",
                    preview.join(" · ")
                )
            } else {
                preview.join(" · ")
            }
        };
        push_finding(
            "CORRUPT_FILES",
            HealthRuleSeverity::Suboptimal,
            Some(ActionGuideId::CorruptFiles),
            pen,
            metrics.corrupt_files_count.to_string(),
            "> 0".to_string(),
            trace,
            health_reason_corrupt_files(lang, metrics.corrupt_files_count),
        );
    }

    // 7. Minidumps proporcionales:
    //    - >= 3 en últimos 7 d -> No Óptimo (-36)
    //    - >= 1 en <= 48 h o 2 en últimos 7 d -> Advertencia (-10)
    //    - 1 único volcado aislado > 48 h (ej. 2.1 d) o antiguos > 7 d -> Informativo (0)
    let recent_7d = metrics.stability_diagnostics.minidumps_recent7d;
    let latest_age = metrics.stability_diagnostics.latest_minidump_age_days;
    let recent_48h = if metrics.stability_diagnostics.minidumps_recent48h > 0 {
        metrics.stability_diagnostics.minidumps_recent48h
    } else if recent_7d > 0 && latest_age.map(|d| d <= 2.0).unwrap_or(false) {
        1
    } else {
        0
    };
    let total_dumps = metrics.stability_diagnostics.minidumps_total.max(recent_7d);
    let age_txt = latest_age
        .map(|d| format!("{d:.1}d"))
        .unwrap_or_else(|| "N/D".to_string());

    if recent_7d >= 3 {
        push_finding(
            "MINIDUMPS_RECENT_MANY",
            HealthRuleSeverity::Suboptimal,
            Some(ActionGuideId::RecentMinidumps),
            36,
            recent_7d.to_string(),
            ">= 3 (<= 7d)".to_string(),
            format!("recent7d={recent_7d}, recent48h={recent_48h}, latest={age_txt}"),
            health_reason_minidumps_recent(lang, recent_7d, latest_age),
        );
    } else if recent_48h >= 1 || recent_7d >= 2 {
        push_finding(
            "MINIDUMPS_RECENT_ACTIVE",
            HealthRuleSeverity::Warning,
            Some(ActionGuideId::RecentMinidumps),
            10,
            if recent_48h >= 1 {
                recent_48h.to_string()
            } else {
                recent_7d.to_string()
            },
            ">= 1 (<= 48h) | >= 2 (7d)".to_string(),
            format!("recent48h={recent_48h}, recent7d={recent_7d}, latest={age_txt}"),
            health_reason_minidumps_recent(lang, recent_7d.max(recent_48h), latest_age),
        );
    } else if total_dumps > 0 {
        push_finding(
            "MINIDUMPS_ISOLATED_OR_OLD_INFO",
            HealthRuleSeverity::Info,
            None,
            0,
            total_dumps.to_string(),
            "info (> 48h aislado / > 7d)".to_string(),
            format!("total={total_dumps}, recent7d={recent_7d}, latest={age_txt}"),
            health_reason_minidumps_isolated_info(lang, total_dumps, latest_age),
        );
    }

    // 8. Eventos críticos reales del Visor de Eventos (`System Level=1`):
    //    - >= 3 en 48 h o >= 10 en 7 d -> Advertencia (-10, o -12 si >= 5 en 48h / >= 15 en 7d)
    //    - 1..=9 en 7 d con < 3 en 48 h -> Informativo (0, sin degradar estado)
    let crit_7d = metrics.stability_diagnostics.recent_critical_events7d;
    let crit_48h = metrics.stability_diagnostics.recent_critical_events48h;
    let top_src = metrics
        .stability_diagnostics
        .top_critical_event_source
        .as_deref();
    let c7 = crit_7d.unwrap_or(0);
    let c48 = crit_48h.unwrap_or(0);
    if c48 >= 3 || c7 >= 10 {
        let pen = if c48 >= 5 || c7 >= 15 { 12 } else { 10 };
        let trace = match (top_src, crit_48h) {
            (Some(src), Some(n48)) => format!("{src} · {n48} (48h) / {c7} (7d)"),
            (Some(src), None) => format!("{src} · {c7} (7d)"),
            (None, Some(n48)) => format!("System Level=1 · {n48} (48h) / {c7} (7d)"),
            (None, None) => format!("System Level=1 · {c7} (7d)"),
        };
        push_finding(
            "CRITICAL_EVENTS_RECENT",
            HealthRuleSeverity::Warning,
            Some(ActionGuideId::CriticalEvents7d),
            pen,
            if c48 >= 3 {
                format!("{c48} (48h) / {c7} (7d)")
            } else {
                c7.to_string()
            },
            ">= 3 (48h) | >= 10 (7d)".to_string(),
            trace,
            health_reason_critical_events_summary(lang, c7, crit_48h, top_src),
        );
    } else if c7 > 0 {
        let trace = match (top_src, crit_48h) {
            (Some(src), Some(n48)) => format!("{src} · {n48} (48h) / {c7} (7d)"),
            (Some(src), None) => format!("{src} · {c7} (7d)"),
            (None, Some(n48)) => format!("System Level=1 · {n48} (48h) / {c7} (7d)"),
            (None, None) => format!("System Level=1 · {c7} (7d)"),
        };
        push_finding(
            "CRITICAL_EVENTS_LOW_INFO",
            HealthRuleSeverity::Info,
            None,
            0,
            c7.to_string(),
            "info (< 3 en 48h y < 10 en 7d)".to_string(),
            trace,
            health_reason_critical_events_low_info(lang, c7, top_src),
        );
    }

    // 9. Servicio de Firewall (mpssvc) comprobado realmente (`None` jamás degrada)
    if metrics.stability_diagnostics.firewall_service_ok == Some(false) {
        push_finding(
            "FIREWALL_INACTIVE",
            HealthRuleSeverity::Warning,
            Some(ActionGuideId::FirewallInactive),
            12,
            "stopped".to_string(),
            "RUNNING".to_string(),
            "service=mpssvc (not RUNNING)".to_string(),
            health_reason_firewall_inactive(lang),
        );
    }

    // 10. Avisos operativos benignos de tareas (informativo a nivel global; tienen su propio menú ⋮)
    let op_warns = &metrics.stability_diagnostics.last_run_operational_warnings;
    if !op_warns.is_empty() {
        let stages: Vec<&str> = op_warns.iter().map(|w| w.stage.as_str()).collect();
        push_finding(
            "OPERATIONAL_WARNINGS_INFO",
            HealthRuleSeverity::Info,
            None,
            0,
            op_warns.len().to_string(),
            "info".to_string(),
            format!("tasks={}", stages.join(",")),
            health_reason_operational_warnings_info(lang, op_warns.len()),
        );
    }

    // Invariante estricta puntuación ↔ estado acotada por la severidad máxima activa:
    // - 0 reglas degradantes -> 100 (Óptimo)
    // - Peor regla = Warning -> 65..=84 (Advertencia; nunca cae a No Óptimo ni a Crítico)
    // - Peor regla = Suboptimal -> 40..=64 (No Óptimo; nunca escala a Crítico sin regla Critical)
    // - >= 1 regla Critical -> 0..=39 (Crítico)
    let raw_score = score.clamp(0, 100);
    let final_score = if has_critical {
        raw_score.clamp(0, 39)
    } else if has_suboptimal {
        raw_score.clamp(40, 64)
    } else if has_warning {
        raw_score.clamp(65, 84)
    } else {
        100
    } as u8;
    let state = SystemHealthState::from_score(final_score);

    let reasons: Vec<String> = findings
        .iter()
        .filter(|f| f.degrades_global_state)
        .map(|f| f.reason.clone())
        .collect();

    let breakdown: Vec<HealthRuleBreakdown> = findings
        .iter()
        .map(|f| HealthRuleBreakdown {
            rule_id: f.rule_id.to_string(),
            severity: f.severity.as_str().to_string(),
            penalty: f.penalty,
            measured_value: f.measured_value.clone(),
            threshold: f.threshold.clone(),
            degrades_global_state: f.degrades_global_state,
            detail: f.reason.clone(),
        })
        .collect();

    HealthAssessment {
        state,
        score: final_score,
        reasons,
        findings,
        breakdown,
    }
}

fn is_legacy_file_rename_reason(reason: &str) -> bool {
    let low = reason.to_lowercase();
    low.contains("operaciones de archivos pendientes")
        || low.contains("pending file rename")
        || low.contains("pendingfilerenameoperations")
}

/// Migra cualquier JSON `1.1.x`, `1.0.x` o `0.x` al esquema actual (`taskCatalogVersion = 3`)
/// sin arrastrar falsos positivos heredados ni claves obsoletas (`OPT*`, antiguo `T05`/`T10`).
fn migrate_loaded_metrics(mut parsed: SystemMetrics) -> SystemMetrics {
    let is_legacy_pre_100 = parsed.app_version.starts_with("0.");
    let is_legacy_v1 = parsed.schema_version < METRICS_SCHEMA_VERSION;
    let needs_catalog_v3 = parsed.task_catalog_version < TASK_CATALOG_VERSION;

    let mut merged_ema = default_task_durations();
    if !is_legacy_pre_100 {
        if needs_catalog_v3 {
            // Reasignar catálogo 1.1.x (12 tareas) -> v1.3.0 (10 tareas seguras):
            // T01..T04 intactas, T06->T05 (TRIM), T07->T06 (Reg), T08->T07 (NTFS/FW), T12->T10 (Integridad), RPT->RPT.
            // Se descartan antiguo T05 (SoftwareDistribution), T10 (WinSxS) y OPT01..OPT04;
            // T08/T09 arrancan con sus nuevos priors rápidos de solo lectura (18 s / 25 s).
            let remap = [
                ("T01", "T01"),
                ("T02", "T02"),
                ("T03", "T03"),
                ("T04", "T04"),
                ("T06", "T05"),
                ("T07", "T06"),
                ("T08", "T07"),
                ("T12", "T10"),
                ("RPT", "RPT"),
            ];
            for (old_k, new_k) in remap {
                if let Some(v) = parsed.task_durations_ema.get(old_k) {
                    if (MIN_STORED_STAGE_SEC..=7200.0).contains(v) && v.is_finite() {
                        merged_ema.insert(new_k.to_string(), (*v * 100.0).round() / 100.0);
                    }
                }
            }
            let mut new_per_task = HashMap::new();
            for (old_k, new_k) in remap {
                if let Some(st) = parsed.eta_metrics.per_task.get(old_k) {
                    new_per_task.insert(new_k.to_string(), st.clone());
                }
            }
            parsed.eta_metrics.per_task = new_per_task;
            parsed.task_catalog_version = TASK_CATALOG_VERSION;
        } else {
            for (k, v) in &parsed.task_durations_ema {
                if is_valid_v130_task_key(k)
                    && (MIN_STORED_STAGE_SEC..=7200.0).contains(v)
                    && v.is_finite()
                {
                    merged_ema.insert(k.clone(), (*v * 100.0).round() / 100.0);
                }
            }
            parsed
                .eta_metrics
                .per_task
                .retain(|k, _| is_valid_v130_task_key(k));
        }
    } else {
        parsed.eta_metrics.per_task.clear();
        parsed.task_catalog_version = TASK_CATALOG_VERSION;
    }
    parsed.task_durations_ema = merged_ema;

    // Filtrar avisos operativos obsoletos (p. ej. antiguo T05_SOFTWARE_DISTRIBUTION_LOCKED)
    parsed
        .stability_diagnostics
        .last_run_operational_warnings
        .retain(|w| w.code != OperationalWarnCode::LegacyObsolete);

    if is_legacy_v1 {
        // 1. Separar falsos reinicios pendientes heredados de PendingFileRenameOperations
        if parsed.reboot_diagnostics.real_pending_reboot_reasons.is_empty()
            && !parsed.pending_reboot_reasons.is_empty()
        {
            let mut real = Vec::new();
            let mut file_renames = 0usize;
            for r in &parsed.pending_reboot_reasons {
                if is_legacy_file_rename_reason(r) {
                    file_renames += 1;
                } else {
                    real.push(r.clone());
                }
            }
            parsed.reboot_diagnostics.real_pending_reboot_reasons = real;
            parsed.reboot_diagnostics.informational_pending_file_renames_count = file_renames;
            parsed.pending_reboot_reasons =
                parsed.reboot_diagnostics.real_pending_reboot_reasons.clone();
            parsed.pending_reboot_count = parsed.pending_reboot_reasons.len() as i32;
        }

        // 2. Migrar minidumpCount y eventos críticos heredados sin asumir antigüedad <= 7d
        if parsed.stability_diagnostics.minidumps_total == 0 && parsed.minidump_count > 0 {
            parsed.stability_diagnostics.minidumps_total = parsed.minidump_count;
        }
        if parsed.stability_diagnostics.recent_critical_events7d.is_none()
            && parsed.recent_critical_events7d > 0
        {
            parsed.stability_diagnostics.recent_critical_events7d =
                Some(parsed.recent_critical_events7d);
        }
        if parsed.stability_diagnostics.recent_app_crashes7d.is_none()
            && parsed.recent_app_crashes7d > 0
        {
            parsed.stability_diagnostics.recent_app_crashes7d = Some(parsed.recent_app_crashes7d);
        }
        if parsed.stability_diagnostics.last_run_real_errors == 0 && parsed.last_run_errors > 0 {
            parsed.stability_diagnostics.last_run_real_errors = parsed.last_run_errors;
        }

        // 3. Migrar temperatura NVMe al bloque thermal v2
        if parsed.thermal.ssd_temp_c.is_none() && parsed.ssd_temp_c > 0 {
            parsed.thermal.ssd_temp_c = Some(parsed.ssd_temp_c);
            parsed.thermal.ssd_temp_source = Some("NVMe Log 0x02".to_string());
        }

        // 4. Si provenía de 1.0.x con EMA inflado (sampleCount=0), recalibrar con pesos base v1.1.0
        if parsed.eta_metrics.per_task.is_empty() {
            parsed.task_durations_ema = default_task_durations();
        }
        parsed.schema_version = METRICS_SCHEMA_VERSION;
    }

    // 5. Migración v1.1.4: descartar conteos de corruptos heredados del escáner v1 (falsos positivos UTF-16/JSONC/NDJSON)
    if parsed.stability_diagnostics.integrity_scanner_version < INTEGRITY_SCANNER_VERSION {
        parsed.corrupt_files_count = 0;
        parsed.stability_diagnostics.corrupt_file_paths.clear();
        parsed.stability_diagnostics.integrity_scanner_version = INTEGRITY_SCANNER_VERSION;
    }

    parsed
}

/// Revalida las rutas persistidas en `stabilityDiagnostics.corruptFilePaths` usando el detector v2.
/// Si alguna dejó de existir o ya no resulta corrupta, actualiza `corruptFilesCount` al instante.
pub fn revalidate_persisted_corrupt_files(metrics: &mut SystemMetrics, lang: Language) -> bool {
    if metrics.stability_diagnostics.integrity_scanner_version < INTEGRITY_SCANNER_VERSION {
        metrics.corrupt_files_count = 0;
        metrics.stability_diagnostics.corrupt_file_paths.clear();
        metrics.stability_diagnostics.integrity_scanner_version = INTEGRITY_SCANNER_VERSION;
        return true;
    }
    if metrics.stability_diagnostics.corrupt_file_paths.is_empty() {
        return false;
    }
    let prev_count = metrics.corrupt_files_count;
    let prev_len = metrics.stability_diagnostics.corrupt_file_paths.len();
    let mut still_corrupt = Vec::new();
    for entry in &metrics.stability_diagnostics.corrupt_file_paths {
        let p = Path::new(&entry.path);
        if let Some(reason) = crate::core::cleaner::revalidate_file_integrity(p) {
            still_corrupt.push(PersistedCorruptFile {
                path: entry.path.clone(),
                reason_code: reason.as_code().to_string(),
                reason_detail: crate::i18n::corrupt_reason_label(lang, reason).to_string(),
            });
        }
    }
    let new_count = still_corrupt.len() as i32;
    metrics.stability_diagnostics.corrupt_file_paths = still_corrupt;
    metrics.corrupt_files_count = new_count;
    new_count != prev_count || metrics.stability_diagnostics.corrupt_file_paths.len() != prev_len
}

pub fn load_metrics(path: &Path, lang: Language) -> SystemMetrics {
    let mut m = SystemMetrics::default();
    if let Ok(raw) = fs::read_to_string(path) {
        let trimmed = raw.trim_start_matches('\u{feff}');
        if let Ok(parsed) = serde_json::from_str::<SystemMetrics>(trimmed) {
            m = migrate_loaded_metrics(parsed);
        }
    }
    sync_evaluated_fields(&mut m, lang);
    m
}

/// Sincroniza en memoria todos los campos derivados de la evaluación determinista (fuente única).
pub fn sync_evaluated_fields(metrics: &mut SystemMetrics, lang: Language) -> HealthAssessment {
    metrics.schema_version = METRICS_SCHEMA_VERSION;
    metrics.pending_reboot_reasons = metrics
        .reboot_diagnostics
        .real_pending_reboot_reasons
        .clone();
    metrics.pending_reboot_count = metrics.pending_reboot_reasons.len() as i32;
    metrics.minidump_count = metrics.stability_diagnostics.minidumps_total;
    metrics.last_run_errors = metrics.stability_diagnostics.last_run_real_errors;
    metrics.last_run_warnings = metrics
        .stability_diagnostics
        .last_run_operational_warnings
        .len() as i32;
    metrics.recent_critical_events7d = metrics
        .stability_diagnostics
        .recent_critical_events7d
        .unwrap_or(0);
    metrics.recent_app_crashes7d = metrics
        .stability_diagnostics
        .recent_app_crashes7d
        .unwrap_or(0);

    let assessment = evaluate_system_health(metrics, lang);
    metrics.evaluated_score = assessment.score;
    metrics.evaluated_state = assessment.state.label_for(lang).to_string();
    metrics.evaluated_reasons = assessment.reasons.clone();
    metrics.health_breakdown = assessment.breakdown.clone();
    assessment
}

pub fn save_metrics(
    path: &Path,
    metrics: &mut SystemMetrics,
    lang: Language,
) -> std::io::Result<()> {
    metrics.app_version = APP_VERSION.to_string();
    metrics.last_updated = current_timestamp_iso();
    let _ = sync_evaluated_fields(metrics, lang);

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(metrics)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    fs::write(path, json)
}

pub fn load_settings(path: &Path) -> AppSettings {
    if let Ok(raw) = fs::read_to_string(path) {
        let trimmed = raw.trim_start_matches('\u{feff}');
        if let Ok(parsed) = serde_json::from_str::<AppSettings>(trimmed) {
            return parsed;
        }
    }
    AppSettings::default()
}

pub fn save_settings(path: &Path, settings: &AppSettings) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(settings)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    fs::write(path, json)
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn is_reg_backup_filename(name_lower: &str) -> bool {
    (name_lower.starts_with("backup_reg_") || name_lower.starts_with("backup_firewallpolicy_"))
        && name_lower.ends_with(".reg")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegBackupOutcome {
    SavedNew { rotated_old: usize },
    UnchangedDuplicate,
}

/// Compara el archivo `.reg` recién exportado (`candidate_tmp`) contra el último backup `.reg`
/// en `logs_dir` byte a byte. Si es idéntico, elimina el temporal sin crear duplicados; si cambió,
/// lo promueve a `final_path` y rota conservando como máximo `max_keep` (3) backups `.reg`.
pub fn deduplicate_and_rotate_reg_backup(
    logs_dir: &Path,
    candidate_tmp: &Path,
    final_path: &Path,
    max_keep: usize,
) -> std::io::Result<RegBackupOutcome> {
    let new_bytes = fs::read(candidate_tmp)?;
    let mut existing: Vec<(PathBuf, SystemTime)> = Vec::new();
    if let Ok(rd) = fs::read_dir(logs_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if !p.is_file() || p == candidate_tmp {
                continue;
            }
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if is_reg_backup_filename(&name.to_ascii_lowercase()) {
                let mtime = entry
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                existing.push((p, mtime));
            }
        }
    }
    existing.sort_by_key(|(_, mt)| std::cmp::Reverse(*mt));

    if let Some((latest_path, _)) = existing.first() {
        if let Ok(latest_bytes) = fs::read(latest_path) {
            if latest_bytes == new_bytes {
                let _ = fs::remove_file(candidate_tmp);
                return Ok(RegBackupOutcome::UnchangedDuplicate);
            }
        }
    }

    fs::rename(candidate_tmp, final_path)?;

    let keep_prev = max_keep.saturating_sub(1);
    let mut rotated_old = 0usize;
    for (old_path, _) in existing.into_iter().skip(keep_prev) {
        if fs::remove_file(&old_path).is_ok() {
            rotated_old += 1;
        }
    }
    Ok(RegBackupOutcome::SavedNew { rotated_old })
}

fn is_protected_core_file(name_lower: &str) -> bool {
    matches!(
        name_lower,
        "system_metrics.json"
            | "settings.json"
            | "diario_cambios.json"
            | "adaptive_telemetry.ndjson"
            | "adaptive_model.json"
    )
}

/// Retención automática de informes `Informe_*.log` en `./logs` (Fase 2):
/// conserva los últimos `max_keep` (20) informes más recientes manteniendo intactos
/// los archivos núcleo (`adaptive_telemetry.ndjson`, `adaptive_model.json`, `system_metrics.json`,
/// `settings.json`, `Diario_Cambios.json`) y la rotación de hasta 3 `.reg`.
pub fn prune_old_report_logs(logs_dir: &Path, max_keep: usize) -> usize {
    if !logs_dir.is_dir() || max_keep == 0 {
        return 0;
    }
    let mut reports: Vec<(PathBuf, SystemTime, String)> = Vec::new();
    let Ok(rd) = fs::read_dir(logs_dir) else {
        return 0;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let low = name.to_ascii_lowercase();
        if is_protected_core_file(&low) {
            continue;
        }
        if low.starts_with("informe_") && low.ends_with(".log") {
            let name_owned = name.to_string();
            let mtime = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            reports.push((p, mtime, name_owned));
        }
    }
    if reports.len() <= max_keep {
        return 0;
    }
    reports.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2)));
    let mut removed = 0usize;
    for (old_path, _, _) in reports.into_iter().skip(max_keep) {
        if fs::remove_file(&old_path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Motor inteligente de purga de artefactos en `./logs` (compatible con informes en ES y EN).
pub fn smart_purge_artifacts(logs_dir: &Path) -> std::io::Result<PurgeReport> {
    let mut rep = PurgeReport::default();
    if !logs_dir.is_dir() {
        return Ok(rep);
    }

    struct FileEntry {
        path: PathBuf,
        name_lower: String,
        size: u64,
        mtime: SystemTime,
    }

    let now = SystemTime::now();
    let max_age = Duration::from_secs(30 * 86_400);

    let mut reports = Vec::new();
    let mut reg_backups = Vec::new();
    let mut diag_dumps = Vec::new();

    for entry in fs::read_dir(logs_dir)? {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let name_lower = name.to_ascii_lowercase();
        if is_protected_core_file(&name_lower) {
            rep.kept_relevant += 1;
            continue;
        }

        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        let size = meta.len();
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);

        if size == 0 || name_lower.ends_with(".tmp") || name_lower.ends_with(".bak") {
            if fs::remove_file(&path).is_ok() {
                rep.files_removed += 1;
                rep.bytes_freed = rep.bytes_freed.saturating_add(size);
            }
            continue;
        }

        let fe = FileEntry {
            path,
            name_lower,
            size,
            mtime,
        };
        if fe.name_lower.starts_with("informe_") && fe.name_lower.ends_with(".log") {
            reports.push(fe);
        } else if is_reg_backup_filename(&fe.name_lower) {
            reg_backups.push(fe);
        } else if fe.name_lower.starts_with("diagnostico_dev_")
            && fe.name_lower.ends_with(".json")
        {
            diag_dumps.push(fe);
        }
    }

    reports.sort_by_key(|f| std::cmp::Reverse(f.mtime));
    let mut kept_general = 0usize;
    let mut kept_error_reports = 0usize;
    let mut kept_sim_reports = 0usize;

    for (idx, f) in reports.into_iter().enumerate() {
        let content = fs::read_to_string(&f.path).unwrap_or_default();
        let is_sim = content.contains("(modo simulado)")
            || content.contains("(simulation mode)")
            || content.contains("DRY-RUN")
            || content.contains("| SIMULADO")
            || content.contains("| SIMULATED");
        let has_diag_errors = content.contains("[ERROR]")
            || content.contains("DAÑADO:")
            || content.contains("CORRUPT:")
            || content.contains("Finalizado con errores")
            || content.contains("Finished with errors")
            || content.contains("| ERROR");
        let is_old = now
            .duration_since(f.mtime)
            .map(|age| age > max_age)
            .unwrap_or(false);

        let keep = if idx == 0 {
            if is_sim {
                kept_sim_reports += 1;
            } else {
                kept_general += 1;
            }
            true
        } else if is_old {
            false
        } else if is_sim {
            if kept_sim_reports < 1 {
                kept_sim_reports += 1;
                true
            } else {
                false
            }
        } else if has_diag_errors && kept_error_reports < 3 {
            kept_error_reports += 1;
            true
        } else if kept_general < 2 && f.size >= 256 {
            kept_general += 1;
            true
        } else {
            false
        };

        if keep {
            rep.kept_relevant += 1;
        } else if fs::remove_file(&f.path).is_ok() {
            rep.files_removed += 1;
            rep.bytes_freed = rep.bytes_freed.saturating_add(f.size);
        }
    }

    reg_backups.sort_by_key(|f| std::cmp::Reverse(f.mtime));
    let mut seen_hashes: HashSet<(u64, u64)> = HashSet::new();
    let mut kept_reg = 0usize;

    for f in reg_backups {
        let hash = fs::read(&f.path).map(|b| fnv1a_64(&b)).unwrap_or(0);
        let sig = (f.size, hash);
        if !seen_hashes.insert(sig) {
            if fs::remove_file(&f.path).is_ok() {
                rep.files_removed += 1;
                rep.duplicates_removed += 1;
                rep.bytes_freed = rep.bytes_freed.saturating_add(f.size);
            }
            continue;
        }
        if kept_reg < MAX_REG_BACKUPS_KEEP {
            kept_reg += 1;
            rep.kept_relevant += 1;
        } else if fs::remove_file(&f.path).is_ok() {
            rep.files_removed += 1;
            rep.bytes_freed = rep.bytes_freed.saturating_add(f.size);
        }
    }

    diag_dumps.sort_by_key(|f| std::cmp::Reverse(f.mtime));
    for (idx, f) in diag_dumps.into_iter().enumerate() {
        if idx < 2 {
            rep.kept_relevant += 1;
        } else if fs::remove_file(&f.path).is_ok() {
            rep.files_removed += 1;
            rep.bytes_freed = rep.bytes_freed.saturating_add(f.size);
        }
    }

    Ok(rep)
}

pub fn current_timestamp_iso() -> String {
    let st = unsafe { GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    )
}

pub fn current_timestamp_display() -> String {
    let st = unsafe { GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    )
}

pub fn current_time_hms() -> String {
    let st = unsafe { GetLocalTime() };
    format!("{:02}:{:02}:{:02}", st.wHour, st.wMinute, st.wSecond)
}

pub fn current_timestamp_compact() -> String {
    let st = unsafe { GetLocalTime() };
    format!(
        "{:04}{:02}{:02}_{:02}{:02}{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::action_guide_content;

    #[test]
    fn v101_real_log_scenario_is_100_percent_deterministic_and_optimal() {
        // Escenario exacto de los logs reales 1.0.1:
        // PendingFileRenameOperations genérico + 1 Minidump antiguo (>7d) + SoftwareDistribution en uso
        // + SSD 99% (35 °C) + C: 45% libre + 0 eventos críticos 7d + 0 errores reales
        let mut m = SystemMetrics {
            ssd_health_pct: 99,
            ssd_temp_c: 35,
            system_drive_free_pct: 45,
            ..SystemMetrics::default()
        };
        m.thermal.ssd_temp_c = Some(35);
        m.thermal.ssd_temp_source = Some("NVMe Log 0x02".to_string());
        m.reboot_diagnostics.informational_pending_file_renames_count = 1;
        m.stability_diagnostics.minidumps_total = 1;
        m.stability_diagnostics.minidumps_recent7d = 0;
        m.stability_diagnostics.latest_minidump_age_days = Some(14.0);
        m.stability_diagnostics.recent_critical_events7d = Some(0);
        m.stability_diagnostics.last_run_real_errors = 0;
        m.stability_diagnostics
            .last_run_operational_warnings
            .push(OperationalWarningRecord {
                code: OperationalWarnCode::WindowsUpdateActiveSkipped,
                stage: "T08".to_string(),
                detail: "TrustedInstaller activo".to_string(),
            });

        let a_es = evaluate_system_health(&m, Language::Es);
        assert_eq!(a_es.score, 100);
        assert_eq!(a_es.state, SystemHealthState::Optimo);
        assert_eq!(a_es.state, SystemHealthState::from_score(a_es.score));
        assert!(a_es.reasons.is_empty());
        // Informativos presentes en breakdown pero sin degradar
        assert!(a_es
            .breakdown
            .iter()
            .any(|b| b.rule_id == "PENDING_FILE_RENAMES_INFO" && !b.degrades_global_state));
        assert!(a_es
            .breakdown
            .iter()
            .any(|b| b.rule_id == "MINIDUMPS_ISOLATED_OR_OLD_INFO" && !b.degrades_global_state));
        assert!(a_es
            .breakdown
            .iter()
            .any(|b| b.rule_id == "OPERATIONAL_WARNINGS_INFO" && !b.degrades_global_state));

        // Verificar que guardar y recargar mantiene coherencia exacta
        let mut synced = m.clone();
        let a2 = sync_evaluated_fields(&mut synced, Language::Es);
        assert_eq!(synced.evaluated_score, a2.score);
        assert_eq!(synced.evaluated_state, "Óptimo");
    }

    #[test]
    fn conservative_thermal_thresholds_and_na_never_cause_false_positives() {
        let mut m = SystemMetrics {
            ssd_health_pct: 99,
            system_drive_free_pct: 50,
            ..SystemMetrics::default()
        };
        // Sin PawnIO / sin sensores (todo None) -> 100 Óptimo sin penalización
        let a_na = evaluate_system_health(&m, Language::Es);
        assert_eq!(a_na.score, 100);
        assert_eq!(a_na.state, SystemHealthState::Optimo);

        // Cargas normales/gaming bajo los nuevos umbrales conservadores -> siguen siendo Óptimo
        m.thermal.ssd_temp_c = Some(66); // antes penalizaba en 62°C; ahora umbral es 70°C
        m.thermal.gpu_temp_c = Some(83); // antes penalizaba en 82°C; ahora umbral es 85°C
        m.thermal.cpu_temp_c = Some(88); // umbral es 90°C
        m.thermal.ram_temp_avg_c = Some(55); // umbral es 58°C
        let a_gaming = evaluate_system_health(&m, Language::Es);
        assert_eq!(a_gaming.score, 100);
        assert_eq!(a_gaming.state, SystemHealthState::Optimo);

        // Advertencias térmicas reales: NVMe 70, GPU 85, CPU 90, RAM 58
        for (label, mutator, expected_guide) in [
            (
                "NVMe 70",
                Box::new(|x: &mut SystemMetrics| x.thermal.ssd_temp_c = Some(70))
                    as Box<dyn Fn(&mut SystemMetrics)>,
                ActionGuideId::SsdTempHigh,
            ),
            (
                "GPU 85",
                Box::new(|x: &mut SystemMetrics| x.thermal.gpu_temp_c = Some(85)),
                ActionGuideId::GpuTempHigh,
            ),
            (
                "CPU 90",
                Box::new(|x: &mut SystemMetrics| x.thermal.cpu_temp_c = Some(90)),
                ActionGuideId::CpuTempHigh,
            ),
            (
                "RAM 58",
                Box::new(|x: &mut SystemMetrics| x.thermal.ram_temp_avg_c = Some(58)),
                ActionGuideId::RamTempHigh,
            ),
        ] {
            let mut tc = SystemMetrics {
                ssd_health_pct: 99,
                system_drive_free_pct: 50,
                ..SystemMetrics::default()
            };
            mutator(&mut tc);
            let a = evaluate_system_health(&tc, Language::Es);
            assert_eq!(a.state, SystemHealthState::Advertencia, "Case {label}");
            assert!(
                (65..=84).contains(&a.score),
                "Case {label} score={}",
                a.score
            );
            assert!(a.findings.iter().any(|f| f.guide == Some(expected_guide)));
        }

        // Críticos térmicos: NVMe 80, GPU 92, CPU 95, RAM 65
        for (label, mutator) in [
            (
                "NVMe 80",
                Box::new(|x: &mut SystemMetrics| x.thermal.ssd_temp_c = Some(80))
                    as Box<dyn Fn(&mut SystemMetrics)>,
            ),
            (
                "GPU 92",
                Box::new(|x: &mut SystemMetrics| x.thermal.gpu_temp_c = Some(92)),
            ),
            (
                "CPU 95",
                Box::new(|x: &mut SystemMetrics| x.thermal.cpu_temp_c = Some(95)),
            ),
            (
                "RAM 65",
                Box::new(|x: &mut SystemMetrics| x.thermal.ram_temp_avg_c = Some(65)),
            ),
        ] {
            let mut tc = SystemMetrics {
                ssd_health_pct: 99,
                system_drive_free_pct: 50,
                ..SystemMetrics::default()
            };
            mutator(&mut tc);
            let a = evaluate_system_health(&tc, Language::En);
            assert_eq!(a.state, SystemHealthState::Critico, "Case {label}");
            assert!(a.score <= 39, "Case {label} score={}", a.score);
        }
    }

    #[test]
    fn real_degradations_trigger_exact_states_and_bilingual_action_guides() {
        let base = SystemMetrics {
            ssd_health_pct: 99,
            system_drive_free_pct: 50,
            ..SystemMetrics::default()
        };

        // Reinicio real CBS/WU -> Advertencia suave (score 65..=84) + guía RealPendingReboot
        let mut reb = base.clone();
        reb.reboot_diagnostics
            .real_pending_reboot_reasons
            .push("Windows Update".to_string());
        reb.reboot_diagnostics
            .real_pending_reboot_keys
            .push("WindowsUpdate\\RebootRequired".to_string());
        let a_reb = evaluate_system_health(&reb, Language::Es);
        assert_eq!(a_reb.state, SystemHealthState::Advertencia);
        assert!((65..=84).contains(&a_reb.score));
        let f_reb = a_reb
            .findings
            .iter()
            .find(|f| f.guide == Some(ActionGuideId::RealPendingReboot))
            .expect("Must have RealPendingReboot finding");
        let g_es = action_guide_content(Language::Es, f_reb.guide.unwrap());
        let g_en = action_guide_content(Language::En, f_reb.guide.unwrap());
        assert!(!g_es.steps.is_empty() && !g_en.steps.is_empty());
        assert_ne!(g_es.title, g_en.title);

        // Minidump reciente (<= 48 h) -> Advertencia + guía RecentMinidumps
        let mut dmp = base.clone();
        dmp.stability_diagnostics.minidumps_total = 1;
        dmp.stability_diagnostics.minidumps_recent48h = 1;
        dmp.stability_diagnostics.minidumps_recent7d = 1;
        dmp.stability_diagnostics.latest_minidump_age_days = Some(0.5);
        let a_dmp = evaluate_system_health(&dmp, Language::Es);
        assert_eq!(a_dmp.state, SystemHealthState::Advertencia);
        assert!(a_dmp
            .findings
            .iter()
            .any(|f| f.guide == Some(ActionGuideId::RecentMinidumps)));

        // SMART degradado + espacio bajo -> No Óptimo (nunca Crítico sin regla Critical)
        let mut low = base.clone();
        low.system_drive_free_pct = 8;
        low.ssd_health_pct = 72;
        let a_low = evaluate_system_health(&low, Language::En);
        assert_eq!(a_low.state, SystemHealthState::NoOptimo);
        assert!((40..=64).contains(&a_low.score));
        assert_eq!(a_low.state, SystemHealthState::from_score(a_low.score));

        let mut smart_crit = base;
        smart_crit.ssd_critical_warning = 0x04;
        let a_crit = evaluate_system_health(&smart_crit, Language::Es);
        assert_eq!(a_crit.state, SystemHealthState::Critico);
        assert!(a_crit.score <= 39);
    }

    #[test]
    fn never_escalates_to_critical_without_critical_rule_and_matches_v110_log_scenario() {
        // 1. Reproducción exacta del escenario real system_metrics.json de v1.1.0:
        //    CBS\RebootPending + 1 Minidump hace 2.1 d + 11 Kernel-Power (41) en 7 d (1 en 48 h)
        //    + 0 reglas Critical -> DEBE ser Advertencia (65..=84), JAMÁS Crítico.
        let mut real_v110 = SystemMetrics {
            ssd_health_pct: 99,
            ssd_temp_c: 43,
            system_drive_free_pct: 37,
            ..SystemMetrics::default()
        };
        real_v110
            .reboot_diagnostics
            .real_pending_reboot_reasons
            .push("Servicio de componentes (CBS)".to_string());
        real_v110
            .reboot_diagnostics
            .real_pending_reboot_keys
            .push("CBS\\RebootPending".to_string());
        real_v110
            .reboot_diagnostics
            .informational_pending_file_renames_count = 1;
        real_v110.stability_diagnostics.minidumps_total = 1;
        real_v110.stability_diagnostics.minidumps_recent48h = 0;
        real_v110.stability_diagnostics.minidumps_recent7d = 1;
        real_v110.stability_diagnostics.latest_minidump_age_days = Some(2.1);
        real_v110.stability_diagnostics.recent_critical_events48h = Some(1);
        real_v110.stability_diagnostics.recent_critical_events7d = Some(11);
        real_v110.stability_diagnostics.top_critical_event_source =
            Some("Kernel-Power (41) x11".to_string());
        real_v110.stability_diagnostics.recent_app_crashes7d = Some(6);
        real_v110.stability_diagnostics.firewall_service_ok = None;

        let a = evaluate_system_health(&real_v110, Language::Es);
        assert_eq!(a.state, SystemHealthState::Advertencia);
        assert!((65..=84).contains(&a.score), "Expected 65..=84, got {}", a.score);
        assert_eq!(a.score, 80);
        assert!(a
            .findings
            .iter()
            .all(|f| f.severity != HealthRuleSeverity::Critical));
        // El minidump aislado de 2.1 d (> 48 h) es informativo y no degrada globalmente
        assert!(a
            .findings
            .iter()
            .any(|f| f.rule_id == "MINIDUMPS_ISOLATED_OR_OLD_INFO" && !f.degrades_global_state));
        // La traza de eventos incluye el proveedor/EventID dominante
        let ev_finding = a
            .findings
            .iter()
            .find(|f| f.rule_id == "CRITICAL_EVENTS_RECENT")
            .expect("Expected CRITICAL_EVENTS_RECENT");
        assert!(ev_finding.traceability.contains("Kernel-Power (41) x11"));

        // 2. Acumular TODAS las reglas Warning simultáneamente jamás cae por debajo de 65 (Advertencia)
        let mut all_warnings = real_v110.clone();
        all_warnings.thermal.ssd_temp_c = Some(74);
        all_warnings.thermal.gpu_temp_c = Some(88);
        all_warnings.thermal.cpu_temp_c = Some(92);
        all_warnings.thermal.ram_temp_avg_c = Some(60);
        all_warnings.stability_diagnostics.minidumps_recent48h = 1;
        all_warnings.stability_diagnostics.firewall_service_ok = Some(false);
        let aw = evaluate_system_health(&all_warnings, Language::Es);
        assert_eq!(aw.state, SystemHealthState::Advertencia);
        assert!(
            (65..=84).contains(&aw.score),
            "Many warnings must stay in 65..=84, got {}",
            aw.score
        );

        // 3. Múltiples reglas Suboptimal + Warning sin ninguna Critical jamás caen por debajo de 40 (No Óptimo)
        let mut many_sub = all_warnings;
        many_sub.ssd_health_pct = 65;
        many_sub.system_drive_free_pct = 8;
        many_sub.corrupt_files_count = 4;
        many_sub.stability_diagnostics.minidumps_recent7d = 4;
        many_sub
            .stability_diagnostics
            .dirty_ntfs_volumes
            .push("C:".to_string());
        let asub = evaluate_system_health(&many_sub, Language::Es);
        assert_eq!(asub.state, SystemHealthState::NoOptimo);
        assert!(
            (40..=64).contains(&asub.score),
            "Suboptimal+Warning must stay in 40..=64, never Critical; got {}",
            asub.score
        );
    }

    #[test]
    fn real_critical_rules_and_isolated_48h_minidump_and_independent_app_crashes() {
        let base = SystemMetrics {
            ssd_health_pct: 99,
            system_drive_free_pct: 45,
            ..SystemMetrics::default()
        };

        // 1 minidump aislado > 48 h + 6 app crashes independientes + firewall None -> 100 Óptimo
        let mut clean = base.clone();
        clean.stability_diagnostics.minidumps_total = 1;
        clean.stability_diagnostics.minidumps_recent48h = 0;
        clean.stability_diagnostics.minidumps_recent7d = 1;
        clean.stability_diagnostics.latest_minidump_age_days = Some(2.1);
        clean.stability_diagnostics.recent_critical_events48h = Some(1);
        clean.stability_diagnostics.recent_critical_events7d = Some(4);
        clean.stability_diagnostics.recent_app_crashes7d = Some(25);
        clean.stability_diagnostics.firewall_service_ok = None;
        let a_clean = evaluate_system_health(&clean, Language::En);
        assert_eq!(a_clean.state, SystemHealthState::Optimo);
        assert_eq!(a_clean.score, 100);

        // Todas las condiciones verdaderamente Critical disparan Crítico (0..=39)
        type MetricMutator = fn(&mut SystemMetrics);
        let critical_mutators: [(&str, MetricMutator); 6] = [
            ("SMART critical_warning", |m| m.ssd_critical_warning = 0x01),
            ("SMART media_errors", |m| m.ssd_media_errors = 2),
            ("SSD health < 50%", |m| m.ssd_health_pct = 42),
            ("C: free < 5%", |m| m.system_drive_free_pct = 3),
            ("CPU critical 96C", |m| m.thermal.cpu_temp_c = Some(96)),
            ("Last run real error", |m| {
                m.stability_diagnostics.last_run_real_errors = 1
            }),
        ];
        for (name, mutator) in critical_mutators {
            let mut m = base.clone();
            mutator(&mut m);
            let a = evaluate_system_health(&m, Language::Es);
            assert_eq!(a.state, SystemHealthState::Critico, "Case {name}");
            assert!(a.score <= 39, "Case {name} score={}", a.score);
        }
    }

    #[test]
    fn migrates_v101_metrics_json_to_v2_and_roundtrips_full_schema() {
        let v101_json = r#"{
            "appVersion": "1.0.1",
            "lastUpdated": "2026-11-28T11:28:19",
            "ssdHealthPct": 99,
            "ssdTempC": 35,
            "ssdWearPct": 1,
            "ssdCriticalWarning": 0,
            "ssdMediaErrors": 0,
            "ssdModel": "Samsung SSD 990 PRO 4TB",
            "systemDriveFreePct": 45,
            "pendingRebootCount": 1,
            "pendingRebootReasons": ["Operaciones de archivos pendientes"],
            "minidumpCount": 1,
            "corruptFilesCount": 0,
            "recentCriticalEvents7d": 0,
            "recentAppCrashes7d": 0,
            "lastRunErrors": 0,
            "lastRunWarnings": 2,
            "evaluatedScore": 56,
            "evaluatedState": "Óptimo",
            "taskDurationsEma": { "OPT01": 1.6, "T05": 6.3 }
        }"#;

        let dir = std::env::temp_dir().join("limpia_win_test_metrics_v110");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("system_metrics.json");
        fs::write(&file, v101_json).unwrap();

        let mut loaded = load_metrics(&file, Language::Es);
        assert_eq!(loaded.schema_version, METRICS_SCHEMA_VERSION);
        assert_eq!(loaded.evaluated_score, 100);
        assert_eq!(loaded.evaluated_state, "Óptimo");
        assert!(loaded.reboot_diagnostics.real_pending_reboot_reasons.is_empty());
        assert_eq!(
            loaded.reboot_diagnostics.informational_pending_file_renames_count,
            1
        );
        assert_eq!(loaded.stability_diagnostics.minidumps_total, 1);
        assert_eq!(loaded.stability_diagnostics.minidumps_recent7d, 0);

        // Rellenar bloques v2 completos (thermal + hardwareSnapshot + etaMetrics) y persistir
        loaded.thermal.pawn_io_available = true;
        loaded.thermal.cpu_temp_c = Some(46);
        loaded.thermal.cpu_temp_source = Some("PawnIO IntelMSR".to_string());
        loaded.thermal.ram_temp_avg_c = Some(37);
        loaded.thermal.ram_dimms_temp_c = vec![36, 38];
        loaded.thermal.ram_temp_source = Some("PawnIO SMBus I801".to_string());
        loaded.thermal.gpu_temp_c = Some(41);
        loaded.thermal.gpu_temp_source = Some("NVML".to_string());
        loaded.eta_metrics.per_task.insert(
            "T01".to_string(),
            TaskEtaStats {
                ema_sec: 0.22,
                sample_count: 3,
                last_actual_sec: 0.19,
                rel_error_ewma: 0.08,
            },
        );
        loaded.eta_metrics.record_run(EtaRunRecord {
            timestamp: "2026-11-28T12:30:00".to_string(),
            profile: "Estándar".to_string(),
            selected_tasks: Some(6),
            total_profile_tasks: Some(10),
            eta_initial_sec: 11.5,
            actual_sec: 10.8,
            abs_error_sec: 0.7,
            rel_error_pct: 6.1,
        });

        save_metrics(&file, &mut loaded, Language::Es).unwrap();
        let raw_saved = fs::read_to_string(&file).unwrap();
        assert!(raw_saved.contains("\"schemaVersion\": 2"));
        assert!(raw_saved.contains("\"healthBreakdown\""));
        assert!(raw_saved.contains("\"thermal\""));
        assert!(raw_saved.contains("\"gpuTempC\": 41"));
        assert!(raw_saved.contains("\"cpuTempC\": 46"));
        assert!(raw_saved.contains("\"ramDimmsTempC\""));
        assert!(raw_saved.contains("\"etaMetrics\""));

        let reloaded = load_metrics(&file, Language::Es);
        assert_eq!(reloaded.thermal.gpu_temp_c, Some(41));
        assert_eq!(reloaded.thermal.cpu_temp_c, Some(46));
        assert_eq!(reloaded.thermal.ram_dimms_temp_c, vec![36, 38]);
        assert_eq!(reloaded.eta_metrics.per_task["T01"].sample_count, 3);
        assert_eq!(reloaded.eta_metrics.recent_runs.len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn migrates_v114_json_pruning_opt_keys_and_remapping_safe_task_catalog_v3() {
        let dir = std::env::temp_dir().join("limpia_win_test_v130_catalog_migrate");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("system_metrics.json");

        let v114_json = r#"{
            "schemaVersion": 2,
            "appVersion": "1.1.4",
            "ssdHealthPct": 99,
            "systemDriveFreePct": 45,
            "taskDurationsEma": {
                "T01": 0.45,
                "T02": 0.62,
                "T05": 3.50,
                "T06": 12.40,
                "T07": 0.55,
                "T08": 1.10,
                "T09": 448.0,
                "T10": 35.0,
                "T11": 112.0,
                "T12": 6.25,
                "OPT01": 0.30,
                "OPT02": 0.60,
                "OPT03": 0.40,
                "OPT04": 0.25,
                "RPT": 0.20
            },
            "stabilityDiagnostics": {
                "integrityScannerVersion": 2,
                "lastRunOperationalWarnings": [
                    { "code": "T05_SOFTWARE_DISTRIBUTION_LOCKED", "stage": "T05", "detail": "locked" },
                    { "code": "T06_TRIM_WARN", "stage": "T06", "detail": "trim" }
                ]
            },
            "etaMetrics": {
                "perTask": {
                    "T06": { "emaSec": 12.4, "sampleCount": 4, "lastActualSec": 11.9, "relErrorEwma": 0.1 },
                    "OPT01": { "emaSec": 0.3, "sampleCount": 2, "lastActualSec": 0.25, "relErrorEwma": 0.1 }
                }
            }
        }"#;
        fs::write(&file, v114_json).unwrap();

        let loaded = load_metrics(&file, Language::Es);
        assert_eq!(loaded.task_catalog_version, TASK_CATALOG_VERSION);
        assert!(!loaded.task_durations_ema.keys().any(|k| k.starts_with("OPT")));
        assert!(!loaded.eta_metrics.per_task.keys().any(|k| k.starts_with("OPT")));
        assert!(!loaded.task_durations_ema.contains_key("T11"));
        assert!(!loaded.task_durations_ema.contains_key("T12"));
        assert!((loaded.task_durations_ema["T05"] - 12.40).abs() < 0.01);
        assert!((loaded.task_durations_ema["T10"] - 6.25).abs() < 0.01);
        assert!(loaded.task_durations_ema["T08"] <= 20.0);
        assert!(loaded.task_durations_ema["T09"] <= 30.0);
        assert_eq!(loaded.eta_metrics.per_task["T05"].sample_count, 4);
        assert_eq!(
            loaded.stability_diagnostics.last_run_operational_warnings.len(),
            1
        );
        assert_eq!(
            loaded.stability_diagnostics.last_run_operational_warnings[0].code,
            OperationalWarnCode::T05TrimWarn
        );

        fs::write(dir.join("adaptive_telemetry.ndjson"), "{}\n").unwrap();
        fs::write(dir.join("adaptive_model.json"), "{}").unwrap();
        for i in 1..=25 {
            fs::write(
                dir.join(format!("Informe_20261201_1000{i:02}.log")),
                format!("report {i}"),
            )
            .unwrap();
        }
        let pruned = prune_old_report_logs(&dir, MAX_REPORT_LOGS_KEEP);
        assert_eq!(pruned, 5);
        assert!(dir.join("adaptive_telemetry.ndjson").exists());
        assert!(dir.join("adaptive_model.json").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_loads_legacy_json_with_pawnio_prompt_dismissed_default_false() {
        let dir = std::env::temp_dir().join("limpia_win_test_settings_v110");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.json");
        fs::write(&file, r#"{"themeMode":"dark","language":"es","notifyOnComplete":true}"#)
            .unwrap();

        let mut loaded = load_settings(&file);
        assert!(!loaded.pawnio_prompt_dismissed);
        loaded.pawnio_prompt_dismissed = true;
        save_settings(&file, &loaded).unwrap();

        let reloaded = load_settings(&file);
        assert!(reloaded.pawnio_prompt_dismissed);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn portable_paths_stay_in_exe_folder_and_recreate_logs_on_demand() {
        let base = std::env::temp_dir().join("limpia_win_test_portable_v110");
        let _ = fs::remove_dir_all(&base);
        let parent_logs = base.join("logs");
        let portable_dir = base.join("MyPortableApp");
        fs::create_dir_all(&parent_logs).unwrap();
        fs::create_dir_all(&portable_dir).unwrap();

        let paths = AppPaths::from_exe_dir(&portable_dir);
        assert_eq!(paths.logs_dir, portable_dir.join("logs"));
        assert!(!paths.logs_dir.exists());

        let def_settings = load_settings(&paths.settings_path);
        assert_eq!(def_settings.language, LanguagePreference::Auto);
        assert!(!def_settings.pawnio_prompt_dismissed);

        save_settings(&paths.settings_path, &def_settings).unwrap();
        assert!(paths.logs_dir.is_dir());
        assert!(paths.settings_path.is_file());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn smart_purge_deduplicates_reg_backups_and_preserves_relevant_logs() {
        let dir = std::env::temp_dir().join("limpia_win_test_smart_purge_v110");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        fs::write(dir.join("system_metrics.json"), "{}").unwrap();
        fs::write(dir.join("settings.json"), "{}").unwrap();
        fs::write(dir.join("Diario_Cambios.json"), "[]").unwrap();

        fs::write(dir.join("stale.tmp"), b"temp").unwrap();
        fs::write(dir.join("Informe_20261101_000000.log"), b"").unwrap();

        fs::write(dir.join("Backup_Reg_20261125_100000.reg"), b"REG_CONTENT_A").unwrap();
        std::thread::sleep(Duration::from_millis(15));
        fs::write(dir.join("Backup_Reg_20261126_100000.reg"), b"REG_CONTENT_A").unwrap();
        std::thread::sleep(Duration::from_millis(15));
        fs::write(dir.join("Backup_Reg_20261127_100000.reg"), b"REG_CONTENT_B").unwrap();

        let pad_body = "X".repeat(320);
        fs::write(
            dir.join("Informe_20261121_100000.log"),
            format!("[ERROR] DISM code 1\n{pad_body}"),
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(15));
        for i in 1..=3 {
            fs::write(
                dir.join(format!("Informe_20261122_10000{i}.log")),
                format!("(simulation mode)\n{pad_body}"),
            )
            .unwrap();
            std::thread::sleep(Duration::from_millis(15));
        }
        for i in 1..=3 {
            fs::write(
                dir.join(format!("Informe_20261127_10000{i}.log")),
                format!("[OK] Clean\n{pad_body}"),
            )
            .unwrap();
            std::thread::sleep(Duration::from_millis(15));
        }

        let report = smart_purge_artifacts(&dir).unwrap();
        assert!(report.files_removed >= 5);
        assert_eq!(report.duplicates_removed, 1);
        assert!(report.bytes_freed > 0);
        assert!(dir.join("system_metrics.json").exists());
        assert!(dir.join("settings.json").exists());
        assert!(dir.join("Diario_Cambios.json").exists());
        assert!(!dir.join("stale.tmp").exists());
        assert!(!dir.join("Informe_20261101_000000.log").exists());
        assert!(dir.join("Informe_20261121_100000.log").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn migrates_v113_stale_corrupt_count_and_revalidates_paths_and_flyout_traceability() {
        let dir = std::env::temp_dir().join("limpia_win_test_v114_corrupt_migrate");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("system_metrics.json");

        // 1a. JSON v1.1.3 sin bloque stabilityDiagnostics pero con corruptFilesCount: 10
        let v113_json = r#"{
            "schemaVersion": 2,
            "appVersion": "1.1.3",
            "ssdHealthPct": 99,
            "systemDriveFreePct": 45,
            "corruptFilesCount": 10,
            "evaluatedScore": 54,
            "evaluatedState": "No Óptimo"
        }"#;
        fs::write(&file, v113_json).unwrap();

        let loaded_minimal = load_metrics(&file, Language::Es);
        assert_eq!(loaded_minimal.corrupt_files_count, 0);
        assert_eq!(
            loaded_minimal.stability_diagnostics.integrity_scanner_version,
            INTEGRITY_SCANNER_VERSION
        );

        // 1b. JSON real de v1.1.3 CON stabilityDiagnostics pero sin integrityScannerVersion
        let v113_real_json = r#"{
            "schemaVersion": 2,
            "appVersion": "1.1.3",
            "ssdHealthPct": 99,
            "systemDriveFreePct": 45,
            "corruptFilesCount": 10,
            "evaluatedScore": 54,
            "evaluatedState": "No Óptimo",
            "stabilityDiagnostics": {
                "minidumpsTotal": 0,
                "dirtyNtfsVolumes": []
            }
        }"#;
        fs::write(&file, v113_real_json).unwrap();

        let mut loaded = load_metrics(&file, Language::Es);
        assert_eq!(loaded.corrupt_files_count, 0);
        assert_eq!(
            loaded.stability_diagnostics.integrity_scanner_version,
            INTEGRITY_SCANNER_VERSION
        );
        assert_eq!(loaded.evaluated_state, "Óptimo");
        assert_eq!(loaded.evaluated_score, 100);

        // 2. Registrar un PDF realmente corrupto en disco -> trazabilidad muestra nombre + causa y persiste al revalidar
        let bad_pdf = dir.join("contrato_danado.pdf");
        fs::write(&bad_pdf, b"%PDF-1.7\n1 0 obj\n<<>>\n").unwrap();
        loaded.corrupt_files_count = 1;
        loaded.stability_diagnostics.corrupt_file_paths = vec![PersistedCorruptFile {
            path: bad_pdf.to_string_lossy().to_string(),
            reason_code: crate::core::cleaner::CorruptReason::TruncatedPdfEof
                .as_code()
                .to_string(),
            reason_detail: crate::i18n::corrupt_reason_label(
                Language::Es,
                crate::core::cleaner::CorruptReason::TruncatedPdfEof,
            )
            .to_string(),
        }];

        let changed_still_bad = revalidate_persisted_corrupt_files(&mut loaded, Language::Es);
        assert!(!changed_still_bad);
        assert_eq!(loaded.corrupt_files_count, 1);

        let a_bad = evaluate_system_health(&loaded, Language::Es);
        assert_eq!(a_bad.state, SystemHealthState::NoOptimo);
        let cf_finding = a_bad
            .findings
            .iter()
            .find(|f| f.rule_id == "CORRUPT_FILES")
            .expect("Expected CORRUPT_FILES finding");
        assert!(
            cf_finding.traceability.contains("contrato_danado.pdf"),
            "Traceability must show affected filename, got: {}",
            cf_finding.traceability
        );
        assert!(
            cf_finding.traceability.contains("%%EOF"),
            "Traceability must include structural reason, got: {}",
            cf_finding.traceability
        );

        // 3. Al reparar o eliminar el archivo y revalidar (botón ↻), limpia la alerta y vuelve a Óptimo
        fs::write(&bad_pdf, b"%PDF-1.7\n1 0 obj\n<<>>\n%%EOF\n").unwrap();
        let changed_fixed = revalidate_persisted_corrupt_files(&mut loaded, Language::Es);
        assert!(changed_fixed);
        assert_eq!(loaded.corrupt_files_count, 0);
        assert!(loaded.stability_diagnostics.corrupt_file_paths.is_empty());
        assert_eq!(loaded.evaluated_state, "Óptimo");
        assert_eq!(loaded.evaluated_score, 100);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reg_backup_deduplication_and_rotation_keeps_max_three_distinct() {
        let dir = std::env::temp_dir().join("limpia_win_test_reg_dedup_v114");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // Respaldo 1 -> guardado
        let tmp1 = dir.join("Backup_Reg_20261128_100001.reg.tmp");
        let fin1 = dir.join("Backup_Reg_20261128_100001.reg");
        fs::write(&tmp1, b"REG_V1").unwrap();
        assert_eq!(
            deduplicate_and_rotate_reg_backup(&dir, &tmp1, &fin1, MAX_REG_BACKUPS_KEEP).unwrap(),
            RegBackupOutcome::SavedNew { rotated_old: 0 }
        );
        assert!(fin1.exists() && !tmp1.exists());

        // Respaldo 2 idéntico al 1 -> descartado sin duplicar
        std::thread::sleep(Duration::from_millis(15));
        let tmp2 = dir.join("Backup_Reg_20261128_100002.reg.tmp");
        let fin2 = dir.join("Backup_Reg_20261128_100002.reg");
        fs::write(&tmp2, b"REG_V1").unwrap();
        assert_eq!(
            deduplicate_and_rotate_reg_backup(&dir, &tmp2, &fin2, MAX_REG_BACKUPS_KEEP).unwrap(),
            RegBackupOutcome::UnchangedDuplicate
        );
        assert!(!fin2.exists() && !tmp2.exists());

        // Respaldos 3, 4 y 5 con contenido distinto -> conserva exactamente los 3 más recientes
        for (idx, payload, expected_rotated) in [
            (3, b"REG_V2", 0usize),
            (4, b"REG_V3", 0usize),
            (5, b"REG_V4", 1usize),
        ] {
            std::thread::sleep(Duration::from_millis(15));
            let tmp = dir.join(format!("Backup_Reg_20261128_10000{idx}.reg.tmp"));
            let fin = dir.join(format!("Backup_Reg_20261128_10000{idx}.reg"));
            fs::write(&tmp, payload).unwrap();
            assert_eq!(
                deduplicate_and_rotate_reg_backup(&dir, &tmp, &fin, MAX_REG_BACKUPS_KEEP).unwrap(),
                RegBackupOutcome::SavedNew {
                    rotated_old: expected_rotated
                }
            );
        }

        let remaining: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.ends_with(".reg"))
            .collect();
        assert_eq!(
            remaining.len(),
            3,
            "Must keep max 3 .reg backups, found: {remaining:?}"
        );
        assert!(!fin1.exists(), "Oldest .reg backup should have been rotated out");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_v130_and_v131_json_loads_with_updater_defaults_and_roundtrips() {
        let legacy_json = r#"{
            "themeMode": "dark",
            "language": "es",
            "notifyOnComplete": true,
            "pawnioPromptDismissed": true,
            "integrityExcludeDirs": ["node_modules"]
        }"#;
        let parsed: AppSettings = serde_json::from_str(legacy_json).unwrap();
        assert!(parsed.auto_check_updates, "autoCheckUpdates must default to true");
        assert!(parsed.skipped_update_version.is_none());
        assert_eq!(parsed.last_update_check_epoch, 0);

        let mut updated = parsed;
        updated.auto_check_updates = false;
        updated.skipped_update_version = Some("1.4.0".to_string());
        updated.last_update_check_epoch = 1_800_000_000;
        let serialized = serde_json::to_string(&updated).unwrap();
        assert!(serialized.contains("\"autoCheckUpdates\":false"));
        assert!(serialized.contains("\"skippedUpdateVersion\":\"1.4.0\""));
        assert!(serialized.contains("\"lastUpdateCheckEpoch\":1800000000"));
        let roundtrip: AppSettings = serde_json::from_str(&serialized).unwrap();
        assert!(!roundtrip.auto_check_updates);
        assert_eq!(roundtrip.skipped_update_version.as_deref(), Some("1.4.0"));
        assert_eq!(roundtrip.last_update_check_epoch, 1_800_000_000);
    }
}
