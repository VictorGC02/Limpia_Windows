use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;

use crate::i18n::{action_guide_content, tr};
use crate::ui::state::{should_show_safe_close_notice, ActionFlyoutKind, AppState, HitId};

#[inline]
pub fn ease_out_cubic(t: f32) -> f32 {
    let c = t.clamp(0.0, 1.0);
    let inv = 1.0 - c;
    1.0 - inv * inv * inv
}

#[derive(Debug, Clone, Copy, Default)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectF {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    pub fn contains(self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.right() && py >= self.y && py <= self.bottom()
    }

    #[cfg(test)]
    pub fn intersects(self, other: RectF) -> bool {
        self.w > 0.0
            && self.h > 0.0
            && other.w > 0.0
            && other.h > 0.0
            && self.x < other.right()
            && self.right() > other.x
            && self.y < other.bottom()
            && self.bottom() > other.y
    }

    pub fn to_d2d(self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.x,
            top: self.y,
            right: self.x + self.w,
            bottom: self.y + self.h,
        }
    }

    pub fn inset(self, dx: f32, dy: f32) -> Self {
        Self {
            x: self.x + dx,
            y: self.y + dy,
            w: (self.w - dx * 2.0).max(0.0),
            h: (self.h - dy * 2.0).max(0.0),
        }
    }

    pub fn expand(self, dx: f32, dy: f32) -> Self {
        Self {
            x: self.x - dx,
            y: self.y - dy,
            w: self.w + dx * 2.0,
            h: self.h + dy * 2.0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct HitTarget {
    pub id: HitId,
    pub rect: RectF,
}

#[derive(Debug, Clone, Default)]
pub struct Layout {
    pub viewport_w: f32,
    pub viewport_h: f32,
    pub content_total_h: f32,

    pub page_scrollbar_track: RectF,
    pub page_scrollbar_thumb: RectF,

    // Tarjeta 1: Cabecera + Título "Información del sistema" + 5 Monitores + Especificaciones
    pub header_card: RectF,
    pub title_rect: RectF,
    pub state_pill_rect: RectF,
    pub health_menu_btn: RectF,
    pub btn_refresh: RectF,
    pub btn_options: RectF,
    pub sysinfo_header: RectF,
    pub hw_tiles: [RectF; 5],
    pub cpu_warn_btn: RectF,
    pub ram_warn_btn: RectF,
    pub gpu_warn_btn: RectF,
    pub ssd_alert_btn: RectF,
    pub ssd_quick_btn: RectF,
    pub btn_toggle_specs: RectF,
    pub specs_panel: RectF,

    // Tarjeta 1B: Opciones para desarrolladores
    pub dev_card: RectF,
    pub dev_header: RectF,
    pub dev_close: RectF,
    pub dev_chk_sim: RectF,
    pub dev_chk_verbose: RectF,
    pub dev_chk_no_pawnio: RectF,
    pub dev_btn_logs: RectF,
    pub dev_btn_smart: RectF,
    pub dev_btn_export: RectF,
    pub dev_btn_err: RectF,

    // Tarjeta 2: Perfil, insignia de tareas activas, Resumen de áreas y Tareas (10 seguras v1.3.0)
    pub profile_card: RectF,
    pub profile_label: RectF,
    pub profile_dropdown: RectF,
    pub profile_tasks_badge: RectF,
    pub profile_desc: RectF,
    pub profile_areas: RectF,
    pub btn_toggle_tasks: RectF,
    pub tasks_panel: RectF,
    pub task_col1_hdr: RectF,
    pub task_col2_hdr: RectF,
    pub task_checks: [RectF; 10],

    // Tarjeta 3: Registro de actividad
    pub log_card: RectF,
    pub btn_toggle_log: RectF,
    pub activity_pill: RectF,
    pub op_warn_menu_btn: RectF,
    pub log_viewport: RectF,
    pub log_scrollbar_track: RectF,
    pub log_scrollbar_thumb: RectF,

    // Zona inferior: Progreso, Botonera y Barra de estado
    pub progress_bar: RectF,
    pub btn_background: RectF,
    pub safe_close_pill: RectF,
    pub btn_cancel: RectF,
    pub btn_run: RectF,
    pub status_bar: RectF,

    // Overlays (mismo HWND Direct2D, estrictamente opacos)
    pub dropdown_popup: RectF,
    pub dropdown_items: [RectF; 3],

    // Flyout accionable (⋮) con scroll propio
    pub action_flyout: RectF,
    pub action_flyout_opens_upward: bool,
    pub action_flyout_close: RectF,
    pub action_flyout_viewport: RectF,
    pub action_flyout_scrollbar_track: RectF,
    pub action_flyout_scrollbar_thumb: RectF,
    pub action_flyout_content_h: f32,

    pub options_modal: RectF,
    pub options_close: RectF,
    pub opt_theme_auto: RectF,
    pub opt_theme_dark: RectF,
    pub opt_theme_light: RectF,
    pub opt_lang_auto: RectF,
    pub opt_lang_es: RectF,
    pub opt_lang_en: RectF,
    pub opt_chk_notify: RectF,
    pub opt_chk_auto_updates: RectF,
    pub opt_btn_open_logs: RectF,
    pub opt_btn_purge_logs: RectF,
    pub opt_btn_export_diag: RectF,
    pub opt_btn_devtools: RectF,
    pub opt_btn_check_updates: RectF,
    pub opt_btn_install_pawnio: RectF,
    pub opt_btn_changelog: RectF,

    pub changelog_modal: RectF,
    pub changelog_close: RectF,
    pub changelog_viewport: RectF,
    pub changelog_scrollbar_track: RectF,
    pub changelog_scrollbar_thumb: RectF,
    pub changelog_content_h: f32,

    pub confirm_modal: RectF,
    pub confirm_btn_ok: RectF,
    pub confirm_btn_cancel: RectF,

    pub pawnio_modal: RectF,
    pub pawnio_close: RectF,
    pub pawnio_chk_dismiss: RectF,
    pub pawnio_btn_later: RectF,
    pub pawnio_btn_install: RectF,

    pub update_modal: RectF,
    pub update_close: RectF,
    pub update_notes_viewport: RectF,
    pub update_scrollbar_track: RectF,
    pub update_scrollbar_thumb: RectF,
    pub update_content_h: f32,
    pub update_btn_skip: RectF,
    pub update_btn_later: RectF,
    pub update_btn_download: RectF,

    pub hits: Vec<HitTarget>,
}

/// Geometría medida del panel lateral de información del perfil (siempre al lado derecho, jamás debajo del desplegable).
#[derive(Debug, Clone)]
pub struct ProfileTooltipLayout {
    pub rect: RectF,
    pub hdr_h: f32,
    pub bullet_heights: Vec<f32>,
}

/// Calcula la geometría del panel de información de cada perfil estrictamente al lado derecho
/// del botón/menú desplegable, con ajuste multilínea real para evitar cualquier recorte o solapamiento.
pub fn compute_profile_tooltip_layout(
    layout: &Layout,
    dropdown_open: bool,
    hdr: &str,
    bullets: &[&str],
) -> ProfileTooltipLayout {
    let anchor = if dropdown_open && layout.dropdown_popup.w > 0.0 {
        layout.dropdown_popup
    } else {
        layout.profile_dropdown
    };
    let gap = 10.0_f32;
    let right_margin = 16.0_f32;
    let tip_x = anchor.right() + gap;
    let avail_right = (layout.viewport_w - tip_x - right_margin).max(160.0);
    let tip_w = avail_right.min(420.0);
    let inner_w = (tip_w - 24.0).max(120.0);

    let hdr_lines = estimate_wrapped_lines(hdr, inner_w, 7.1);
    let hdr_h = (hdr_lines as f32) * 18.0 + 4.0;

    let mut bullet_heights = Vec::with_capacity(bullets.len());
    let mut bullets_total_h = 0.0_f32;
    for b in bullets {
        let line = format!("• {b}");
        let lines = estimate_wrapped_lines(&line, inner_w, 6.4);
        let h = (lines as f32) * 16.5 + 3.0;
        bullet_heights.push(h);
        bullets_total_h += h;
    }

    let raw_h = 10.0 + hdr_h + 6.0 + bullets_total_h + 10.0;
    let tip_h = raw_h.min((layout.viewport_h - 16.0).max(60.0));
    let max_y = (layout.viewport_h - tip_h - 8.0).max(8.0);
    let tip_y = anchor.y.clamp(8.0, max_y);

    ProfileTooltipLayout {
        rect: RectF::new(tip_x, tip_y, tip_w, tip_h),
        hdr_h,
        bullet_heights,
    }
}

/// Estima de forma conservadora cuántas líneas ocupa un texto al ajustarse (`word wrap`) en DirectWrite.
pub fn estimate_wrapped_lines(text: &str, width_dip: f32, avg_char_dip: f32) -> usize {
    if text.is_empty() {
        return 1;
    }
    let chars_per_line = ((width_dip / avg_char_dip.max(4.0)).floor() as usize).max(14);
    let mut lines = 0usize;
    for para in text.split('\n') {
        let mut cur = 0usize;
        let mut para_lines = 1usize;
        for word in para.split_whitespace() {
            let wlen = word.chars().count();
            if cur == 0 {
                if wlen > chars_per_line {
                    para_lines += wlen / chars_per_line;
                    cur = wlen % chars_per_line;
                } else {
                    cur = wlen;
                }
            } else if cur + 1 + wlen <= chars_per_line {
                cur += 1 + wlen;
            } else {
                para_lines += 1;
                if wlen > chars_per_line {
                    para_lines += wlen / chars_per_line;
                    cur = wlen % chars_per_line;
                } else {
                    cur = wlen;
                }
            }
        }
        lines += para_lines;
    }
    lines.max(1)
}

#[derive(Debug, Clone)]
pub struct FlyoutCardMetrics {
    pub title_h: f32,
    pub trace_h: f32,
    pub summary_h: f32,
    pub step_heights: Vec<f32>,
    pub total_h: f32,
}

/// Calcula alturas exactas (con margen seguro) para que ningún título, traza, resumen o paso se corte en el flyout `⋮`.
pub fn measure_flyout_card(
    title: &str,
    trace_line: &str,
    summary: &str,
    steps: &[&str],
    card_w: f32,
) -> FlyoutCardMetrics {
    let title_w = (card_w - 114.0).max(80.0);
    let body_w = (card_w - 22.0).max(100.0);
    let step_w = (card_w - 26.0).max(100.0);

    let title_lines = estimate_wrapped_lines(title, title_w, 7.1);
    let title_h = ((title_lines as f32) * 18.5).max(22.0);

    let trace_lines = estimate_wrapped_lines(trace_line, body_w, 6.4);
    let trace_h = (trace_lines as f32) * 16.5;

    let summary_lines = estimate_wrapped_lines(summary, body_w, 6.4);
    let summary_h = (summary_lines as f32) * 17.0;

    let step_heights: Vec<f32> = steps
        .iter()
        .enumerate()
        .map(|(i, st)| {
            let numbered = format!("{}. {st}", i + 1);
            let ln = estimate_wrapped_lines(&numbered, step_w, 6.4);
            (ln as f32) * 17.0 + 4.0
        })
        .collect();

    let steps_sum: f32 = step_heights.iter().sum();
    // top(9) + title + gap(6) + trace + gap(5) + summary + gap(6) + steps_hdr(18) + gap(3) + steps + bottom(10)
    let total_h = 9.0 + title_h + 6.0 + trace_h + 5.0 + summary_h + 6.0 + 18.0 + 3.0 + steps_sum + 10.0;

    FlyoutCardMetrics {
        title_h,
        trace_h,
        summary_h,
        step_heights,
        total_h,
    }
}

impl Layout {
    pub fn compute(state: &AppState, w: f32, h: f32) -> Self {
        let mut l = Layout {
            viewport_w: w.max(620.0),
            viewport_h: h.max(460.0),
            ..Default::default()
        };

        let pad_left = 20.0;
        let pad_right = 22.0;
        let pad_top = 18.0;
        let card_pad = 18.0;
        let gap = 14.0;
        let content_w = (l.viewport_w - pad_left - pad_right).max(576.0);
        let x0 = pad_left;
        let mut y = pad_top - state.page_scroll_y;

        // ====================================================================
        // 1. TARJETA CABECERA: Título, estado (+ ⋮ si != Óptimo), [↻][⚙], 5 monitores, Specs
        // ====================================================================
        let hdr_top = y;
        let inner_x = x0 + card_pad;
        let inner_w = content_w - card_pad * 2.0;
        let mut cy = hdr_top + 16.0;

        let icon_btn_sz = 40.0;
        let icon_gap = 8.0;
        l.btn_options = RectF::new(
            inner_x + inner_w - icon_btn_sz,
            cy,
            icon_btn_sz,
            icon_btn_sz,
        );
        l.btn_refresh = RectF::new(
            l.btn_options.x - icon_gap - icon_btn_sz,
            cy,
            icon_btn_sz,
            icon_btn_sz,
        );

        l.title_rect = RectF::new(inner_x, cy + 2.0, 200.0, 34.0);
        l.state_pill_rect = RectF::new(l.title_rect.right() + 10.0, cy + 7.0, 128.0, 26.0);
        if state.has_health_menu() {
            l.health_menu_btn = RectF::new(l.state_pill_rect.right() + 6.0, cy + 7.0, 26.0, 26.0);
        }

        cy += 48.0;

        // Título del apartado "Información del sistema"
        l.sysinfo_header = RectF::new(inner_x, cy, inner_w, 20.0);
        cy += 24.0;

        let tile_gap = 10.0;
        if inner_w >= 760.0 {
            let tile_w = (inner_w - tile_gap * 4.0) / 5.0;
            let tile_h = 112.0;
            for (i, tile) in l.hw_tiles.iter_mut().enumerate() {
                *tile = RectF::new(
                    inner_x + (i as f32) * (tile_w + tile_gap),
                    cy,
                    tile_w,
                    tile_h,
                );
            }
            cy += tile_h + 12.0;
        } else {
            let tile_h = 110.0;
            let w3 = (inner_w - tile_gap * 2.0) / 3.0;
            for (i, tile) in l.hw_tiles.iter_mut().enumerate().take(3) {
                *tile = RectF::new(inner_x + (i as f32) * (w3 + tile_gap), cy, w3, tile_h);
            }
            let row2_y = cy + tile_h + tile_gap;
            let w2 = (inner_w - tile_gap) / 2.0;
            l.hw_tiles[3] = RectF::new(inner_x, row2_y, w2, tile_h);
            l.hw_tiles[4] = RectF::new(inner_x + w2 + tile_gap, row2_y, w2, tile_h);
            cy = row2_y + tile_h + 12.0;
        }

        // Botones aislados `⋮` en tarjetas con alerta térmica / SMART + botón `↻` de disco
        if state.has_cpu_temp_alert() {
            let t = l.hw_tiles[0];
            l.cpu_warn_btn = RectF::new(t.right() - 28.0, t.y + 6.0, 22.0, 22.0);
        }
        if state.has_ram_temp_alert() {
            let t = l.hw_tiles[1];
            l.ram_warn_btn = RectF::new(t.right() - 28.0, t.y + 6.0, 22.0, 22.0);
        }
        if state.has_gpu_temp_alert() {
            let t = l.hw_tiles[2];
            l.gpu_warn_btn = RectF::new(t.right() - 28.0, t.y + 6.0, 22.0, 22.0);
        }
        let ssd_t = l.hw_tiles[4];
        l.ssd_quick_btn = RectF::new(ssd_t.right() - 32.0, ssd_t.y + 7.0, 25.0, 25.0);
        if state.has_ssd_alert() {
            l.ssd_alert_btn = RectF::new(l.ssd_quick_btn.x - 26.0, ssd_t.y + 7.0, 22.0, 25.0);
        }

        l.btn_toggle_specs = RectF::new(inner_x, cy, inner_w, 36.0);
        cy += 36.0;
        if state.specs_tr.is_visible() {
            let e = state.specs_tr.eased(state.specs_expanded);
            let gap_s = 10.0 * e;
            let specs_h = 158.0 * e;
            cy += gap_s;
            l.specs_panel = RectF::new(inner_x, cy, inner_w, specs_h);
            cy += specs_h;
        }
        cy += 14.0;
        l.header_card = RectF::new(x0, hdr_top, content_w, cy - hdr_top);
        y = l.header_card.bottom() + gap;

        // ====================================================================
        // 1B. PANEL OCULTO: OPCIONES PARA DESARROLLADORES (Fluent 2 Motion)
        // ====================================================================
        if state.dev_tr.is_visible() {
            let e = state.dev_tr.eased(state.dev_tools_open);
            let dev_top = y;
            let full_dev_h = 148.0;
            let cur_dev_h = full_dev_h * e;
            let mut dy = dev_top + 14.0;
            l.dev_header = RectF::new(inner_x, dy, inner_w - 40.0, 26.0);
            l.dev_close = RectF::new(inner_x + inner_w - 30.0, dy - 2.0, 30.0, 28.0);
            dy += 34.0;

            let chk_w = ((inner_w - 24.0) / 3.0).max(160.0);
            l.dev_chk_sim = RectF::new(inner_x, dy, chk_w, 28.0);
            l.dev_chk_verbose = RectF::new(inner_x + chk_w + 12.0, dy, chk_w, 28.0);
            l.dev_chk_no_pawnio = RectF::new(inner_x + (chk_w + 12.0) * 2.0, dy, chk_w, 28.0);
            dy += 36.0;

            let bw = (inner_w - 30.0) / 4.0;
            let bh = 36.0;
            l.dev_btn_logs = RectF::new(inner_x, dy, bw, bh);
            l.dev_btn_smart = RectF::new(inner_x + (bw + 10.0), dy, bw, bh);
            l.dev_btn_export = RectF::new(inner_x + (bw + 10.0) * 2.0, dy, bw, bh);
            l.dev_btn_err = RectF::new(inner_x + (bw + 10.0) * 3.0, dy, bw, bh);

            l.dev_card = RectF::new(x0, dev_top, content_w, cur_dev_h);
            y = l.dev_card.bottom() + gap * e;
        }

        // ====================================================================
        // 2. TARJETA PERFIL, RESUMEN DINÁMICO DE ÁREAS Y TAREAS INDIVIDUALES (10 tareas seguras)
        // ====================================================================
        let prof_top = y;
        let mut py = prof_top + 16.0;
        l.profile_label = RectF::new(inner_x, py + 7.0, 62.0, 26.0);
        let badge_w = 168.0;
        let dd_w = (inner_w - 70.0 - badge_w - 14.0).clamp(220.0, 290.0);
        l.profile_dropdown = RectF::new(l.profile_label.right() + 6.0, py, dd_w, 40.0);
        l.profile_tasks_badge = RectF::new(inner_x + inner_w - badge_w, py + 5.0, badge_w, 30.0);
        py += 46.0;

        l.profile_desc = RectF::new(inner_x, py, inner_w, 20.0);
        py += 23.0;
        l.profile_areas = RectF::new(inner_x, py, inner_w, 24.0);
        py += 32.0;

        l.btn_toggle_tasks = RectF::new(inner_x, py, inner_w, 36.0);
        py += 36.0;

        if state.tasks_tr.is_visible() {
            let e = state.tasks_tr.eased(state.tasks_expanded);
            let full_tasks_h = 182.0;
            let cur_tasks_h = full_tasks_h * e;
            py += 12.0 * e;
            let col_gap = 20.0;
            let col_w = (inner_w - col_gap) / 2.0;
            let col2_x = inner_x + col_w + col_gap;
            let t_top = py;
            l.task_col1_hdr = RectF::new(inner_x, t_top, col_w, 22.0);
            l.task_col2_hdr = RectF::new(col2_x, t_top, col_w, 22.0);
            let rows_y = t_top + 26.0;
            let row_h = 30.0;
            for i in 0..5 {
                let ry = rows_y + (i as f32) * row_h;
                l.task_checks[i] = RectF::new(inner_x, ry, col_w, 26.0);
                l.task_checks[i + 5] = RectF::new(col2_x, ry, col_w, 26.0);
            }
            l.tasks_panel = RectF::new(inner_x, t_top, inner_w, cur_tasks_h);
            py += cur_tasks_h;
        }
        py += 14.0;
        l.profile_card = RectF::new(x0, prof_top, content_w, py - prof_top);
        y = l.profile_card.bottom() + gap;

        // ====================================================================
        // 3. TARJETA REGISTRO DE ACTIVIDAD (+ ⋮ en avisos operativos post-ejecución)
        // ====================================================================
        let log_top = y;
        let mut ly = log_top + 14.0;
        let toggle_w = 240.0;
        l.btn_toggle_log = RectF::new(inner_x, ly, toggle_w, 36.0);
        let pill_x = l.btn_toggle_log.right() + 12.0;
        l.activity_pill = RectF::new(pill_x, ly, (inner_x + inner_w - pill_x).max(160.0), 36.0);
        if state.has_operational_warnings() && !state.is_running() {
            l.op_warn_menu_btn = RectF::new(
                l.activity_pill.right() - 32.0,
                l.activity_pill.y + 5.0,
                26.0,
                26.0,
            );
        }
        ly += 36.0;

        if state.log_tr.is_visible() {
            let e = state.log_tr.eased(state.log_expanded);
            ly += 12.0 * e;
            let log_h = 230.0 * e;
            l.log_viewport = RectF::new(inner_x, ly, inner_w, log_h);
            if log_h > 32.0 {
                l.log_scrollbar_track =
                    RectF::new(l.log_viewport.right() - 11.0, ly + 6.0, 6.0, log_h - 12.0);
                let total_text_h = (state.log_lines.len() as f32) * 20.0 + 16.0;
                if total_text_h > log_h + 0.5 {
                    let ratio = (log_h / total_text_h).clamp(0.12, 1.0);
                    let thumb_h = (l.log_scrollbar_track.h * ratio).max(26.0);
                    let max_scroll = (total_text_h - log_h).max(1.0);
                    let frac = (state.log_scroll_y / max_scroll).clamp(0.0, 1.0);
                    let thumb_y =
                        l.log_scrollbar_track.y + (l.log_scrollbar_track.h - thumb_h) * frac;
                    l.log_scrollbar_thumb =
                        RectF::new(l.log_scrollbar_track.x, thumb_y, 6.0, thumb_h);
                }
            }
            ly += log_h;
        }
        ly += 14.0;
        l.log_card = RectF::new(x0, log_top, content_w, ly - log_top);
        y = l.log_card.bottom() + gap;

        // ====================================================================
        // 4. PIE: PROGRESO, BOTONERA Y BARRA DE ESTADO AZUL FLUENT
        // ====================================================================
        l.progress_bar = RectF::new(x0, y, content_w, 28.0);
        y = l.progress_bar.bottom() + 14.0;

        let btn_h = 42.0;
        let b_gap = 10.0;
        let w_run = 204.0;
        let w_cancel = 112.0;
        l.btn_run = RectF::new(x0 + content_w - w_run, y, w_run, btn_h);
        l.btn_cancel = RectF::new(l.btn_run.x - b_gap - w_cancel, y, w_cancel, btn_h);

        if state.is_running() {
            let bg_w = 176.0_f32.min((l.btn_cancel.x - x0 - b_gap).max(124.0));
            l.btn_background = RectF::new(x0, y, bg_w, btn_h);
        } else if should_show_safe_close_notice(state.run_state) {
            let safe_h = 30.0;
            let safe_w = 224.0_f32.min((l.btn_cancel.x - x0 - b_gap).max(150.0));
            l.safe_close_pill = RectF::new(x0, y + (btn_h - safe_h) * 0.5, safe_w, safe_h);
        }
        y += btn_h + 14.0;

        l.status_bar = RectF::new(x0, y, content_w, 40.0);
        let bottom_unscrolled = (l.status_bar.bottom() + state.page_scroll_y) + pad_top;
        l.content_total_h = bottom_unscrolled;

        if l.content_total_h > l.viewport_h + 1.0 {
            let track_w = 7.0;
            let track_x = l.viewport_w - 13.0;
            let track_y = 12.0;
            let track_h = (l.viewport_h - 24.0).max(40.0);
            l.page_scrollbar_track = RectF::new(track_x, track_y, track_w, track_h);
            let ratio = (l.viewport_h / l.content_total_h).clamp(0.10, 1.0);
            let thumb_h = (track_h * ratio).max(34.0);
            let max_s = (l.content_total_h - l.viewport_h).max(1.0);
            let frac = (state.page_scroll_y / max_s).clamp(0.0, 1.0);
            let thumb_y = track_y + (track_h - thumb_h) * frac;
            l.page_scrollbar_thumb = RectF::new(track_x, thumb_y, track_w, thumb_h);
        }

        // ====================================================================
        // 5. OVERLAYS (Perfil, Flyout ⋮, Opciones, Novedades, Confirmación, PawnIO)
        // ====================================================================
        if state.profile_dropdown_open || state.dropdown_tr.is_visible() {
            let item_h = 36.0;
            let pop_h = item_h * 3.0 + 10.0;
            l.dropdown_popup = RectF::new(
                l.profile_dropdown.x,
                l.profile_dropdown.bottom() + 4.0,
                l.profile_dropdown.w,
                pop_h,
            );
            for i in 0..3 {
                l.dropdown_items[i] = RectF::new(
                    l.dropdown_popup.x + 5.0,
                    l.dropdown_popup.y + 5.0 + (i as f32) * item_h,
                    l.dropdown_popup.w - 10.0,
                    item_h,
                );
            }
        }

        // Flyout accionable (⋮) Direct2D 100 % opaco con scroll propio
        if state.active_flyout.is_some() || state.flyout_tr.is_visible() {
            let kind = state.active_flyout.unwrap_or(state.last_flyout_kind);
            let anchor = match kind {
                ActionFlyoutKind::Health => {
                    if l.health_menu_btn.w > 0.0 {
                        l.health_menu_btn
                    } else {
                        l.state_pill_rect
                    }
                }
                ActionFlyoutKind::OperationalWarnings => {
                    if l.op_warn_menu_btn.w > 0.0 {
                        l.op_warn_menu_btn
                    } else {
                        l.activity_pill
                    }
                }
                ActionFlyoutKind::CpuTemp => {
                    if l.cpu_warn_btn.w > 0.0 {
                        l.cpu_warn_btn
                    } else {
                        l.hw_tiles[0]
                    }
                }
                ActionFlyoutKind::RamTemp => {
                    if l.ram_warn_btn.w > 0.0 {
                        l.ram_warn_btn
                    } else {
                        l.hw_tiles[1]
                    }
                }
                ActionFlyoutKind::GpuTemp => {
                    if l.gpu_warn_btn.w > 0.0 {
                        l.gpu_warn_btn
                    } else {
                        l.hw_tiles[2]
                    }
                }
                ActionFlyoutKind::SsdAlert => {
                    if l.ssd_alert_btn.w > 0.0 {
                        l.ssd_alert_btn
                    } else {
                        l.hw_tiles[4]
                    }
                }
            };

            let items = state.active_flyout_items();
            let lang = state.lang();
            let s_loc = tr(lang);
            let fw = 540.0_f32.min(l.viewport_w - 32.0);
            let max_fh = (l.viewport_h - 44.0).min(490.0);
            let inner_card_w = (fw - 54.0).max(160.0);
            let content_h: f32 = if items.is_empty() {
                54.0
            } else {
                items
                    .iter()
                    .map(|it| {
                        let guide = action_guide_content(lang, it.guide);
                        let trace_line = format!("{} {}", s_loc.flyout_trace_prefix, it.traceability);
                        measure_flyout_card(
                            guide.title,
                            &trace_line,
                            guide.summary,
                            guide.steps,
                            inner_card_w,
                        )
                        .total_h
                            + 10.0
                    })
                    .sum::<f32>()
                    + 8.0
            };
            l.action_flyout_content_h = content_h;

            let fh = (58.0 + content_h + 12.0).clamp(136.0, max_fh);

            let fx = (anchor.x - 18.0).clamp(16.0, (l.viewport_w - fw - 16.0).max(16.0));
            let below_y = anchor.bottom() + 8.0;
            let (fy, upward) = if below_y + fh <= l.viewport_h - 14.0 {
                (below_y, false)
            } else {
                let above_y = (anchor.y - fh - 8.0).max(14.0);
                (above_y, true)
            };

            l.action_flyout = RectF::new(fx, fy, fw, fh);
            l.action_flyout_opens_upward = upward;
            l.action_flyout_close = RectF::new(fx + fw - 40.0, fy + 12.0, 28.0, 28.0);
            let vp_y = fy + 50.0;
            let vp_h = (fh - 62.0).max(60.0);
            l.action_flyout_viewport = RectF::new(fx + 14.0, vp_y, fw - 28.0, vp_h);
            l.action_flyout_scrollbar_track = RectF::new(
                l.action_flyout_viewport.right() - 9.0,
                vp_y + 4.0,
                6.0,
                vp_h - 8.0,
            );
            if content_h > vp_h + 0.5 {
                let ratio = (vp_h / content_h).clamp(0.14, 1.0);
                let thumb_h = (l.action_flyout_scrollbar_track.h * ratio).max(26.0);
                let max_s = (content_h - vp_h).max(1.0);
                let frac = (state.flyout_scroll_y / max_s).clamp(0.0, 1.0);
                let thumb_y = l.action_flyout_scrollbar_track.y
                    + (l.action_flyout_scrollbar_track.h - thumb_h) * frac;
                l.action_flyout_scrollbar_thumb =
                    RectF::new(l.action_flyout_scrollbar_track.x, thumb_y, 6.0, thumb_h);
            }
        }

        if state.options_open || state.options_tr.is_visible() {
            let show_pawnio_btn = !state.telemetry.pawnio_available;
            let mw = 496.0_f32.min(l.viewport_w - 40.0);
            let base_mh = if show_pawnio_btn { 588.0_f32 } else { 548.0_f32 };
            let mh = base_mh.min(l.viewport_h - 24.0);
            let mx = (l.viewport_w - mw) * 0.5;
            let my = (l.viewport_h - mh) * 0.5;
            l.options_modal = RectF::new(mx, my, mw, mh);

            let ox = mx + 22.0;
            let ow = mw - 44.0;
            let mut oy = my + 16.0;
            l.options_close = RectF::new(mx + mw - 46.0, oy - 2.0, 30.0, 30.0);
            oy += 38.0;

            oy += 20.0;
            let seg3 = (ow - 12.0) / 3.0;
            l.opt_theme_auto = RectF::new(ox, oy, seg3, 34.0);
            l.opt_theme_dark = RectF::new(ox + seg3 + 6.0, oy, seg3, 34.0);
            l.opt_theme_light = RectF::new(ox + (seg3 + 6.0) * 2.0, oy, seg3, 34.0);
            oy += 46.0;

            oy += 20.0;
            l.opt_lang_auto = RectF::new(ox, oy, seg3, 34.0);
            l.opt_lang_es = RectF::new(ox + seg3 + 6.0, oy, seg3, 34.0);
            l.opt_lang_en = RectF::new(ox + (seg3 + 6.0) * 2.0, oy, seg3, 34.0);
            oy += 46.0;

            oy += 20.0;
            l.opt_chk_notify = RectF::new(ox, oy, ow, 26.0);
            oy += 30.0;
            l.opt_chk_auto_updates = RectF::new(ox, oy, ow, 26.0);
            oy += 36.0;

            oy += 20.0;
            let half = (ow - 10.0) / 2.0;
            l.opt_btn_open_logs = RectF::new(ox, oy, half, 34.0);
            l.opt_btn_purge_logs = RectF::new(ox + half + 10.0, oy, half, 34.0);
            oy += 40.0;
            l.opt_btn_export_diag = RectF::new(ox, oy, half, 34.0);
            l.opt_btn_devtools = RectF::new(ox + half + 10.0, oy, half, 34.0);
            oy += 40.0;
            l.opt_btn_check_updates = RectF::new(ox, oy, ow, 34.0);
            oy += 40.0;
            if show_pawnio_btn {
                l.opt_btn_install_pawnio = RectF::new(ox, oy, ow, 34.0);
                oy += 40.0;
            }
            l.opt_btn_changelog = RectF::new(ox, oy, ow, 48.0);
        }

        if state.changelog_open || state.changelog_tr.is_visible() {
            let cw = 620.0_f32.min(l.viewport_w - 40.0);
            let ch = 530.0_f32.min(l.viewport_h - 40.0);
            let cx = (l.viewport_w - cw) * 0.5;
            let cy2 = (l.viewport_h - ch) * 0.5;
            l.changelog_modal = RectF::new(cx, cy2, cw, ch);
            l.changelog_close = RectF::new(cx + cw - 46.0, cy2 + 16.0, 30.0, 30.0);

            let vp_y = cy2 + 114.0;
            let vp_h = (ch - 134.0).max(160.0);
            l.changelog_viewport = RectF::new(cx + 20.0, vp_y, cw - 40.0, vp_h);
            l.changelog_scrollbar_track = RectF::new(
                l.changelog_viewport.right() - 11.0,
                vp_y + 6.0,
                6.0,
                vp_h - 12.0,
            );
            let total_h = (state.changelog.entries.len() as f32) * 102.0 + 16.0;
            l.changelog_content_h = total_h;
            if total_h > vp_h + 0.5 {
                let ratio = (vp_h / total_h).clamp(0.14, 1.0);
                let thumb_h = (l.changelog_scrollbar_track.h * ratio).max(28.0);
                let max_s = (total_h - vp_h).max(1.0);
                let frac = (state.changelog_scroll_y / max_s).clamp(0.0, 1.0);
                let thumb_y =
                    l.changelog_scrollbar_track.y + (l.changelog_scrollbar_track.h - thumb_h) * frac;
                l.changelog_scrollbar_thumb =
                    RectF::new(l.changelog_scrollbar_track.x, thumb_y, 6.0, thumb_h);
            }
        }

        if state.confirm_pending.is_some() || state.confirm_tr.is_visible() {
            let cw = 464.0_f32.min(l.viewport_w - 40.0);
            let ch = 212.0;
            let cx = (l.viewport_w - cw) * 0.5;
            let cy2 = (l.viewport_h - ch) * 0.5;
            l.confirm_modal = RectF::new(cx, cy2, cw, ch);
            l.confirm_btn_ok = RectF::new(cx + cw - 20.0 - 168.0, cy2 + ch - 56.0, 168.0, 38.0);
            l.confirm_btn_cancel =
                RectF::new(l.confirm_btn_ok.x - 10.0 - 116.0, cy2 + ch - 56.0, 116.0, 38.0);
        }

        if state.pawnio_modal_open || state.pawnio_tr.is_visible() {
            let pw = 512.0_f32.min(l.viewport_w - 40.0);
            let ph = 296.0_f32.min(l.viewport_h - 40.0);
            let px = (l.viewport_w - pw) * 0.5;
            let py2 = (l.viewport_h - ph) * 0.5;
            l.pawnio_modal = RectF::new(px, py2, pw, ph);
            l.pawnio_close = RectF::new(px + pw - 44.0, py2 + 14.0, 28.0, 28.0);
            l.pawnio_chk_dismiss = RectF::new(px + 22.0, py2 + ph - 96.0, pw - 44.0, 26.0);
            l.pawnio_btn_install =
                RectF::new(px + pw - 22.0 - 166.0, py2 + ph - 54.0, 166.0, 38.0);
            l.pawnio_btn_later =
                RectF::new(l.pawnio_btn_install.x - 10.0 - 118.0, py2 + ph - 54.0, 118.0, 38.0);
        }

        if state.update_modal_open || state.update_tr.is_visible() {
            let uw = 540.0_f32.min(l.viewport_w - 40.0);
            let uh = 420.0_f32.min(l.viewport_h - 36.0);
            let ux = (l.viewport_w - uw) * 0.5;
            let uy = (l.viewport_h - uh) * 0.5;
            l.update_modal = RectF::new(ux, uy, uw, uh);
            l.update_close = RectF::new(ux + uw - 44.0, uy + 14.0, 28.0, 28.0);

            let vp_y = uy + 110.0;
            let status_reserve = if matches!(
                state.update_download_status,
                crate::ui::state::UpdateDownloadStatus::Idle
            ) {
                182.0
            } else {
                210.0
            };
            let vp_h = (uh - status_reserve).max(96.0);
            l.update_notes_viewport = RectF::new(ux + 22.0, vp_y, uw - 44.0, vp_h);
            l.update_scrollbar_track = RectF::new(
                l.update_notes_viewport.right() - 10.0,
                vp_y + 6.0,
                6.0,
                (vp_h - 12.0).max(20.0),
            );
            let notes_text = state
                .update_available
                .as_ref()
                .map(|u| u.notes.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(tr(state.lang()).update_modal_no_notes);
            let inner_text_w = (l.update_notes_viewport.w - 30.0).max(120.0);
            let total_lines = estimate_wrapped_lines(notes_text, inner_text_w, 6.4);
            let total_h = (total_lines as f32) * 18.0 + 20.0;
            l.update_content_h = total_h;
            if total_h > vp_h + 0.5 {
                let ratio = (vp_h / total_h).clamp(0.14, 1.0);
                let thumb_h = (l.update_scrollbar_track.h * ratio).max(26.0);
                let max_s = (total_h - vp_h).max(1.0);
                let frac = (state.update_scroll_y / max_s).clamp(0.0, 1.0);
                let thumb_y =
                    l.update_scrollbar_track.y + (l.update_scrollbar_track.h - thumb_h) * frac;
                l.update_scrollbar_thumb =
                    RectF::new(l.update_scrollbar_track.x, thumb_y, 6.0, thumb_h);
            }

            let btn_y = uy + uh - 54.0;
            let w_dl = 176.0_f32.min((uw - 44.0) * 0.42);
            let w_later = 104.0_f32.min((uw - 44.0) * 0.24);
            l.update_btn_download = RectF::new(ux + uw - 22.0 - w_dl, btn_y, w_dl, 38.0);
            l.update_btn_later =
                RectF::new(l.update_btn_download.x - 10.0 - w_later, btn_y, w_later, 38.0);
            let skip_w = (l.update_btn_later.x - (ux + 22.0) - 10.0).clamp(110.0, 170.0);
            l.update_btn_skip = RectF::new(ux + 22.0, btn_y + 3.0, skip_w, 32.0);
        }

        l.register_hits(state);
        l
    }

    fn register_hits(&mut self, state: &AppState) {
        if state.confirm_pending.is_some() {
            self.push_hit(HitId::ConfirmAccept, self.confirm_btn_ok);
            self.push_hit(HitId::ConfirmCancel, self.confirm_btn_cancel);
            self.push_hit(HitId::ConfirmCardBody, self.confirm_modal);
            self.push_hit(
                HitId::ConfirmScrim,
                RectF::new(0.0, 0.0, self.viewport_w, self.viewport_h),
            );
            return;
        }

        if state.update_modal_open {
            self.push_hit(HitId::UpdateClose, self.update_close);
            if self.update_scrollbar_thumb.h > 0.0 {
                self.push_hit(
                    HitId::UpdateScrollThumb,
                    self.update_scrollbar_thumb.expand(4.0, 2.0),
                );
                self.push_hit(
                    HitId::UpdateScrollTrack,
                    self.update_scrollbar_track.expand(4.0, 0.0),
                );
            }
            self.push_hit(HitId::UpdateSkip, self.update_btn_skip);
            self.push_hit(HitId::UpdateLater, self.update_btn_later);
            self.push_hit(HitId::UpdateDownload, self.update_btn_download);
            self.push_hit(HitId::UpdateCardBody, self.update_modal);
            self.push_hit(
                HitId::UpdateScrim,
                RectF::new(0.0, 0.0, self.viewport_w, self.viewport_h),
            );
            return;
        }

        if state.pawnio_modal_open {
            self.push_hit(HitId::PawnIoClose, self.pawnio_close);
            self.push_hit(HitId::PawnIoDismissChk, self.pawnio_chk_dismiss);
            self.push_hit(HitId::PawnIoInstall, self.pawnio_btn_install);
            self.push_hit(HitId::PawnIoLater, self.pawnio_btn_later);
            self.push_hit(HitId::PawnIoCardBody, self.pawnio_modal);
            self.push_hit(
                HitId::PawnIoScrim,
                RectF::new(0.0, 0.0, self.viewport_w, self.viewport_h),
            );
            return;
        }

        if state.changelog_open {
            self.push_hit(HitId::ChangelogClose, self.changelog_close);
            if self.changelog_scrollbar_thumb.h > 0.0 {
                self.push_hit(
                    HitId::ChangelogScrollThumb,
                    self.changelog_scrollbar_thumb.expand(4.0, 2.0),
                );
                self.push_hit(
                    HitId::ChangelogScrollTrack,
                    self.changelog_scrollbar_track.expand(4.0, 0.0),
                );
            }
            self.push_hit(HitId::ChangelogCardBody, self.changelog_modal);
            self.push_hit(
                HitId::ChangelogScrim,
                RectF::new(0.0, 0.0, self.viewport_w, self.viewport_h),
            );
            return;
        }

        if state.options_open {
            self.push_hit(HitId::OptionsClose, self.options_close);
            self.push_hit(HitId::OptThemeAuto, self.opt_theme_auto);
            self.push_hit(HitId::OptThemeDark, self.opt_theme_dark);
            self.push_hit(HitId::OptThemeLight, self.opt_theme_light);
            self.push_hit(HitId::OptLangAuto, self.opt_lang_auto);
            self.push_hit(HitId::OptLangEs, self.opt_lang_es);
            self.push_hit(HitId::OptLangEn, self.opt_lang_en);
            self.push_hit(HitId::OptNotifyDone, self.opt_chk_notify);
            self.push_hit(HitId::OptAutoCheckUpdates, self.opt_chk_auto_updates);
            self.push_hit(HitId::OptOpenLogs, self.opt_btn_open_logs);
            self.push_hit(HitId::OptPurgeLogs, self.opt_btn_purge_logs);
            self.push_hit(HitId::OptExportDiag, self.opt_btn_export_diag);
            self.push_hit(HitId::OptToggleDevTools, self.opt_btn_devtools);
            self.push_hit(HitId::OptCheckUpdates, self.opt_btn_check_updates);
            self.push_hit(HitId::OptInstallPawnIo, self.opt_btn_install_pawnio);
            self.push_hit(HitId::OptViewChangelog, self.opt_btn_changelog);
            self.push_hit(HitId::OptionsCardBody, self.options_modal);
            self.push_hit(
                HitId::OptionsScrim,
                RectF::new(0.0, 0.0, self.viewport_w, self.viewport_h),
            );
            return;
        }

        if state.active_flyout.is_some() {
            self.push_hit(HitId::ActionFlyoutClose, self.action_flyout_close);
            if self.action_flyout_scrollbar_thumb.h > 0.0 {
                self.push_hit(
                    HitId::ActionFlyoutScrollThumb,
                    self.action_flyout_scrollbar_thumb.expand(4.0, 2.0),
                );
                self.push_hit(
                    HitId::ActionFlyoutScrollTrack,
                    self.action_flyout_scrollbar_track.expand(4.0, 0.0),
                );
            }
            self.push_hit(HitId::ActionFlyoutBody, self.action_flyout);
            self.push_hit(
                HitId::ActionFlyoutScrim,
                RectF::new(0.0, 0.0, self.viewport_w, self.viewport_h),
            );
            return;
        }

        if self.page_scrollbar_thumb.h > 0.0 {
            self.push_hit(
                HitId::PageScrollThumb,
                self.page_scrollbar_thumb.expand(5.0, 2.0),
            );
            self.push_hit(
                HitId::PageScrollTrack,
                self.page_scrollbar_track.expand(5.0, 0.0),
            );
        }

        if state.profile_dropdown_open {
            for i in 0..3 {
                self.push_hit(HitId::ProfileOption(i), self.dropdown_items[i]);
            }
        }

        self.push_hit(HitId::HealthActionMenu, self.health_menu_btn);
        self.push_hit(HitId::StatePill, self.state_pill_rect);
        self.push_hit(HitId::BtnRefresh, self.btn_refresh);
        self.push_hit(HitId::BtnOptions, self.btn_options);

        // Orden estricto de hijos `⋮` antes de las tarjetas contenedoras `HwTile(_)`
        self.push_hit(HitId::CpuTempWarnMenu, self.cpu_warn_btn);
        self.push_hit(HitId::RamTempWarnMenu, self.ram_warn_btn);
        self.push_hit(HitId::GpuTempWarnMenu, self.gpu_warn_btn);
        for i in 0..4 {
            self.push_hit(HitId::HwTile(i), self.hw_tiles[i]);
        }

        // Orden estricto de hijos (`↻`, `⋮`) antes de `SsdCard`
        self.push_hit(HitId::SsdQuickCheck, self.ssd_quick_btn);
        self.push_hit(HitId::SsdAlertMenu, self.ssd_alert_btn);
        self.push_hit(HitId::SsdCard, self.hw_tiles[4]);

        self.push_hit(HitId::ToggleSpecs, self.btn_toggle_specs);

        if state.dev_tools_open && state.dev_tr.progress > 0.7 {
            self.push_hit(HitId::DevClose, self.dev_close);
            self.push_hit(HitId::DevSimMode, self.dev_chk_sim);
            self.push_hit(HitId::DevVerbose, self.dev_chk_verbose);
            self.push_hit(HitId::DevSimNoPawnIo, self.dev_chk_no_pawnio);
            self.push_hit(HitId::DevOpenLogs, self.dev_btn_logs);
            self.push_hit(HitId::DevForceSmart, self.dev_btn_smart);
            self.push_hit(HitId::DevExportDiag, self.dev_btn_export);
            self.push_hit(HitId::DevTestError, self.dev_btn_err);
        }

        self.push_hit(HitId::ProfileDropdown, self.profile_dropdown);
        self.push_hit(HitId::ToggleTasks, self.btn_toggle_tasks);
        if state.tasks_expanded && state.tasks_tr.progress > 0.7 {
            for i in 0..10 {
                self.push_hit(HitId::TaskCheck(i), self.task_checks[i]);
            }
        }

        self.push_hit(HitId::OperationalWarnMenu, self.op_warn_menu_btn);
        self.push_hit(HitId::ToggleLog, self.btn_toggle_log);
        if state.log_expanded && self.log_scrollbar_thumb.h > 0.0 {
            self.push_hit(
                HitId::LogScrollThumb,
                self.log_scrollbar_thumb.expand(4.0, 2.0),
            );
            self.push_hit(
                HitId::LogScrollTrack,
                self.log_scrollbar_track.expand(4.0, 0.0),
            );
        }

        if state.is_running() {
            self.push_hit(HitId::BtnBackground, self.btn_background);
        }
        self.push_hit(HitId::BtnCancel, self.btn_cancel);
        self.push_hit(HitId::BtnRun, self.btn_run);
    }

    fn push_hit(&mut self, id: HitId, rect: RectF) {
        if rect.w > 0.0 && rect.h > 0.0 {
            self.hits.push(HitTarget { id, rect });
        }
    }

    pub fn hit_test(&self, px: f32, py: f32) -> Option<HitId> {
        for h in &self.hits {
            if h.rect.contains(px, py) {
                return Some(h.id);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::{OperationalWarnCode, OperationalWarningRecord, SystemHealthState};

    fn center(r: RectF) -> (f32, f32) {
        (r.x + r.w * 0.5, r.y + r.h * 0.5)
    }

    #[test]
    fn disk_refresh_button_ssd_card_and_header_refresh_are_strictly_isolated() {
        let state = AppState::new(1.0);
        for (w, h) in [(1060.0_f32, 760.0_f32), (660.0_f32, 500.0_f32)] {
            let layout = Layout::compute(&state, w, h);

            let (qx, qy) = center(layout.ssd_quick_btn);
            assert_eq!(layout.hit_test(qx, qy), Some(HitId::SsdQuickCheck));

            let cx = layout.hw_tiles[4].x + 14.0;
            let cy = layout.hw_tiles[4].bottom() - 14.0;
            assert!(!layout.ssd_quick_btn.contains(cx, cy));
            assert_eq!(layout.hit_test(cx, cy), Some(HitId::SsdCard));

            let (rx, ry) = center(layout.btn_refresh);
            assert_eq!(layout.hit_test(rx, ry), Some(HitId::BtnRefresh));

            assert!(!layout.btn_refresh.contains(qx, qy));
            assert!(!layout.ssd_quick_btn.contains(rx, ry));
        }
    }

    #[test]
    fn all_action_menu_three_dots_buttons_and_pawnio_modal_are_strictly_isolated() {
        let mut state = AppState::new(1.0);
        state.health_state = SystemHealthState::NoOptimo;
        state.telemetry.cpu_temp_c = Some(92);
        state.telemetry.ram_temp_avg_c = Some(60);
        state.telemetry.gpu_temp_c = Some(88);
        state.telemetry.ssd_temp_c = Some(74);
        state
            .metrics
            .stability_diagnostics
            .last_run_operational_warnings
            .push(OperationalWarningRecord {
                code: OperationalWarnCode::WindowsUpdateActiveSkipped,
                stage: "T08".to_string(),
                detail: "TrustedInstaller activo".to_string(),
            });

        for (w, h) in [(1060.0_f32, 760.0_f32), (660.0_f32, 540.0_f32)] {
            let l = Layout::compute(&state, w, h);

            // Cabecera: StatePill y HealthActionMenu (⋮) no colisionan ni con BtnRefresh
            let (hx, hy) = center(l.health_menu_btn);
            assert_eq!(l.hit_test(hx, hy), Some(HitId::HealthActionMenu));
            assert!(!l.state_pill_rect.contains(hx, hy));
            assert!(!l.btn_refresh.contains(hx, hy));
            let (sx, sy) = center(l.state_pill_rect);
            assert_eq!(l.hit_test(sx, sy), Some(HitId::StatePill));

            // Tarjetas CPU/RAM/GPU: sus ⋮ son estrictamente aislados de HwTile(_)
            let (cwx, cwy) = center(l.cpu_warn_btn);
            assert_eq!(l.hit_test(cwx, cwy), Some(HitId::CpuTempWarnMenu));
            let (rwx, rwy) = center(l.ram_warn_btn);
            assert_eq!(l.hit_test(rwx, rwy), Some(HitId::RamTempWarnMenu));
            let (gwx, gwy) = center(l.gpu_warn_btn);
            assert_eq!(l.hit_test(gwx, gwy), Some(HitId::GpuTempWarnMenu));

            // Tarjeta SSD: SsdAlertMenu (⋮), SsdQuickCheck (↻) y SsdCard no se solapan
            let (sax, say) = center(l.ssd_alert_btn);
            let (sqx, sqy) = center(l.ssd_quick_btn);
            assert_eq!(l.hit_test(sax, say), Some(HitId::SsdAlertMenu));
            assert_eq!(l.hit_test(sqx, sqy), Some(HitId::SsdQuickCheck));
            assert!(!l.ssd_quick_btn.contains(sax, say));
            assert!(!l.ssd_alert_btn.contains(sqx, sqy));

            // Aviso operativo ⋮ junto a activity_pill no colisiona con ToggleLog
            let (ox, oy) = center(l.op_warn_menu_btn);
            assert_eq!(l.hit_test(ox, oy), Some(HitId::OperationalWarnMenu));
            assert!(!l.btn_toggle_log.contains(ox, oy));
        }

        // Modal informativo de PawnIO: botones y checkbox aislados y capturan clicks por encima del fondo
        state.pawnio_modal_open = true;
        let lm = Layout::compute(&state, 1060.0, 760.0);
        let (ix, iy) = center(lm.pawnio_btn_install);
        let (lx, ly) = center(lm.pawnio_btn_later);
        let (cx, cy) = center(lm.pawnio_chk_dismiss);
        assert_eq!(lm.hit_test(ix, iy), Some(HitId::PawnIoInstall));
        assert_eq!(lm.hit_test(lx, ly), Some(HitId::PawnIoLater));
        assert_eq!(lm.hit_test(cx, cy), Some(HitId::PawnIoDismissChk));
        assert!(!lm.pawnio_btn_later.contains(ix, iy));
        assert_eq!(lm.hit_test(4.0, 4.0), Some(HitId::PawnIoScrim));
    }

    #[test]
    fn flyout_card_measurement_wraps_long_event_titles_and_traceability_without_clipping() {
        let title = "Eventos críticos del sistema en los últimos 7 días";
        let trace = "Dato detectado: 11 eventos críticos en Visor de eventos (7 d · Kernel-Power (41) x11)";
        let summary = "El Visor de eventos registró múltiples cierres inesperados o reinicios abruptos del sistema en la última semana.";
        let steps = [
            "Abre el Visor de eventos (eventvwr.msc) y revisa Registros de Windows > Sistema filtrando por nivel Crítico (ID 41).",
            "Comprueba si coincidieron con cortes eléctricos, reinicios forzados o inestabilidad de drivers/overclock.",
        ];
        let narrow = measure_flyout_card(title, trace, summary, &steps, 340.0);
        let wide = measure_flyout_card(title, trace, summary, &steps, 486.0);

        // El título largo y la traza de 11 eventos expanden su altura automáticamente sin recortarse
        assert!(narrow.title_h > 22.0);
        assert!(narrow.trace_h > 16.5);
        assert!(narrow.total_h > wide.total_h);
        assert_eq!(narrow.step_heights.len(), 2);
        assert!(narrow.step_heights.iter().all(|&h| h >= 21.0));
        assert!(estimate_wrapped_lines(trace, 420.0, 6.4) >= 2);
    }

    #[test]
    fn profile_tooltip_always_renders_beside_dropdown_never_overlapping_across_all_viewports() {
        use crate::core::Profile;
        use crate::i18n::{profile_label, profile_tooltip_lines, Language};

        let viewports = [
            (660.0_f32, 500.0_f32),
            (800.0_f32, 600.0_f32),
            (900.0_f32, 680.0_f32),
            (1060.0_f32, 760.0_f32),
            (1440.0_f32, 900.0_f32),
        ];

        for &(vw, vh) in &viewports {
            for &open in &[false, true] {
                let mut state = AppState::new(1.0);
                state.profile_dropdown_open = open;
                let l = Layout::compute(&state, vw, vh);

                for lang in [Language::Es, Language::En] {
                    let s = tr(lang);
                    for prof in [Profile::Basico, Profile::Estandar, Profile::Profundo] {
                        let hdr = format!("{}: {}", s.profile_tooltip_hdr, profile_label(lang, prof));
                        let bullets = profile_tooltip_lines(lang, prof);
                        let tip = compute_profile_tooltip_layout(&l, open, &hdr, bullets);

                        // 1. Siempre estrictamente al lado derecho (jamás debajo del selector)
                        assert!(
                            tip.rect.x >= l.profile_dropdown.right() + 8.0,
                            "Tooltip must sit beside dropdown at {vw}x{vh} (open={open}), got x={} vs dd.right={}",
                            tip.rect.x,
                            l.profile_dropdown.right()
                        );
                        // 2. Cero solapamiento con el botón de perfil ni con el menú desplegable ni sus opciones
                        assert!(
                            !tip.rect.intersects(l.profile_dropdown),
                            "Tooltip overlapped profile_dropdown at {vw}x{vh}"
                        );
                        if open {
                            assert!(
                                !tip.rect.intersects(l.dropdown_popup),
                                "Tooltip overlapped dropdown_popup at {vw}x{vh}"
                            );
                            for (idx, item) in l.dropdown_items.iter().enumerate() {
                                assert!(
                                    !tip.rect.intersects(*item),
                                    "Tooltip overlapped dropdown_items[{idx}] at {vw}x{vh}"
                                );
                            }
                        }
                        // 3. Siempre íntegramente dentro del viewport sin clipping
                        assert!(tip.rect.right() <= vw - 8.0, "Tooltip clipped right at {vw}x{vh}");
                        assert!(tip.rect.bottom() <= vh - 4.0, "Tooltip clipped bottom at {vw}x{vh}");
                        assert!(tip.rect.y >= 8.0);
                        assert!(tip.rect.w >= 200.0, "Tooltip too narrow ({}) at {vw}x{vh}", tip.rect.w);
                    }
                }
            }
        }
    }

    #[test]
    fn options_updater_controls_and_update_modal_are_strictly_isolated_and_non_overlapping() {
        use crate::core::updater::UpdateReleaseInfo;

        let mut state = AppState::new(1.0);
        state.telemetry.pawnio_available = false;
        state.options_open = true;

        for (w, h) in [(1060.0_f32, 760.0_f32), (800.0_f32, 620.0_f32)] {
            let l = Layout::compute(&state, w, h);
            let (ax, ay) = center(l.opt_chk_auto_updates);
            let (cx, cy) = center(l.opt_btn_check_updates);
            let (nx, ny) = center(l.opt_chk_notify);
            let (vx, vy) = center(l.opt_btn_changelog);

            assert_eq!(l.hit_test(nx, ny), Some(HitId::OptNotifyDone));
            assert_eq!(l.hit_test(ax, ay), Some(HitId::OptAutoCheckUpdates));
            assert_eq!(l.hit_test(cx, cy), Some(HitId::OptCheckUpdates));
            assert_eq!(l.hit_test(vx, vy), Some(HitId::OptViewChangelog));
            assert!(!l.opt_chk_notify.intersects(l.opt_chk_auto_updates));
            assert!(!l.opt_btn_check_updates.intersects(l.opt_btn_devtools));
            assert!(!l.opt_btn_check_updates.intersects(l.opt_btn_install_pawnio));
            assert!(!l.opt_btn_check_updates.intersects(l.opt_btn_changelog));
            assert!(l.opt_btn_changelog.bottom() <= l.options_modal.bottom());
        }

        // Modal "Actualización disponible" con notas largas y scroll
        state.options_open = false;
        state.update_modal_open = true;
        state.update_available = Some(UpdateReleaseInfo {
            version: "9.9.9".to_string(),
            tag_name: "v9.9.9".to_string(),
            name: "Limpia Windows v9.9.9".to_string(),
            html_url: "https://github.com/VictorGC02/Limpia_Windows/releases/tag/v9.9.9".to_string(),
            download_url: Some(
                "https://github.com/VictorGC02/Limpia_Windows/releases/download/v9.9.9/LimpiaWindows-v9.9.9-win64.zip"
                    .to_string(),
            ),
            asset_name: Some("LimpiaWindows-v9.9.9-win64.zip".to_string()),
            asset_size: 800_000,
            notes: "• Línea de prueba de notas de actualización.\n".repeat(25),
            simulated: true,
        });

        for (w, h) in [(660.0_f32, 500.0_f32), (1060.0_f32, 760.0_f32), (1440.0_f32, 900.0_f32)] {
            let l = Layout::compute(&state, w, h);
            let (dx, dy) = center(l.update_btn_download);
            let (lx, ly) = center(l.update_btn_later);
            let (sx, sy) = center(l.update_btn_skip);
            let (clx, cly) = center(l.update_close);

            assert_eq!(l.hit_test(dx, dy), Some(HitId::UpdateDownload));
            assert_eq!(l.hit_test(lx, ly), Some(HitId::UpdateLater));
            assert_eq!(l.hit_test(sx, sy), Some(HitId::UpdateSkip));
            assert_eq!(l.hit_test(clx, cly), Some(HitId::UpdateClose));
            assert_eq!(l.hit_test(4.0, 4.0), Some(HitId::UpdateScrim));
            assert!(!l.update_btn_skip.intersects(l.update_btn_later));
            assert!(!l.update_btn_later.intersects(l.update_btn_download));
            assert!(!l.update_notes_viewport.intersects(l.update_btn_download));
            assert!(l.update_modal.right() <= w - 8.0);
            assert!(l.update_modal.bottom() <= h - 8.0);
            assert!(l.update_scrollbar_thumb.h > 0.0, "Long notes must activate scrollbar");
        }
    }
}
