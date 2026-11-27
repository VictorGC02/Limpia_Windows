use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::i18n::{
    health_reason_corrupt_files, health_reason_critical_events, health_reason_disk_free_crit,
    health_reason_disk_free_low, health_reason_disk_health_crit, health_reason_disk_health_wear,
    health_reason_disk_media_errors, health_reason_disk_smart_alert,
    health_reason_disk_temp_crit, health_reason_disk_temp_high, health_reason_last_run_errors,
    health_reason_last_run_warnings, health_reason_minidumps, health_reason_pending_reboot,
    localize_state_token, state_label, theme_mode_label, Language, LanguagePreference,
};
use crate::APP_VERSION;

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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    pub theme_mode: ThemeMode,
    pub language: LanguagePreference,
    pub notify_on_complete: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme_mode: ThemeMode::Auto,
            language: LanguagePreference::Auto,
            notify_on_complete: true,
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
    pub fn label_for(self, lang: Language) -> &'static str {
        state_label(lang, self)
    }
}

#[derive(Debug, Clone)]
pub struct HealthAssessment {
    pub state: SystemHealthState,
    pub score: u8,
    pub reasons: Vec<String>,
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
    /// Resuelve rutas de forma 100 % portable respecto al directorio del ejecutable (`current_exe()`).
    /// - Si el binario se ejecuta desde `target\debug` o `target\release` durante desarrollo/tests,
    ///   sube al directorio del `Cargo.toml` correspondiente.
    /// - En cualquier otra ubicación (raíz o carpeta portable arbitraria), resuelve `logs\` y `assets\`
    ///   directamente junto a `LimpiaWindows.exe` y **NO** crea `logs\` hasta que sea necesario (bajo demanda).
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
    // Solo subir al root del repositorio si realmente corremos dentro de `...\target\{debug,release}[\\deps]`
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

/// Pesos iniciales (segundos) recalibrados para el reparto de tareas de Limpia Windows v1.0.0:
/// - Básico (`T01`, `T02`, `RPT`): ~6.5 s
/// - Estándar (`T01..T06`, `T08`, `RPT`): ~40.0 s
/// - Profundo (`T01..T12`, `RPT`): ~588.0 s
pub fn default_task_durations() -> HashMap<String, f64> {
    let entries = [
        ("T01", 2.0),   // Temporales de usuario
        ("T02", 2.5),   // Cachés ligeras de usuario
        ("T03", 3.5),   // Temporales de sistema y cachés seguras Windows
        ("T04", 2.0),   // Papelera de reciclaje y caché DNS
        ("T05", 8.0),   // Caché Windows Update (SoftwareDistribution)
        ("T06", 12.0),  // Optimización SSD TRIM y salud SMART
        ("T07", 6.0),   // Respaldo preventivo del Registro
        ("T08", 8.0),   // Comprobación NTFS, volcados y Firewall
        ("T09", 360.0), // Reparación de imagen Windows (DISM /RestoreHealth)
        ("T10", 45.0),  // Limpieza WinSxS (/StartComponentCleanup)
        ("T11", 125.0), // Archivos protegidos (SFC /scannow), WMI y red avanzada
        ("T12", 12.0),  // Escáner paralelo de integridad de archivos personales
        ("RPT", 2.0),   // Informe y métricas
        ("OPT01", 2.0),
        ("OPT02", 3.5),
        ("OPT03", 2.0),
        ("OPT04", 2.0),
    ];
    entries
        .iter()
        .map(|(k, v)| ((*k).to_string(), *v))
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SystemMetrics {
    pub app_version: String,
    pub last_updated: String,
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
}

impl Default for SystemMetrics {
    fn default() -> Self {
        Self {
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
        }
    }
}

/// Motor compuesto de diagnóstico y puntuación de salud (0–100) con umbrales duros de seguridad.
/// Todas las cadenas visibles pasan estrictamente por `src\i18n.rs`.
pub fn assess_system_health(metrics: &SystemMetrics, lang: Language) -> HealthAssessment {
    let mut score: i32 = 100;
    let mut hard_critical = false;
    let mut hard_suboptimal = false;
    let mut reasons = Vec::new();

    if metrics.ssd_critical_warning != 0 {
        hard_critical = true;
        score -= 55;
        reasons.push(health_reason_disk_smart_alert(lang));
    }
    if metrics.ssd_health_pct >= 0 && metrics.ssd_health_pct < 50 {
        hard_critical = true;
        score -= 45;
        reasons.push(health_reason_disk_health_crit(lang, metrics.ssd_health_pct));
    } else if metrics.ssd_health_pct >= 50 && metrics.ssd_health_pct < 80 {
        hard_suboptimal = true;
        score -= (80 - metrics.ssd_health_pct).min(28);
        reasons.push(health_reason_disk_health_wear(lang, metrics.ssd_health_pct));
    } else if metrics.ssd_health_pct >= 80 && metrics.ssd_health_pct < 95 {
        score -= ((95 - metrics.ssd_health_pct) / 3).max(1);
    }

    if metrics.ssd_media_errors > 0 {
        hard_critical = true;
        score -= 40;
        reasons.push(health_reason_disk_media_errors(lang, metrics.ssd_media_errors));
    }

    if metrics.ssd_temp_c >= 70 {
        hard_critical = true;
        score -= 35;
        reasons.push(health_reason_disk_temp_crit(lang, metrics.ssd_temp_c));
    } else if metrics.ssd_temp_c >= 62 {
        hard_suboptimal = true;
        score -= 16;
        reasons.push(health_reason_disk_temp_high(lang, metrics.ssd_temp_c));
    }

    if metrics.system_drive_free_pct >= 0 && metrics.system_drive_free_pct < 5 {
        hard_critical = true;
        score -= 40;
        reasons.push(health_reason_disk_free_crit(lang, metrics.system_drive_free_pct));
    } else if metrics.system_drive_free_pct >= 5 && metrics.system_drive_free_pct < 12 {
        hard_suboptimal = true;
        score -= 20;
        reasons.push(health_reason_disk_free_low(lang, metrics.system_drive_free_pct));
    }

    if metrics.last_run_errors > 0 {
        hard_critical = true;
        score -= (metrics.last_run_errors * 18).min(45);
        reasons.push(health_reason_last_run_errors(lang, metrics.last_run_errors));
    }

    if metrics.pending_reboot_count > 0 {
        hard_suboptimal = true;
        score -= 18;
        reasons.push(health_reason_pending_reboot(lang));
    }

    if metrics.corrupt_files_count > 0 {
        hard_suboptimal = true;
        score -= (metrics.corrupt_files_count * 8).min(24);
        reasons.push(health_reason_corrupt_files(lang, metrics.corrupt_files_count));
    }

    if metrics.minidump_count >= 3 {
        hard_suboptimal = true;
        score -= 20;
        reasons.push(health_reason_minidumps(lang, metrics.minidump_count, true));
    } else if metrics.minidump_count > 0 {
        score -= 10;
        reasons.push(health_reason_minidumps(lang, metrics.minidump_count, false));
    }

    if metrics.last_run_warnings >= 2 {
        hard_suboptimal = true;
        score -= 16;
        reasons.push(health_reason_last_run_warnings(lang, metrics.last_run_warnings));
    } else if metrics.last_run_warnings == 1 {
        score -= 8;
        reasons.push(health_reason_last_run_warnings(lang, 1));
    }

    if metrics.recent_critical_events7d >= 5 {
        score -= ((metrics.recent_critical_events7d - 3) * 2).min(18);
        reasons.push(health_reason_critical_events(
            lang,
            metrics.recent_critical_events7d,
        ));
    }

    let final_score = score.clamp(0, 100) as u8;
    let state = if hard_critical || final_score < 40 {
        SystemHealthState::Critico
    } else if hard_suboptimal || final_score < 65 {
        SystemHealthState::NoOptimo
    } else if !reasons.is_empty() || final_score < 85 {
        SystemHealthState::Advertencia
    } else {
        SystemHealthState::Optimo
    };

    HealthAssessment {
        state,
        score: final_score,
        reasons,
    }
}

pub fn load_metrics(path: &Path, lang: Language) -> SystemMetrics {
    let mut m = SystemMetrics::default();
    if let Ok(raw) = fs::read_to_string(path) {
        let trimmed = raw.trim_start_matches('\u{feff}');
        if let Ok(parsed) = serde_json::from_str::<SystemMetrics>(trimmed) {
            let mut merged_ema = default_task_durations();
            // Los perfiles v1.0.0 reordenan T01..T12: migrar limpio desde versiones 0.x sin contaminar EMA
            let is_legacy_schema = parsed.app_version.starts_with("0.");
            if !is_legacy_schema {
                for (k, v) in &parsed.task_durations_ema {
                    if (0.5..=7200.0).contains(v) {
                        merged_ema.insert(k.clone(), *v);
                    }
                }
            }
            m = parsed;
            m.task_durations_ema = merged_ema;
        }
    }
    let assessment = assess_system_health(&m, lang);
    m.evaluated_score = assessment.score;
    m.evaluated_state = localize_state_token(lang, assessment.state.label_for(lang)).to_string();
    m.evaluated_reasons = assessment.reasons;
    m
}

pub fn save_metrics(
    path: &Path,
    metrics: &mut SystemMetrics,
    lang: Language,
) -> std::io::Result<()> {
    metrics.app_version = APP_VERSION.to_string();
    metrics.last_updated = current_timestamp_iso();
    let assessment = assess_system_health(metrics, lang);
    metrics.evaluated_score = assessment.score;
    metrics.evaluated_state =
        localize_state_token(lang, assessment.state.label_for(lang)).to_string();
    metrics.evaluated_reasons = assessment.reasons;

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

fn is_protected_core_file(name_lower: &str) -> bool {
    matches!(
        name_lower,
        "system_metrics.json" | "settings.json" | "diario_cambios.json"
    )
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
        } else if fe.name_lower.starts_with("backup_reg_") && fe.name_lower.ends_with(".reg") {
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
        if kept_reg < 2 {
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

    #[test]
    fn evaluates_composite_health_score_and_states() {
        let base = SystemMetrics {
            ssd_health_pct: 99,
            ssd_temp_c: 42,
            system_drive_free_pct: 45,
            ..SystemMetrics::default()
        };
        let a_opt = assess_system_health(&base, Language::Es);
        assert_eq!(a_opt.state, SystemHealthState::Optimo);
        assert_eq!(a_opt.score, 100);
        assert!(a_opt.reasons.is_empty());

        let mut warn = base.clone();
        warn.last_run_warnings = 1;
        let a_warn = assess_system_health(&warn, Language::Es);
        assert_eq!(a_warn.state, SystemHealthState::Advertencia);
        assert!(a_warn.score < 100 && a_warn.score >= 85);

        let mut subopt = base.clone();
        subopt.pending_reboot_count = 1;
        subopt.ssd_health_pct = 72;
        subopt.system_drive_free_pct = 9;
        let a_no_es = assess_system_health(&subopt, Language::Es);
        assert_eq!(a_no_es.state, SystemHealthState::NoOptimo);
        assert_eq!(a_no_es.state.label_for(Language::Es), "No Óptimo");
        assert!(a_no_es.score < 65);
        assert_eq!(a_no_es.reasons.len(), 3);

        let a_no_en = assess_system_health(&subopt, Language::En);
        assert_eq!(a_no_en.state.label_for(Language::En), "Suboptimal");
        assert!(a_no_en
            .reasons
            .iter()
            .any(|r| r.contains("Pending Windows reboot")));

        let mut crit = base;
        crit.last_run_errors = 1;
        let a_crit_es = assess_system_health(&crit, Language::Es);
        assert_eq!(a_crit_es.state, SystemHealthState::Critico);
        assert_eq!(a_crit_es.state.label_for(Language::Es), "Crítico");
        let a_crit_en = assess_system_health(&crit, Language::En);
        assert_eq!(a_crit_en.state.label_for(Language::En), "Critical");
    }

    #[test]
    fn portable_paths_stay_in_exe_folder_and_recreate_logs_on_demand() {
        let base = std::env::temp_dir().join("limpia_win_test_portable_v100");
        let _ = fs::remove_dir_all(&base);
        let parent_logs = base.join("logs");
        let portable_dir = base.join("MyPortableApp");
        fs::create_dir_all(&parent_logs).unwrap();
        fs::create_dir_all(&portable_dir).unwrap();

        // Aunque el directorio padre tenga logs/, el binario portable debe usar su propia carpeta
        let paths = AppPaths::from_exe_dir(&portable_dir);
        assert_eq!(paths.logs_dir, portable_dir.join("logs"));
        // Creación bajo demanda: resolver rutas no crea logs/ todavía
        assert!(!paths.logs_dir.exists());

        // Sin settings.json previo arranca en Automático (SO)
        let def_settings = load_settings(&paths.settings_path);
        assert_eq!(def_settings.language, LanguagePreference::Auto);

        // Al guardar ajustes se recrea logs/ bajo demanda
        save_settings(&paths.settings_path, &def_settings).unwrap();
        assert!(paths.logs_dir.is_dir());
        assert!(paths.settings_path.is_file());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn smart_purge_deduplicates_reg_backups_and_preserves_relevant_logs() {
        let dir = std::env::temp_dir().join("limpia_win_test_smart_purge_v100");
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
    fn migrates_legacy_pre_100_metrics_ema_cleanly() {
        let legacy_json = r#"{
            "appVersion": "0.5.2",
            "ssdHealthPct": 99,
            "ssdTempC": 44,
            "ssdWearPct": 1,
            "ssdCriticalWarning": 0,
            "ssdMediaErrors": 0,
            "ssdModel": "Samsung SSD 990 PRO 4TB",
            "pendingRebootCount": 0,
            "minidumpCount": 1,
            "recentCriticalEvents7d": 9,
            "taskDurationsEma": { "T03": 420.0, "T05": 115.0 }
        }"#;

        let dir = std::env::temp_dir().join("limpia_win_test_metrics_v100");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("system_metrics.json");
        fs::write(&file, legacy_json).unwrap();

        let mut loaded = load_metrics(&file, Language::Es);
        assert_eq!(loaded.ssd_health_pct, 99);
        assert_eq!(loaded.evaluated_state, "Advertencia");
        // En v1.0.0 T03 es temporales de sistema (3.5s), no el antiguo DISM (420s)
        assert!((loaded.task_durations_ema["T03"] - 3.5).abs() < 0.01);
        assert!((loaded.task_durations_ema["T09"] - 360.0).abs() < 0.01);

        loaded.minidump_count = 0;
        loaded.recent_critical_events7d = 0;
        save_metrics(&file, &mut loaded, Language::Es).unwrap();
        let reloaded = load_metrics(&file, Language::Es);
        assert_eq!(reloaded.evaluated_state, "Óptimo");
        assert_eq!(reloaded.app_version, APP_VERSION);

        let _ = fs::remove_dir_all(&dir);
    }
}
