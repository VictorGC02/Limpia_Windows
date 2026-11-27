use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;

use crate::ui::state::{should_show_safe_close_notice, AppState, HitId};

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

    // Scrollbar principal integrada con el tema
    pub page_scrollbar_track: RectF,
    pub page_scrollbar_thumb: RectF,

    // Tarjeta 1: Cabecera + Monitores de Hardware + Especificaciones desplegables
    pub header_card: RectF,
    pub title_rect: RectF,
    pub state_pill_rect: RectF,
    pub btn_refresh: RectF,
    pub btn_options: RectF,
    pub hw_tiles: [RectF; 5],
    pub ssd_quick_btn: RectF,
    pub btn_toggle_specs: RectF,
    pub specs_panel: RectF,

    // Tarjeta 1B: Opciones para desarrolladores (oculta por defecto)
    pub dev_card: RectF,
    pub dev_header: RectF,
    pub dev_close: RectF,
    pub dev_chk_sim: RectF,
    pub dev_chk_verbose: RectF,
    pub dev_btn_logs: RectF,
    pub dev_btn_smart: RectF,
    pub dev_btn_export: RectF,
    pub dev_btn_err: RectF,

    // Tarjeta 2: Perfil, Optimización general, Resumen de áreas y Tareas
    pub profile_card: RectF,
    pub profile_label: RectF,
    pub profile_dropdown: RectF,
    pub btn_optimize: RectF,
    pub profile_desc: RectF,
    pub profile_areas: RectF,
    pub btn_toggle_tasks: RectF,
    pub tasks_panel: RectF,
    pub task_col1_hdr: RectF,
    pub task_col2_hdr: RectF,
    pub task_checks: [RectF; 12],

    // Tarjeta 3: Registro de actividad (colapsado por defecto, 100% opaco)
    pub log_card: RectF,
    pub btn_toggle_log: RectF,
    pub activity_pill: RectF,
    pub log_viewport: RectF,
    pub log_scrollbar_track: RectF,
    pub log_scrollbar_thumb: RectF,

    // Zona inferior: Progreso, Botonera (+ Segundo plano / Aviso tras finalizar) y Barra de estado
    pub progress_bar: RectF,
    pub btn_background: RectF,
    pub safe_close_pill: RectF,
    pub btn_cancel: RectF,
    pub btn_run: RectF,
    pub status_bar: RectF,

    // Overlays (mismo HWND Direct2D, estrictamente opacos)
    pub dropdown_popup: RectF,
    pub dropdown_items: [RectF; 3],

    pub options_modal: RectF,
    pub options_close: RectF,
    pub opt_theme_auto: RectF,
    pub opt_theme_dark: RectF,
    pub opt_theme_light: RectF,
    pub opt_lang_auto: RectF,
    pub opt_lang_es: RectF,
    pub opt_lang_en: RectF,
    pub opt_chk_notify: RectF,
    pub opt_btn_open_logs: RectF,
    pub opt_btn_purge_logs: RectF,
    pub opt_btn_export_diag: RectF,
    pub opt_btn_devtools: RectF,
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

    pub hits: Vec<HitTarget>,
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
        // 1. TARJETA CABECERA: Título, estado, [↻][⚙], 5 monitores, Specs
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

        cy += 52.0;

        // Bloque unificado de 5 monitores de hardware (CPU, RAM, Disco, GPU, Salud del disco + ↻)
        let tile_gap = 10.0;
        if inner_w >= 760.0 {
            let tile_w = (inner_w - tile_gap * 4.0) / 5.0;
            let tile_h = 76.0;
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
            let tile_h = 74.0;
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

        // Botón rápido ↻ integrado dentro de la tarjeta Salud del disco (tile 4) — hit-testing aislado
        let ssd_t = l.hw_tiles[4];
        l.ssd_quick_btn = RectF::new(ssd_t.right() - 32.0, ssd_t.y + 7.0, 25.0, 25.0);

        // Barra desplegable de Especificaciones del sistema (animada con curva ease-out)
        l.btn_toggle_specs = RectF::new(inner_x, cy, inner_w, 36.0);
        cy += 36.0;
        if state.specs_anim > 0.005 {
            let e = ease_out_cubic(state.specs_anim);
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
        // 1B. PANEL OCULTO: OPCIONES PARA DESARROLLADORES (animado)
        // ====================================================================
        if state.dev_anim > 0.005 {
            let e = ease_out_cubic(state.dev_anim);
            let dev_top = y;
            let full_dev_h = 148.0;
            let cur_dev_h = full_dev_h * e;
            let mut dy = dev_top + 14.0;
            l.dev_header = RectF::new(inner_x, dy, inner_w - 40.0, 26.0);
            l.dev_close = RectF::new(inner_x + inner_w - 30.0, dy - 2.0, 30.0, 28.0);
            dy += 34.0;

            l.dev_chk_sim = RectF::new(inner_x, dy, 230.0, 28.0);
            l.dev_chk_verbose = RectF::new(inner_x + 246.0, dy, 220.0, 28.0);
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
        // 2. TARJETA PERFIL, RESUMEN DINÁMICO DE ÁREAS Y TAREAS INDIVIDUALES
        // ====================================================================
        let prof_top = y;
        let mut py = prof_top + 16.0;
        l.profile_label = RectF::new(inner_x, py + 7.0, 62.0, 26.0);
        let opt_w = 205.0;
        let dd_w = (inner_w - 70.0 - opt_w - 16.0).clamp(220.0, 300.0);
        l.profile_dropdown = RectF::new(l.profile_label.right() + 6.0, py, dd_w, 40.0);
        l.btn_optimize = RectF::new(inner_x + inner_w - opt_w, py, opt_w, 40.0);
        py += 46.0;

        l.profile_desc = RectF::new(inner_x, py, inner_w, 20.0);
        py += 23.0;
        l.profile_areas = RectF::new(inner_x, py, inner_w, 24.0);
        py += 32.0;

        l.btn_toggle_tasks = RectF::new(inner_x, py, inner_w, 36.0);
        py += 36.0;

        if state.tasks_anim > 0.005 {
            let e = ease_out_cubic(state.tasks_anim);
            let full_tasks_h = 212.0;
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
            for i in 0..6 {
                let ry = rows_y + (i as f32) * row_h;
                l.task_checks[i] = RectF::new(inner_x, ry, col_w, 26.0);
                l.task_checks[i + 6] = RectF::new(col2_x, ry, col_w, 26.0);
            }
            l.tasks_panel = RectF::new(inner_x, t_top, inner_w, cur_tasks_h);
            py += cur_tasks_h;
        }
        py += 14.0;
        l.profile_card = RectF::new(x0, prof_top, content_w, py - prof_top);
        y = l.profile_card.bottom() + gap;

        // ====================================================================
        // 3. TARJETA REGISTRO DE ACTIVIDAD (Colapsada por defecto, 100% opaca)
        // ====================================================================
        let log_top = y;
        let mut ly = log_top + 14.0;
        let toggle_w = 240.0;
        l.btn_toggle_log = RectF::new(inner_x, ly, toggle_w, 36.0);
        let pill_x = l.btn_toggle_log.right() + 12.0;
        l.activity_pill = RectF::new(pill_x, ly, (inner_x + inner_w - pill_x).max(160.0), 36.0);
        ly += 36.0;

        if state.log_anim > 0.005 {
            let e = ease_out_cubic(state.log_anim);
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

        // Scrollbar principal integrada con el tema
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
        // 5. OVERLAYS (Perfil, Opciones, Visor de cambios, Confirmación de riesgo)
        // ====================================================================
        if state.profile_dropdown_open || state.dropdown_anim > 0.005 {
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

        if state.options_open || state.options_anim > 0.005 {
            let mw = 496.0_f32.min(l.viewport_w - 40.0);
            let mh = 492.0_f32.min(l.viewport_h - 32.0);
            let mx = (l.viewport_w - mw) * 0.5;
            let my = (l.viewport_h - mh) * 0.5;
            l.options_modal = RectF::new(mx, my, mw, mh);

            let ox = mx + 22.0;
            let ow = mw - 44.0;
            let mut oy = my + 18.0;
            l.options_close = RectF::new(mx + mw - 46.0, oy - 2.0, 30.0, 30.0);
            oy += 42.0;

            oy += 22.0;
            let seg3 = (ow - 12.0) / 3.0;
            l.opt_theme_auto = RectF::new(ox, oy, seg3, 36.0);
            l.opt_theme_dark = RectF::new(ox + seg3 + 6.0, oy, seg3, 36.0);
            l.opt_theme_light = RectF::new(ox + (seg3 + 6.0) * 2.0, oy, seg3, 36.0);
            oy += 50.0;

            oy += 22.0;
            l.opt_lang_auto = RectF::new(ox, oy, seg3, 36.0);
            l.opt_lang_es = RectF::new(ox + seg3 + 6.0, oy, seg3, 36.0);
            l.opt_lang_en = RectF::new(ox + (seg3 + 6.0) * 2.0, oy, seg3, 36.0);
            oy += 50.0;

            oy += 22.0;
            l.opt_chk_notify = RectF::new(ox, oy, ow, 28.0);
            oy += 42.0;

            oy += 22.0;
            let half = (ow - 10.0) / 2.0;
            l.opt_btn_open_logs = RectF::new(ox, oy, half, 36.0);
            l.opt_btn_purge_logs = RectF::new(ox + half + 10.0, oy, half, 36.0);
            oy += 44.0;
            l.opt_btn_export_diag = RectF::new(ox, oy, half, 36.0);
            l.opt_btn_devtools = RectF::new(ox + half + 10.0, oy, half, 36.0);
            oy += 46.0;
            l.opt_btn_changelog = RectF::new(ox, oy, ow, 50.0);
        }

        if state.changelog_open || state.changelog_anim > 0.005 {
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

        if state.confirm_pending.is_some() || state.confirm_anim > 0.005 {
            let cw = 464.0_f32.min(l.viewport_w - 40.0);
            let ch = 212.0;
            let cx = (l.viewport_w - cw) * 0.5;
            let cy2 = (l.viewport_h - ch) * 0.5;
            l.confirm_modal = RectF::new(cx, cy2, cw, ch);
            l.confirm_btn_ok = RectF::new(cx + cw - 20.0 - 168.0, cy2 + ch - 56.0, 168.0, 38.0);
            l.confirm_btn_cancel =
                RectF::new(l.confirm_btn_ok.x - 10.0 - 116.0, cy2 + ch - 56.0, 116.0, 38.0);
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
            self.push_hit(HitId::OptOpenLogs, self.opt_btn_open_logs);
            self.push_hit(HitId::OptPurgeLogs, self.opt_btn_purge_logs);
            self.push_hit(HitId::OptExportDiag, self.opt_btn_export_diag);
            self.push_hit(HitId::OptToggleDevTools, self.opt_btn_devtools);
            self.push_hit(HitId::OptViewChangelog, self.opt_btn_changelog);
            self.push_hit(HitId::OptionsCardBody, self.options_modal);
            self.push_hit(
                HitId::OptionsScrim,
                RectF::new(0.0, 0.0, self.viewport_w, self.viewport_h),
            );
            return;
        }

        // Scrollbar principal (prioridad alta para arrastre limpio)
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

        self.push_hit(HitId::StatePill, self.state_pill_rect);
        self.push_hit(HitId::BtnRefresh, self.btn_refresh);
        self.push_hit(HitId::BtnOptions, self.btn_options);

        // Tarjetas de sensores 0..3 (pasivas, solo borde suave en hover)
        for i in 0..4 {
            self.push_hit(HitId::HwTile(i), self.hw_tiles[i]);
        }

        // Orden estricto de hijo específico -> contenedor padre para evitar resaltados cruzados
        self.push_hit(HitId::SsdQuickCheck, self.ssd_quick_btn);
        self.push_hit(HitId::SsdCard, self.hw_tiles[4]);

        self.push_hit(HitId::ToggleSpecs, self.btn_toggle_specs);

        if state.dev_tools_open && state.dev_anim > 0.7 {
            self.push_hit(HitId::DevClose, self.dev_close);
            self.push_hit(HitId::DevSimMode, self.dev_chk_sim);
            self.push_hit(HitId::DevVerbose, self.dev_chk_verbose);
            self.push_hit(HitId::DevOpenLogs, self.dev_btn_logs);
            self.push_hit(HitId::DevForceSmart, self.dev_btn_smart);
            self.push_hit(HitId::DevExportDiag, self.dev_btn_export);
            self.push_hit(HitId::DevTestError, self.dev_btn_err);
        }

        self.push_hit(HitId::ProfileDropdown, self.profile_dropdown);
        self.push_hit(HitId::BtnOptimize, self.btn_optimize);
        self.push_hit(HitId::ToggleTasks, self.btn_toggle_tasks);
        if state.tasks_expanded && state.tasks_anim > 0.7 {
            for i in 0..12 {
                self.push_hit(HitId::TaskCheck(i), self.task_checks[i]);
            }
        }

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

    #[test]
    fn disk_refresh_button_ssd_card_and_header_refresh_are_strictly_isolated() {
        let state = AppState::new(1.0);
        for (w, h) in [(1060.0_f32, 760.0_f32), (660.0_f32, 500.0_f32)] {
            let layout = Layout::compute(&state, w, h);

            let qx = layout.ssd_quick_btn.x + layout.ssd_quick_btn.w * 0.5;
            let qy = layout.ssd_quick_btn.y + layout.ssd_quick_btn.h * 0.5;
            assert_eq!(layout.hit_test(qx, qy), Some(HitId::SsdQuickCheck));

            let cx = layout.hw_tiles[4].x + 14.0;
            let cy = layout.hw_tiles[4].bottom() - 14.0;
            assert!(!layout.ssd_quick_btn.contains(cx, cy));
            assert_eq!(layout.hit_test(cx, cy), Some(HitId::SsdCard));

            let rx = layout.btn_refresh.x + layout.btn_refresh.w * 0.5;
            let ry = layout.btn_refresh.y + layout.btn_refresh.h * 0.5;
            assert_eq!(layout.hit_test(rx, ry), Some(HitId::BtnRefresh));

            assert!(!layout.btn_refresh.contains(qx, qy));
            assert!(!layout.ssd_quick_btn.contains(rx, ry));
        }
    }
}
