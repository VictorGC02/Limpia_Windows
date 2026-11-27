use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::Instant;
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

use crate::changelog::{load_embedded_changelog, ChangelogDoc};
use crate::core::{LogLevel, Profile, WorkerEvent};
use crate::eta::ChronoFlowEtaEngine;
use crate::hardware::{
    format_disk_card_label, is_windows_dark_theme, DiskSmartSummary, LiveTelemetry, SystemSpecs,
};
use crate::i18n::{log_level_tag, tr, Language, LogMessage, StageId};
use crate::metrics::{
    assess_system_health, current_time_hms, load_metrics, load_settings, AppPaths, AppSettings,
    SystemHealthState, SystemMetrics, ThemeMode,
};
use crate::ui::theme::Palette;
use crate::APP_VERSION;

/// Amortiguador de resorte crítico (*critically damped spring*) analítico exacto:
/// - Continuidad $C^1$ (posición y velocidad continuas) entre muestras de 4 Hz renderizadas a 240 Hz.
/// - Cero rebotes (*zero overshoot*) y estabilidad incondicional para cualquier `dt`.
/// - Corte limpio a `0.0` en reposo para garantizar barras 100 % vacías/oscuras al `0 %` y retorno a `0 %` CPU.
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

        // Regla estricta: si decae hacia 0 %, anclar exactamente a 0.0 sin píxel residual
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

/// El aviso "Es seguro cerrar el programa" se muestra ÚNICAMENTE tras:
/// 1. Cancelación manual (`Cancelled`)
/// 2. Finalización por error (`Error`)
/// 3. Finalización completa (`Completed`)
///
/// Permanece oculto en reposo al arrancar (`Idle`) y durante una ejecución activa (`Running`).
pub fn should_show_safe_close_notice(run_state: RunVisualState) -> bool {
    matches!(
        run_state,
        RunVisualState::Cancelled | RunVisualState::Error | RunVisualState::Completed
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingAction {
    Maintenance,
    GeneralOpt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollKind {
    Page,
    Log,
    Changelog,
}

#[derive(Debug, Clone, Copy)]
pub struct ScrollDrag {
    pub kind: ScrollKind,
    pub grab_offset_y: f32,
}

/// Entrada estructurada del Registro de Actividad que permite re-traducción instantánea
/// al cambiar de idioma en Opciones.
#[derive(Debug, Clone)]
pub struct LogEntry {
    pub ts: String,
    pub level: LogLevel,
    pub message: LogMessage,
}

impl LogEntry {
    pub fn format_line(&self, lang: Language) -> String {
        let tag = log_level_tag(lang, self.level);
        format!("[{}] [{}] {}", self.ts, tag, self.message.render(lang))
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
    BtnRefresh,
    BtnOptions,
    /// Tarjetas pasivas de sensores (0=CPU, 1=RAM, 2=Disco, 3=GPU) para sutil borde Fluent en hover.
    HwTile(usize),
    /// Botón específico de actualizar disco dentro de la tarjeta Salud del disco.
    SsdQuickCheck,
    /// Contenedor pasivo de la tarjeta Salud del disco (desacoplado de `SsdQuickCheck` y `BtnRefresh`).
    SsdCard,
    ToggleSpecs,
    // DevTools
    DevClose,
    DevSimMode,
    DevVerbose,
    DevOpenLogs,
    DevForceSmart,
    DevExportDiag,
    DevTestError,
    // Profile & Tasks
    ProfileDropdown,
    ProfileOption(usize),
    BtnOptimize,
    ToggleTasks,
    TaskCheck(usize),
    // Log
    ToggleLog,
    LogScrollThumb,
    LogScrollTrack,
    // Page scrollbar
    PageScrollThumb,
    PageScrollTrack,
    // Footer
    BtnBackground,
    BtnCancel,
    BtnRun,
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
    OptOpenLogs,
    OptPurgeLogs,
    OptExportDiag,
    OptViewChangelog,
    OptToggleDevTools,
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
}

pub struct AppState {
    pub paths: AppPaths,
    pub settings: AppSettings,
    pub resolved_lang: Language,
    pub metrics: SystemMetrics,
    pub health_state: SystemHealthState,
    pub health_score: u8,
    pub health_reasons: Vec<String>,
    pub palette: Palette,
    pub dpi_scale: f32,
    pub changelog: ChangelogDoc,

    pub profile: Profile,
    pub tasks: [bool; 12],

    // Paneles desplegables y modales (colapsados/ocultos por defecto)
    pub specs_expanded: bool,
    pub tasks_expanded: bool,
    pub log_expanded: bool,
    pub dev_tools_open: bool,
    pub options_open: bool,
    pub changelog_open: bool,
    pub profile_dropdown_open: bool,
    pub confirm_pending: Option<PendingAction>,

    // Animaciones suaves 240 Hz de paneles, modales, tooltips, checkboxes y respuesta táctil
    pub specs_anim: f32,
    pub tasks_anim: f32,
    pub log_anim: f32,
    pub dev_anim: f32,
    pub dropdown_arrow_anim: f32,
    pub dropdown_anim: f32,
    pub options_anim: f32,
    pub changelog_anim: f32,
    pub confirm_anim: f32,
    pub state_tooltip_anim: f32,
    pub profile_tooltip_anim: f32,
    pub tooltip_profile_preview: Profile,
    pub hover_anim: HashMap<HitId, f32>,
    pub press_anim: HashMap<HitId, f32>,
    pub task_check_anim: [f32; 12],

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

    // Telemetría 4 Hz y barras con amortiguación crítica a 240 Hz
    pub telemetry: LiveTelemetry,
    pub specs: SystemSpecs,
    pub primary_ssd: Option<DiskSmartSummary>,
    pub cpu_spring: SpringValue,
    pub ram_spring: SpringValue,
    pub disk_spring: SpringValue,
    pub gpu_spring: SpringValue,
    pub ssd_spring: SpringValue,

    // Animaciones completamente independientes para cada botón de actualizar (ciclo mínimo >= 360°)
    pub refresh_busy: bool,
    pub refresh_spin_phase: f32,
    pub refresh_min_spin: f32,
    pub ssd_busy: bool,
    pub ssd_spin_phase: f32,
    pub ssd_min_spin: f32,

    // Progreso, ETA ChronoFlow v3, modo segundo plano y estado visual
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

    // Registro de actividad estructurado, changelog y scroll cinético (100% opaco en Direct2D)
    pub log_lines: Vec<LogEntry>,
    pub log_scroll_y: f32,
    pub log_scroll_target: f32,
    pub log_max_scroll: f32,
    pub log_auto_scroll: bool,
    pub changelog_scroll_y: f32,
    pub changelog_scroll_target: f32,
    pub changelog_max_scroll: f32,
    pub page_scroll_y: f32,
    pub page_scroll_target: f32,
    pub page_max_scroll: f32,

    // Interacción y arrastre de barras de desplazamiento
    pub hover_hit: Option<HitId>,
    pub pressed_hit: Option<HitId>,
    pub drag_scroll: Option<ScrollDrag>,

    // Hilos en segundo plano (worker de mantenimiento, sonda SMART y muestreador de telemetría/GPU)
    pub cancel_flag: Option<Arc<AtomicBool>>,
    pub background_flag: Option<Arc<AtomicBool>>,
    pub worker_rx: Option<Receiver<WorkerEvent>>,
    pub hw_rx: Option<Receiver<HwProbeResult>>,
    pub telemetry_rx: Option<Receiver<LiveTelemetry>>,
    pub telemetry_trigger: Option<Arc<AtomicBool>>,
    pub telemetry_stop: Option<Arc<AtomicBool>>,
    pub window_minimized: Option<Arc<AtomicBool>>,
}

impl AppState {
    pub fn new(dpi_scale: f32) -> Self {
        let paths = AppPaths::resolve();
        let settings = load_settings(&paths.settings_path);
        let resolved_lang = settings.language.resolve();
        let metrics = load_metrics(&paths.metrics_path, resolved_lang);
        let assessment = assess_system_health(&metrics, resolved_lang);
        let is_dark = Self::resolve_dark_theme(settings.theme_mode);
        let palette = Palette::for_dark(is_dark);
        let changelog = load_embedded_changelog(resolved_lang);
        let s = tr(resolved_lang);

        let mut telemetry = LiveTelemetry::default();
        if metrics.ssd_health_pct >= 0 {
            telemetry.ssd_health_pct = Some(metrics.ssd_health_pct as u8);
        }
        if metrics.ssd_temp_c > 0 {
            telemetry.ssd_temp_c = Some(metrics.ssd_temp_c);
        }
        if !metrics.ssd_model.is_empty() {
            telemetry.disk_model_label =
                format_disk_card_label(&metrics.ssd_model, 0, s.hw_disk_fallback);
        }
        let ssd_initial = telemetry.ssd_health_pct.map(f32::from).unwrap_or(0.0);

        let profile = Profile::Estandar;
        let tasks = profile.default_tasks();
        let mut task_check_anim = [0.0_f32; 12];
        for i in 0..12 {
            task_check_anim[i] = if tasks[i] { 1.0 } else { 0.0 };
        }

        let (pill_bg, pill_fg, pill_bd) = target_pill_colors(&palette, assessment.state);

        Self {
            paths,
            settings,
            resolved_lang,
            metrics,
            health_state: assessment.state,
            health_score: assessment.score,
            health_reasons: assessment.reasons,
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
            specs_anim: 0.0,
            tasks_anim: 0.0,
            log_anim: 0.0,
            dev_anim: 0.0,
            dropdown_arrow_anim: 0.0,
            dropdown_anim: 0.0,
            options_anim: 0.0,
            changelog_anim: 0.0,
            confirm_anim: 0.0,
            state_tooltip_anim: 0.0,
            profile_tooltip_anim: 0.0,
            tooltip_profile_preview: profile,
            hover_anim: HashMap::with_capacity(12),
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
            telemetry,
            specs: SystemSpecs::loading(resolved_lang),
            primary_ssd: None,
            cpu_spring: SpringValue::new(0.0),
            ram_spring: SpringValue::new(0.0),
            disk_spring: SpringValue::new(0.0),
            gpu_spring: SpringValue::new(0.0),
            ssd_spring: SpringValue::new(ssd_initial),
            refresh_busy: false,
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
            telemetry_stop: None,
            window_minimized: None,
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
        // Al cambiar de tema claro/oscuro, sincronizar colores inmediatamente para evitar parpadeos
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
        let a = assess_system_health(&self.metrics, self.resolved_lang);
        self.health_state = a.state;
        self.health_score = a.score;
        self.health_reasons = a.reasons;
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
        self.push_log_entry(current_time_hms(), level, message);
    }

    pub fn push_log_entry(&mut self, ts: String, level: LogLevel, message: LogMessage) {
        self.log_lines.push(LogEntry { ts, level, message });
        if self.log_lines.len() > 2000 {
            self.log_lines.drain(0..200);
        }
        if self.log_auto_scroll {
            self.log_scroll_target = f32::MAX;
        }
    }

    fn want_state_tooltip(&self) -> bool {
        self.hover_hit == Some(HitId::StatePill)
            && !self.options_open
            && !self.changelog_open
            && !self.profile_dropdown_open
            && self.confirm_pending.is_none()
    }

    fn want_profile_tooltip(&self) -> Option<Profile> {
        if self.options_open || self.changelog_open || self.confirm_pending.is_some() {
            return None;
        }
        match self.hover_hit {
            Some(HitId::ProfileDropdown) if !self.profile_dropdown_open => Some(self.profile),
            Some(HitId::ProfileOption(0)) if self.profile_dropdown_open => Some(Profile::Basico),
            Some(HitId::ProfileOption(1)) if self.profile_dropdown_open => Some(Profile::Estandar),
            Some(HitId::ProfileOption(2)) if self.profile_dropdown_open => Some(Profile::Profundo),
            _ => None,
        }
    }

    pub fn needs_animation(&self) -> bool {
        let ssd_target = self.telemetry.ssd_health_pct.map(f32::from).unwrap_or(0.0);
        let disk_target = self.telemetry.disk_active_pct.unwrap_or(0.0);
        let specs_t = if self.specs_expanded { 1.0 } else { 0.0 };
        let tasks_t = if self.tasks_expanded { 1.0 } else { 0.0 };
        let log_t = if self.log_expanded { 1.0 } else { 0.0 };
        let dev_t = if self.dev_tools_open { 1.0 } else { 0.0 };
        let dd_t = if self.profile_dropdown_open { 1.0 } else { 0.0 };
        let opt_t = if self.options_open { 1.0 } else { 0.0 };
        let chg_t = if self.changelog_open { 1.0 } else { 0.0 };
        let cnf_t = if self.confirm_pending.is_some() { 1.0 } else { 0.0 };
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

        let check_pending = (0..12).any(|i| {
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
            || hover_pending
            || press_pending
            || check_pending
            || colors_pending
            || (self.progress_display - self.progress_target).abs() > 0.04
            || !self.cpu_spring.is_settled(self.telemetry.cpu_pct, 0.06, 0.35)
            || !self.ram_spring.is_settled(self.telemetry.ram_pct, 0.06, 0.35)
            || !self.disk_spring.is_settled(disk_target, 0.06, 0.35)
            || !self
                .gpu_spring
                .is_settled(self.telemetry.gpu_usage_pct, 0.06, 0.35)
            || (self.telemetry.ssd_health_pct.is_some()
                && !self.ssd_spring.is_settled(ssd_target, 0.06, 0.35))
            || (self.specs_anim - specs_t).abs() > 0.003
            || (self.tasks_anim - tasks_t).abs() > 0.003
            || (self.log_anim - log_t).abs() > 0.003
            || (self.dev_anim - dev_t).abs() > 0.003
            || (self.dropdown_arrow_anim - dd_t).abs() > 0.003
            || (self.dropdown_anim - dd_t).abs() > 0.003
            || (self.options_anim - opt_t).abs() > 0.003
            || (self.changelog_anim - chg_t).abs() > 0.003
            || (self.confirm_anim - cnf_t).abs() > 0.003
            || (self.state_tooltip_anim - st_tip_t).abs() > 0.004
            || (self.profile_tooltip_anim - pr_tip_t).abs() > 0.004
            || (self.page_scroll_y - self.page_scroll_target).abs() > 0.30
            || (self.log_scroll_y - self.log_scroll_target).abs() > 0.30
            || (self.changelog_scroll_y - self.changelog_scroll_target).abs() > 0.30
    }

    /// Avanza todas las animaciones (amortiguación crítica 240 Hz, colores, hover/press y paneles).
    /// Devuelve `true` si cambió la geometría/scroll y conviene recalcular el layout.
    pub fn advance_animations(&mut self, dt: f32) -> bool {
        let dt_clamped = dt.clamp(0.0005, 0.05);
        let mut layout_dirty = false;

        // 1. Progreso y brillo shimmer activo en primer plano
        ease_towards(
            &mut self.progress_display,
            self.progress_target,
            dt_clamped,
            11.0,
            0.04,
        );
        if self.is_running() && !self.background_mode {
            self.shimmer_phase += dt_clamped * 0.74;
            if self.shimmer_phase > 1.45 {
                self.shimmer_phase = -0.45;
            }
            self.status_pulse = (self.status_pulse + dt_clamped * 3.4) % std::f32::consts::TAU;
        }

        // 2. Barras de rendimiento amortiguadas críticamente a hasta 240 Hz (omega=13 rad/s)
        self.cpu_spring
            .step(self.telemetry.cpu_pct, dt_clamped, 13.0, 0.06, 0.35);
        self.ram_spring
            .step(self.telemetry.ram_pct, dt_clamped, 12.0, 0.06, 0.35);
        let disk_target = self.telemetry.disk_active_pct.unwrap_or(0.0);
        self.disk_spring
            .step(disk_target, dt_clamped, 13.5, 0.06, 0.35);
        self.gpu_spring
            .step(self.telemetry.gpu_usage_pct, dt_clamped, 13.0, 0.06, 0.35);
        if let Some(target_u8) = self.telemetry.ssd_health_pct {
            self.ssd_spring
                .step(f32::from(target_u8), dt_clamped, 14.0, 0.06, 0.35);
        }

        // 3. Transiciones suaves de color en barra inferior, barra de progreso y semáforo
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

        // 4. Halos giratorios independientes estilo Windows 11 (con ciclo completo mínimo garantizado)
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

        // 5. Transiciones táctiles de hover, press y checkboxes (240 Hz)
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

        for i in 0..12 {
            let target = if self.tasks[i] { 1.0 } else { 0.0 };
            ease_towards(&mut self.task_check_anim[i], target, dt_clamped, 22.0, 0.008);
        }

        // 6. Despliegue suave de paneles, desplegable de perfil, modales y tooltips
        let specs_t = if self.specs_expanded { 1.0 } else { 0.0 };
        let tasks_t = if self.tasks_expanded { 1.0 } else { 0.0 };
        let log_t = if self.log_expanded { 1.0 } else { 0.0 };
        let dev_t = if self.dev_tools_open { 1.0 } else { 0.0 };
        let dd_t = if self.profile_dropdown_open { 1.0 } else { 0.0 };
        let opt_t = if self.options_open { 1.0 } else { 0.0 };
        let chg_t = if self.changelog_open { 1.0 } else { 0.0 };
        let cnf_t = if self.confirm_pending.is_some() { 1.0 } else { 0.0 };
        let st_tip_t = if self.want_state_tooltip() { 1.0 } else { 0.0 };
        let pr_tip_t = if let Some(prof) = self.want_profile_tooltip() {
            self.tooltip_profile_preview = prof;
            1.0
        } else {
            0.0
        };

        if ease_towards(&mut self.specs_anim, specs_t, dt_clamped, 14.0, 0.003) {
            layout_dirty = true;
        }
        if ease_towards(&mut self.tasks_anim, tasks_t, dt_clamped, 14.0, 0.003) {
            layout_dirty = true;
        }
        if ease_towards(&mut self.log_anim, log_t, dt_clamped, 14.0, 0.003) {
            layout_dirty = true;
        }
        if ease_towards(&mut self.dev_anim, dev_t, dt_clamped, 14.0, 0.003) {
            layout_dirty = true;
        }
        ease_towards(&mut self.dropdown_arrow_anim, dd_t, dt_clamped, 18.0, 0.003);
        ease_towards(&mut self.dropdown_anim, dd_t, dt_clamped, 21.0, 0.003);
        ease_towards(&mut self.options_anim, opt_t, dt_clamped, 19.0, 0.003);
        ease_towards(&mut self.changelog_anim, chg_t, dt_clamped, 19.0, 0.003);
        ease_towards(&mut self.confirm_anim, cnf_t, dt_clamped, 21.0, 0.003);
        ease_towards(
            &mut self.state_tooltip_anim,
            st_tip_t,
            dt_clamped,
            22.0,
            0.004,
        );
        ease_towards(
            &mut self.profile_tooltip_anim,
            pr_tip_t,
            dt_clamped,
            22.0,
            0.004,
        );

        // 7. Scroll cinético suave (página principal, registro de actividad y novedades)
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
        SystemHealthState::Advertencia | SystemHealthState::NoOptimo => {
            (pal.amber_pill_bg, pal.amber_soft, pal.amber)
        }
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
        let entry = LogEntry {
            ts: "12:00:00".to_string(),
            level: LogLevel::Ok,
            message: LogMessage::T09Ok,
        };
        let es = entry.format_line(Language::Es);
        let en = entry.format_line(Language::En);
        assert!(es.contains("[12:00:00] [OK]") && es.contains("Imagen de Windows"));
        assert!(en.contains("[12:00:00] [OK]") && en.contains("Windows image verified"));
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

        // Regreso a 0 % debe converger exactamente a 0.0 (barra vacía/oscura)
        for _ in 0..480 {
            s.step(0.0, dt, 13.0, 0.06, 0.35);
        }
        assert_eq!(s.value, 0.0);
        assert_eq!(s.velocity, 0.0);
        assert!(s.is_settled(0.0, 0.06, 0.35));
    }
}
