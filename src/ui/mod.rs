pub mod layout;
pub mod renderer;
pub mod state;
pub mod theme;
pub mod tray;

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use windows::core::{Result, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
    VK_CONTROL, VK_ESCAPE, VK_SHIFT,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetWindowLongPtrW, IsIconic, LoadCursorW, LoadImageW, PeekMessageW, PostMessageW,
    PostQuitMessage, RegisterClassExW, SendMessageW, SetCursor, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, TranslateMessage, CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HICON,
    ICON_BIG, ICON_SMALL, IDC_ARROW, IDC_HAND, IMAGE_ICON, LR_DEFAULTSIZE, LR_LOADFROMFILE, MB_OK,
    MINMAXINFO, MSG, PM_REMOVE, SIZE_MINIMIZED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER,
    SW_MINIMIZE, SW_SHOW, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_CREATE, WM_DESTROY, WM_DPICHANGED,
    WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCREATE, WM_PAINT, WM_QUIT, WM_RBUTTONUP, WM_SETCURSOR,
    WM_SETICON, WM_SETTINGCHANGE, WM_SIZE, WNDCLASSEXW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};

use crate::changelog::load_embedded_changelog;
use crate::core::adaptive::{
    current_epoch_sec, record_health_refresh_snapshot, record_run_completion, AdaptiveLiveContext,
};
use crate::core::updater::{
    check_latest_release, download_release_zip_direct, open_release_url_in_browser,
    resolve_downloads_dir, reveal_file_in_explorer, sanitize_asset_filename,
    should_run_auto_update_check, should_show_update_popup, simulated_update_version,
    UpdateCheckOutcome, UpdateCheckResult, UpdateDownloadEvent,
};
use crate::core::{
    execute_job, requires_risk_confirmation, set_current_process_background_priority, JobConfig,
    JobKind, LogLevel, Profile, RunOutcome, WorkerEvent, TASK_KEYS,
};
use crate::eta::{format_activity_running_label, format_status_right_running, MIN_STAGE_SEC};
use crate::hardware::telemetry::refresh_specs_thermal_lines;
use crate::hardware::{
    collect_system_specs_localized, format_disk_card_label, install_pawnio_official,
    is_pawnio_installed, scan_all_disks_smart_localized, select_primary_ssd,
    should_show_pawnio_prompt, PawnIoInstallOutcome, TelemetrySampler,
};
use crate::i18n::{
    fmt_cancelled_status, fmt_diag_exported, fmt_manual_refresh_status, fmt_smart_purge_result,
    fmt_status_start_maint, profile_short, state_label, tr, LanguagePreference, LogMessage,
};
use crate::metrics::{
    current_timestamp_compact, current_timestamp_iso, revalidate_persisted_corrupt_files,
    save_metrics, save_settings, smart_purge_artifacts, EtaRunRecord, NvmeLifetimeSnapshot,
    ThemeMode, INTEGRITY_SCANNER_VERSION,
};
use crate::ui::layout::Layout;
use crate::ui::renderer::D2DRenderer;
use crate::ui::state::{
    ActionFlyoutKind, AppState, HitId, HwProbeMode, HwProbeResult, PawnIoModalStatus,
    PendingAction, RunVisualState, ScrollDrag, ScrollKind, UpdateCheckUiStatus,
    UpdateDownloadStatus, VisualTelemetryDigest,
};
use crate::ui::theme::apply_dwm_window_theme;
use crate::ui::tray::{
    TrayController, TrayState, IDM_TRAY_EXIT, IDM_TRAY_RESTORE, WM_APP_TRAY,
};
use crate::{APP_VERSION, WINDOW_CLASS, WINDOW_TITLE, WM_APP_RESTORE_FROM_TRAY};

const WM_APP_WAKE: u32 = WM_APP + 1;
const WM_MOUSELEAVE: u32 = 0x02A3;
const MIN_REFRESH_SPIN_SEC: f32 = 0.72;

struct AppWindow {
    hwnd: HWND,
    state: AppState,
    renderer: D2DRenderer,
    layout: Layout,
    tray: TrayController,
    width_px: u32,
    height_px: u32,
    tracking_mouse: bool,
}

impl AppWindow {
    fn new(hwnd: HWND, dpi: f32) -> Result<Self> {
        let state = AppState::new(dpi / 96.0);
        let renderer = D2DRenderer::new(dpi)?;
        let layout = Layout::compute(&state, 1060.0, 820.0);
        Ok(Self {
            hwnd,
            state,
            renderer,
            layout,
            tray: TrayController::new(),
            width_px: 1060,
            height_px: 820,
            tracking_mouse: false,
        })
    }

    fn build_adaptive_live_context(&self) -> AdaptiveLiveContext {
        let logical_cpus = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        AdaptiveLiveContext {
            logical_cpus,
            cpu_pct: self.state.telemetry.cpu_sustained_pct,
            disk_pct: self.state.telemetry.disk_active_pct.unwrap_or(0.0),
            ram_pct: self.state.telemetry.ram_pct.unwrap_or(0.0),
            cpu_temp_c: self.state.telemetry.cpu_temp_c,
            ram_temp_c: self.state.telemetry.ram_temp_avg_c,
            gpu_temp_c: self.state.telemetry.gpu_temp_c,
            ssd_temp_c: self.state.telemetry.ssd_temp_c,
            wu_active_conflict: false,
            ..AdaptiveLiveContext::default()
        }
    }

    fn current_tray_tooltip(&self) -> String {
        let lang = self.state.lang();
        TrayState::format_tooltip(
            lang,
            self.state.is_running(),
            profile_short(lang, self.state.profile),
            self.state.progress_target.round() as i32,
            &self.state.eta_text,
            self.tray.state.completed_while_hidden,
        )
    }

    fn width_dip(&self) -> f32 {
        (self.width_px as f32) / self.state.dpi_scale.max(1.0)
    }

    fn height_dip(&self) -> f32 {
        (self.height_px as f32) / self.state.dpi_scale.max(1.0)
    }

    fn recompute_layout(&mut self) {
        let w = self.width_dip();
        let h = self.height_dip();
        let l0 = Layout::compute(&self.state, w, h);

        self.state.page_max_scroll = (l0.content_total_h - h).max(0.0);
        self.state.page_scroll_target = self
            .state
            .page_scroll_target
            .clamp(0.0, self.state.page_max_scroll);
        self.state.page_scroll_y = self
            .state
            .page_scroll_y
            .clamp(0.0, self.state.page_max_scroll);

        if self.state.log_tr.is_visible() {
            let total_log_h = (self.state.log_lines.len() as f32) * 20.0 + 16.0;
            self.state.log_max_scroll = (total_log_h - l0.log_viewport.h).max(0.0);
            if self.state.log_auto_scroll {
                self.state.log_scroll_target = self.state.log_max_scroll;
                self.state.log_scroll_y = self
                    .state
                    .log_scroll_y
                    .clamp(0.0, self.state.log_max_scroll);
            } else {
                self.state.log_scroll_target = self
                    .state
                    .log_scroll_target
                    .clamp(0.0, self.state.log_max_scroll);
                self.state.log_scroll_y = self
                    .state
                    .log_scroll_y
                    .clamp(0.0, self.state.log_max_scroll);
            }
        } else {
            self.state.log_max_scroll = 0.0;
        }

        if self.state.changelog_open || self.state.changelog_tr.is_visible() {
            self.state.changelog_max_scroll =
                (l0.changelog_content_h - l0.changelog_viewport.h).max(0.0);
            self.state.changelog_scroll_target = self
                .state
                .changelog_scroll_target
                .clamp(0.0, self.state.changelog_max_scroll);
            self.state.changelog_scroll_y = self
                .state
                .changelog_scroll_y
                .clamp(0.0, self.state.changelog_max_scroll);
        }

        if self.state.active_flyout.is_some() || self.state.flyout_tr.is_visible() {
            self.state.flyout_max_scroll =
                (l0.action_flyout_content_h - l0.action_flyout_viewport.h).max(0.0);
            self.state.flyout_scroll_target = self
                .state
                .flyout_scroll_target
                .clamp(0.0, self.state.flyout_max_scroll);
            self.state.flyout_scroll_y = self
                .state
                .flyout_scroll_y
                .clamp(0.0, self.state.flyout_max_scroll);
        }

        if self.state.update_modal_open || self.state.update_tr.is_visible() {
            self.state.update_max_scroll =
                (l0.update_content_h - l0.update_notes_viewport.h).max(0.0);
            self.state.update_scroll_target = self
                .state
                .update_scroll_target
                .clamp(0.0, self.state.update_max_scroll);
            self.state.update_scroll_y = self
                .state
                .update_scroll_y
                .clamp(0.0, self.state.update_max_scroll);
        }

        self.layout = Layout::compute(&self.state, w, h);
    }

    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }

    /// Hilo de telemetría en segundo plano (CPU, RAM, Disco, GPU y sensores térmicos):
    /// - 1 Hz (1000 ms) mientras la ventana es visible (sin repintar Direct2D en idle gracias a huella diferencial).
    /// - 0.5 Hz (2000 ms) automático al minimizar u ocultar en bandeja, sin despertar el hilo UI.
    fn spawn_telemetry_worker(&mut self) {
        let (tx, rx) = mpsc::channel();
        let trigger = Arc::new(AtomicBool::new(false));
        let reinit_counters = Arc::new(AtomicBool::new(false));
        let reload_pawnio = Arc::new(AtomicBool::new(false));
        let sim_no_pawnio = Arc::new(AtomicBool::new(self.state.dev_sim_no_pawnio));
        let stop = Arc::new(AtomicBool::new(false));
        let minimized = Arc::new(AtomicBool::new(false));
        let trigger_w = Arc::clone(&trigger);
        let reinit_w = Arc::clone(&reinit_counters);
        let reload_w = Arc::clone(&reload_pawnio);
        let sim_w = Arc::clone(&sim_no_pawnio);
        let stop_w = Arc::clone(&stop);
        let minimized_w = Arc::clone(&minimized);
        let hwnd_raw = self.hwnd.0 as isize;

        self.state.telemetry_rx = Some(rx);
        self.state.telemetry_trigger = Some(trigger);
        self.state.telemetry_reinit_counters = Some(reinit_counters);
        self.state.telemetry_reload_pawnio = Some(reload_pawnio);
        self.state.telemetry_sim_no_pawnio = Some(sim_no_pawnio);
        self.state.telemetry_stop = Some(stop);
        self.state.window_minimized = Some(minimized);

        std::thread::spawn(move || {
            let mut sampler = TelemetrySampler::new(sim_w.load(Ordering::Relaxed));
            std::thread::sleep(Duration::from_millis(160));
            while !stop_w.load(Ordering::Relaxed) {
                if reload_w.swap(false, Ordering::SeqCst) {
                    sampler.reload_pawnio(sim_w.load(Ordering::Relaxed));
                }
                if reinit_w.swap(false, Ordering::SeqCst) {
                    sampler.reinit_counters();
                }
                let sample = sampler.sample();
                if tx.send(sample).is_err() {
                    break;
                }
                if !minimized_w.load(Ordering::Relaxed) {
                    unsafe {
                        let _ = PostMessageW(
                            HWND(hwnd_raw as *mut _),
                            WM_APP_WAKE,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
                // Visible: 20 * 50 ms = 1000 ms (1 Hz) | Minimizada/bandeja: 20 * 100 ms = 2000 ms (0.5 Hz)
                let (slices, slice_ms) = if minimized_w.load(Ordering::Relaxed) {
                    (20, 100)
                } else {
                    (20, 50)
                };
                for _ in 0..slices {
                    if stop_w.load(Ordering::Relaxed)
                        || reload_w.load(Ordering::Relaxed)
                        || reinit_w.load(Ordering::Relaxed)
                    {
                        break;
                    }
                    if trigger_w.swap(false, Ordering::SeqCst) {
                        sampler.rediscover_ram_sensors();
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(slice_ms));
                }
            }
        });
    }

    fn trigger_telemetry_now(&self) {
        if let Some(trig) = &self.state.telemetry_trigger {
            trig.store(true, Ordering::SeqCst);
        }
    }

    /// Fuerza la reapertura de contadores PDH/IOCTL y un muestreo inmediato al pulsar `↻`.
    fn reinit_telemetry_counters_now(&self) {
        if let Some(reinit) = &self.state.telemetry_reinit_counters {
            reinit.store(true, Ordering::SeqCst);
        }
        self.trigger_telemetry_now();
    }

    fn start_pawnio_install(&mut self) {
        if self.state.pawnio_install_busy {
            return;
        }
        self.state.pawnio_install_busy = true;
        self.state.pawnio_modal_status = Some(PawnIoModalStatus::Installing);
        self.state.shimmer_phase = -0.45;
        let (tx, rx) = mpsc::channel();
        self.state.pawnio_install_rx = Some(rx);
        let hwnd_raw = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let outcome = install_pawnio_official();
            let _ = tx.send(outcome);
            unsafe {
                let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_APP_WAKE, WPARAM(0), LPARAM(0));
            }
        });
        self.invalidate();
    }

    fn spawn_update_check(&mut self, manual: bool) {
        if self.state.update_rx.is_some() {
            return;
        }
        let now = current_epoch_sec();
        let sim_override = simulated_update_version().is_some();
        if !manual
            && !should_run_auto_update_check(
                self.state.settings.auto_check_updates,
                self.state.settings.last_update_check_epoch,
                now,
                sim_override,
            )
        {
            return;
        }
        if manual {
            self.state.update_check_status = UpdateCheckUiStatus::Checking;
            self.invalidate();
        }
        let (tx, rx) = mpsc::channel();
        self.state.update_rx = Some(rx);
        let hwnd_raw = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let outcome = check_latest_release(APP_VERSION);
            let _ = tx.send(UpdateCheckResult {
                manual,
                checked_epoch: now,
                outcome,
            });
            unsafe {
                let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_APP_WAKE, WPARAM(0), LPARAM(0));
            }
        });
    }

    fn cancel_update_download_for_exit(&mut self) {
        if let Some(flag) = self.state.update_download_cancel.take() {
            flag.store(true, Ordering::SeqCst);
        }
        if let Some(done) = self.state.update_download_done.take() {
            let deadline = Instant::now() + Duration::from_millis(250);
            while !done.load(Ordering::Acquire) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        if let Some(part_path) = self.state.update_download_part_path.take() {
            let _ = fs::remove_file(part_path);
        }
        self.state.update_download_rx = None;
    }

    fn spawn_hw_probe(&mut self, mode: HwProbeMode) {
        // Si ya hay un sondeo en vuelo, nunca dejamos banderas atascadas ni pisamos el canal activo:
        // encolamos un refresco manual pendiente que se lanzará automáticamente al concluir el actual.
        if self.state.hw_rx.is_some() {
            match mode {
                HwProbeMode::Manual => {
                    self.state.pending_manual_refresh = true;
                    self.state.refresh_min_spin = MIN_REFRESH_SPIN_SEC;
                    self.state.refresh_busy = true;
                    if !self.state.is_running() {
                        self.state.reset_post_run_visuals_for_refresh();
                        self.recompute_layout();
                    }
                }
                HwProbeMode::QuickCheck | HwProbeMode::ForceDev => {
                    self.state.ssd_min_spin = MIN_REFRESH_SPIN_SEC;
                }
                HwProbeMode::Boot => {}
            }
            self.invalidate();
            return;
        }

        match mode {
            HwProbeMode::Manual => {
                self.state.refresh_min_spin = MIN_REFRESH_SPIN_SEC;
                self.state.refresh_busy = true;
                self.state.pending_manual_refresh = false;
            }
            HwProbeMode::QuickCheck | HwProbeMode::ForceDev => {
                self.state.ssd_min_spin = MIN_REFRESH_SPIN_SEC;
                self.state.ssd_busy = true;
            }
            HwProbeMode::Boot => {}
        }

        let lang = self.state.lang();
        let s = tr(lang);
        let thermal_ctx = self.state.current_thermal_context();
        if !self.state.is_running() {
            match mode {
                HwProbeMode::Manual => {
                    self.state.reset_post_run_visuals_for_refresh();
                    self.recompute_layout();
                }
                HwProbeMode::QuickCheck | HwProbeMode::ForceDev => {
                    self.state.run_state = RunVisualState::Idle;
                    self.state.status_text = match mode {
                        HwProbeMode::QuickCheck => s.status_smart_quick.to_string(),
                        _ => s.status_refreshing.to_string(),
                    };
                    self.recompute_layout();
                }
                HwProbeMode::Boot => {}
            }
        }
        let (tx, rx) = mpsc::channel();
        self.state.hw_rx = Some(rx);
        let hwnd_raw = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            struct WakeOnDrop(isize);
            impl Drop for WakeOnDrop {
                fn drop(&mut self) {
                    unsafe {
                        let _ = PostMessageW(
                            HWND(self.0 as *mut _),
                            WM_APP_WAKE,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            }
            let _wake_guard = WakeOnDrop(hwnd_raw);
            let disks = scan_all_disks_smart_localized(lang);
            let primary_ssd = select_primary_ssd(&disks);
            let specs = collect_system_specs_localized(
                primary_ssd.as_ref().map(|d| d.summary_line.as_str()),
                &thermal_ctx,
                lang,
            );
            let _ = tx.send(HwProbeResult {
                mode,
                specs,
                disks,
                primary_ssd,
            });
        });
        self.invalidate();
    }

    /// Confirmación automática ÚNICAMENTE para acciones profundas (Profundo / DISM / SFC / T10).
    fn request_start_job(&mut self, action: PendingAction) {
        if self.state.is_running() {
            return;
        }
        let needs_confirm = match action {
            PendingAction::Maintenance => requires_risk_confirmation(
                self.state.profile,
                &self.state.tasks,
                self.state.simulation_mode,
            ),
        };
        if needs_confirm {
            self.state.confirm_pending = Some(action);
            self.recompute_layout();
            self.invalidate();
            return;
        }
        self.launch_job(action);
    }

    fn launch_job(&mut self, action: PendingAction) {
        if self.state.is_running() {
            return;
        }
        self.state.confirm_pending = None;
        self.state.options_open = false;
        self.state.changelog_open = false;
        self.state.profile_dropdown_open = false;
        self.state.active_flyout = None;
        self.state.dev_error_test = false;
        self.state.background_mode = false;
        self.state.last_elapsed_whole_sec = None;

        let sim = self.state.simulation_mode;
        let lang = self.state.lang();
        let s = tr(lang);
        // Refresca predicciones adaptativas con la telemetría viva actual antes de armar el plan ETA
        self.state.refresh_adaptive_predictions();

        let (kind, stages, start_status) = match action {
            PendingAction::Maintenance => {
                let mut plan = Vec::new();
                for (i, &enabled) in self.state.tasks.iter().enumerate() {
                    if enabled {
                        let k = TASK_KEYS[i];
                        plan.push((k.to_string(), self.expected_stage_sec(k, sim)));
                    }
                }
                plan.push(("RPT".to_string(), self.expected_stage_sec("RPT", sim)));
                (
                    JobKind::Maintenance {
                        profile: self.state.profile,
                        tasks: self.state.tasks,
                    },
                    plan,
                    fmt_status_start_maint(lang, sim),
                )
            }
        };

        self.state.log_lines.clear();
        self.state.log_scroll_y = 0.0;
        self.state.log_scroll_target = 0.0;
        self.state.log_auto_scroll = true;
        self.state.eta.configure_plan_with_stats(
            &stages,
            &self.state.metrics.eta_metrics.per_task,
            sim,
        );
        self.state.eta.set_background_mode(false);
        self.state.run_state = RunVisualState::Running;
        self.state.progress_target = 0.0;
        self.state.progress_display = 0.0;
        self.state.shimmer_phase = -0.45;
        self.state.eta_text = s.status_eta_calc.to_string();
        self.state.activity_text = s.activity_starting.to_string();
        self.state.status_text = start_status;
        // Sin duplicación de ETA: la barra inferior derecha muestra exclusivamente el tiempo transcurrido
        self.state.status_right_text = "00:00".to_string();
        self.state.current_stage = None;
        self.state.current_step_idx = 0;
        self.state.current_total_steps = 0;
        self.state.run_started_at = Instant::now();
        self.state.stage_started_at = Instant::now();
        self.state.has_real_sub_progress = false;
        self.state.stage_sub_pct = 0.0;

        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = Arc::clone(&cancel);
        self.state.cancel_flag = Some(cancel);

        let bg_flag = Arc::new(AtomicBool::new(false));
        let bg_worker = Arc::clone(&bg_flag);
        self.state.background_flag = Some(bg_flag);

        let (tx, rx) = mpsc::channel();
        self.state.worker_rx = Some(rx);

        let cfg = JobConfig {
            kind,
            simulation_mode: sim,
            verbose: self.state.verbose,
            cpu_load_pct: self.state.telemetry.cpu_sustained_pct,
            initial_eta_sec: self.state.eta.initial_planned_sec(),
            thermal_ctx: self.state.current_thermal_context(),
            integrity_exclude_dirs: self.state.settings.integrity_exclude_dirs.clone(),
            lang,
            paths: self.state.paths.clone(),
            adaptive_live: self.build_adaptive_live_context(),
            metrics_snapshot: Box::new(self.state.metrics.clone()),
        };

        let hwnd_raw = self.hwnd.0 as isize;
        let (inner_tx, inner_rx) = mpsc::channel();
        std::thread::spawn(move || {
            execute_job(cfg, inner_tx, cancel_worker, bg_worker);
        });
        std::thread::spawn(move || {
            while let Ok(ev) = inner_rx.recv() {
                let is_end = matches!(ev, WorkerEvent::Finished(_));
                let _ = tx.send(ev);
                unsafe {
                    let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_APP_WAKE, WPARAM(0), LPARAM(0));
                }
                if is_end {
                    break;
                }
            }
        });

        self.recompute_layout();
        self.invalidate();
    }

    fn toggle_background_mode(&mut self) {
        if !self.state.is_running() {
            return;
        }
        let s = tr(self.state.lang());
        let next_bg = !self.state.background_mode;
        self.state.background_mode = next_bg;
        if let Some(flag) = &self.state.background_flag {
            flag.store(next_bg, Ordering::SeqCst);
        }
        set_current_process_background_priority(next_bg);
        self.state.eta.set_background_mode(next_bg);

        if next_bg {
            self.state.status_text = s.status_background_on.to_string();
            self.state
                .push_log_msg(LogLevel::Info, LogMessage::BackgroundModeOn);
            if let Some(min_flag) = &self.state.window_minimized {
                min_flag.store(true, Ordering::Relaxed);
            }
            let tip = self.current_tray_tooltip();
            if !self.tray.hide_to_tray(self.hwnd, &tip) {
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_MINIMIZE);
                }
            }
            return;
        } else {
            self.state.status_text = s.status_background_off.to_string();
            self.state
                .push_log_msg(LogLevel::Info, LogMessage::BackgroundModeOff);
        }
        self.recompute_layout();
        self.invalidate();
    }

    fn restore_from_system_tray(&mut self) {
        self.tray.restore_from_tray(self.hwnd);
        if self.state.background_mode {
            self.state.background_mode = false;
            if let Some(flag) = &self.state.background_flag {
                flag.store(false, Ordering::SeqCst);
            }
            self.state.eta.set_background_mode(false);
            if self.state.is_running() {
                let s = tr(self.state.lang());
                self.state.status_text = s.status_background_off.to_string();
                self.state
                    .push_log_msg(LogLevel::Info, LogMessage::BackgroundModeOff);
            }
        }
        // Restaura siempre prioridad NORMAL_PRIORITY_CLASS al volver a primer plano
        set_current_process_background_priority(false);
        // Restaura cadencia normal de telemetría (1 Hz) y fuerza muestreo inmediato
        if let Some(min_flag) = &self.state.window_minimized {
            min_flag.store(false, Ordering::Relaxed);
        }
        if std::mem::take(&mut self.state.pending_update_popup_on_restore)
            && self.state.update_available.is_some()
            && !self.state.pawnio_modal_open
            && self.state.confirm_pending.is_none()
        {
            self.state.update_modal_open = true;
            self.state.update_scroll_y = 0.0;
            self.state.update_scroll_target = 0.0;
        }
        self.trigger_telemetry_now();
        self.recompute_layout();
        self.invalidate();
    }

    fn request_cancel(&mut self) {
        if !self.state.is_running() {
            return;
        }
        let lang = self.state.lang();
        let s = tr(lang);
        if let Some(flag) = &self.state.cancel_flag {
            flag.store(true, Ordering::SeqCst);
        }
        if let Some(bg) = &self.state.background_flag {
            bg.store(false, Ordering::SeqCst);
        }
        self.state.background_mode = false;
        set_current_process_background_priority(false);
        let _ = self.state.eta.mark_cancelled(lang);
        self.state.run_state = RunVisualState::Cancelled;
        self.state.eta_text = s.status_cancelled_label.to_string();
        self.state.activity_text = s.activity_cancelling.to_string();
        self.state.status_text = s.status_cancelling.to_string();
        self.state.status_right_text = s.status_cancelled_label.to_string();
        self.recompute_layout();
        self.invalidate();
    }

    fn expected_stage_sec(&self, key: &str, sim: bool) -> f64 {
        let base = self.state.predicted_stage_sec(key);
        if sim {
            base.clamp(MIN_STAGE_SEC, 1.5)
        } else {
            base.max(MIN_STAGE_SEC)
        }
    }

    fn apply_specs_to_metrics(&mut self) {
        let specs = &self.state.specs;
        self.state.metrics.pending_reboot_count = specs.real_pending_reboot_enums.len() as i32;
        self.state.metrics.pending_reboot_reasons = specs.pending_reboot_reasons.clone();
        self.state.metrics.reboot_diagnostics.real_pending_reboot_reasons =
            specs.pending_reboot_reasons.clone();
        self.state.metrics.reboot_diagnostics.real_pending_reboot_keys = specs
            .real_pending_reboot_enums
            .iter()
            .map(|r| r.canonical_key().to_string())
            .collect();
        self.state
            .metrics
            .reboot_diagnostics
            .informational_pending_file_renames_count =
            specs.informational_pending_file_renames_count;

        self.state.metrics.minidump_count = specs.minidumps.total;
        self.state.metrics.stability_diagnostics.minidumps_total = specs.minidumps.total;
        self.state.metrics.stability_diagnostics.minidumps_recent48h = specs.minidumps.recent_48h;
        self.state.metrics.stability_diagnostics.minidumps_recent7d = specs.minidumps.recent_7d;
        self.state
            .metrics
            .stability_diagnostics
            .latest_minidump_age_days = specs.minidumps.latest_age_days;

        self.state
            .metrics
            .stability_diagnostics
            .recent_critical_events48h = specs.event_log_7d.critical_system_48h;
        self.state
            .metrics
            .stability_diagnostics
            .recent_critical_events7d = specs.event_log_7d.critical_system_7d;
        self.state
            .metrics
            .stability_diagnostics
            .top_critical_event_source = specs.event_log_7d.top_critical_source.clone();
        self.state
            .metrics
            .stability_diagnostics
            .recent_app_crashes7d = specs.event_log_7d.app_crashes_7d;
        self.state.metrics.recent_critical_events7d =
            specs.event_log_7d.critical_system_7d.unwrap_or(0);
        self.state.metrics.recent_app_crashes7d = specs.event_log_7d.app_crashes_7d.unwrap_or(0);
        if specs.firewall_service_ok.is_some() {
            self.state.metrics.stability_diagnostics.firewall_service_ok =
                specs.firewall_service_ok;
        }

        self.state.metrics.system_drive_free_pct = specs.system_drive_free_pct;
        self.state.metrics.hardware_snapshot.volumes = specs.volumes.clone();
    }

    fn apply_primary_ssd_to_state(&mut self, ssd: &crate::hardware::DiskSmartSummary) {
        let s = tr(self.state.lang());
        self.state.telemetry.ssd_health_pct = ssd.health_pct;
        self.state.telemetry.ssd_temp_c = ssd.temp_c;
        self.state.telemetry.ssd_temp_source = ssd.source_method.clone();
        self.state.telemetry.disk_model_label =
            format_disk_card_label(&ssd.model, ssd.capacity_bytes, s.hw_disk_fallback);

        if let Some(pct) = ssd.health_pct {
            self.state.metrics.ssd_health_pct = i32::from(pct);
        }
        if let Some(tc) = ssd.temp_c {
            self.state.metrics.ssd_temp_c = tc;
            self.state.metrics.thermal.ssd_temp_c = Some(tc);
        }
        if let Some(ref src) = ssd.source_method {
            self.state.metrics.thermal.ssd_temp_source = Some(src.clone());
        }
        if let Some(w) = ssd.wear_pct {
            self.state.metrics.ssd_wear_pct = i32::from(w);
        }
        self.state.metrics.ssd_critical_warning = i32::from(ssd.critical_warning);
        self.state.metrics.ssd_media_errors = ssd.media_errors as i64;
        self.state.metrics.ssd_model = ssd.model.clone();

        let tb_written = ssd
            .bytes_written
            .map(|b| ((b / 1_000_000_000_000.0) * 100.0).round() / 100.0);
        self.state.metrics.hardware_snapshot.nvme_lifetime = Some(NvmeLifetimeSnapshot {
            model: ssd.model.clone(),
            power_on_hours: ssd.power_on_hours,
            tb_written,
            wear_pct: ssd.wear_pct,
            available_spare_pct: ssd.available_spare,
            media_errors: ssd.media_errors,
            critical_warning: ssd.critical_warning,
            source_method: ssd.source_method.clone(),
        });
    }

    fn drain_background_channels(&mut self) {
        let mut dirty = false;
        let lang = self.state.lang();
        let s = tr(lang);

        // 0. Telemetría live (CPU, RAM, Disco, GPU PDH/NVML, PawnIO a 1 Hz)
        let mut latest_tel = None;
        if let Some(rx) = &self.state.telemetry_rx {
            while let Ok(sample) = rx.try_recv() {
                latest_tel = Some(sample);
            }
        }
        if let Some(mut t) = latest_tel {
            let prev_alerts = (
                self.state.has_cpu_temp_alert(),
                self.state.has_ram_temp_alert(),
                self.state.has_gpu_temp_alert(),
                self.state.telemetry.pawnio_available,
            );
            t.ssd_health_pct = self.state.telemetry.ssd_health_pct;
            t.ssd_temp_c = self.state.telemetry.ssd_temp_c;
            t.ssd_temp_source = self.state.telemetry.ssd_temp_source.clone();
            t.disk_model_label = self.state.telemetry.disk_model_label.clone();
            self.state.session_hw.record(&t);
            self.state.telemetry = t;
            self.state
                .session_hw
                .apply_to_metrics(&self.state.telemetry, &mut self.state.metrics);
            // Mantener sincronizadas las temperaturas en «Especificaciones del sistema» al vuelo
            let live_th = self.state.current_thermal_context();
            refresh_specs_thermal_lines(&mut self.state.specs, &live_th, lang);
            let next_alerts = (
                self.state.has_cpu_temp_alert(),
                self.state.has_ram_temp_alert(),
                self.state.has_gpu_temp_alert(),
                self.state.telemetry.pawnio_available,
            );
            if next_alerts != prev_alerts {
                self.state.refresh_health_evaluation();
            }
            let next_digest = VisualTelemetryDigest::from_state(&self.state);
            if next_digest != self.state.last_visual_digest || self.state.needs_animation() {
                self.state.last_visual_digest = next_digest;
                dirty = true;
            }
        }

        // 0B. Resultado de instalación opcional de PawnIO en hilo secundario (con recarga en caliente)
        let pawnio_done = if let Some(rx) = &self.state.pawnio_install_rx {
            rx.try_recv().ok()
        } else {
            None
        };
        if let Some(outcome) = pawnio_done {
            self.state.pawnio_install_rx = None;
            self.state.pawnio_install_busy = false;
            match outcome {
                PawnIoInstallOutcome::Installed => {
                    self.state.pawnio_modal_status = Some(PawnIoModalStatus::InstalledOk);
                    self.state.dev_sim_no_pawnio = false;
                    if let Some(sim_f) = &self.state.telemetry_sim_no_pawnio {
                        sim_f.store(false, Ordering::SeqCst);
                    }
                    if let Some(rel) = &self.state.telemetry_reload_pawnio {
                        rel.store(true, Ordering::SeqCst);
                    }
                    self.trigger_telemetry_now();
                    self.spawn_hw_probe(HwProbeMode::Boot);
                    self.state
                        .push_log_msg(LogLevel::Ok, LogMessage::PawnIoInstalledHotReloaded);
                    self.state.status_text = s.pawnio_installed_ok.to_string();
                }
                PawnIoInstallOutcome::InstalledNeedsReboot => {
                    self.state.pawnio_modal_status = Some(PawnIoModalStatus::InstalledNeedsReboot);
                    self.state
                        .push_log_msg(LogLevel::Warn, LogMessage::PawnIoInstallNeedsReboot);
                    self.state.status_text = s.pawnio_installed_reboot.to_string();
                }
                PawnIoInstallOutcome::OpenedBrowserFallback(detail) => {
                    self.state.pawnio_modal_status = Some(PawnIoModalStatus::BrowserFallback);
                    self.state
                        .push_log_msg(LogLevel::Warn, LogMessage::PawnIoInstallFallback { detail });
                    self.state.status_text = s.pawnio_fallback_browser.to_string();
                }
            }
            dirty = true;
        }

        // 0C. Resultado del comprobador nativo de actualizaciones en hilo secundario
        let update_done = if let Some(rx) = &self.state.update_rx {
            rx.try_recv().ok()
        } else {
            None
        };
        if let Some(res) = update_done {
            self.state.update_rx = None;
            match res.outcome {
                UpdateCheckOutcome::Available(info) => {
                    if !info.simulated {
                        self.state.settings.last_update_check_epoch = res.checked_epoch;
                        let _ = save_settings(&self.state.paths.settings_path, &self.state.settings);
                    }
                    let should_open = should_show_update_popup(
                        &info,
                        APP_VERSION,
                        self.state.settings.skipped_update_version.as_deref(),
                        res.manual,
                    );
                    self.state.update_check_status =
                        UpdateCheckUiStatus::Available(info.version.clone());
                    self.state.update_download_status = UpdateDownloadStatus::Idle;
                    self.state.update_available = Some(info);
                    if should_open {
                        self.state.update_badge_pending = true;
                        if self.tray.state.hidden_in_tray {
                            self.state.pending_update_popup_on_restore = true;
                        } else if !self.state.pawnio_modal_open
                            && self.state.confirm_pending.is_none()
                        {
                            if res.manual {
                                self.state.options_open = false;
                            }
                            self.state.update_modal_open = true;
                            self.state.update_scroll_y = 0.0;
                            self.state.update_scroll_target = 0.0;
                        }
                    }
                    dirty = true;
                }
                UpdateCheckOutcome::UpToDate { .. } => {
                    self.state.settings.last_update_check_epoch = res.checked_epoch;
                    let _ = save_settings(&self.state.paths.settings_path, &self.state.settings);
                    self.state.update_badge_pending = false;
                    if res.manual {
                        self.state.update_check_status = UpdateCheckUiStatus::UpToDate;
                        dirty = true;
                    }
                }
                UpdateCheckOutcome::Failed(_) => {
                    if res.manual {
                        self.state.update_check_status = UpdateCheckUiStatus::Failed;
                        dirty = true;
                    }
                }
            }
        }

        // 0c. Descarga directa del ZIP de actualización (WinHTTP asíncrono sin navegador)
        let mut dl_events = Vec::new();
        let mut dl_disconnected = false;
        if let Some(rx) = &self.state.update_download_rx {
            loop {
                match rx.try_recv() {
                    Ok(ev) => dl_events.push(ev),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        dl_disconnected = true;
                        break;
                    }
                }
            }
        }
        for ev in dl_events {
            match ev {
                UpdateDownloadEvent::Progress { downloaded, total } => {
                    self.state.update_download_status =
                        UpdateDownloadStatus::Downloading { downloaded, total };
                    dirty = true;
                }
                UpdateDownloadEvent::Completed(path) => {
                    self.state.update_download_rx = None;
                    self.state.update_download_cancel = None;
                    self.state.update_download_done = None;
                    self.state.update_download_part_path = None;
                    self.state.update_badge_pending = false;
                    let _ = reveal_file_in_explorer(&path);
                    self.state.update_download_status = UpdateDownloadStatus::Completed(path);
                    self.recompute_layout();
                    dirty = true;
                }
                UpdateDownloadEvent::Failed(err) => {
                    self.state.update_download_rx = None;
                    self.state.update_download_cancel = None;
                    self.state.update_download_done = None;
                    self.state.update_download_part_path = None;
                    self.state.update_download_status = UpdateDownloadStatus::Failed(err);
                    self.recompute_layout();
                    dirty = true;
                }
            }
        }
        if dl_disconnected {
            self.state.update_download_rx = None;
            self.state.update_download_cancel = None;
            self.state.update_download_done = None;
            self.state.update_download_part_path = None;
        }

        // 1. Hardware & SMART probe (manejo explícito de Disconnected para jamás atascar ↻)
        enum HwPoll {
            Pending,
            Done(Box<HwProbeResult>),
            Disconnected,
        }
        let hw_poll = if let Some(rx) = &self.state.hw_rx {
            match rx.try_recv() {
                Ok(res) => HwPoll::Done(Box::new(res)),
                Err(mpsc::TryRecvError::Empty) => HwPoll::Pending,
                Err(mpsc::TryRecvError::Disconnected) => HwPoll::Disconnected,
            }
        } else {
            HwPoll::Pending
        };
        match hw_poll {
            HwPoll::Pending => {}
            HwPoll::Disconnected => {
                self.state.hw_rx = None;
                self.state.refresh_busy = false;
                self.state.ssd_busy = false;
                self.state.pending_manual_refresh = false;
                dirty = true;
            }
            HwPoll::Done(res) => {
                self.state.hw_rx = None;
                match res.mode {
                    HwProbeMode::Manual => self.state.refresh_busy = false,
                    HwProbeMode::QuickCheck | HwProbeMode::ForceDev => self.state.ssd_busy = false,
                    HwProbeMode::Boot => {
                        if !self.state.pending_manual_refresh {
                            self.state.refresh_busy = false;
                        }
                        self.state.ssd_busy = false;
                    }
                }
                self.state.specs = res.specs;
                let live_th = self.state.current_thermal_context();
                refresh_specs_thermal_lines(&mut self.state.specs, &live_th, lang);
                self.apply_specs_to_metrics();
                // Revalidar rutas corruptas persistidas para que cualquier archivo ya saneado o inexistente
                // actualice corruptFilesCount y el estado global al instante al pulsar ↻.
                let _ = revalidate_persisted_corrupt_files(&mut self.state.metrics, lang);

                if let Some(ssd) = res.primary_ssd {
                    self.apply_primary_ssd_to_state(&ssd);
                    self.state
                        .session_hw
                        .apply_to_metrics(&self.state.telemetry, &mut self.state.metrics);

                    self.state.refresh_health_evaluation();
                    if res.mode == HwProbeMode::Manual {
                        let live_ctx = self.build_adaptive_live_context();
                        record_health_refresh_snapshot(
                            &self.state.paths.logs_dir,
                            &mut self.state.metrics,
                            &live_ctx,
                        );
                        self.state.refresh_adaptive_predictions();
                    }
                    let _ = save_metrics(
                        &self.state.paths.metrics_path,
                        &mut self.state.metrics,
                        lang,
                    );

                    if matches!(res.mode, HwProbeMode::QuickCheck | HwProbeMode::ForceDev)
                        && !self.state.is_running()
                    {
                        for d in &res.disks {
                            self.state.push_log_msg(
                                LogLevel::Info,
                                LogMessage::SmartLine {
                                    summary: d.summary_line.clone(),
                                },
                            );
                        }
                        let is_crit = ssd.critical_warning != 0
                            || ssd.health_pct.map(|p| p < 50).unwrap_or(false);
                        self.state.run_state = if is_crit {
                            RunVisualState::Error
                        } else {
                            RunVisualState::Idle
                        };
                        self.state.status_text = format!(
                            "SMART: {} · {} · {}",
                            ssd.model,
                            ssd.health_pct
                                .map(|p| format!("{p}%"))
                                .unwrap_or_else(|| s.nd.to_string()),
                            ssd.temp_c
                                .map(|c| format!("{c} °C"))
                                .unwrap_or_else(|| s.nd.to_string()),
                        );
                    } else if res.mode == HwProbeMode::Manual && !self.state.is_running() {
                        let ssd_pct_txt = ssd
                            .health_pct
                            .map(|p| format!("{p}%"))
                            .unwrap_or_else(|| s.nd.to_string());
                        self.state.status_text = fmt_manual_refresh_status(
                            lang,
                            &self.state.telemetry.disk_model_label,
                            &ssd_pct_txt,
                            self.state.health_state,
                        );
                    }
                    self.state.primary_ssd = Some(ssd);
                } else {
                    self.state
                        .session_hw
                        .apply_to_metrics(&self.state.telemetry, &mut self.state.metrics);
                    self.state.refresh_health_evaluation();
                    if res.mode == HwProbeMode::Manual {
                        let live_ctx = self.build_adaptive_live_context();
                        record_health_refresh_snapshot(
                            &self.state.paths.logs_dir,
                            &mut self.state.metrics,
                            &live_ctx,
                        );
                        self.state.refresh_adaptive_predictions();
                    }
                    let _ = save_metrics(
                        &self.state.paths.metrics_path,
                        &mut self.state.metrics,
                        lang,
                    );
                    if res.mode != HwProbeMode::Boot && !self.state.is_running() {
                        self.state.status_text = s.status_no_nvme.to_string();
                    }
                }

                if std::mem::take(&mut self.state.pending_manual_refresh) {
                    self.spawn_hw_probe(HwProbeMode::Manual);
                }
                dirty = true;
            }
        }

        // 2. Worker events
        let mut events = Vec::new();
        if let Some(rx) = &self.state.worker_rx {
            while let Ok(ev) = rx.try_recv() {
                events.push(ev);
            }
        }
        for ev in events {
            dirty = true;
            match ev {
                WorkerEvent::Log { ts, level, message } => {
                    self.state.push_log_entry(ts, level, message);
                }
                WorkerEvent::StageBegin {
                    stage,
                    step_idx,
                    total_steps,
                } => {
                    self.state.eta.begin_stage(stage.key());
                    self.state.current_stage = Some(stage);
                    self.state.current_step_idx = step_idx;
                    self.state.current_total_steps = total_steps;
                    self.state.stage_started_at = Instant::now();
                    self.state.has_real_sub_progress = false;
                    self.state.stage_sub_pct = 0.0;
                    self.state.active_tool_name.clear();
                    self.state.active_tool_sub.clear();
                    if self.state.run_state != RunVisualState::Cancelled {
                        let st_txt = stage.status_with_step(lang, step_idx, total_steps);
                        self.state.status_text = if self.state.simulation_mode {
                            format!("{st_txt} {}", s.status_sim_tag)
                        } else {
                            st_txt
                        };
                    }
                    if self.tray.state.hidden_in_tray {
                        let total_sec = self.state.run_started_at.elapsed().as_secs_f64();
                        let snap = self.state.eta.evaluate(total_sec, 0.0, 0.25, false, lang);
                        self.state.progress_target = snap.progress_pct as f32;
                        self.state.eta_text = snap.eta_display;
                        let tip = self.current_tray_tooltip();
                        self.tray.update_tooltip_throttled(self.hwnd, &tip);
                    }
                }
                WorkerEvent::StageSubProgress {
                    tool,
                    fraction_01,
                    display,
                } => {
                    self.state.active_tool_name = tool;
                    self.state.active_tool_sub = display;
                    self.state.has_real_sub_progress = true;
                    self.state.stage_sub_pct = fraction_01;
                    if self.tray.state.hidden_in_tray {
                        let total_sec = self.state.run_started_at.elapsed().as_secs_f64();
                        let stage_sec = self.state.stage_started_at.elapsed().as_secs_f64();
                        self.state.eta.update_stage_sub_progress(fraction_01, stage_sec);
                        let snap = self.state.eta.evaluate(total_sec, stage_sec, 0.25, false, lang);
                        self.state.progress_target = snap.progress_pct as f32;
                        self.state.eta_text = snap.eta_display;
                        let tip = self.current_tray_tooltip();
                        self.tray.update_tooltip_throttled(self.hwnd, &tip);
                    }
                }
                WorkerEvent::StageComplete { key, actual_sec } => {
                    if let Some(upd) = self.state.eta.complete_stage(&key, actual_sec) {
                        if !self.state.simulation_mode && self.state.eta.should_persist_ema() {
                            self.state
                                .metrics
                                .task_durations_ema
                                .insert(upd.key.clone(), upd.new_ema_sec);
                            self.state
                                .metrics
                                .eta_metrics
                                .per_task
                                .insert(upd.key, upd.stats);
                        }
                    }
                }
                WorkerEvent::HasError => {
                    if self.state.run_state != RunVisualState::Cancelled {
                        self.state.eta.mark_error();
                        self.state.run_state = RunVisualState::Error;
                    }
                }
                WorkerEvent::Finished(outcome) => {
                    let was_background_run =
                        self.state.background_mode || self.tray.state.hidden_in_tray;
                    self.state.worker_rx = None;
                    self.state.cancel_flag = None;
                    self.state.background_flag = None;
                    self.state.background_mode = false;
                    self.state.current_stage = None;
                    self.state.current_step_idx = 0;
                    self.state.current_total_steps = 0;
                    set_current_process_background_priority(false);
                    match *outcome {
                        RunOutcome::Cancelled { elapsed_label } => {
                            let snap = self.state.eta.mark_cancelled(lang);
                            self.state.run_state = RunVisualState::Cancelled;
                            self.state.progress_target = snap.progress_pct as f32;
                            self.state.eta_text = s.status_cancelled_label.to_string();
                            self.state.activity_text =
                                format!("{} ({elapsed_label})", s.status_cancelled_label);
                            self.state.status_text = fmt_cancelled_status(lang, &elapsed_label);
                            self.state.status_right_text = s.status_cancelled_label.to_string();
                        }
                        RunOutcome::Completed {
                            had_errors,
                            elapsed_label,
                            report_path,
                            metrics_update,
                            primary_ssd,
                            specs,
                        } => {
                            let metrics_update = *metrics_update;
                            let snap = self.state.eta.evaluate(0.0, 0.0, 0.01, true, lang);
                            self.state.progress_target = snap.progress_pct as f32;
                            self.state.eta_text = String::new();
                            self.state.specs = *specs;
                            let live_th = self.state.current_thermal_context();
                            refresh_specs_thermal_lines(&mut self.state.specs, &live_th, lang);
                            self.apply_specs_to_metrics();
                            if let Some(ssd) = *primary_ssd {
                                self.apply_primary_ssd_to_state(&ssd);
                                self.state.primary_ssd = Some(ssd);
                            }

                            let op_warn_count = metrics_update.operational_warnings.len() as i32;
                            self.state.metrics.last_run_timestamp =
                                metrics_update.timestamp.clone();
                            self.state.metrics.last_run_mode = metrics_update.mode;
                            self.state.metrics.last_run_errors = metrics_update.errors;
                            self.state.metrics.last_run_warnings = op_warn_count;
                            self.state.metrics.stability_diagnostics.last_run_real_errors =
                                metrics_update.errors;
                            self.state
                                .metrics
                                .stability_diagnostics
                                .last_run_operational_warnings =
                                metrics_update.operational_warnings;
                            self.state.metrics.stability_diagnostics.dirty_ntfs_volumes =
                                metrics_update.dirty_ntfs_volumes;
                            if metrics_update.firewall_service_ok.is_some() {
                                self.state.metrics.stability_diagnostics.firewall_service_ok =
                                    metrics_update.firewall_service_ok;
                            }
                            if metrics_update.corrupt_files_count >= 0 {
                                self.state.metrics.corrupt_files_count =
                                    metrics_update.corrupt_files_count;
                                self.state
                                    .metrics
                                    .stability_diagnostics
                                    .corrupt_file_paths = metrics_update.corrupt_file_paths;
                                self.state
                                    .metrics
                                    .stability_diagnostics
                                    .integrity_scanner_version = INTEGRITY_SCANNER_VERSION;
                            }
                            self.state
                                .session_hw
                                .apply_to_metrics(&self.state.telemetry, &mut self.state.metrics);

                            let profile_label_for_adaptive = metrics_update.profile_label.clone();
                            if self.state.eta.should_persist_ema() {
                                let abs_err = (metrics_update.actual_sec
                                    - metrics_update.initial_eta_sec)
                                    .abs();
                                let rel_err_pct = if metrics_update.actual_sec > 0.05 {
                                    (abs_err / metrics_update.actual_sec) * 100.0
                                } else {
                                    0.0
                                };
                                self.state.metrics.eta_metrics.record_run(EtaRunRecord {
                                    timestamp: metrics_update.timestamp,
                                    profile: metrics_update.profile_label,
                                    eta_initial_sec: (metrics_update.initial_eta_sec * 100.0)
                                        .round()
                                        / 100.0,
                                    actual_sec: (metrics_update.actual_sec * 100.0).round() / 100.0,
                                    abs_error_sec: (abs_err * 100.0).round() / 100.0,
                                    rel_error_pct: (rel_err_pct * 10.0).round() / 10.0,
                                    selected_tasks: metrics_update.selected_tasks,
                                    total_profile_tasks: metrics_update.total_profile_tasks,
                                });
                            }

                            self.state.refresh_health_evaluation();
                            let live_ctx = self.build_adaptive_live_context();
                            record_run_completion(
                                &self.state.paths.logs_dir,
                                &mut self.state.metrics,
                                &live_ctx,
                                &profile_label_for_adaptive,
                                &metrics_update.adaptive_plan,
                                &metrics_update.adaptive_task_telemetry,
                                metrics_update.actual_sec,
                                self.state.simulation_mode,
                                false,
                                was_background_run,
                            );
                            if !self.state.simulation_mode {
                                let _ = save_metrics(
                                    &self.state.paths.metrics_path,
                                    &mut self.state.metrics,
                                    lang,
                                );
                            }
                            self.state.refresh_adaptive_predictions();

                            if had_errors {
                                self.state.run_state = RunVisualState::Error;
                                self.state.activity_text =
                                    format!("{} ({elapsed_label})", s.status_completed_errors);
                            } else {
                                self.state.run_state = RunVisualState::Completed;
                                self.state.activity_text =
                                    format!("{} ({elapsed_label})", s.status_completed);
                            }

                            let rep_name = report_path
                                .as_ref()
                                .and_then(|p| p.file_name())
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_else(|| "logs".to_string());
                            let head_txt = if self.state.simulation_mode {
                                s.status_sim_completed
                            } else if had_errors {
                                s.status_completed_errors
                            } else {
                                s.status_completed
                            };
                            self.state.status_text =
                                format!("{head_txt} ({elapsed_label}) · {rep_name}");
                            self.state.status_right_text = if self.state.simulation_mode {
                                format!("{} · {elapsed_label}", s.status_sim_tag)
                            } else {
                                elapsed_label
                            };
                            if self.tray.state.hidden_in_tray {
                                if let Some(done_tip) =
                                    self.tray.state.mark_completed_in_tray(lang, Instant::now())
                                {
                                    if self.state.settings.notify_on_complete {
                                        self.tray.show_completion_balloon(
                                            self.hwnd,
                                            s.app_title,
                                            &done_tip,
                                        );
                                        unsafe {
                                            let _ = MessageBeep(MB_OK);
                                        }
                                    } else {
                                        self.tray.force_tooltip(self.hwnd, &done_tip);
                                    }
                                }
                            } else if self.state.settings.notify_on_complete {
                                unsafe {
                                    let _ = MessageBeep(MB_OK);
                                }
                            }
                        }
                    }
                }
            }
        }

        if dirty {
            self.recompute_layout();
            if !self.tray.state.should_suppress_render() {
                self.invalidate();
            }
        }
    }

    /// Avanza animaciones con delta-time real (QPC, hasta 240 Hz) y renderiza directamente.
    fn on_anim_frame(&mut self, dt_sec: f32) {
        if self.tray.state.should_suppress_render() {
            return;
        }
        if self.state.is_running() {
            let lang = self.state.lang();
            let total_sec = self.state.run_started_at.elapsed().as_secs_f64();
            let stage_sec = self.state.stage_started_at.elapsed().as_secs_f64();
            if self.state.has_real_sub_progress {
                self.state
                    .eta
                    .update_stage_sub_progress(self.state.stage_sub_pct, stage_sec);
            }
            let snap = self
                .state
                .eta
                .evaluate(total_sec, stage_sec, f64::from(dt_sec), false, lang);
            self.state.progress_target = snap.progress_pct as f32;
            // ETA único exclusivamente en la barra de progreso
            self.state.eta_text = snap.eta_display;

            let whole_sec = total_sec as u64;
            if self.state.last_elapsed_whole_sec != Some(whole_sec) {
                self.state.last_elapsed_whole_sec = Some(whole_sec);
                let mins = whole_sec / 60;
                let secs = whole_sec % 60;
                let elapsed = format!("{mins:02}:{secs:02}");
                self.state.status_right_text = format_status_right_running(&elapsed);
            }
            let stage_lbl = self
                .state
                .current_stage
                .map(|st| {
                    st.label_with_step(
                        lang,
                        self.state.current_step_idx,
                        self.state.current_total_steps,
                    )
                })
                .unwrap_or_else(|| tr(lang).activity_starting.to_string());
            // Pastilla Paso X/Y sin ETA ni temporizador duplicado; barra inferior derecha solo elapsed
            self.state.activity_text = format_activity_running_label(
                &stage_lbl,
                &self.state.active_tool_name,
                &self.state.active_tool_sub,
            );
        }

        if self.state.advance_animations(dt_sec) {
            self.recompute_layout();
        }
        self.renderer
            .render(self.hwnd, self.width_px, self.height_px, &self.state, &self.layout);
    }

    fn export_diagnostics(&mut self) {
        let lang = self.state.lang();
        let _ = fs::create_dir_all(&self.state.paths.logs_dir);
        let path = self.state.paths.logs_dir.join(format!(
            "Diagnostico_Dev_{}.json",
            current_timestamp_compact()
        ));
        let diag = serde_json::json!({
            "timestamp": current_timestamp_iso(),
            "version": APP_VERSION,
            "language": lang.display_name(),
            "languagePreference": self.state.settings.language,
            "themeMode": self.state.settings.theme_mode.label_for(lang),
            "simulationMode": self.state.simulation_mode,
            "verbose": self.state.verbose,
            "healthScore": self.state.health_score,
            "healthState": state_label(lang, self.state.health_state),
            "specs": {
                "os": self.state.specs.os_line,
                "cpu": self.state.specs.cpu_line,
                "gpu": self.state.specs.gpu_line,
                "ramMobo": self.state.specs.ram_mobo_line,
                "storage": self.state.specs.storage_line,
                "smart": self.state.specs.smart_line,
            },
            "metrics": &self.state.metrics,
            "primarySsd": &self.state.primary_ssd,
            "telemetry": {
                "cpuPct": self.state.telemetry.cpu_pct,
                "cpuSustainedPct": self.state.telemetry.cpu_sustained_pct,
                "cpuModel": &self.state.telemetry.cpu_model,
                "cpuTempC": self.state.telemetry.cpu_temp_c,
                "cpuTempSource": self.state.telemetry.cpu_temp_source,
                "ramUsedGb": self.state.telemetry.ram_used_gb,
                "ramTotalGb": self.state.telemetry.ram_total_gb,
                "ramTempAvgC": self.state.telemetry.ram_temp_avg_c,
                "ramTempMaxDimm": self.state.telemetry.ram_temp_max_dimm,
                "ramDimmsTempC": &self.state.telemetry.ram_dimms_temp_c,
                "ramTempSource": self.state.telemetry.ram_temp_source,
                "gpuUsagePct": self.state.telemetry.gpu_usage_pct,
                "gpuTempC": self.state.telemetry.gpu_temp_c,
                "gpuTempSource": self.state.telemetry.gpu_temp_source,
                "ssdHealthPct": self.state.telemetry.ssd_health_pct,
                "ssdTempC": self.state.telemetry.ssd_temp_c,
                "pawnIoAvailable": self.state.telemetry.pawnio_available,
            }
        });
        match serde_json::to_string_pretty(&diag)
            .and_then(|s| fs::write(&path, s).map_err(serde_json::Error::io))
        {
            Ok(()) => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                self.state.status_text = fmt_diag_exported(lang, &name);
                self.state.push_log_msg(
                    LogLevel::Ok,
                    LogMessage::DevDiagSaved {
                        path: path.display().to_string(),
                    },
                );
            }
            Err(e) => {
                self.state.run_state = RunVisualState::Error;
                self.state.status_text = format!("Error: {e}");
            }
        }
        self.invalidate();
    }

    fn toggle_dev_tools(&mut self) {
        self.state.dev_tools_open = !self.state.dev_tools_open;
        let s = tr(self.state.lang());
        if self.state.dev_tools_open && !self.state.is_running() {
            self.state.status_text = s.status_dev_opened.to_string();
        }
        self.recompute_layout();
        self.invalidate();
    }

    fn apply_theme_mode(&mut self, mode: ThemeMode) {
        self.state.settings.theme_mode = mode;
        self.state.refresh_palette();
        apply_dwm_window_theme(self.hwnd, &self.state.palette);
        let _ = save_settings(&self.state.paths.settings_path, &self.state.settings);
        self.invalidate();
    }

    fn apply_language_pref(&mut self, pref: LanguagePreference) {
        self.state.settings.language = pref;
        let new_lang = pref.resolve();
        let lang_changed = self.state.resolved_lang != new_lang;
        self.state.resolved_lang = new_lang;
        let _ = save_settings(&self.state.paths.settings_path, &self.state.settings);

        if lang_changed {
            self.state.changelog = load_embedded_changelog(new_lang);
            self.state.refresh_health_evaluation();
            let s = tr(new_lang);
            if self.state.run_state == RunVisualState::Idle {
                self.state.activity_text = s.activity_idle.to_string();
                self.state.status_text =
                    format!("{} {APP_VERSION} {}", s.app_title, s.status_ready_suffix);
                self.state.status_right_text = if self.state.simulation_mode {
                    s.status_sim_tag.to_string()
                } else {
                    String::new()
                };
            } else if let Some(stage) = self.state.current_stage {
                let st_txt = stage.status_with_step(
                    new_lang,
                    self.state.current_step_idx,
                    self.state.current_total_steps,
                );
                self.state.status_text = if self.state.simulation_mode {
                    format!("{st_txt} {}", s.status_sim_tag)
                } else {
                    st_txt
                };
            }
            self.spawn_hw_probe(HwProbeMode::Boot);
            self.recompute_layout();
        }
        self.invalidate();
    }

    fn start_scrollbar_drag(&mut self, kind: ScrollKind, dip_y: f32) {
        let thumb = match kind {
            ScrollKind::Page => self.layout.page_scrollbar_thumb,
            ScrollKind::Log => self.layout.log_scrollbar_thumb,
            ScrollKind::Changelog => self.layout.changelog_scrollbar_thumb,
            ScrollKind::Flyout => self.layout.action_flyout_scrollbar_thumb,
            ScrollKind::UpdateNotes => self.layout.update_scrollbar_thumb,
        };
        let grab_offset_y = (dip_y - thumb.y).clamp(0.0, thumb.h.max(1.0));
        self.state.drag_scroll = Some(ScrollDrag { kind, grab_offset_y });
        unsafe {
            let _ = SetCapture(self.hwnd);
        }
        self.invalidate();
    }

    fn update_scrollbar_drag(&mut self, dip_y: f32) {
        let Some(drag) = self.state.drag_scroll else {
            return;
        };
        match drag.kind {
            ScrollKind::Page => {
                let track = self.layout.page_scrollbar_track;
                let thumb = self.layout.page_scrollbar_thumb;
                let travel = (track.h - thumb.h).max(1.0);
                let frac = ((dip_y - drag.grab_offset_y - track.y) / travel).clamp(0.0, 1.0);
                let pos = frac * self.state.page_max_scroll;
                self.state.page_scroll_y = pos;
                self.state.page_scroll_target = pos;
            }
            ScrollKind::Log => {
                let track = self.layout.log_scrollbar_track;
                let thumb = self.layout.log_scrollbar_thumb;
                let travel = (track.h - thumb.h).max(1.0);
                let frac = ((dip_y - drag.grab_offset_y - track.y) / travel).clamp(0.0, 1.0);
                let pos = frac * self.state.log_max_scroll;
                self.state.log_scroll_y = pos;
                self.state.log_scroll_target = pos;
                self.state.log_auto_scroll = (self.state.log_max_scroll - pos) <= 6.0;
            }
            ScrollKind::Changelog => {
                let track = self.layout.changelog_scrollbar_track;
                let thumb = self.layout.changelog_scrollbar_thumb;
                let travel = (track.h - thumb.h).max(1.0);
                let frac = ((dip_y - drag.grab_offset_y - track.y) / travel).clamp(0.0, 1.0);
                let pos = frac * self.state.changelog_max_scroll;
                self.state.changelog_scroll_y = pos;
                self.state.changelog_scroll_target = pos;
            }
            ScrollKind::Flyout => {
                let track = self.layout.action_flyout_scrollbar_track;
                let thumb = self.layout.action_flyout_scrollbar_thumb;
                let travel = (track.h - thumb.h).max(1.0);
                let frac = ((dip_y - drag.grab_offset_y - track.y) / travel).clamp(0.0, 1.0);
                let pos = frac * self.state.flyout_max_scroll;
                self.state.flyout_scroll_y = pos;
                self.state.flyout_scroll_target = pos;
            }
            ScrollKind::UpdateNotes => {
                let track = self.layout.update_scrollbar_track;
                let thumb = self.layout.update_scrollbar_thumb;
                let travel = (track.h - thumb.h).max(1.0);
                let frac = ((dip_y - drag.grab_offset_y - track.y) / travel).clamp(0.0, 1.0);
                let pos = frac * self.state.update_max_scroll;
                self.state.update_scroll_y = pos;
                self.state.update_scroll_target = pos;
            }
        }
        self.recompute_layout();
        self.invalidate();
    }

    fn jump_scrollbar_track(&mut self, kind: ScrollKind, dip_y: f32) {
        match kind {
            ScrollKind::Page => {
                let track = self.layout.page_scrollbar_track;
                let thumb = self.layout.page_scrollbar_thumb;
                let travel = (track.h - thumb.h).max(1.0);
                let frac = ((dip_y - track.y - thumb.h * 0.5) / travel).clamp(0.0, 1.0);
                self.state.page_scroll_target = frac * self.state.page_max_scroll;
            }
            ScrollKind::Log => {
                let track = self.layout.log_scrollbar_track;
                let thumb = self.layout.log_scrollbar_thumb;
                let travel = (track.h - thumb.h).max(1.0);
                let frac = ((dip_y - track.y - thumb.h * 0.5) / travel).clamp(0.0, 1.0);
                self.state.log_scroll_target = frac * self.state.log_max_scroll;
                self.state.log_auto_scroll =
                    (self.state.log_max_scroll - self.state.log_scroll_target) <= 6.0;
            }
            ScrollKind::Changelog => {
                let track = self.layout.changelog_scrollbar_track;
                let thumb = self.layout.changelog_scrollbar_thumb;
                let travel = (track.h - thumb.h).max(1.0);
                let frac = ((dip_y - track.y - thumb.h * 0.5) / travel).clamp(0.0, 1.0);
                self.state.changelog_scroll_target = frac * self.state.changelog_max_scroll;
            }
            ScrollKind::Flyout => {
                let track = self.layout.action_flyout_scrollbar_track;
                let thumb = self.layout.action_flyout_scrollbar_thumb;
                let travel = (track.h - thumb.h).max(1.0);
                let frac = ((dip_y - track.y - thumb.h * 0.5) / travel).clamp(0.0, 1.0);
                self.state.flyout_scroll_target = frac * self.state.flyout_max_scroll;
            }
            ScrollKind::UpdateNotes => {
                let track = self.layout.update_scrollbar_track;
                let thumb = self.layout.update_scrollbar_thumb;
                let travel = (track.h - thumb.h).max(1.0);
                let frac = ((dip_y - track.y - thumb.h * 0.5) / travel).clamp(0.0, 1.0);
                self.state.update_scroll_target = frac * self.state.update_max_scroll;
            }
        }
        self.invalidate();
    }

    fn handle_click(&mut self, hit: HitId) {
        let lang = self.state.lang();
        let s = tr(lang);

        match hit {
            HitId::StatePill
            | HitId::HwTile(_)
            | HitId::SsdCard
            | HitId::PageScrollThumb
            | HitId::PageScrollTrack
            | HitId::LogScrollThumb
            | HitId::LogScrollTrack
            | HitId::ChangelogScrollThumb
            | HitId::ChangelogScrollTrack
            | HitId::ActionFlyoutScrollThumb
            | HitId::ActionFlyoutScrollTrack
            | HitId::UpdateScrollThumb
            | HitId::UpdateScrollTrack => {}
            HitId::HealthActionMenu => {
                self.state.open_flyout(ActionFlyoutKind::Health);
                self.recompute_layout();
                self.invalidate();
            }
            HitId::CpuTempWarnMenu => {
                self.state.open_flyout(ActionFlyoutKind::CpuTemp);
                self.recompute_layout();
                self.invalidate();
            }
            HitId::RamTempWarnMenu => {
                self.state.open_flyout(ActionFlyoutKind::RamTemp);
                self.recompute_layout();
                self.invalidate();
            }
            HitId::GpuTempWarnMenu => {
                self.state.open_flyout(ActionFlyoutKind::GpuTemp);
                self.recompute_layout();
                self.invalidate();
            }
            HitId::SsdAlertMenu => {
                self.state.open_flyout(ActionFlyoutKind::SsdAlert);
                self.recompute_layout();
                self.invalidate();
            }
            HitId::OperationalWarnMenu => {
                self.state.open_flyout(ActionFlyoutKind::OperationalWarnings);
                self.recompute_layout();
                self.invalidate();
            }
            HitId::ActionFlyoutBody => {}
            HitId::ActionFlyoutClose | HitId::ActionFlyoutScrim => {
                self.state.active_flyout = None;
                self.recompute_layout();
                self.invalidate();
            }
            HitId::BtnRefresh => {
                self.reinit_telemetry_counters_now();
                self.spawn_hw_probe(HwProbeMode::Manual);
            }
            HitId::BtnOptions => {
                self.state.profile_dropdown_open = false;
                self.state.active_flyout = None;
                self.state.changelog_open = false;
                self.state.options_open = !self.state.options_open;
                self.recompute_layout();
                self.invalidate();
            }
            HitId::SsdQuickCheck => {
                self.spawn_hw_probe(HwProbeMode::QuickCheck);
            }
            HitId::ToggleSpecs => {
                self.state.specs_expanded = !self.state.specs_expanded;
                self.recompute_layout();
                self.invalidate();
            }
            // DevTools
            HitId::DevClose => self.toggle_dev_tools(),
            HitId::DevSimMode => {
                if !self.state.is_running() {
                    self.state.simulation_mode = !self.state.simulation_mode;
                    self.state.status_right_text = if self.state.simulation_mode {
                        s.status_sim_tag.to_string()
                    } else {
                        String::new()
                    };
                    self.invalidate();
                }
            }
            HitId::DevVerbose => {
                self.state.verbose = !self.state.verbose;
                self.invalidate();
            }
            HitId::DevSimNoPawnIo => {
                self.state.dev_sim_no_pawnio = !self.state.dev_sim_no_pawnio;
                if let Some(sim_f) = &self.state.telemetry_sim_no_pawnio {
                    sim_f.store(self.state.dev_sim_no_pawnio, Ordering::SeqCst);
                }
                if let Some(rel) = &self.state.telemetry_reload_pawnio {
                    rel.store(true, Ordering::SeqCst);
                }
                self.trigger_telemetry_now();
                if self.state.dev_sim_no_pawnio && !self.state.settings.pawnio_prompt_dismissed {
                    self.state.pawnio_modal_status = None;
                    self.state.pawnio_modal_open = true;
                }
                self.recompute_layout();
                self.invalidate();
            }
            HitId::DevOpenLogs | HitId::OptOpenLogs => {
                let _ = fs::create_dir_all(&self.state.paths.logs_dir);
                open_folder_in_explorer(&self.state.paths.logs_dir);
            }
            HitId::DevForceSmart => {
                self.spawn_hw_probe(HwProbeMode::ForceDev);
            }
            HitId::DevExportDiag | HitId::OptExportDiag => {
                self.export_diagnostics();
            }
            HitId::DevTestError => {
                self.state.dev_error_test = !self.state.dev_error_test;
                if self.state.dev_error_test {
                    self.state.run_state = RunVisualState::Error;
                    self.state.status_text = s.status_err_test_on.to_string();
                } else {
                    self.state.run_state = RunVisualState::Idle;
                    self.state.status_text =
                        format!("{} {APP_VERSION} {}", s.app_title, s.status_err_test_off);
                }
                self.recompute_layout();
                self.invalidate();
            }
            // Profile & Tasks
            HitId::ProfileDropdown => {
                if !self.state.is_running() {
                    self.state.profile_dropdown_open = !self.state.profile_dropdown_open;
                    self.recompute_layout();
                    self.invalidate();
                }
            }
            HitId::ProfileOption(idx) => {
                let prof = match idx {
                    0 => Profile::Basico,
                    2 => Profile::Profundo,
                    _ => Profile::Estandar,
                };
                self.state.profile = prof;
                self.state.tasks = prof.default_tasks();
                self.state.profile_dropdown_open = false;
                self.recompute_layout();
                self.invalidate();
            }
            HitId::ToggleTasks => {
                self.state.tasks_expanded = !self.state.tasks_expanded;
                self.recompute_layout();
                self.invalidate();
            }
            HitId::TaskCheck(i) => {
                if !self.state.is_running() && i < 10 {
                    self.state.tasks[i] = !self.state.tasks[i];
                    self.invalidate();
                }
            }
            // Log
            HitId::ToggleLog => {
                self.state.log_expanded = !self.state.log_expanded;
                self.recompute_layout();
                self.invalidate();
            }
            // Footer
            HitId::BtnBackground => {
                self.toggle_background_mode();
            }
            HitId::BtnCancel => {
                self.request_cancel();
            }
            HitId::BtnRun => {
                self.request_start_job(PendingAction::Maintenance);
            }
            // Options Modal
            HitId::OptionsCardBody
            | HitId::ConfirmCardBody
            | HitId::ChangelogCardBody
            | HitId::PawnIoCardBody
            | HitId::UpdateCardBody => {}
            HitId::OptionsClose | HitId::OptionsScrim => {
                self.state.options_open = false;
                self.recompute_layout();
                self.invalidate();
            }
            HitId::OptThemeAuto => self.apply_theme_mode(ThemeMode::Auto),
            HitId::OptThemeDark => self.apply_theme_mode(ThemeMode::Dark),
            HitId::OptThemeLight => self.apply_theme_mode(ThemeMode::Light),
            HitId::OptLangAuto => self.apply_language_pref(LanguagePreference::Auto),
            HitId::OptLangEs => self.apply_language_pref(LanguagePreference::Es),
            HitId::OptLangEn => self.apply_language_pref(LanguagePreference::En),
            HitId::OptNotifyDone => {
                self.state.settings.notify_on_complete = !self.state.settings.notify_on_complete;
                let _ = save_settings(&self.state.paths.settings_path, &self.state.settings);
                self.invalidate();
            }
            HitId::OptAutoCheckUpdates => {
                self.state.settings.auto_check_updates = !self.state.settings.auto_check_updates;
                let _ = save_settings(&self.state.paths.settings_path, &self.state.settings);
                self.invalidate();
            }
            HitId::OptCheckUpdates => {
                if self.state.update_available.is_some()
                    && matches!(
                        self.state.update_check_status,
                        UpdateCheckUiStatus::Available(_)
                    )
                {
                    self.state.options_open = false;
                    self.state.update_modal_open = true;
                    self.state.update_scroll_y = 0.0;
                    self.state.update_scroll_target = 0.0;
                    self.recompute_layout();
                    self.invalidate();
                } else {
                    self.spawn_update_check(true);
                }
            }
            HitId::OptPurgeLogs => match smart_purge_artifacts(&self.state.paths.logs_dir) {
                Ok(rep) => {
                    self.state.status_text = fmt_smart_purge_result(lang, &rep);
                    self.state.push_log_msg(
                        LogLevel::Ok,
                        LogMessage::SmartPurgeSummary { report: rep },
                    );
                    self.invalidate();
                }
                Err(e) => {
                    self.state.run_state = RunVisualState::Error;
                    self.state.status_text = format!("Error: {e}");
                    self.invalidate();
                }
            },
            HitId::OptViewChangelog => {
                self.state.options_open = false;
                self.state.changelog_open = true;
                self.state.changelog_scroll_y = 0.0;
                self.state.changelog_scroll_target = 0.0;
                self.recompute_layout();
                self.invalidate();
            }
            HitId::OptToggleDevTools => {
                self.state.options_open = false;
                self.toggle_dev_tools();
            }
            HitId::OptInstallPawnIo => {
                self.state.options_open = false;
                self.state.pawnio_modal_status = None;
                self.state.pawnio_modal_open = true;
                self.recompute_layout();
                self.invalidate();
            }
            // Changelog Modal
            HitId::ChangelogClose | HitId::ChangelogScrim => {
                self.state.changelog_open = false;
                self.recompute_layout();
                self.invalidate();
            }
            // Confirm Modal
            HitId::ConfirmCancel | HitId::ConfirmScrim => {
                self.state.confirm_pending = None;
                self.recompute_layout();
                self.invalidate();
            }
            HitId::ConfirmAccept => {
                if let Some(act) = self.state.confirm_pending.take() {
                    self.launch_job(act);
                }
            }
            // PawnIO Setup Modal
            HitId::PawnIoClose | HitId::PawnIoLater | HitId::PawnIoScrim => {
                if !self.state.pawnio_install_busy {
                    self.state.pawnio_modal_open = false;
                    let _ = save_settings(&self.state.paths.settings_path, &self.state.settings);
                    self.recompute_layout();
                    self.invalidate();
                }
            }
            HitId::PawnIoDismissChk => {
                self.state.settings.pawnio_prompt_dismissed =
                    !self.state.settings.pawnio_prompt_dismissed;
                let _ = save_settings(&self.state.paths.settings_path, &self.state.settings);
                self.invalidate();
            }
            HitId::PawnIoInstall => {
                self.start_pawnio_install();
            }
            // Update Available Modal
            HitId::UpdateClose | HitId::UpdateLater | HitId::UpdateScrim => {
                self.state.update_modal_open = false;
                if self.state.update_available.is_some() {
                    self.state.update_badge_pending = true;
                }
                self.recompute_layout();
                self.invalidate();
            }
            HitId::UpdateSkip => {
                if let Some(rel) = &self.state.update_available {
                    self.state.settings.skipped_update_version = Some(rel.version.clone());
                    let _ = save_settings(&self.state.paths.settings_path, &self.state.settings);
                }
                self.state.update_badge_pending = false;
                self.state.update_modal_open = false;
                self.recompute_layout();
                self.invalidate();
            }
            HitId::UpdateDownload => {
                match &self.state.update_download_status {
                    UpdateDownloadStatus::Downloading { .. } => {}
                    UpdateDownloadStatus::Completed(path) => {
                        let _ = reveal_file_in_explorer(path);
                    }
                    UpdateDownloadStatus::Idle | UpdateDownloadStatus::Failed(_) => {
                        if let Some(rel) = self.state.update_available.clone() {
                            if let (Some(dl_url), Some(asset_name)) =
                                (rel.download_url.clone(), rel.asset_name.clone())
                            {
                                let expected_size = rel.asset_size;
                                let fallback_dir = self
                                    .state
                                    .paths
                                    .logs_dir
                                    .parent()
                                    .map(std::path::Path::to_path_buf)
                                    .unwrap_or_else(|| self.state.paths.logs_dir.clone());
                                let (tx, rx) = mpsc::channel();
                                let dl_cancel = Arc::new(AtomicBool::new(false));
                                let dl_done = Arc::new(AtomicBool::new(false));
                                let part_path = sanitize_asset_filename(&asset_name).map(|clean| {
                                    resolve_downloads_dir(&fallback_dir)
                                        .join(format!("{clean}.part"))
                                });
                                self.state.update_download_rx = Some(rx);
                                self.state.update_download_cancel = Some(Arc::clone(&dl_cancel));
                                self.state.update_download_done = Some(Arc::clone(&dl_done));
                                self.state.update_download_part_path = part_path;
                                self.state.update_download_status =
                                    UpdateDownloadStatus::Downloading {
                                        downloaded: 0,
                                        total: expected_size,
                                    };
                                let hwnd_raw = self.hwnd.0 as isize;
                                std::thread::spawn(move || {
                                    struct DoneGuard(Arc<AtomicBool>);
                                    impl Drop for DoneGuard {
                                        fn drop(&mut self) {
                                            self.0.store(true, Ordering::Release);
                                        }
                                    }
                                    let _done_guard = DoneGuard(dl_done);
                                    let wake = || unsafe {
                                        let _ = PostMessageW(
                                            HWND(hwnd_raw as *mut _),
                                            WM_APP_WAKE,
                                            WPARAM(0),
                                            LPARAM(0),
                                        );
                                    };
                                    let res = download_release_zip_direct(
                                        &dl_url,
                                        &asset_name,
                                        expected_size,
                                        &fallback_dir,
                                        &dl_cancel,
                                        |downloaded, total| {
                                            let _ = tx.send(UpdateDownloadEvent::Progress {
                                                downloaded,
                                                total,
                                            });
                                            wake();
                                        },
                                    );
                                    match res {
                                        Ok(path) => {
                                            let _ = tx.send(UpdateDownloadEvent::Completed(path));
                                        }
                                        Err(e) => {
                                            let _ = tx.send(UpdateDownloadEvent::Failed(e));
                                        }
                                    }
                                    wake();
                                });
                            } else {
                                // Fallback solo si la release no incluye asset .zip
                                let _ = open_release_url_in_browser(&rel.html_url);
                                self.state.update_modal_open = false;
                            }
                        }
                    }
                }
                self.recompute_layout();
                self.invalidate();
            }
        }
    }

    /// Gestión de rueda del ratón sin bloqueos con encadenado al límite y scroll cinético a 240 Hz.
    fn handle_mouse_wheel(&mut self, px_dip: f32, py_dip: f32, delta: i16) {
        let step = -(f32::from(delta) / 120.0) * 58.0;
        if self.state.update_modal_open {
            if self.state.update_max_scroll > 0.5 {
                self.state.update_scroll_target = (self.state.update_scroll_target + step)
                    .clamp(0.0, self.state.update_max_scroll);
                self.invalidate();
            }
            return;
        }
        if self.state.changelog_open {
            if self.state.changelog_max_scroll > 0.5 {
                self.state.changelog_scroll_target = (self.state.changelog_scroll_target + step)
                    .clamp(0.0, self.state.changelog_max_scroll);
                self.invalidate();
            }
            return;
        }
        if self.state.active_flyout.is_some() {
            if self.state.flyout_max_scroll > 0.5 {
                self.state.flyout_scroll_target = (self.state.flyout_scroll_target + step)
                    .clamp(0.0, self.state.flyout_max_scroll);
                self.invalidate();
            }
            return;
        }
        if self.state.options_open
            || self.state.confirm_pending.is_some()
            || self.state.pawnio_modal_open
        {
            return;
        }

        if self.state.log_expanded
            && self.state.log_max_scroll > 0.5
            && self.layout.log_viewport.contains(px_dip, py_dip)
        {
            let can_scroll_up = step < 0.0 && self.state.log_scroll_target > 0.5;
            let can_scroll_down =
                step > 0.0 && self.state.log_scroll_target < self.state.log_max_scroll - 0.5;
            if can_scroll_up || can_scroll_down {
                self.state.log_scroll_target = (self.state.log_scroll_target + step)
                    .clamp(0.0, self.state.log_max_scroll);
                self.state.log_auto_scroll =
                    (self.state.log_max_scroll - self.state.log_scroll_target) <= 6.0;
                self.invalidate();
                return;
            }
        }

        if self.state.page_max_scroll > 0.5 {
            self.state.page_scroll_target =
                (self.state.page_scroll_target + step).clamp(0.0, self.state.page_max_scroll);
            self.invalidate();
        }
    }
}

fn qpc_now() -> i64 {
    let mut counter = 0i64;
    unsafe {
        let _ = QueryPerformanceCounter(&mut counter);
    }
    counter
}

fn qpc_freq() -> f64 {
    let mut freq = 0i64;
    unsafe {
        let _ = QueryPerformanceFrequency(&mut freq);
    }
    (freq.max(1)) as f64
}

fn load_app_icons(hinstance: HINSTANCE) -> (HICON, HICON) {
    #[allow(clippy::manual_dangling_ptr)]
    let icon_res_id = PCWSTR(1usize as *const u16);
    let big_res =
        unsafe { LoadImageW(hinstance, icon_res_id, IMAGE_ICON, 32, 32, LR_DEFAULTSIZE) };
    let small_res =
        unsafe { LoadImageW(hinstance, icon_res_id, IMAGE_ICON, 16, 16, LR_DEFAULTSIZE) };
    if let (Ok(b), Ok(s)) = (big_res, small_res) {
        if !b.0.is_null() && !s.0.is_null() {
            return (HICON(b.0), HICON(s.0));
        }
    }
    let paths = crate::metrics::AppPaths::resolve();
    let ico = paths.assets_dir.join("limpia-windows_icon.ico");
    if ico.is_file() {
        let mut wide: Vec<u16> = ico.to_string_lossy().encode_utf16().collect();
        wide.push(0);
        let b =
            unsafe { LoadImageW(None, PCWSTR(wide.as_ptr()), IMAGE_ICON, 32, 32, LR_LOADFROMFILE) };
        let s =
            unsafe { LoadImageW(None, PCWSTR(wide.as_ptr()), IMAGE_ICON, 16, 16, LR_LOADFROMFILE) };
        if let (Ok(bh), Ok(sh)) = (b, s) {
            return (HICON(bh.0), HICON(sh.0));
        }
    }
    (HICON::default(), HICON::default())
}

fn open_folder_in_explorer(dir: &Path) {
    let mut wide: Vec<u16> = dir.to_string_lossy().encode_utf16().collect();
    wide.push(0);
    let op: Vec<u16> = "open\0".encode_utf16().collect();
    unsafe {
        let _ = ShellExecuteW(
            HWND::default(),
            PCWSTR(op.as_ptr()),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOW,
        );
    }
}

pub fn run_app() -> Result<()> {
    let hinstance: HINSTANCE = unsafe { GetModuleHandleW(None)?.into() };
    let (icon_big, icon_small) = load_app_icons(hinstance);

    let class_w: Vec<u16> = format!("{WINDOW_CLASS}\0").encode_utf16().collect();
    let title_w: Vec<u16> = format!("{WINDOW_TITLE}\0").encode_utf16().collect();

    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinstance,
        hIcon: icon_big,
        hIconSm: icon_small,
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
        lpszClassName: PCWSTR(class_w.as_ptr()),
        ..Default::default()
    };
    unsafe { RegisterClassExW(&wc) };

    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 1060,
        bottom: 820,
    };
    unsafe {
        let _ = AdjustWindowRectExForDpi(
            &mut rect,
            WS_OVERLAPPEDWINDOW,
            false,
            Default::default(),
            96,
        );
    }

    let hwnd = unsafe {
        CreateWindowExW(
            Default::default(),
            PCWSTR(class_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            120,
            80,
            rect.right - rect.left,
            rect.bottom - rect.top,
            None,
            None,
            hinstance,
            None,
        )?
    };

    if !icon_big.0.is_null() {
        unsafe {
            SendMessageW(
                hwnd,
                WM_SETICON,
                WPARAM(ICON_BIG as usize),
                LPARAM(icon_big.0 as isize),
            );
        }
    }
    if !icon_small.0.is_null() {
        unsafe {
            SendMessageW(
                hwnd,
                WM_SETICON,
                WPARAM(ICON_SMALL as usize),
                LPARAM(icon_small.0 as isize),
            );
        }
    }

    let real_dpi = unsafe { GetDpiForWindow(hwnd).max(96) };
    if real_dpi != 96 {
        let scale = (real_dpi as f32) / 96.0;
        let mut r2 = RECT {
            left: 0,
            top: 0,
            right: (1060.0 * scale).round() as i32,
            bottom: (820.0 * scale).round() as i32,
        };
        unsafe {
            let _ = AdjustWindowRectExForDpi(
                &mut r2,
                WS_OVERLAPPEDWINDOW,
                false,
                Default::default(),
                real_dpi,
            );
            let _ = SetWindowPos(
                hwnd,
                HWND::default(),
                0,
                0,
                r2.right - r2.left,
                r2.bottom - r2.top,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE,
            );
        }
    }

    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
    }

    // Bucle híbrido hasta 240 Hz:
    // - En reposo o minimizado: GetMessageW bloqueante (~0 % CPU/GPU).
    // - Animando en primer plano: drena mensajes con PeekMessageW (0 ms input lag), interpola con QPC
    //   y sincroniza al refresco del monitor vía DwmFlush (hasta 240 Hz = 4.166 ms).
    let freq = qpc_freq();
    let mut last_qpc = qpc_now();
    let mut was_animating = false;
    let mut msg = MSG::default();

    loop {
        let is_animating = unsafe {
            let minimized = IsIconic(hwnd).as_bool();
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const AppWindow;
            !minimized
                && !ptr.is_null()
                && !(*ptr).tray.state.should_suppress_render()
                && (*ptr).state.needs_animation()
        };

        if !is_animating {
            was_animating = false;
            let got = unsafe { GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() };
            if !got {
                break;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        } else {
            let mut quit = false;
            while unsafe { PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE).as_bool() } {
                if msg.message == WM_QUIT {
                    quit = true;
                    break;
                }
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            if quit {
                break;
            }

            let now_qpc = qpc_now();
            let dt_sec = if !was_animating {
                was_animating = true;
                1.0 / 240.0
            } else {
                (((now_qpc - last_qpc) as f64) / freq).clamp(0.0005, 0.05) as f32
            };
            last_qpc = now_qpc;

            let frame_start = Instant::now();
            unsafe {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppWindow;
                if ptr.is_null() {
                    break;
                }
                (*ptr).on_anim_frame(dt_sec);
                if !IsIconic(hwnd).as_bool()
                    && !(*ptr).tray.state.should_suppress_render()
                    && (*ptr).state.needs_animation()
                {
                    let flushed = DwmFlush();
                    if flushed.is_err() || frame_start.elapsed() < Duration::from_micros(3800) {
                        let min_frame = Duration::from_micros(4166);
                        if let Some(rem) = min_frame.checked_sub(frame_start.elapsed()) {
                            std::thread::sleep(rem);
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

fn point_from_lparam(lp: LPARAM) -> (f32, f32) {
    let x = (lp.0 & 0xFFFF) as i16 as f32;
    let y = ((lp.0 >> 16) & 0xFFFF) as i16 as f32;
    (x, y)
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let _ = lparam.0 as *const CREATESTRUCTW;
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    if msg == WM_CREATE {
        let dpi = GetDpiForWindow(hwnd).max(96) as f32;
        if let Ok(mut app) = AppWindow::new(hwnd, dpi) {
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            app.width_px = (rc.right - rc.left).max(1) as u32;
            app.height_px = (rc.bottom - rc.top).max(1) as u32;
            apply_dwm_window_theme(hwnd, &app.state.palette);
            let pawnio_present = is_pawnio_installed(app.state.dev_sim_no_pawnio);
            if should_show_pawnio_prompt(pawnio_present, app.state.settings.pawnio_prompt_dismissed)
            {
                app.state.pawnio_modal_open = true;
            }
            app.recompute_layout();
            app.spawn_telemetry_worker();
            app.spawn_hw_probe(HwProbeMode::Boot);
            app.spawn_update_check(false);

            let boxed = Box::new(app);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(boxed) as isize);
        }
        return LRESULT(0);
    }

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppWindow;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let app = &mut *ptr;

    if msg != 0 && msg == app.tray.taskbar_created_msg() {
        app.tray.on_taskbar_created(hwnd);
        return LRESULT(0);
    }

    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_GETMINMAXINFO => {
            let mmi = &mut *(lparam.0 as *mut MINMAXINFO);
            let sc = app.state.dpi_scale.max(1.0);
            mmi.ptMinTrackSize.x = (660.0 * sc).round() as i32;
            mmi.ptMinTrackSize.y = (500.0 * sc).round() as i32;
            LRESULT(0)
        }
        WM_SIZE => {
            let is_min = wparam.0 == SIZE_MINIMIZED as usize;
            if let Some(min_flag) = &app.state.window_minimized {
                let was_min = min_flag.swap(is_min, Ordering::Relaxed);
                if was_min && !is_min {
                    app.trigger_telemetry_now();
                }
            }
            let w = (lparam.0 & 0xFFFF) as u32;
            let h = ((lparam.0 >> 16) & 0xFFFF) as u32;
            if !is_min && w > 0 && h > 0 {
                app.width_px = w;
                app.height_px = h;
                app.renderer.resize(w, h);
                app.recompute_layout();
                app.invalidate();
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam.0 & 0xFFFF) as f32;
            app.state.dpi_scale = (new_dpi / 96.0).max(1.0);
            app.renderer.set_dpi(new_dpi);
            let suggested = &*(lparam.0 as *const RECT);
            let _ = SetWindowPos(
                hwnd,
                HWND::default(),
                suggested.left,
                suggested.top,
                suggested.right - suggested.left,
                suggested.bottom - suggested.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            app.recompute_layout();
            app.invalidate();
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            if app.state.settings.theme_mode == ThemeMode::Auto {
                app.state.refresh_palette();
                apply_dwm_window_theme(hwnd, &app.state.palette);
                app.invalidate();
            }
            LRESULT(0)
        }
        WM_PAINT => {
            app.renderer
                .render(hwnd, app.width_px, app.height_px, &app.state, &app.layout);
            let _ = windows::Win32::Graphics::Gdi::ValidateRect(hwnd, None);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if !app.tracking_mouse {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
                app.tracking_mouse = true;
            }
            let (px, py) = point_from_lparam(lparam);
            let dip_x = px / app.state.dpi_scale.max(1.0);
            let dip_y = py / app.state.dpi_scale.max(1.0);

            if app.state.drag_scroll.is_some() {
                app.update_scrollbar_drag(dip_y);
                return LRESULT(0);
            }

            let hit = app.layout.hit_test(dip_x, dip_y);
            if hit != app.state.hover_hit {
                app.state.hover_hit = hit;
                app.invalidate();
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) == 1 {
                let cur_id = match app.state.hover_hit {
                    Some(
                        HitId::StatePill
                        | HitId::HwTile(_)
                        | HitId::SsdCard
                        | HitId::OptionsScrim
                        | HitId::ConfirmScrim
                        | HitId::ChangelogScrim
                        | HitId::ActionFlyoutScrim
                        | HitId::PawnIoScrim
                        | HitId::UpdateScrim
                        | HitId::OptionsCardBody
                        | HitId::ConfirmCardBody
                        | HitId::ChangelogCardBody
                        | HitId::ActionFlyoutBody
                        | HitId::PawnIoCardBody
                        | HitId::UpdateCardBody,
                    )
                    | None => IDC_ARROW,
                    Some(_) => IDC_HAND,
                };
                if let Ok(c) = LoadCursorW(None, cur_id) {
                    SetCursor(c);
                    return LRESULT(1);
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSELEAVE => {
            app.tracking_mouse = false;
            if app.state.drag_scroll.is_none()
                && (app.state.hover_hit.is_some() || app.state.pressed_hit.is_some())
            {
                app.state.hover_hit = None;
                app.state.pressed_hit = None;
                app.invalidate();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (px, py) = point_from_lparam(lparam);
            let dip_x = px / app.state.dpi_scale.max(1.0);
            let dip_y = py / app.state.dpi_scale.max(1.0);
            let hit = app.layout.hit_test(dip_x, dip_y);

            match hit {
                Some(HitId::PageScrollThumb) => {
                    app.start_scrollbar_drag(ScrollKind::Page, dip_y);
                    return LRESULT(0);
                }
                Some(HitId::LogScrollThumb) => {
                    app.start_scrollbar_drag(ScrollKind::Log, dip_y);
                    return LRESULT(0);
                }
                Some(HitId::ChangelogScrollThumb) => {
                    app.start_scrollbar_drag(ScrollKind::Changelog, dip_y);
                    return LRESULT(0);
                }
                Some(HitId::ActionFlyoutScrollThumb) => {
                    app.start_scrollbar_drag(ScrollKind::Flyout, dip_y);
                    return LRESULT(0);
                }
                Some(HitId::UpdateScrollThumb) => {
                    app.start_scrollbar_drag(ScrollKind::UpdateNotes, dip_y);
                    return LRESULT(0);
                }
                Some(HitId::PageScrollTrack) => {
                    app.jump_scrollbar_track(ScrollKind::Page, dip_y);
                    return LRESULT(0);
                }
                Some(HitId::LogScrollTrack) => {
                    app.jump_scrollbar_track(ScrollKind::Log, dip_y);
                    return LRESULT(0);
                }
                Some(HitId::ChangelogScrollTrack) => {
                    app.jump_scrollbar_track(ScrollKind::Changelog, dip_y);
                    return LRESULT(0);
                }
                Some(HitId::ActionFlyoutScrollTrack) => {
                    app.jump_scrollbar_track(ScrollKind::Flyout, dip_y);
                    return LRESULT(0);
                }
                Some(HitId::UpdateScrollTrack) => {
                    app.jump_scrollbar_track(ScrollKind::UpdateNotes, dip_y);
                    return LRESULT(0);
                }
                _ => {}
            }

            if app.state.profile_dropdown_open
                && !matches!(hit, Some(HitId::ProfileDropdown | HitId::ProfileOption(_)))
            {
                app.state.profile_dropdown_open = false;
                app.state.pressed_hit = None;
                app.recompute_layout();
                app.invalidate();
                return LRESULT(0);
            }
            app.state.pressed_hit = hit;
            app.invalidate();
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if app.state.drag_scroll.take().is_some() {
                let _ = ReleaseCapture();
                app.invalidate();
                return LRESULT(0);
            }
            let (px, py) = point_from_lparam(lparam);
            let dip_x = px / app.state.dpi_scale.max(1.0);
            let dip_y = py / app.state.dpi_scale.max(1.0);
            let hit = app.layout.hit_test(dip_x, dip_y);
            let pressed = app.state.pressed_hit.take();
            if let Some(h) = hit {
                if pressed == Some(h) {
                    app.handle_click(h);
                }
            }
            app.invalidate();
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
            let mut pt = windows::Win32::Foundation::POINT {
                x: (lparam.0 & 0xFFFF) as i16 as i32,
                y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
            };
            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut pt);
            let dip_x = (pt.x as f32) / app.state.dpi_scale.max(1.0);
            let dip_y = (pt.y as f32) / app.state.dpi_scale.max(1.0);
            app.handle_mouse_wheel(dip_x, dip_y, delta);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            let ctrl = (GetKeyState(i32::from(VK_CONTROL.0)) as u16 & 0x8000) != 0;
            let shift = (GetKeyState(i32::from(VK_SHIFT.0)) as u16 & 0x8000) != 0;
            if ctrl && shift && vk == b'D' as u16 {
                app.toggle_dev_tools();
                return LRESULT(0);
            }
            if vk == VK_ESCAPE.0 {
                if app.state.confirm_pending.is_some() {
                    app.state.confirm_pending = None;
                    app.recompute_layout();
                    app.invalidate();
                } else if app.state.update_modal_open {
                    app.state.update_modal_open = false;
                    if app.state.update_available.is_some() {
                        app.state.update_badge_pending = true;
                    }
                    app.recompute_layout();
                    app.invalidate();
                } else if app.state.pawnio_modal_open && !app.state.pawnio_install_busy {
                    app.state.pawnio_modal_open = false;
                    let _ = save_settings(&app.state.paths.settings_path, &app.state.settings);
                    app.recompute_layout();
                    app.invalidate();
                } else if app.state.changelog_open {
                    app.state.changelog_open = false;
                    app.recompute_layout();
                    app.invalidate();
                } else if app.state.options_open {
                    app.state.options_open = false;
                    app.recompute_layout();
                    app.invalidate();
                } else if app.state.active_flyout.is_some() {
                    app.state.active_flyout = None;
                    app.recompute_layout();
                    app.invalidate();
                } else if app.state.profile_dropdown_open {
                    app.state.profile_dropdown_open = false;
                    app.recompute_layout();
                    app.invalidate();
                }
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_APP_WAKE => {
            app.drain_background_channels();
            LRESULT(0)
        }
        WM_APP_TRAY => {
            let ev = (lparam.0 as u32) & 0xFFFF;
            match ev {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                    app.restore_from_system_tray();
                }
                WM_RBUTTONUP | WM_CONTEXTMENU => {
                    if let Some(cmd) = app.tray.show_context_menu(hwnd, app.state.lang()) {
                        match cmd {
                            IDM_TRAY_RESTORE => app.restore_from_system_tray(),
                            IDM_TRAY_EXIT => {
                                if let Some(flag) = &app.state.cancel_flag {
                                    flag.store(true, Ordering::SeqCst);
                                }
                                if let Some(stop) = &app.state.telemetry_stop {
                                    stop.store(true, Ordering::SeqCst);
                                }
                                app.cancel_update_download_for_exit();
                                set_current_process_background_priority(false);
                                app.tray.remove_icon();
                                let _ = DestroyWindow(hwnd);
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_APP_RESTORE_FROM_TRAY => {
            app.restore_from_system_tray();
            LRESULT(0)
        }
        WM_CLOSE => {
            if let Some(flag) = &app.state.cancel_flag {
                flag.store(true, Ordering::SeqCst);
            }
            if let Some(stop) = &app.state.telemetry_stop {
                stop.store(true, Ordering::SeqCst);
            }
            app.cancel_update_download_for_exit();
            set_current_process_background_priority(false);
            app.tray.remove_icon();
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            if let Some(stop) = &app.state.telemetry_stop {
                stop.store(true, Ordering::SeqCst);
            }
            app.cancel_update_download_for_exit();
            app.tray.remove_icon();
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(ptr));
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
