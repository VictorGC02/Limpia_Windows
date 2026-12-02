use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::Instant;
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

use crate::changelog::{load_embedded_changelog, ChangelogDoc};
use crate::core::adaptive::{predict_task_durations_from_disk, AdaptiveLiveContext};
use crate::core::updater::{UpdateCheckResult, UpdateDownloadEvent, UpdateReleaseInfo};
use crate::core::{LogLevel, Profile, WorkerEvent, TASK_KEYS};
use crate::eta::ChronoFlowEtaEngine;
use crate::hardware::{
    format_disk_card_label, is_pawnio_simulated_absent, is_windows_dark_theme, DiskSmartSummary,
    LiveTelemetry, PawnIoInstallOutcome, SpecsThermalContext, SystemSpecs,
};
use crate::i18n::{log_level_tag, tr, Language, LogMessage, StageId};
use crate::metrics::{
    evaluate_system_health, load_metrics, load_settings, ActionGuideId, AppPaths, AppSettings,
    HealthFinding, HealthRuleSeverity, SystemHealthState, SystemMetrics, ThemeMode,
    CPU_TEMP_WARN_C, GPU_TEMP_WARN_C, NVME_TEMP_WARN_C, RAM_TEMP_WARN_C,
};
use crate::ui::theme::Palette;
use crate::APP_VERSION;

/// Duraciones asimétricas suaves estilo Windows 11 **Fluent 2 Motion**:
/// - Flyouts (Perfil, menú `⋮`): apertura suave (~260 ms) y cierre fluido (~175 ms).
/// - Menús popup / modales (Opciones, Novedades, Confirmación, PawnIO): apertura sedosa (~290 ms) y cierre suave (~195 ms).
/// - Submenús desplegables en línea (Specs, Tareas, Registro, Dev): apertura (~270 ms) y cierre (~180 ms).
pub const FLYOUT_OPEN_DUR_SEC: f32 = 0.260;
pub const FLYOUT_CLOSE_DUR_SEC: f32 = 0.175;
pub const POPUP_MODAL_OPEN_DUR_SEC: f32 = 0.290;
pub const POPUP_MODAL_CLOSE_DUR_SEC: f32 = 0.195;
pub const FLUENT_EXPAND_OPEN_SEC: f32 = 0.270;
pub const FLUENT_EXPAND_CLOSE_SEC: f32 = 0.180;

/// Evaluador exacto de curva Bézier cúbica CSS/WinUI (`cubic-bezier(x1, y1, x2, y2)`) sin asignaciones.
#[inline]
pub fn cubic_bezier_y(x: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let sample_x = |t: f32| {
        let u = 1.0 - t;
        3.0 * u * u * t * x1 + 3.0 * u * t * t * x2 + t * t * t
    };
    let sample_y = |t: f32| {
        let u = 1.0 - t;
        3.0 * u * u * t * y1 + 3.0 * u * t * t * y2 + t * t * t
    };
    let mut lo = 0.0_f32;
    let mut hi = 1.0_f32;
    for _ in 0..10 {
        let mid = (lo + hi) * 0.5;
        if sample_x(mid) < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    sample_y((lo + hi) * 0.5).clamp(0.0, 1.0)
}

/// Normaliza la temperatura real de un componente (`°C`) a `[0.0, 1.0]` con tramos por banda:
/// - `[floor_c .. med_c]` -> `[0.10 .. 0.46]` (zona normal: barra blanca)
/// - `[med_c   .. high_c]` -> `[0.46 .. 0.74]` (zona media: degradado blanco -> amarillo)
/// - `[high_c  .. max_c]` -> `[0.74 .. 1.00]` (zona alta: degradado amarillo -> rojo)
pub fn normalize_component_temp_01(
    temp_c: Option<i32>,
    floor_c: f32,
    med_c: f32,
    high_c: f32,
    max_c: f32,
) -> f32 {
    let Some(raw) = temp_c else {
        return 0.0;
    };
    let t = raw as f32;
    if t <= floor_c {
        return 0.10;
    }
    if t <= med_c {
        let k = (t - floor_c) / (med_c - floor_c).max(1.0);
        0.10 + k * 0.36
    } else if t <= high_c {
        let k = (t - med_c) / (high_c - med_c).max(1.0);
        0.46 + k * 0.28
    } else {
        let k = ((t - high_c) / (max_c - high_c).max(1.0)).clamp(0.0, 1.0);
        0.74 + k * 0.26
    }
}

/// Transición asimétrica determinista (0.0 -> 1.0) estilo Windows 11 **Fluent 2 Motion**.
#[derive(Debug, Clone, Copy, Default)]
pub struct FlyoutTransition {
    pub progress: f32,
}

impl FlyoutTransition {
    pub fn step(&mut self, open: bool, dt: f32, open_dur: f32, close_dur: f32) -> bool {
        let target = if open { 1.0 } else { 0.0 };
        if (self.progress - target).abs() <= 0.0005 {
            if (self.progress - target).abs() > f32::EPSILON {
                self.progress = target;
                return true;
            }
            return false;
        }
        if open {
            self.progress = (self.progress + dt / open_dur.max(0.05)).min(1.0);
        } else {
            self.progress = (self.progress - dt / close_dur.max(0.05)).max(0.0);
        }
        true
    }

    pub fn eased(&self, open: bool) -> f32 {
        let t = self.progress.clamp(0.0, 1.0);
        if open {
            // Fluent 2 Decelerate suave: respuesta ágil con frenado sedoso al asentarse
            cubic_bezier_y(t, 0.16, 0.88, 0.24, 1.0)
        } else {
            // Fluent 2 Accelerate Exit suave: salida fluida sin corte brusco
            1.0 - cubic_bezier_y(1.0 - t, 0.55, 0.0, 0.85, 0.45)
        }
    }

    pub fn is_visible(&self) -> bool {
        self.progress > 0.002
    }

    pub fn is_animating(&self, open: bool) -> bool {
        let target = if open { 1.0 } else { 0.0 };
        (self.progress - target).abs() > 0.0005
    }
}

/// Amortiguador de resorte crítico (*critically damped spring*) analítico exacto a 240 Hz.
#[derive(Debug, Clone, Copy, Default)]
pub struct SpringValue {
    pub value: f32,
    pub velocity: f32,
}

impl SpringValue {
    pub const fn new(initial: f32) -> Self {
        Self {
            value: initial,
            velocity: 0.0,
        }
    }

    pub fn step(&mut self, target: f32, dt: f32, omega: f32, eps: f32, vel_eps: f32) -> bool {
        let x0 = self.value - target;
        if x0.abs() <= eps && self.velocity.abs() <= vel_eps {
            if (self.value - target).abs() > f32::EPSILON || self.velocity != 0.0 {
                self.value = target;
                self.velocity = 0.0;
                return true;
            }
            return false;
        }
        let e = (-omega * dt).exp();
        let c1 = x0;
        let c2 = self.velocity + omega * x0;
        let next_val = target + (c1 + c2 * dt) * e;
        let next_vel = (c2 - omega * (c1 + c2 * dt)) * e;
        self.value = next_val.clamp(0.0, 100.0);
        self.velocity = next_vel;

        if target <= 0.001 && self.value < 0.08 && self.velocity <= 0.0 {
            self.value = 0.0;
            self.velocity = 0.0;
        }
        true
    }

    pub fn is_settled(&self, target: f32, eps: f32, vel_eps: f32) -> bool {
        (self.value - target).abs() <= eps && self.velocity.abs() <= vel_eps
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunVisualState {
    Idle,
    Running,
    Completed,
    Cancelled,
    Error,
}

pub fn should_show_safe_close_notice(run_state: RunVisualState) -> bool {
    matches!(
        run_state,
        RunVisualState::Cancelled | RunVisualState::Error | RunVisualState::Completed
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingAction {
    Maintenance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollKind {
    Page,
    Log,
    Changelog,
    Flyout,
    UpdateNotes,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UpdateCheckUiStatus {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(String),
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UpdateDownloadStatus {
    #[default]
    Idle,
    Downloading { downloaded: u64, total: u64 },
    Completed(std::path::PathBuf),
    Failed(String),
}

#[derive(Debug, Clone, Copy)]
pub struct ScrollDrag {
    pub kind: ScrollKind,
    pub grab_offset_y: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionFlyoutKind {
    Health,
    OperationalWarnings,
    CpuTemp,
    RamTemp,
    GpuTemp,
    SsdAlert,
}

#[derive(Debug, Clone)]
pub struct FlyoutGuideItem {
    pub severity: HealthRuleSeverity,
    pub guide: ActionGuideId,
    pub traceability: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PawnIoModalStatus {
    Installing,
    InstalledOk,
    InstalledNeedsReboot,
    BrowserFallback,
}

/// Acumulador de estadísticas de sesión (medias y picos de CPU/RAM/GPU y picos térmicos).
#[derive(Debug, Clone, Default)]
pub struct SessionHwAccumulator {
    pub samples: u64,
    cpu_sum: f64,
    cpu_n: u64,
    pub cpu_peak: Option<f32>,
    ram_sum: f64,
    ram_n: u64,
    pub ram_peak: Option<f32>,
    gpu_sum: f64,
    gpu_n: u64,
    pub gpu_peak: Option<f32>,
    pub cpu_temp_peak: Option<i32>,
    pub ram_temp_peak: Option<i32>,
    pub gpu_temp_peak: Option<i32>,
    pub ssd_temp_peak: Option<i32>,
}

impl SessionHwAccumulator {
    pub fn record(&mut self, t: &LiveTelemetry) {
        self.samples = self.samples.saturating_add(1);
        if let Some(c) = t.cpu_pct {
            self.cpu_sum += f64::from(c);
            self.cpu_n += 1;
            self.cpu_peak = Some(self.cpu_peak.map_or(c, |p| p.max(c)));
        }
        if let Some(r) = t.ram_pct {
            self.ram_sum += f64::from(r);
            self.ram_n += 1;
            self.ram_peak = Some(self.ram_peak.map_or(r, |p| p.max(r)));
        }
        if let Some(g) = t.gpu_usage_pct {
            self.gpu_sum += f64::from(g);
            self.gpu_n += 1;
            self.gpu_peak = Some(self.gpu_peak.map_or(g, |p| p.max(g)));
        }
        if let Some(tc) = t.cpu_temp_c {
            self.cpu_temp_peak = Some(self.cpu_temp_peak.map_or(tc, |p| p.max(tc)));
        }
        if let Some(tc) = t.ram_temp_avg_c {
            self.ram_temp_peak = Some(self.ram_temp_peak.map_or(tc, |p| p.max(tc)));
        }
        if let Some(tc) = t.gpu_temp_c {
            self.gpu_temp_peak = Some(self.gpu_temp_peak.map_or(tc, |p| p.max(tc)));
        }
        if let Some(tc) = t.ssd_temp_c {
            self.ssd_temp_peak = Some(self.ssd_temp_peak.map_or(tc, |p| p.max(tc)));
        }
    }

    pub fn apply_to_metrics(&self, t: &LiveTelemetry, m: &mut SystemMetrics) {
        let round1 = |v: f64| ((v * 10.0).round() / 10.0) as f32;
        m.hardware_snapshot.session_samples = self.samples;
        m.hardware_snapshot.cpu_avg_session_pct = (self.cpu_n > 0)
            .then(|| round1(self.cpu_sum / (self.cpu_n as f64)));
        m.hardware_snapshot.cpu_peak_session_pct = self.cpu_peak.map(|v| round1(f64::from(v)));
        m.hardware_snapshot.ram_avg_session_pct = (self.ram_n > 0)
            .then(|| round1(self.ram_sum / (self.ram_n as f64)));
        m.hardware_snapshot.ram_peak_session_pct = self.ram_peak.map(|v| round1(f64::from(v)));
        m.hardware_snapshot.gpu_avg_session_pct = (self.gpu_n > 0)
            .then(|| round1(self.gpu_sum / (self.gpu_n as f64)));
        m.hardware_snapshot.gpu_peak_session_pct = self.gpu_peak.map(|v| round1(f64::from(v)));

        m.thermal.pawn_io_available = t.pawnio_available;
        m.thermal.cpu_temp_c = t.cpu_temp_c;
        m.thermal.cpu_temp_source = t.cpu_temp_source.map(str::to_string);
        m.thermal.cpu_temp_peak_session_c = self.cpu_temp_peak.or(t.cpu_temp_c);
        m.thermal.ram_temp_avg_c = t.ram_temp_avg_c;
        m.thermal.ram_dimms_temp_c = t.ram_dimms_temp_c.clone();
        m.thermal.ram_temp_source = t.ram_temp_source.map(str::to_string);
        m.thermal.ram_temp_peak_session_c = self.ram_temp_peak.or(t.ram_temp_avg_c);
        m.thermal.gpu_temp_c = t.gpu_temp_c;
        m.thermal.gpu_temp_source = t.gpu_temp_source.map(str::to_string);
        m.thermal.gpu_temp_peak_session_c = self.gpu_temp_peak.or(t.gpu_temp_c);
        if let Some(sc) = t.ssd_temp_c {
            m.thermal.ssd_temp_c = Some(sc);
            m.ssd_temp_c = sc;
        }
        if let Some(ref ssrc) = t.ssd_temp_source {
            m.thermal.ssd_temp_source = Some(ssrc.clone());
        }
        m.thermal.ssd_temp_peak_session_c = self.ssd_temp_peak.or(m.thermal.ssd_temp_c);
    }
}

/// Huella visual compacta para evitar repintados redundantes en reposo (0 FPS reales en idle).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VisualTelemetryDigest {
    pub cpu_pct: i16,
    pub ram_pct: i16,
    pub ram_used_tenths: i32,
    pub disk_pct: i16,
    pub gpu_pct: i16,
    pub cpu_temp: i16,
    pub ram_temp: i16,
    pub ram_temp_max_dimm: u8,
    pub ram_dimms_hash: u32,
    pub gpu_temp: i16,
    pub ssd_temp: i16,
    pub ssd_health: i16,
    pub alerts_bits: u8,
    pub health_score: u8,
}

impl VisualTelemetryDigest {
    pub fn from_state(state: &AppState) -> Self {
        let t = &state.telemetry;
        let alerts_bits = u8::from(state.has_cpu_temp_alert())
            | (u8::from(state.has_ram_temp_alert()) << 1)
            | (u8::from(state.has_gpu_temp_alert()) << 2)
            | (u8::from(state.has_ssd_alert()) << 3)
            | (u8::from(t.pawnio_available) << 4);
        let ram_dimms_hash = if state.specs_expanded {
            t.ram_dimms_temp_c
                .iter()
                .fold(2166136261u32, |h, &c| (h ^ (c as u32)).wrapping_mul(16777619))
        } else {
            0
        };
        Self {
            cpu_pct: t.cpu_pct.map(|v| v.round() as i16).unwrap_or(-1),
            ram_pct: t.ram_pct.map(|v| v.round() as i16).unwrap_or(-1),
            ram_used_tenths: (t.ram_used_gb * 10.0).round() as i32,
            disk_pct: t.disk_active_pct.map(|v| v.round() as i16).unwrap_or(-1),
            gpu_pct: t.gpu_usage_pct.map(|v| v.round() as i16).unwrap_or(-1),
            cpu_temp: t.cpu_temp_c.map(|v| v as i16).unwrap_or(-1),
            ram_temp: t.ram_temp_avg_c.map(|v| v as i16).unwrap_or(-1),
            ram_temp_max_dimm: t.ram_temp_max_dimm.unwrap_or(0),
            ram_dimms_hash,
            gpu_temp: t.gpu_temp_c.map(|v| v as i16).unwrap_or(-1),
            ssd_temp: t.ssd_temp_c.map(|v| v as i16).unwrap_or(-1),
            ssd_health: t.ssd_health_pct.map(i16::from).unwrap_or(-1),
            alerts_bits,
            health_score: state.health_score,
        }
    }
}

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub ts: String,
    pub level: LogLevel,
    pub message: LogMessage,
    cached_line: RefCell<Option<(Language, String)>>,
}

impl LogEntry {
    pub fn new(ts: String, level: LogLevel, message: LogMessage) -> Self {
        Self {
            ts,
            level,
            message,
            cached_line: RefCell::new(None),
        }
    }

    /// Formatea y cachea por idioma para evitar asignaciones `String` en cada frame de 240 Hz.
    pub fn with_formatted_line<R>(&self, lang: Language, f: impl FnOnce(&str) -> R) -> R {
        let needs_rebuild = match self.cached_line.borrow().as_ref() {
            Some((cached_lang, _)) => *cached_lang != lang,
            None => true,
        };
        if needs_rebuild {
            let tag = log_level_tag(lang, self.level);
            let formatted = format!("[{}] [{}] {}", self.ts, tag, self.message.render(lang));
            *self.cached_line.borrow_mut() = Some((lang, formatted));
        }
        let guard = self.cached_line.borrow();
        let text = guard.as_ref().map(|(_, s)| s.as_str()).unwrap_or("");
        f(text)
    }

    #[cfg(test)]
    pub fn format_line(&self, lang: Language) -> String {
        self.with_formatted_line(lang, str::to_string)
    }
}

#[derive(Debug, Clone)]
pub struct HwProbeResult {
    pub mode: HwProbeMode,
    pub specs: SystemSpecs,
    pub disks: Vec<DiskSmartSummary>,
    pub primary_ssd: Option<DiskSmartSummary>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HwProbeMode {
    Boot,
    Manual,
    QuickCheck,
    ForceDev,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HitId {
    StatePill,
    HealthActionMenu,
    BtnRefresh,
    BtnOptions,
    /// Botones aislados `⋮` en tarjetas con alerta térmica / SMART (prioridad sobre la tarjeta).
    CpuTempWarnMenu,
    RamTempWarnMenu,
    GpuTempWarnMenu,
    SsdAlertMenu,
    /// Tarjetas pasivas de sensores (0=CPU, 1=RAM, 2=Disco, 3=GPU).
    HwTile(usize),
    /// Botón específico de actualizar disco (`↻`) dentro de la tarjeta Salud del disco.
    SsdQuickCheck,
    /// Contenedor pasivo de la tarjeta Salud del disco.
    SsdCard,
    ToggleSpecs,
    // DevTools
    DevClose,
    DevSimMode,
    DevVerbose,
    DevSimNoPawnIo,
    DevOpenLogs,
    DevForceSmart,
    DevExportDiag,
    DevTestError,
    // Profile & Tasks
    ProfileDropdown,
    ProfileOption(usize),
    ToggleTasks,
    TaskCheck(usize),
    // Log & operational warnings
    ToggleLog,
    OperationalWarnMenu,
    LogScrollThumb,
    LogScrollTrack,
    // Page scrollbar
    PageScrollThumb,
    PageScrollTrack,
    // Footer
    BtnBackground,
    BtnCancel,
    BtnRun,
    // Actionable ⋮ Flyout
    ActionFlyoutBody,
    ActionFlyoutScrim,
    ActionFlyoutClose,
    ActionFlyoutScrollThumb,
    ActionFlyoutScrollTrack,
    // Options Modal
    OptionsCardBody,
    OptionsScrim,
    OptionsClose,
    OptThemeAuto,
    OptThemeDark,
    OptThemeLight,
    OptLangAuto,
    OptLangEs,
    OptLangEn,
    OptNotifyDone,
    OptAutoCheckUpdates,
    OptCheckUpdates,
    OptOpenLogs,
    OptPurgeLogs,
    OptExportDiag,
    OptViewChangelog,
    OptToggleDevTools,
    OptInstallPawnIo,
    // Changelog Modal
    ChangelogCardBody,
    ChangelogScrim,
    ChangelogClose,
    ChangelogScrollThumb,
    ChangelogScrollTrack,
    // Confirm Modal
    ConfirmCardBody,
    ConfirmScrim,
    ConfirmAccept,
    ConfirmCancel,
    // PawnIO Setup Modal
    PawnIoCardBody,
    PawnIoScrim,
    PawnIoClose,
    PawnIoInstall,
    PawnIoLater,
    PawnIoDismissChk,
    // Update Available Modal
    UpdateCardBody,
    UpdateScrim,
    UpdateClose,
    UpdateDownload,
    UpdateLater,
    UpdateSkip,
    UpdateScrollThumb,
    UpdateScrollTrack,
}

pub struct AppState {
    pub paths: AppPaths,
    pub settings: AppSettings,
    pub resolved_lang: Language,
    pub metrics: SystemMetrics,
    pub health_state: SystemHealthState,
    pub health_score: u8,
    pub health_reasons: Vec<String>,
    pub health_findings: Vec<HealthFinding>,
    pub palette: Palette,
    pub dpi_scale: f32,
    pub changelog: ChangelogDoc,

    pub profile: Profile,
    pub tasks: [bool; 10],

    // Paneles desplegables, flyouts `⋮` y modales
    pub specs_expanded: bool,
    pub tasks_expanded: bool,
    pub log_expanded: bool,
    pub dev_tools_open: bool,
    pub options_open: bool,
    pub changelog_open: bool,
    pub profile_dropdown_open: bool,
    pub confirm_pending: Option<PendingAction>,
    pub active_flyout: Option<ActionFlyoutKind>,
    pub last_flyout_kind: ActionFlyoutKind,
    pub pawnio_modal_open: bool,
    pub pawnio_install_busy: bool,
    pub pawnio_modal_status: Option<PawnIoModalStatus>,
    pub update_modal_open: bool,
    pub update_available: Option<UpdateReleaseInfo>,
    pub update_check_status: UpdateCheckUiStatus,
    pub update_download_status: UpdateDownloadStatus,
    pub update_badge_pending: bool,
    pub pending_update_popup_on_restore: bool,

    // Animaciones 240 Hz: Fluent 2 Motion asimétricas en submenús desplegables y flyouts
    pub specs_tr: FlyoutTransition,
    pub tasks_tr: FlyoutTransition,
    pub log_tr: FlyoutTransition,
    pub dev_tr: FlyoutTransition,
    pub dropdown_arrow_anim: f32,
    pub dropdown_tr: FlyoutTransition,
    pub flyout_tr: FlyoutTransition,
    pub options_tr: FlyoutTransition,
    pub changelog_tr: FlyoutTransition,
    pub confirm_tr: FlyoutTransition,
    pub pawnio_tr: FlyoutTransition,
    pub update_tr: FlyoutTransition,
    pub state_tooltip_anim: f32,
    pub profile_tooltip_anim: f32,
    pub tooltip_profile_preview: Profile,
    pub hover_anim: HashMap<HitId, f32>,
    pub press_anim: HashMap<HitId, f32>,
    pub task_check_anim: [f32; 10],

    // Transiciones suaves de color en barra inferior, barra de progreso y pastilla de estado
    pub status_bg_color: D2D1_COLOR_F,
    pub status_bd_color: D2D1_COLOR_F,
    pub status_fg_color: D2D1_COLOR_F,
    pub progress_fill_color: D2D1_COLOR_F,
    pub pill_bg_color: D2D1_COLOR_F,
    pub pill_fg_color: D2D1_COLOR_F,
    pub pill_bd_color: D2D1_COLOR_F,

    // Opciones de desarrollador (Modo Simulación desactivado por defecto)
    pub simulation_mode: bool,
    pub verbose: bool,
    pub dev_error_test: bool,
    pub dev_sim_no_pawnio: bool,

    // Telemetría 1 Hz, acumulador de sesión, huella visual idle y barras con amortiguación crítica a 240 Hz
    pub telemetry: LiveTelemetry,
    pub session_hw: SessionHwAccumulator,
    pub last_visual_digest: VisualTelemetryDigest,
    pub last_elapsed_whole_sec: Option<u64>,
    pub adaptive_predicted_durations: HashMap<String, f64>,
    pub specs: SystemSpecs,
    pub primary_ssd: Option<DiskSmartSummary>,
    pub cpu_spring: SpringValue,
    pub ram_spring: SpringValue,
    pub disk_spring: SpringValue,
    pub gpu_spring: SpringValue,
    pub ssd_spring: SpringValue,
    // Barras térmicas normalizadas (0..100) con resorte amortiguado a 240 Hz
    pub cpu_temp_spring: SpringValue,
    pub ram_temp_spring: SpringValue,
    pub gpu_temp_spring: SpringValue,
    pub ssd_temp_spring: SpringValue,

    // Animaciones independientes de los botones actualizar (↻)
    pub refresh_busy: bool,
    pub pending_manual_refresh: bool,
    pub refresh_spin_phase: f32,
    pub refresh_min_spin: f32,
    pub ssd_busy: bool,
    pub ssd_spin_phase: f32,
    pub ssd_min_spin: f32,

    // Progreso, ETA ChronoFlow v4, modo segundo plano y estado visual
    pub eta: ChronoFlowEtaEngine,
    pub run_state: RunVisualState,
    pub background_mode: bool,
    pub progress_target: f32,
    pub progress_display: f32,
    pub shimmer_phase: f32,
    pub status_pulse: f32,
    pub eta_text: String,
    pub activity_text: String,
    pub status_text: String,
    pub status_right_text: String,
    pub current_stage: Option<StageId>,
    pub current_step_idx: usize,
    pub current_total_steps: usize,
    pub active_tool_name: String,
    pub active_tool_sub: String,
    pub run_started_at: Instant,
    pub stage_started_at: Instant,
    pub has_real_sub_progress: bool,
    pub stage_sub_pct: f64,

    // Registro de actividad estructurado, changelog, flyout y scroll cinético
    pub log_lines: Vec<LogEntry>,
    pub log_scroll_y: f32,
    pub log_scroll_target: f32,
    pub log_max_scroll: f32,
    pub log_auto_scroll: bool,
    pub changelog_scroll_y: f32,
    pub changelog_scroll_target: f32,
    pub changelog_max_scroll: f32,
    pub flyout_scroll_y: f32,
    pub flyout_scroll_target: f32,
    pub flyout_max_scroll: f32,
    pub update_scroll_y: f32,
    pub update_scroll_target: f32,
    pub update_max_scroll: f32,
    pub page_scroll_y: f32,
    pub page_scroll_target: f32,
    pub page_max_scroll: f32,

    // Interacción y arrastre de barras de desplazamiento
    pub hover_hit: Option<HitId>,
    pub pressed_hit: Option<HitId>,
    pub drag_scroll: Option<ScrollDrag>,

    // Hilos en segundo plano
    pub cancel_flag: Option<Arc<AtomicBool>>,
    pub background_flag: Option<Arc<AtomicBool>>,
    pub worker_rx: Option<Receiver<WorkerEvent>>,
    pub hw_rx: Option<Receiver<HwProbeResult>>,
    pub telemetry_rx: Option<Receiver<LiveTelemetry>>,
    pub telemetry_trigger: Option<Arc<AtomicBool>>,
    pub telemetry_reinit_counters: Option<Arc<AtomicBool>>,
    pub telemetry_reload_pawnio: Option<Arc<AtomicBool>>,
    pub telemetry_sim_no_pawnio: Option<Arc<AtomicBool>>,
    pub telemetry_stop: Option<Arc<AtomicBool>>,
    pub window_minimized: Option<Arc<AtomicBool>>,
    pub pawnio_install_rx: Option<Receiver<PawnIoInstallOutcome>>,
    pub update_rx: Option<Receiver<UpdateCheckResult>>,
    pub update_download_rx: Option<Receiver<UpdateDownloadEvent>>,
    pub update_download_cancel: Option<Arc<AtomicBool>>,
    pub update_download_done: Option<Arc<AtomicBool>>,
    pub update_download_part_path: Option<std::path::PathBuf>,
}

impl AppState {
    pub fn new(dpi_scale: f32) -> Self {
        let paths = AppPaths::resolve();
        let settings = load_settings(&paths.settings_path);
        let resolved_lang = settings.language.resolve();
        let metrics = load_metrics(&paths.metrics_path, resolved_lang);
        let assessment = evaluate_system_health(&metrics, resolved_lang);
        let is_dark = Self::resolve_dark_theme(settings.theme_mode);
        let palette = Palette::for_dark(is_dark);
        let changelog = load_embedded_changelog(resolved_lang);
        let s = tr(resolved_lang);

        let mut telemetry = LiveTelemetry::default();
        if metrics.ssd_health_pct >= 0 {
            telemetry.ssd_health_pct = Some(metrics.ssd_health_pct as u8);
        }
        if let Some(sc) = metrics
            .thermal
            .ssd_temp_c
            .or_else(|| (metrics.ssd_temp_c > 0).then_some(metrics.ssd_temp_c))
        {
            telemetry.ssd_temp_c = Some(sc);
        }
        telemetry.ssd_temp_source = metrics.thermal.ssd_temp_source.clone();
        if !metrics.ssd_model.is_empty() {
            telemetry.disk_model_label =
                format_disk_card_label(&metrics.ssd_model, 0, s.hw_disk_fallback);
        }
        let ssd_initial = telemetry.ssd_health_pct.map(f32::from).unwrap_or(0.0);
        let ssd_temp_initial =
            normalize_component_temp_01(telemetry.ssd_temp_c, 20.0, 52.0, 66.0, 82.0) * 100.0;

        let profile = Profile::Estandar;
        let tasks = profile.default_tasks();
        let mut task_check_anim = [0.0_f32; 10];
        for i in 0..10 {
            task_check_anim[i] = if tasks[i] { 1.0 } else { 0.0 };
        }
        let adaptive_predicted_durations = predict_task_durations_from_disk(
            &paths.logs_dir,
            &metrics,
            &AdaptiveLiveContext::default(),
        );

        let (pill_bg, pill_fg, pill_bd) = target_pill_colors(&palette, assessment.state);
        let env_sim_no_pawnio = is_pawnio_simulated_absent(false);

        Self {
            paths,
            settings,
            resolved_lang,
            metrics,
            health_state: assessment.state,
            health_score: assessment.score,
            health_reasons: assessment.reasons,
            health_findings: assessment.findings,
            palette,
            dpi_scale,
            changelog,
            profile,
            tasks,
            specs_expanded: false,
            tasks_expanded: false,
            log_expanded: false,
            dev_tools_open: false,
            options_open: false,
            changelog_open: false,
            profile_dropdown_open: false,
            confirm_pending: None,
            active_flyout: None,
            last_flyout_kind: ActionFlyoutKind::Health,
            pawnio_modal_open: false,
            pawnio_install_busy: false,
            pawnio_modal_status: None,
            update_modal_open: false,
            update_available: None,
            update_check_status: UpdateCheckUiStatus::Idle,
            update_download_status: UpdateDownloadStatus::Idle,
            update_badge_pending: false,
            pending_update_popup_on_restore: false,
            specs_tr: FlyoutTransition::default(),
            tasks_tr: FlyoutTransition::default(),
            log_tr: FlyoutTransition::default(),
            dev_tr: FlyoutTransition::default(),
            dropdown_arrow_anim: 0.0,
            dropdown_tr: FlyoutTransition::default(),
            flyout_tr: FlyoutTransition::default(),
            options_tr: FlyoutTransition::default(),
            changelog_tr: FlyoutTransition::default(),
            confirm_tr: FlyoutTransition::default(),
            pawnio_tr: FlyoutTransition::default(),
            update_tr: FlyoutTransition::default(),
            state_tooltip_anim: 0.0,
            profile_tooltip_anim: 0.0,
            tooltip_profile_preview: profile,
            hover_anim: HashMap::with_capacity(16),
            press_anim: HashMap::with_capacity(4),
            task_check_anim,
            status_bg_color: palette.status_blue,
            status_bd_color: palette.status_blue_border,
            status_fg_color: palette.status_blue_text,
            progress_fill_color: palette.green,
            pill_bg_color: pill_bg,
            pill_fg_color: pill_fg,
            pill_bd_color: pill_bd,
            simulation_mode: false,
            verbose: false,
            dev_error_test: false,
            dev_sim_no_pawnio: env_sim_no_pawnio,
            telemetry,
            session_hw: SessionHwAccumulator::default(),
            last_visual_digest: VisualTelemetryDigest::default(),
            last_elapsed_whole_sec: None,
            adaptive_predicted_durations,
            specs: SystemSpecs::loading(resolved_lang),
            primary_ssd: None,
            cpu_spring: SpringValue::new(0.0),
            ram_spring: SpringValue::new(0.0),
            disk_spring: SpringValue::new(0.0),
            gpu_spring: SpringValue::new(0.0),
            ssd_spring: SpringValue::new(ssd_initial),
            cpu_temp_spring: SpringValue::new(0.0),
            ram_temp_spring: SpringValue::new(0.0),
            gpu_temp_spring: SpringValue::new(0.0),
            ssd_temp_spring: SpringValue::new(ssd_temp_initial),
            refresh_busy: false,
            pending_manual_refresh: false,
            refresh_spin_phase: 0.0,
            refresh_min_spin: 0.0,
            ssd_busy: false,
            ssd_spin_phase: 0.0,
            ssd_min_spin: 0.0,
            eta: ChronoFlowEtaEngine::new(),
            run_state: RunVisualState::Idle,
            background_mode: false,
            progress_target: 0.0,
            progress_display: 0.0,
            shimmer_phase: -0.45,
            status_pulse: 0.0,
            eta_text: String::new(),
            activity_text: s.activity_idle.to_string(),
            status_text: format!("{} {APP_VERSION} {}", s.app_title, s.status_ready_suffix),
            status_right_text: String::new(),
            current_stage: None,
            current_step_idx: 0,
            current_total_steps: 0,
            active_tool_name: String::new(),
            active_tool_sub: String::new(),
            run_started_at: Instant::now(),
            stage_started_at: Instant::now(),
            has_real_sub_progress: false,
            stage_sub_pct: 0.0,
            log_lines: Vec::with_capacity(512),
            log_scroll_y: 0.0,
            log_scroll_target: 0.0,
            log_max_scroll: 0.0,
            log_auto_scroll: true,
            changelog_scroll_y: 0.0,
            changelog_scroll_target: 0.0,
            changelog_max_scroll: 0.0,
            flyout_scroll_y: 0.0,
            flyout_scroll_target: 0.0,
            flyout_max_scroll: 0.0,
            update_scroll_y: 0.0,
            update_scroll_target: 0.0,
            update_max_scroll: 0.0,
            page_scroll_y: 0.0,
            page_scroll_target: 0.0,
            page_max_scroll: 0.0,
            hover_hit: None,
            pressed_hit: None,
            drag_scroll: None,
            cancel_flag: None,
            background_flag: None,
            worker_rx: None,
            hw_rx: None,
            telemetry_rx: None,
            telemetry_trigger: None,
            telemetry_reinit_counters: None,
            telemetry_reload_pawnio: None,
            telemetry_sim_no_pawnio: None,
            telemetry_stop: None,
            window_minimized: None,
            pawnio_install_rx: None,
            update_rx: None,
            update_download_rx: None,
            update_download_cancel: None,
            update_download_done: None,
            update_download_part_path: None,
        }
    }

    pub fn lang(&self) -> Language {
        self.resolved_lang
    }

    pub fn cpu_display_pct(&self) -> f32 {
        self.cpu_spring.value
    }

    pub fn ram_display_pct(&self) -> f32 {
        self.ram_spring.value
    }

    pub fn disk_display_pct(&self) -> f32 {
        self.disk_spring.value
    }

    pub fn gpu_display_pct(&self) -> f32 {
        self.gpu_spring.value
    }

    pub fn ssd_display_pct(&self) -> f32 {
        self.ssd_spring.value
    }

    pub fn cpu_temp_target_100(&self) -> f32 {
        normalize_component_temp_01(self.telemetry.cpu_temp_c, 25.0, 68.0, 85.0, 98.0) * 100.0
    }

    pub fn ram_temp_target_100(&self) -> f32 {
        normalize_component_temp_01(self.telemetry.ram_temp_avg_c, 20.0, 45.0, 55.0, 68.0) * 100.0
    }

    pub fn gpu_temp_target_100(&self) -> f32 {
        normalize_component_temp_01(self.telemetry.gpu_temp_c, 25.0, 65.0, 80.0, 95.0) * 100.0
    }

    pub fn ssd_temp_target_100(&self) -> f32 {
        normalize_component_temp_01(self.telemetry.ssd_temp_c, 20.0, 52.0, 66.0, 82.0) * 100.0
    }

    pub fn cpu_temp_norm_01(&self) -> f32 {
        (self.cpu_temp_spring.value / 100.0).clamp(0.0, 1.0)
    }

    pub fn ram_temp_norm_01(&self) -> f32 {
        (self.ram_temp_spring.value / 100.0).clamp(0.0, 1.0)
    }

    pub fn gpu_temp_norm_01(&self) -> f32 {
        (self.gpu_temp_spring.value / 100.0).clamp(0.0, 1.0)
    }

    pub fn ssd_temp_norm_01(&self) -> f32 {
        (self.ssd_temp_spring.value / 100.0).clamp(0.0, 1.0)
    }

    pub fn has_health_menu(&self) -> bool {
        self.health_state != SystemHealthState::Optimo
    }

    pub fn has_operational_warnings(&self) -> bool {
        !self
            .metrics
            .stability_diagnostics
            .last_run_operational_warnings
            .is_empty()
    }

    pub fn operational_warnings_count(&self) -> usize {
        self.metrics
            .stability_diagnostics
            .last_run_operational_warnings
            .len()
    }

    pub fn has_cpu_temp_alert(&self) -> bool {
        self.telemetry
            .cpu_temp_c
            .map(|c| c >= CPU_TEMP_WARN_C)
            .unwrap_or(false)
    }

    pub fn has_ram_temp_alert(&self) -> bool {
        self.telemetry
            .ram_temp_avg_c
            .map(|c| c >= RAM_TEMP_WARN_C)
            .unwrap_or(false)
    }

    pub fn has_gpu_temp_alert(&self) -> bool {
        self.telemetry
            .gpu_temp_c
            .map(|c| c >= GPU_TEMP_WARN_C)
            .unwrap_or(false)
    }

    pub fn has_ssd_alert(&self) -> bool {
        self.metrics.ssd_critical_warning != 0
            || self.metrics.ssd_media_errors > 0
            || (self.metrics.ssd_health_pct >= 0 && self.metrics.ssd_health_pct < 80)
            || self
                .telemetry
                .ssd_temp_c
                .map(|c| c >= NVME_TEMP_WARN_C)
                .unwrap_or(false)
    }

    pub fn current_thermal_context(&self) -> SpecsThermalContext {
        SpecsThermalContext {
            cpu_temp_c: self.telemetry.cpu_temp_c,
            cpu_temp_source: self.telemetry.cpu_temp_source.map(str::to_string),
            ram_temp_avg_c: self.telemetry.ram_temp_avg_c,
            ram_temp_max_dimm: self.telemetry.ram_temp_max_dimm,
            ram_dimms_temp_c: self.telemetry.ram_dimms_temp_c.clone(),
            ram_temp_source: self.telemetry.ram_temp_source.map(str::to_string),
            gpu_temp_c: self.telemetry.gpu_temp_c,
            gpu_temp_source: self.telemetry.gpu_temp_source.map(str::to_string),
        }
    }

    /// Devuelve la lista de guías activas para el flyout `⋮` (mantiene contenido durante cierre).
    pub fn active_flyout_items(&self) -> Vec<FlyoutGuideItem> {
        let kind = self.active_flyout.unwrap_or(self.last_flyout_kind);
        match kind {
            ActionFlyoutKind::Health => self
                .health_findings
                .iter()
                .filter(|f| f.degrades_global_state)
                .filter_map(|f| {
                    f.guide.map(|g| FlyoutGuideItem {
                        severity: f.severity,
                        guide: g,
                        traceability: f.traceability.clone(),
                    })
                })
                .collect(),
            ActionFlyoutKind::OperationalWarnings => self
                .metrics
                .stability_diagnostics
                .last_run_operational_warnings
                .iter()
                .map(|w| FlyoutGuideItem {
                    severity: HealthRuleSeverity::Warning,
                    guide: w.code.guide_id(),
                    traceability: format!("{} · {}", w.stage, w.detail),
                })
                .collect(),
            ActionFlyoutKind::CpuTemp => {
                let c = self.telemetry.cpu_temp_c.unwrap_or(CPU_TEMP_WARN_C);
                let src = self.telemetry.cpu_temp_source.unwrap_or("PawnIO");
                let sev = if c >= crate::metrics::CPU_TEMP_CRIT_C {
                    HealthRuleSeverity::Critical
                } else {
                    HealthRuleSeverity::Warning
                };
                vec![FlyoutGuideItem {
                    severity: sev,
                    guide: ActionGuideId::CpuTempHigh,
                    traceability: format!("{c} °C [{src}]"),
                }]
            }
            ActionFlyoutKind::RamTemp => {
                let c = self.telemetry.ram_temp_avg_c.unwrap_or(RAM_TEMP_WARN_C);
                let src = self.telemetry.ram_temp_source.unwrap_or("PawnIO SMBus");
                let sev = if c >= crate::metrics::RAM_TEMP_CRIT_C {
                    HealthRuleSeverity::Critical
                } else {
                    HealthRuleSeverity::Warning
                };
                let trace = if self.telemetry.ram_dimms_temp_c.len() > 1 {
                    let list: Vec<String> = self
                        .telemetry
                        .ram_dimms_temp_c
                        .iter()
                        .enumerate()
                        .map(|(i, d)| format!("D{}:{d}°", i + 1))
                        .collect();
                    if let Some(d_idx) = self.telemetry.ram_temp_max_dimm {
                        format!("{c} °C (DIMM {d_idx} · {}) [{src}]", list.join(" "))
                    } else {
                        format!("{c} °C ({}) [{src}]", list.join(" "))
                    }
                } else if let Some(d_idx) = self.telemetry.ram_temp_max_dimm {
                    format!("{c} °C (DIMM {d_idx}) [{src}]")
                } else {
                    format!("{c} °C [{src}]")
                };
                vec![FlyoutGuideItem {
                    severity: sev,
                    guide: ActionGuideId::RamTempHigh,
                    traceability: trace,
                }]
            }
            ActionFlyoutKind::GpuTemp => {
                let c = self.telemetry.gpu_temp_c.unwrap_or(GPU_TEMP_WARN_C);
                let src = self.telemetry.gpu_temp_source.unwrap_or("NVML");
                let sev = if c >= crate::metrics::GPU_TEMP_CRIT_C {
                    HealthRuleSeverity::Critical
                } else {
                    HealthRuleSeverity::Warning
                };
                vec![FlyoutGuideItem {
                    severity: sev,
                    guide: ActionGuideId::GpuTempHigh,
                    traceability: format!("{c} °C [{src}]"),
                }]
            }
            ActionFlyoutKind::SsdAlert => {
                let items: Vec<FlyoutGuideItem> = self
                    .health_findings
                    .iter()
                    .filter(|f| {
                        f.degrades_global_state
                            && matches!(
                                f.guide,
                                Some(
                                    ActionGuideId::SsdSmartCritical
                                        | ActionGuideId::SsdHealthCritical
                                        | ActionGuideId::SsdHealthWear
                                        | ActionGuideId::SsdMediaErrors
                                        | ActionGuideId::SsdTempHigh
                                )
                            )
                    })
                    .filter_map(|f| {
                        f.guide.map(|g| FlyoutGuideItem {
                            severity: f.severity,
                            guide: g,
                            traceability: f.traceability.clone(),
                        })
                    })
                    .collect();
                items
            }
        }
    }

    pub fn open_flyout(&mut self, kind: ActionFlyoutKind) {
        if self.active_flyout == Some(kind) {
            self.active_flyout = None;
        } else {
            self.active_flyout = Some(kind);
            self.last_flyout_kind = kind;
            self.flyout_scroll_y = 0.0;
            self.flyout_scroll_target = 0.0;
            self.profile_dropdown_open = false;
        }
    }

    /// Actualiza las duraciones predichas por el motor adaptativo a partir del modelo en disco y el contexto actual.
    pub fn refresh_adaptive_predictions(&mut self) {
        let live = AdaptiveLiveContext {
            cpu_pct: self.telemetry.cpu_sustained_pct,
            disk_pct: self.telemetry.disk_active_pct.unwrap_or(0.0),
            ram_pct: self.telemetry.ram_pct.unwrap_or(0.0),
            cpu_temp_c: self.telemetry.cpu_temp_c,
            ram_temp_c: self.telemetry.ram_temp_avg_c,
            gpu_temp_c: self.telemetry.gpu_temp_c,
            ssd_temp_c: self.telemetry.ssd_temp_c,
            ..AdaptiveLiveContext::default()
        };
        self.adaptive_predicted_durations =
            predict_task_durations_from_disk(&self.paths.logs_dir, &self.metrics, &live);
    }

    /// Devuelve la duración esperada (en segundos) de una etapa priorizando la predicción adaptativa sobre EMA.
    pub fn predicted_stage_sec(&self, key: &str) -> f64 {
        self.adaptive_predicted_durations
            .get(key)
            .copied()
            .or_else(|| self.metrics.task_durations_ema.get(key).copied())
            .unwrap_or(1.0)
            .max(crate::eta::MIN_STAGE_SEC)
    }

    /// Estima la duración total de un perfil alineada con las tareas seleccionadas (`self.tasks` si coincide con el perfil activo).
    pub fn estimated_profile_eta_sec(&self, profile: Profile) -> f64 {
        let active_tasks = if profile == self.profile {
            self.tasks
        } else {
            profile.default_tasks()
        };
        let mut total = self.predicted_stage_sec("RPT");
        for (i, &en) in active_tasks.iter().enumerate() {
            if en {
                total += self.predicted_stage_sec(TASK_KEYS[i]);
            }
        }
        total
    }

    pub fn resolve_dark_theme(mode: ThemeMode) -> bool {
        match mode {
            ThemeMode::Auto => is_windows_dark_theme(),
            ThemeMode::Dark => true,
            ThemeMode::Light => false,
        }
    }

    pub fn refresh_palette(&mut self) {
        let dark = Self::resolve_dark_theme(self.settings.theme_mode);
        self.palette = Palette::for_dark(dark);
        let (sb_bg, sb_bd, sb_fg) = target_status_colors(&self.palette, self.run_state);
        self.status_bg_color = sb_bg;
        self.status_bd_color = sb_bd;
        self.status_fg_color = sb_fg;
        self.progress_fill_color = target_progress_color(&self.palette, self.run_state);
        let (p_bg, p_fg, p_bd) = target_pill_colors(&self.palette, self.health_state);
        self.pill_bg_color = p_bg;
        self.pill_fg_color = p_fg;
        self.pill_bd_color = p_bd;
    }

    pub fn refresh_health_evaluation(&mut self) {
        let a = evaluate_system_health(&self.metrics, self.resolved_lang);
        self.health_state = a.state;
        self.health_score = a.score;
        self.health_reasons = a.reasons;
        self.health_findings = a.findings;
        if self.active_flyout == Some(ActionFlyoutKind::Health)
            && self.health_state == SystemHealthState::Optimo
        {
            self.active_flyout = None;
        }
    }

    /// Restaura de forma integral los estados visuales residuales (barra 100 %, pastilla de actividad,
    /// duración derecha, prueba de error) al lanzar un refresco manual (`↻`) tras una limpieza.
    pub fn reset_post_run_visuals_for_refresh(&mut self) {
        if self.is_running() {
            return;
        }
        let s = tr(self.resolved_lang);
        self.dev_error_test = false;
        self.run_state = RunVisualState::Idle;
        self.progress_target = 0.0;
        self.progress_display = 0.0;
        self.eta_text.clear();
        self.activity_text = s.activity_idle.to_string();
        self.status_text = s.status_refreshing.to_string();
        self.status_right_text = if self.simulation_mode {
            s.status_sim_tag.to_string()
        } else {
            String::new()
        };
    }

    pub fn is_running(&self) -> bool {
        self.run_state == RunVisualState::Running
    }

    pub fn is_refresh_spinning(&self) -> bool {
        self.refresh_busy || self.refresh_min_spin > 0.001
    }

    pub fn is_ssd_spinning(&self) -> bool {
        self.ssd_busy || self.ssd_min_spin > 0.001
    }

    pub fn hover_level(&self, id: HitId) -> f32 {
        self.hover_anim.get(&id).copied().unwrap_or(0.0)
    }

    pub fn press_level(&self, id: HitId) -> f32 {
        self.press_anim.get(&id).copied().unwrap_or(0.0)
    }

    pub fn selected_task_count(&self) -> usize {
        self.tasks.iter().filter(|&&b| b).count()
    }

    pub fn push_log_msg(&mut self, level: LogLevel, message: LogMessage) {
        self.push_log_entry(crate::metrics::current_time_hms(), level, message);
    }

    pub fn push_log_entry(&mut self, ts: String, level: LogLevel, message: LogMessage) {
        self.log_lines.push(LogEntry::new(ts, level, message));
        if self.log_lines.len() > 2000 {
            self.log_lines.drain(0..200);
        }
        if self.log_auto_scroll {
            self.log_scroll_target = f32::MAX;
        }
    }

    fn has_any_overlay_open(&self) -> bool {
        self.options_open
            || self.changelog_open
            || self.confirm_pending.is_some()
            || self.pawnio_modal_open
            || self.update_modal_open
            || self.active_flyout.is_some()
    }

    fn want_state_tooltip(&self) -> bool {
        self.hover_hit == Some(HitId::StatePill)
            && !self.has_any_overlay_open()
            && !self.profile_dropdown_open
    }

    fn want_profile_tooltip(&self) -> Option<Profile> {
        if self.has_any_overlay_open() {
            return None;
        }
        match self.hover_hit {
            Some(HitId::ProfileDropdown) => Some(self.profile),
            Some(HitId::ProfileOption(0)) if self.profile_dropdown_open => Some(Profile::Basico),
            Some(HitId::ProfileOption(1)) if self.profile_dropdown_open => Some(Profile::Estandar),
            Some(HitId::ProfileOption(2)) if self.profile_dropdown_open => Some(Profile::Profundo),
            _ => None,
        }
    }

    pub fn needs_animation(&self) -> bool {
        let cpu_target = self.telemetry.cpu_pct.unwrap_or(0.0);
        let ram_target = self.telemetry.ram_pct.unwrap_or(0.0);
        let disk_target = self.telemetry.disk_active_pct.unwrap_or(0.0);
        let gpu_target = self.telemetry.gpu_usage_pct.unwrap_or(0.0);
        let ssd_target = self.telemetry.ssd_health_pct.map(f32::from).unwrap_or(0.0);
        let cpu_t_target = self.cpu_temp_target_100();
        let ram_t_target = self.ram_temp_target_100();
        let gpu_t_target = self.gpu_temp_target_100();
        let ssd_t_target = self.ssd_temp_target_100();
        let dd_t = if self.profile_dropdown_open { 1.0 } else { 0.0 };
        let st_tip_t = if self.want_state_tooltip() { 1.0 } else { 0.0 };
        let pr_tip_t = if self.want_profile_tooltip().is_some() { 1.0 } else { 0.0 };

        let hover_pending = self
            .hover_hit
            .map(|h| (self.hover_level(h) - 1.0).abs() > 0.008)
            .unwrap_or(false)
            || self
                .hover_anim
                .iter()
                .any(|(id, &val)| Some(*id) != self.hover_hit && val > 0.008);

        let press_pending = self
            .pressed_hit
            .map(|h| (self.press_level(h) - 1.0).abs() > 0.01)
            .unwrap_or(false)
            || self
                .press_anim
                .iter()
                .any(|(id, &val)| Some(*id) != self.pressed_hit && val > 0.01);

        let check_pending = (0..10).any(|i| {
            let t = if self.tasks[i] { 1.0 } else { 0.0 };
            (self.task_check_anim[i] - t).abs() > 0.008
        });

        let (sb_bg, sb_bd, sb_fg) = target_status_colors(&self.palette, self.run_state);
        let prog_col = target_progress_color(&self.palette, self.run_state);
        let (p_bg, p_fg, p_bd) = target_pill_colors(&self.palette, self.health_state);
        let colors_pending = !color_close(self.status_bg_color, sb_bg)
            || !color_close(self.status_bd_color, sb_bd)
            || !color_close(self.status_fg_color, sb_fg)
            || !color_close(self.progress_fill_color, prog_col)
            || !color_close(self.pill_bg_color, p_bg)
            || !color_close(self.pill_fg_color, p_fg)
            || !color_close(self.pill_bd_color, p_bd);

        self.is_running()
            || self.is_refresh_spinning()
            || self.is_ssd_spinning()
            || self.pawnio_install_busy
            || hover_pending
            || press_pending
            || check_pending
            || colors_pending
            || (self.progress_display - self.progress_target).abs() > 0.04
            || !self.cpu_spring.is_settled(cpu_target, 0.15, 0.70)
            || !self.ram_spring.is_settled(ram_target, 0.15, 0.70)
            || !self.disk_spring.is_settled(disk_target, 0.15, 0.70)
            || !self.gpu_spring.is_settled(gpu_target, 0.15, 0.70)
            || (self.telemetry.ssd_health_pct.is_some()
                && !self.ssd_spring.is_settled(ssd_target, 0.15, 0.70))
            || !self.cpu_temp_spring.is_settled(cpu_t_target, 0.15, 0.70)
            || !self.ram_temp_spring.is_settled(ram_t_target, 0.15, 0.70)
            || !self.gpu_temp_spring.is_settled(gpu_t_target, 0.15, 0.70)
            || !self.ssd_temp_spring.is_settled(ssd_t_target, 0.15, 0.70)
            || self.specs_tr.is_animating(self.specs_expanded)
            || self.tasks_tr.is_animating(self.tasks_expanded)
            || self.log_tr.is_animating(self.log_expanded)
            || self.dev_tr.is_animating(self.dev_tools_open)
            || (self.dropdown_arrow_anim - dd_t).abs() > 0.003
            || self.dropdown_tr.is_animating(self.profile_dropdown_open)
            || self.flyout_tr.is_animating(self.active_flyout.is_some())
            || self.options_tr.is_animating(self.options_open)
            || self.changelog_tr.is_animating(self.changelog_open)
            || self.confirm_tr.is_animating(self.confirm_pending.is_some())
            || self.pawnio_tr.is_animating(self.pawnio_modal_open)
            || self.update_tr.is_animating(self.update_modal_open)
            || (self.state_tooltip_anim - st_tip_t).abs() > 0.004
            || (self.profile_tooltip_anim - pr_tip_t).abs() > 0.004
            || (self.page_scroll_y - self.page_scroll_target).abs() > 0.30
            || (self.log_scroll_y - self.log_scroll_target).abs() > 0.30
            || (self.changelog_scroll_y - self.changelog_scroll_target).abs() > 0.30
            || (self.flyout_scroll_y - self.flyout_scroll_target).abs() > 0.30
            || (self.update_scroll_y - self.update_scroll_target).abs() > 0.30
    }

    pub fn advance_animations(&mut self, dt: f32) -> bool {
        let dt_clamped = dt.clamp(0.0005, 0.05);
        let mut layout_dirty = false;

        ease_towards(
            &mut self.progress_display,
            self.progress_target,
            dt_clamped,
            11.0,
            0.04,
        );
        if (self.is_running() && !self.background_mode) || self.pawnio_install_busy {
            self.shimmer_phase += dt_clamped * 0.74;
            if self.shimmer_phase > 1.45 {
                self.shimmer_phase = -0.45;
            }
            self.status_pulse = (self.status_pulse + dt_clamped * 3.4) % std::f32::consts::TAU;
        }

        // Barras de uso y barras térmicas amortiguadas críticamente con asentamiento rápido en reposo
        self.cpu_spring.step(
            self.telemetry.cpu_pct.unwrap_or(0.0),
            dt_clamped,
            13.0,
            0.15,
            0.70,
        );
        self.ram_spring.step(
            self.telemetry.ram_pct.unwrap_or(0.0),
            dt_clamped,
            12.0,
            0.15,
            0.70,
        );
        self.disk_spring.step(
            self.telemetry.disk_active_pct.unwrap_or(0.0),
            dt_clamped,
            13.5,
            0.15,
            0.70,
        );
        self.gpu_spring.step(
            self.telemetry.gpu_usage_pct.unwrap_or(0.0),
            dt_clamped,
            13.0,
            0.15,
            0.70,
        );
        if let Some(target_u8) = self.telemetry.ssd_health_pct {
            self.ssd_spring
                .step(f32::from(target_u8), dt_clamped, 14.0, 0.15, 0.70);
        }
        let cpu_tt = self.cpu_temp_target_100();
        let ram_tt = self.ram_temp_target_100();
        let gpu_tt = self.gpu_temp_target_100();
        let ssd_tt = self.ssd_temp_target_100();
        self.cpu_temp_spring.step(cpu_tt, dt_clamped, 11.0, 0.15, 0.70);
        self.ram_temp_spring.step(ram_tt, dt_clamped, 11.0, 0.15, 0.70);
        self.gpu_temp_spring.step(gpu_tt, dt_clamped, 11.0, 0.15, 0.70);
        self.ssd_temp_spring.step(ssd_tt, dt_clamped, 11.0, 0.15, 0.70);

        let (sb_bg, sb_bd, sb_fg) = target_status_colors(&self.palette, self.run_state);
        ease_color(&mut self.status_bg_color, sb_bg, dt_clamped, 12.0);
        ease_color(&mut self.status_bd_color, sb_bd, dt_clamped, 12.0);
        ease_color(&mut self.status_fg_color, sb_fg, dt_clamped, 14.0);
        let prog_col = target_progress_color(&self.palette, self.run_state);
        ease_color(&mut self.progress_fill_color, prog_col, dt_clamped, 12.0);
        let (p_bg, p_fg, p_bd) = target_pill_colors(&self.palette, self.health_state);
        ease_color(&mut self.pill_bg_color, p_bg, dt_clamped, 12.0);
        ease_color(&mut self.pill_fg_color, p_fg, dt_clamped, 12.0);
        ease_color(&mut self.pill_bd_color, p_bd, dt_clamped, 12.0);

        if self.refresh_min_spin > 0.0 {
            self.refresh_min_spin = (self.refresh_min_spin - dt_clamped).max(0.0);
        }
        if self.is_refresh_spinning() {
            self.refresh_spin_phase =
                (self.refresh_spin_phase + dt_clamped * 5.6) % std::f32::consts::TAU;
        }
        if self.ssd_min_spin > 0.0 {
            self.ssd_min_spin = (self.ssd_min_spin - dt_clamped).max(0.0);
        }
        if self.is_ssd_spinning() {
            self.ssd_spin_phase =
                (self.ssd_spin_phase + dt_clamped * 5.6) % std::f32::consts::TAU;
        }

        if let Some(h) = self.hover_hit {
            self.hover_anim.entry(h).or_insert(0.0);
        }
        let active_hover = self.hover_hit;
        self.hover_anim.retain(|&id, val| {
            let target = if Some(id) == active_hover { 1.0 } else { 0.0 };
            ease_towards(val, target, dt_clamped, 24.0, 0.008);
            *val > 0.004 || Some(id) == active_hover
        });

        if let Some(p) = self.pressed_hit {
            self.press_anim.entry(p).or_insert(0.0);
        }
        let active_press = self.pressed_hit;
        self.press_anim.retain(|&id, val| {
            let target = if Some(id) == active_press { 1.0 } else { 0.0 };
            ease_towards(val, target, dt_clamped, 32.0, 0.01);
            *val > 0.005 || Some(id) == active_press
        });

        for i in 0..10 {
            let target = if self.tasks[i] { 1.0 } else { 0.0 };
            ease_towards(&mut self.task_check_anim[i], target, dt_clamped, 22.0, 0.008);
        }

        let dd_t = if self.profile_dropdown_open { 1.0 } else { 0.0 };
        let st_tip_t = if self.want_state_tooltip() { 1.0 } else { 0.0 };
        let pr_tip_t = if let Some(prof) = self.want_profile_tooltip() {
            self.tooltip_profile_preview = prof;
            1.0
        } else {
            0.0
        };

        // Submenús desplegables en línea con Fluent 2 Motion (220 ms Decelerate / 145 ms Accelerate)
        if self.specs_tr.step(
            self.specs_expanded,
            dt_clamped,
            FLUENT_EXPAND_OPEN_SEC,
            FLUENT_EXPAND_CLOSE_SEC,
        ) {
            layout_dirty = true;
        }
        if self.tasks_tr.step(
            self.tasks_expanded,
            dt_clamped,
            FLUENT_EXPAND_OPEN_SEC,
            FLUENT_EXPAND_CLOSE_SEC,
        ) {
            layout_dirty = true;
        }
        if self.log_tr.step(
            self.log_expanded,
            dt_clamped,
            FLUENT_EXPAND_OPEN_SEC,
            FLUENT_EXPAND_CLOSE_SEC,
        ) {
            layout_dirty = true;
        }
        if self.dev_tr.step(
            self.dev_tools_open,
            dt_clamped,
            FLUENT_EXPAND_OPEN_SEC,
            FLUENT_EXPAND_CLOSE_SEC,
        ) {
            layout_dirty = true;
        }
        ease_towards(&mut self.dropdown_arrow_anim, dd_t, dt_clamped, 14.0, 0.003);

        // Transiciones Fluent 2 Popup / Flyout suaves y asimétricas
        self.dropdown_tr.step(
            self.profile_dropdown_open,
            dt_clamped,
            FLYOUT_OPEN_DUR_SEC,
            FLYOUT_CLOSE_DUR_SEC,
        );
        self.flyout_tr.step(
            self.active_flyout.is_some(),
            dt_clamped,
            FLYOUT_OPEN_DUR_SEC,
            FLYOUT_CLOSE_DUR_SEC,
        );
        self.options_tr.step(
            self.options_open,
            dt_clamped,
            POPUP_MODAL_OPEN_DUR_SEC,
            POPUP_MODAL_CLOSE_DUR_SEC,
        );
        self.changelog_tr.step(
            self.changelog_open,
            dt_clamped,
            POPUP_MODAL_OPEN_DUR_SEC,
            POPUP_MODAL_CLOSE_DUR_SEC,
        );
        self.confirm_tr.step(
            self.confirm_pending.is_some(),
            dt_clamped,
            POPUP_MODAL_OPEN_DUR_SEC,
            POPUP_MODAL_CLOSE_DUR_SEC,
        );
        self.pawnio_tr.step(
            self.pawnio_modal_open,
            dt_clamped,
            POPUP_MODAL_OPEN_DUR_SEC,
            POPUP_MODAL_CLOSE_DUR_SEC,
        );
        self.update_tr.step(
            self.update_modal_open,
            dt_clamped,
            POPUP_MODAL_OPEN_DUR_SEC,
            POPUP_MODAL_CLOSE_DUR_SEC,
        );

        ease_towards(
            &mut self.state_tooltip_anim,
            st_tip_t,
            dt_clamped,
            14.0,
            0.004,
        );
        ease_towards(
            &mut self.profile_tooltip_anim,
            pr_tip_t,
            dt_clamped,
            14.0,
            0.004,
        );

        if ease_towards(
            &mut self.page_scroll_y,
            self.page_scroll_target,
            dt_clamped,
            18.0,
            0.30,
        ) {
            layout_dirty = true;
        }
        if ease_towards(
            &mut self.log_scroll_y,
            self.log_scroll_target,
            dt_clamped,
            20.0,
            0.30,
        ) {
            layout_dirty = true;
        }
        if ease_towards(
            &mut self.changelog_scroll_y,
            self.changelog_scroll_target,
            dt_clamped,
            20.0,
            0.30,
        ) {
            layout_dirty = true;
        }
        if ease_towards(
            &mut self.flyout_scroll_y,
            self.flyout_scroll_target,
            dt_clamped,
            22.0,
            0.30,
        ) {
            layout_dirty = true;
        }
        if ease_towards(
            &mut self.update_scroll_y,
            self.update_scroll_target,
            dt_clamped,
            20.0,
            0.30,
        ) {
            layout_dirty = true;
        }

        layout_dirty
    }
}

fn target_status_colors(
    pal: &Palette,
    run_state: RunVisualState,
) -> (D2D1_COLOR_F, D2D1_COLOR_F, D2D1_COLOR_F) {
    match run_state {
        RunVisualState::Error => (pal.red, pal.red_hover, pal.white),
        RunVisualState::Cancelled => (pal.amber, pal.amber_hover, pal.white),
        _ => (pal.status_blue, pal.status_blue_border, pal.status_blue_text),
    }
}

fn target_progress_color(pal: &Palette, run_state: RunVisualState) -> D2D1_COLOR_F {
    match run_state {
        RunVisualState::Error => pal.red,
        RunVisualState::Cancelled => pal.amber,
        _ => pal.green,
    }
}

fn target_pill_colors(
    pal: &Palette,
    health: SystemHealthState,
) -> (D2D1_COLOR_F, D2D1_COLOR_F, D2D1_COLOR_F) {
    match health {
        SystemHealthState::Optimo => (pal.green_pill_bg, pal.green_soft, pal.green),
        SystemHealthState::Advertencia => (pal.amber_pill_bg, pal.amber_soft, pal.amber),
        SystemHealthState::NoOptimo => (pal.orange_pill_bg, pal.orange_soft, pal.orange),
        SystemHealthState::Critico => (pal.red_pill_bg, pal.red_soft, pal.red),
    }
}

#[inline]
fn color_close(a: D2D1_COLOR_F, b: D2D1_COLOR_F) -> bool {
    (a.r - b.r).abs() <= 0.004
        && (a.g - b.g).abs() <= 0.004
        && (a.b - b.b).abs() <= 0.004
        && (a.a - b.a).abs() <= 0.004
}

#[inline]
fn ease_color(cur: &mut D2D1_COLOR_F, target: D2D1_COLOR_F, dt: f32, speed: f32) {
    if color_close(*cur, target) {
        *cur = target;
        return;
    }
    let alpha = 1.0 - (-dt * speed).exp();
    cur.r += (target.r - cur.r) * alpha;
    cur.g += (target.g - cur.g) * alpha;
    cur.b += (target.b - cur.b) * alpha;
    cur.a += (target.a - cur.a) * alpha;
}

#[inline]
fn ease_towards(current: &mut f32, target: f32, dt: f32, speed: f32, eps: f32) -> bool {
    let diff = target - *current;
    if diff.abs() > eps {
        let alpha = 1.0 - (-dt * speed).exp();
        *current += diff * alpha;
        true
    } else if (*current - target).abs() > f32::EPSILON {
        *current = target;
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_close_notice_visibility_matches_specification() {
        assert!(!should_show_safe_close_notice(RunVisualState::Idle));
        assert!(!should_show_safe_close_notice(RunVisualState::Running));
        assert!(should_show_safe_close_notice(RunVisualState::Cancelled));
        assert!(should_show_safe_close_notice(RunVisualState::Error));
        assert!(should_show_safe_close_notice(RunVisualState::Completed));
    }

    #[test]
    fn structured_log_entry_retranslates_live_on_language_switch() {
        let entry = LogEntry::new("12:00:00".to_string(), LogLevel::Ok, LogMessage::T08DismOk);
        let es = entry.format_line(Language::Es);
        let en = entry.format_line(Language::En);
        assert!(es.contains("[12:00:00] [OK]") && es.contains("Imagen de Windows"));
        assert!(en.contains("[12:00:00] [OK]") && en.contains("Windows image verified"));
    }

    #[test]
    fn flyout_transition_opens_and_closes_asymmetrically_at_240hz_and_settles() {
        let mut tr = FlyoutTransition::default();
        let dt = 1.0 / 240.0;
        let mut open_frames = 0;
        while tr.is_animating(true) && open_frames < 200 {
            tr.step(true, dt, FLYOUT_OPEN_DUR_SEC, FLYOUT_CLOSE_DUR_SEC);
            open_frames += 1;
        }
        assert!((tr.progress - 1.0).abs() < 0.001);
        assert!(!tr.is_animating(true));

        let mut close_frames = 0;
        while tr.is_animating(false) && close_frames < 200 {
            tr.step(false, dt, FLYOUT_OPEN_DUR_SEC, FLYOUT_CLOSE_DUR_SEC);
            close_frames += 1;
        }
        assert_eq!(tr.progress, 0.0);
        assert!(!tr.is_animating(false));
        assert!(
            close_frames < open_frames,
            "Close ({close_frames}) must be faster than open ({open_frames})"
        );
        // Verificar curva Fluent 2 Decelerate suave: respuesta ágil y frenado gradual
        let mid_open = cubic_bezier_y(0.35, 0.16, 0.88, 0.24, 1.0);
        assert!(mid_open > 0.65, "Fluent 2 Decelerate should reach >65% at t=0.35, got {mid_open}");

        // Verificar transición más pausada y asimétrica para menús popup/modal (Opciones, etc.)
        let mut opt_tr = FlyoutTransition::default();
        let mut opt_open = 0;
        while opt_tr.is_animating(true) && opt_open < 240 {
            opt_tr.step(true, dt, POPUP_MODAL_OPEN_DUR_SEC, POPUP_MODAL_CLOSE_DUR_SEC);
            opt_open += 1;
        }
        let mut opt_close = 0;
        while opt_tr.is_animating(false) && opt_close < 240 {
            opt_tr.step(false, dt, POPUP_MODAL_OPEN_DUR_SEC, POPUP_MODAL_CLOSE_DUR_SEC);
            opt_close += 1;
        }
        assert!(opt_open > open_frames && opt_close < opt_open);
    }

    #[test]
    fn thermal_normalization_maps_normal_medium_high_bands_smoothly() {
        assert_eq!(normalize_component_temp_01(None, 25.0, 68.0, 85.0, 98.0), 0.0);
        // Normal (blanco): <= 0.46
        let cool_cpu = normalize_component_temp_01(Some(42), 25.0, 68.0, 85.0, 98.0);
        assert!(cool_cpu > 0.10 && cool_cpu < 0.46, "cool_cpu={cool_cpu}");
        // Media (blanco -> amarillo): 0.46..=0.74
        let warm_cpu = normalize_component_temp_01(Some(74), 25.0, 68.0, 85.0, 98.0);
        assert!(warm_cpu > 0.46 && warm_cpu < 0.74, "warm_cpu={warm_cpu}");
        // Alta (amarillo -> rojo): 0.74..=1.00
        let hot_cpu = normalize_component_temp_01(Some(92), 25.0, 68.0, 85.0, 98.0);
        assert!(hot_cpu > 0.74 && hot_cpu <= 1.0, "hot_cpu={hot_cpu}");
        // RAM 33°C -> zona normal blanca
        let cool_ram = normalize_component_temp_01(Some(33), 20.0, 45.0, 55.0, 68.0);
        assert!(cool_ram > 0.10 && cool_ram < 0.46, "cool_ram={cool_ram}");
    }

    #[test]
    fn critically_damped_spring_converges_smoothly_at_240hz_without_overshoot_and_snaps_zero() {
        let mut s = SpringValue::new(0.0);
        let dt = 1.0 / 240.0;
        let mut max_seen = 0.0_f32;
        for _ in 0..360 {
            s.step(65.0, dt, 13.0, 0.06, 0.35);
            max_seen = max_seen.max(s.value);
        }
        assert!((s.value - 65.0).abs() < 0.01);
        assert!(max_seen <= 65.01, "Must not overshoot target, saw {max_seen}");
        assert!(s.is_settled(65.0, 0.06, 0.35));

        for _ in 0..480 {
            s.step(0.0, dt, 13.0, 0.06, 0.35);
        }
        assert_eq!(s.value, 0.0);
        assert_eq!(s.velocity, 0.0);
        assert!(s.is_settled(0.0, 0.06, 0.35));
    }

    #[test]
    fn refresh_resets_post_deep_visual_state_and_recomputes_health() {
        let mut metrics = SystemMetrics {
            ssd_health_pct: 99,
            system_drive_free_pct: 45,
            corrupt_files_count: 10,
            ..SystemMetrics::default()
        };
        let mut state = AppState::new(1.0);
        state.resolved_lang = Language::Es;
        state.metrics = metrics.clone();

        // Simular estado residual tras finalizar una limpieza Profundo (12/12)
        state.run_state = RunVisualState::Completed;
        state.progress_target = 100.0;
        state.progress_display = 100.0;
        state.eta_text = "Completado".to_string();
        state.activity_text = "Completado (12:32)".to_string();
        state.status_right_text = "12:32".to_string();
        state.dev_error_test = true;
        state.refresh_health_evaluation();
        assert_eq!(state.health_state, SystemHealthState::NoOptimo);

        // Al pulsar ↻: limpia todos los estados visuales residuales de la limpieza previa
        state.reset_post_run_visuals_for_refresh();
        assert_eq!(state.run_state, RunVisualState::Idle);
        assert_eq!(state.progress_target, 0.0);
        assert_eq!(state.progress_display, 0.0);
        assert!(state.eta_text.is_empty());
        assert_eq!(state.activity_text, tr(Language::Es).activity_idle);
        assert!(state.status_right_text.is_empty());
        assert!(!state.dev_error_test);
        assert_eq!(state.status_text, tr(Language::Es).status_refreshing);

        // Cuando llegan las métricas saneadas (0 dañados), recalcula salud a Óptimo y cierra flyout si estaba abierto
        state.active_flyout = Some(ActionFlyoutKind::Health);
        metrics.corrupt_files_count = 0;
        state.metrics = metrics;
        state.refresh_health_evaluation();
        assert_eq!(state.health_state, SystemHealthState::Optimo);
        assert_eq!(state.health_score, 100);
        assert!(state.active_flyout.is_none());
    }

    #[test]
    fn estimated_profile_eta_syncs_live_with_selected_tasks() {
        let mut state = AppState::new(1.0);
        state.profile = Profile::Estandar;
        state.tasks = Profile::Estandar.default_tasks();
        let full_eta = state.estimated_profile_eta_sec(Profile::Estandar);
        // Desmarcar tareas en el perfil activo reduce dinámicamente la estimación previa
        state.tasks[2] = false;
        state.tasks[4] = false;
        let partial_eta = state.estimated_profile_eta_sec(Profile::Estandar);
        assert!(
            partial_eta < full_eta,
            "partial_eta ({partial_eta}) should be < full_eta ({full_eta})"
        );
        // Previsualizar otro perfil en el desplegable sigue usando sus tareas por defecto
        let deep_eta = state.estimated_profile_eta_sec(Profile::Profundo);
        assert!(deep_eta > full_eta);
    }
}
