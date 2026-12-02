use std::cell::RefCell;

use windows::core::{w, Result, HRESULT};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN,
    D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_SIZE_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1Layer, ID2D1LinearGradientBrush,
    ID2D1PathGeometry, ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL, D2D1_CAP_STYLE_ROUND,
    D2D1_DASH_STYLE_SOLID, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_LAYER_OPTIONS_NONE, D2D1_LAYER_PARAMETERS, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_LINE_JOIN_ROUND, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
    D2D1_SWEEP_DIRECTION_CLOCKWISE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

use crate::core::{LogLevel, Profile};
use crate::eta::format_progress_bar_label;
use crate::i18n::{
    action_guide_content, category_label, fmt_active_tasks_badge, fmt_confirm_risk_body,
    fmt_profile_areas, fmt_tasks_toggle, fmt_version_label, profile_desc, profile_label,
    profile_tooltip_lines, state_label, tr, Language, LanguagePreference, Strings,
};
use crate::metrics::{
    HealthRuleSeverity, SystemHealthState, ThemeMode, CPU_TEMP_CRIT_C, CPU_TEMP_WARN_C,
    GPU_TEMP_CRIT_C, GPU_TEMP_WARN_C, NVME_TEMP_CRIT_C, RAM_TEMP_CRIT_C, RAM_TEMP_WARN_C,
};
use crate::ui::layout::{
    compute_profile_tooltip_layout, ease_out_cubic, estimate_wrapped_lines, measure_flyout_card,
    Layout, RectF,
};
use crate::ui::state::{
    should_show_safe_close_notice, ActionFlyoutKind, AppState, HitId, PawnIoModalStatus,
    RunVisualState, ScrollKind, UpdateCheckUiStatus, UpdateDownloadStatus,
};
use crate::ui::theme::{rgba, Palette};
use crate::APP_VERSION;

#[inline]
fn matrix_identity() -> Matrix3x2 {
    Matrix3x2 {
        M11: 1.0,
        M12: 0.0,
        M21: 0.0,
        M22: 1.0,
        M31: 0.0,
        M32: 0.0,
    }
}

#[inline]
fn matrix_rotation_around(angle_rad: f32, cx: f32, cy: f32) -> Matrix3x2 {
    let (s, c) = angle_rad.sin_cos();
    Matrix3x2 {
        M11: c,
        M12: s,
        M21: -s,
        M22: c,
        M31: cx - c * cx + s * cy,
        M32: cy - s * cx - c * cy,
    }
}

#[inline]
fn matrix_translation(dx: f32, dy: f32) -> Matrix3x2 {
    Matrix3x2 {
        M11: 1.0,
        M12: 0.0,
        M21: 0.0,
        M22: 1.0,
        M31: dx,
        M32: dy,
    }
}

#[inline]
fn matrix_scale_translate_around(scale: f32, cx: f32, cy: f32, dx: f32, dy: f32) -> Matrix3x2 {
    Matrix3x2 {
        M11: scale,
        M12: 0.0,
        M21: 0.0,
        M22: scale,
        M31: cx * (1.0 - scale) + dx,
        M32: cy * (1.0 - scale) + dy,
    }
}

#[inline]
fn lerp_color(a: D2D1_COLOR_F, b: D2D1_COLOR_F, t: f32) -> D2D1_COLOR_F {
    let k = t.clamp(0.0, 1.0);
    D2D1_COLOR_F {
        r: a.r + (b.r - a.r) * k,
        g: a.g + (b.g - a.g) * k,
        b: a.b + (b.b - a.b) * k,
        a: a.a + (b.a - a.a) * k,
    }
}

#[inline]
fn scale_alpha(mut c: D2D1_COLOR_F, factor: f32) -> D2D1_COLOR_F {
    c.a *= factor.clamp(0.0, 1.0);
    c
}

pub struct TextFormats {
    pub title: IDWriteTextFormat,
    pub version_center: IDWriteTextFormat,
    pub section: IDWriteTextFormat,
    pub body: IDWriteTextFormat,
    pub body_bold: IDWriteTextFormat,
    pub body_bold_wrap: IDWriteTextFormat,
    pub body_center: IDWriteTextFormat,
    pub body_bold_center: IDWriteTextFormat,
    pub body_wrap: IDWriteTextFormat,
    pub small: IDWriteTextFormat,
    pub small_bold: IDWriteTextFormat,
    pub small_center: IDWriteTextFormat,
    pub small_right: IDWriteTextFormat,
    pub small_wrap: IDWriteTextFormat,
    pub hw_label: IDWriteTextFormat,
    pub hw_value: IDWriteTextFormat,
    pub hw_sub: IDWriteTextFormat,
    pub micro_left: IDWriteTextFormat,
    pub micro_right: IDWriteTextFormat,
    pub mono: IDWriteTextFormat,
}

impl TextFormats {
    fn create(dw: &IDWriteFactory) -> Result<Self> {
        let ui_font = "Segoe UI Variable";
        Ok(Self {
            title: make_fmt(
                dw,
                ui_font,
                21.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?,
            version_center: make_fmt(
                dw,
                ui_font,
                11.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?,
            section: make_fmt(
                dw,
                ui_font,
                14.5,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?,
            body: make_fmt(
                dw,
                ui_font,
                13.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?,
            body_bold: make_fmt(
                dw,
                ui_font,
                13.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?,
            body_bold_wrap: make_fmt(
                dw,
                ui_font,
                12.8,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                true,
            )?,
            body_center: make_fmt(
                dw,
                ui_font,
                13.0,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?,
            body_bold_center: make_fmt(
                dw,
                ui_font,
                13.2,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?,
            body_wrap: make_fmt(
                dw,
                ui_font,
                12.3,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                true,
            )?,
            small: make_fmt(
                dw,
                ui_font,
                12.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?,
            small_bold: make_fmt(
                dw,
                ui_font,
                11.8,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?,
            small_center: make_fmt(
                dw,
                ui_font,
                12.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?,
            small_right: make_fmt(
                dw,
                ui_font,
                12.0,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?,
            small_wrap: make_fmt(
                dw,
                ui_font,
                11.8,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                true,
            )?,
            hw_label: make_fmt(
                dw,
                ui_font,
                11.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                false,
            )?,
            hw_value: make_fmt(
                dw,
                ui_font,
                16.5,
                DWRITE_FONT_WEIGHT_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                false,
            )?,
            hw_sub: make_fmt(
                dw,
                ui_font,
                11.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                false,
            )?,
            micro_left: make_fmt(
                dw,
                ui_font,
                10.2,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?,
            micro_right: make_fmt(
                dw,
                ui_font,
                10.2,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?,
            mono: make_fmt(
                dw,
                "Consolas",
                11.5,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            )?,
        })
    }
}

fn make_fmt(
    dw: &IDWriteFactory,
    family: &str,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
    h_align: DWRITE_TEXT_ALIGNMENT,
    v_align: DWRITE_PARAGRAPH_ALIGNMENT,
    wrap: bool,
) -> Result<IDWriteTextFormat> {
    let mut wide: Vec<u16> = family.encode_utf16().collect();
    wide.push(0);
    unsafe {
        let fmt = dw.CreateTextFormat(
            windows::core::PCWSTR(wide.as_ptr()),
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!(""),
        )?;
        fmt.SetTextAlignment(h_align)?;
        fmt.SetParagraphAlignment(v_align)?;
        fmt.SetWordWrapping(if wrap {
            DWRITE_WORD_WRAPPING_WRAP
        } else {
            DWRITE_WORD_WRAPPING_NO_WRAP
        })?;
        if !wrap {
            if let Ok(ellipsis) = dw.CreateEllipsisTrimmingSign(&fmt) {
                let trim = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                let _ = fmt.SetTrimming(&trim, &ellipsis);
            }
        }
        Ok(fmt)
    }
}

fn create_temp_gradient_brush(
    rt: &ID2D1HwndRenderTarget,
    pal: &Palette,
) -> Result<ID2D1LinearGradientBrush> {
    // Degradado suave continuo: normal (blanco) -> media (amarillo) -> alta (rojo)
    let stops = [
        D2D1_GRADIENT_STOP {
            position: 0.0,
            color: pal.temp_norm,
        },
        D2D1_GRADIENT_STOP {
            position: 0.46,
            color: pal.temp_norm,
        },
        D2D1_GRADIENT_STOP {
            position: 0.74,
            color: pal.temp_med,
        },
        D2D1_GRADIENT_STOP {
            position: 0.96,
            color: pal.temp_high,
        },
    ];
    let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
        startPoint: D2D_POINT_2F { x: 0.0, y: 0.0 },
        endPoint: D2D_POINT_2F { x: 100.0, y: 0.0 },
    };
    unsafe {
        let collection =
            rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
        rt.CreateLinearGradientBrush(&props, None, &collection)
    }
}

/// Contrato de visualización térmica SSD: la temperatura NVMe se muestra EXCLUSIVAMENTE
/// en la tarjeta 5 (`SALUD DEL DISCO`, índice `4`), nunca duplicada en `DISCO` (`2`).
pub const fn hw_tile_shows_ssd_temp(tile_idx: usize) -> bool {
    tile_idx == 4
}

fn build_unit_refresh_icon_geometry(d2d: &ID2D1Factory) -> Option<ID2D1PathGeometry> {
    let path = unsafe { d2d.CreatePathGeometry() }.ok()?;
    let sink = unsafe { path.Open() }.ok()?;
    let start = -0.35_f32;
    let span = 4.95_f32;
    let end_a = start + span;
    let p0 = D2D_POINT_2F {
        x: start.cos(),
        y: start.sin(),
    };
    let p1 = D2D_POINT_2F {
        x: end_a.cos(),
        y: end_a.sin(),
    };
    let arc = D2D1_ARC_SEGMENT {
        point: p1,
        size: D2D_SIZE_F {
            width: 1.0,
            height: 1.0,
        },
        rotationAngle: 0.0,
        sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
        arcSize: D2D1_ARC_SIZE_LARGE,
    };
    let wing1_a = end_a - 2.35;
    let wing2_a = end_a - 0.85;
    let arrow_len = 0.64_f32;
    let w1 = D2D_POINT_2F {
        x: p1.x + wing1_a.cos() * arrow_len,
        y: p1.y + wing1_a.sin() * arrow_len,
    };
    let w2 = D2D_POINT_2F {
        x: p1.x + wing2_a.cos() * arrow_len,
        y: p1.y + wing2_a.sin() * arrow_len,
    };
    unsafe {
        sink.BeginFigure(p0, D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddArc(&arc);
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.BeginFigure(w1, D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddLine(p1);
        sink.AddLine(w2);
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close().ok()?;
    }
    Some(path)
}

pub struct D2DRenderer {
    d2d: ID2D1Factory,
    _dwrite: IDWriteFactory,
    round_stroke: ID2D1StrokeStyle,
    refresh_icon_geo: Option<ID2D1PathGeometry>,
    rt: Option<ID2D1HwndRenderTarget>,
    brush: Option<ID2D1SolidColorBrush>,
    popup_layer: Option<ID2D1Layer>,
    temp_grad_dark: Option<ID2D1LinearGradientBrush>,
    temp_grad_light: Option<ID2D1LinearGradientBrush>,
    fmt: TextFormats,
    utf16_buf: RefCell<Vec<u16>>,
    dpi: f32,
}

impl D2DRenderer {
    pub fn new(dpi: f32) -> Result<Self> {
        let d2d: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let stroke_props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 10.0,
            dashStyle: D2D1_DASH_STYLE_SOLID,
            dashOffset: 0.0,
        };
        let round_stroke = unsafe { d2d.CreateStrokeStyle(&stroke_props, None)? };
        let refresh_icon_geo = build_unit_refresh_icon_geometry(&d2d);
        let fmt = TextFormats::create(&dwrite)?;
        Ok(Self {
            d2d,
            _dwrite: dwrite,
            round_stroke,
            refresh_icon_geo,
            rt: None,
            brush: None,
            popup_layer: None,
            temp_grad_dark: None,
            temp_grad_light: None,
            fmt,
            utf16_buf: RefCell::new(Vec::with_capacity(256)),
            dpi: dpi.max(96.0),
        })
    }

    pub fn set_dpi(&mut self, dpi: f32) {
        self.dpi = dpi.max(96.0);
        if let Some(rt) = &self.rt {
            unsafe { rt.SetDpi(self.dpi, self.dpi) };
        }
    }

    pub fn resize(&mut self, width_px: u32, height_px: u32) {
        if width_px == 0 || height_px == 0 {
            return;
        }
        if let Some(rt) = &self.rt {
            let size = D2D_SIZE_U {
                width: width_px,
                height: height_px,
            };
            let _ = unsafe { rt.Resize(&size) };
        }
    }

    fn ensure_target(&mut self, hwnd: HWND, width_px: u32, height_px: u32) -> Result<()> {
        if self.rt.is_some() && self.brush.is_some() {
            return Ok(());
        }
        let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                // D2D1_ALPHA_MODE_IGNORE garantiza superficie 100% opaca sin transparencia residual
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: self.dpi,
            dpiY: self.dpi,
            ..Default::default()
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd,
            pixelSize: D2D_SIZE_U {
                width: width_px.max(1),
                height: height_px.max(1),
            },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        let rt = unsafe { self.d2d.CreateHwndRenderTarget(&rt_props, &hwnd_props)? };
        let brush = unsafe { rt.CreateSolidColorBrush(&Palette::dark().white, None)? };
        self.popup_layer = unsafe { rt.CreateLayer(None).ok() };
        self.temp_grad_dark = create_temp_gradient_brush(&rt, &Palette::dark()).ok();
        self.temp_grad_light = create_temp_gradient_brush(&rt, &Palette::light()).ok();
        self.rt = Some(rt);
        self.brush = Some(brush);
        Ok(())
    }

    pub fn render(
        &mut self,
        hwnd: HWND,
        width_px: u32,
        height_px: u32,
        state: &AppState,
        layout: &Layout,
    ) {
        if self.ensure_target(hwnd, width_px, height_px).is_err() {
            return;
        }
        let Some(rt) = self.rt.clone() else {
            return;
        };
        let Some(brush) = self.brush.clone() else {
            return;
        };
        let temp_grad = if state.palette.is_dark {
            self.temp_grad_dark.as_ref()
        } else {
            self.temp_grad_light.as_ref()
        };

        let ctx = DrawCtx {
            d2d: &self.d2d,
            rt: &rt,
            brush: &brush,
            popup_layer: self.popup_layer.as_ref(),
            temp_grad,
            round_stroke: &self.round_stroke,
            refresh_icon_geo: self.refresh_icon_geo.as_ref(),
            fmt: &self.fmt,
            utf16_buf: &self.utf16_buf,
            pal: &state.palette,
            s: tr(state.lang()),
            state,
            layout,
        };

        unsafe {
            rt.BeginDraw();
            rt.SetTransform(&matrix_identity());
            rt.Clear(Some(&state.palette.bg));
        }

        ctx.draw_header_card();
        if state.dev_tr.is_visible() {
            ctx.draw_dev_card();
        }
        ctx.draw_profile_card();
        ctx.draw_log_card();
        ctx.draw_footer();

        // Scrollbar principal integrada con el tema
        if layout.page_scrollbar_thumb.h > 0.0 {
            ctx.draw_scrollbar(
                layout.page_scrollbar_track,
                layout.page_scrollbar_thumb,
                HitId::PageScrollThumb,
                HitId::PageScrollTrack,
                ScrollKind::Page,
            );
        }

        // Tooltips opacos Direct2D con transición suave
        if state.state_tooltip_anim > 0.01 {
            ctx.draw_state_tooltip(state.state_tooltip_anim);
        }

        if state.dropdown_tr.is_visible() {
            ctx.draw_profile_dropdown_popup(state.dropdown_tr.eased(state.profile_dropdown_open));
        }
        if state.profile_tooltip_anim > 0.01 {
            ctx.draw_profile_tooltip(state.profile_tooltip_anim);
        }
        if state.flyout_tr.is_visible() {
            ctx.draw_action_flyout(state.flyout_tr.eased(state.active_flyout.is_some()));
        }
        if state.options_tr.is_visible() {
            ctx.draw_options_modal(state.options_tr.eased(state.options_open));
        }
        if state.changelog_tr.is_visible() {
            ctx.draw_changelog_modal(state.changelog_tr.eased(state.changelog_open));
        }
        if state.pawnio_tr.is_visible() {
            ctx.draw_pawnio_modal(state.pawnio_tr.eased(state.pawnio_modal_open));
        }
        if state.update_tr.is_visible() {
            ctx.draw_update_modal(state.update_tr.eased(state.update_modal_open));
        }
        if state.confirm_tr.is_visible() {
            ctx.draw_confirm_modal(state.confirm_tr.eased(state.confirm_pending.is_some()));
        }

        let res = unsafe { rt.EndDraw(None, None) };
        if let Err(e) = res {
            if e.code() == HRESULT(D2DERR_RECREATE_TARGET.0) {
                self.rt = None;
                self.brush = None;
                self.popup_layer = None;
                self.temp_grad_dark = None;
                self.temp_grad_light = None;
            }
        }
    }
}

struct DrawCtx<'a> {
    d2d: &'a ID2D1Factory,
    rt: &'a ID2D1HwndRenderTarget,
    brush: &'a ID2D1SolidColorBrush,
    popup_layer: Option<&'a ID2D1Layer>,
    temp_grad: Option<&'a ID2D1LinearGradientBrush>,
    round_stroke: &'a ID2D1StrokeStyle,
    refresh_icon_geo: Option<&'a ID2D1PathGeometry>,
    fmt: &'a TextFormats,
    utf16_buf: &'a RefCell<Vec<u16>>,
    pal: &'a Palette,
    s: &'a Strings,
    state: &'a AppState,
    layout: &'a Layout,
}

impl<'a> DrawCtx<'a> {
    /// Empuja una capa GPU con opacidad atómica durante la transición de entrada/salida de popups.
    /// En estado abierto estable (`opacity >= 0.995`) no incurre en coste alguno.
    fn push_popup_opacity_layer(&self, bounds: RectF, opacity: f32) -> bool {
        let alpha = opacity.clamp(0.0, 1.0);
        if alpha >= 0.995 {
            return false;
        }
        let Some(layer) = self.popup_layer else {
            return false;
        };
        let params = D2D1_LAYER_PARAMETERS {
            contentBounds: bounds.expand(24.0, 24.0).to_d2d(),
            geometricMask: std::mem::ManuallyDrop::new(None),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: matrix_identity(),
            opacity: alpha,
            opacityBrush: std::mem::ManuallyDrop::new(None),
            layerOptions: D2D1_LAYER_OPTIONS_NONE,
        };
        unsafe {
            self.rt.PushLayer(&params, layer);
        }
        true
    }

    fn pop_popup_opacity_layer(&self, active: bool) {
        if active {
            unsafe {
                self.rt.PopLayer();
            }
        }
    }

    fn set_color(&self, c: D2D1_COLOR_F) {
        unsafe { self.brush.SetColor(&c) };
    }

    fn fill_rr(&self, r: RectF, radius: f32, color: D2D1_COLOR_F) {
        self.set_color(color);
        let rr = D2D1_ROUNDED_RECT {
            rect: r.to_d2d(),
            radiusX: radius,
            radiusY: radius,
        };
        unsafe { self.rt.FillRoundedRectangle(&rr, self.brush) };
    }

    fn stroke_rr(&self, r: RectF, radius: f32, color: D2D1_COLOR_F, width: f32) {
        self.set_color(color);
        let rr = D2D1_ROUNDED_RECT {
            rect: r.to_d2d(),
            radiusX: radius,
            radiusY: radius,
        };
        unsafe { self.rt.DrawRoundedRectangle(&rr, self.brush, width, None) };
    }

    fn draw_card(&self, r: RectF) {
        self.fill_rr(r, 10.0, self.pal.card);
        self.stroke_rr(r, 10.0, self.pal.border, 1.0);
    }

    /// Renderizado de texto DirectWrite reutilizando el búfer UTF-16 (cero asignaciones a 240 Hz).
    fn draw_text(&self, text: &str, r: RectF, fmt: &IDWriteTextFormat, color: D2D1_COLOR_F) {
        if r.w <= 1.0 || r.h <= 1.0 || text.is_empty() {
            return;
        }
        let mut buf = self.utf16_buf.borrow_mut();
        buf.clear();
        buf.extend(text.encode_utf16());
        self.set_color(color);
        unsafe {
            self.rt.DrawText(
                &buf,
                fmt,
                &r.to_d2d(),
                self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    fn draw_scrollbar(
        &self,
        track: RectF,
        thumb: RectF,
        thumb_hit: HitId,
        track_hit: HitId,
        kind: ScrollKind,
    ) {
        let dragging = self
            .state
            .drag_scroll
            .map(|d| d.kind == kind)
            .unwrap_or(false);
        let hover_t = self
            .state
            .hover_level(thumb_hit)
            .max(self.state.hover_level(track_hit));
        let radius = track.w * 0.5;

        if hover_t > 0.02 || dragging {
            let mut trk = self.pal.scroll_track;
            trk.a *= if dragging { 1.0 } else { hover_t };
            self.fill_rr(track, radius, trk);
        }
        let thumb_col = if dragging {
            self.pal.scroll_thumb_active
        } else {
            lerp_color(self.pal.scroll_thumb, self.pal.scroll_thumb_hover, hover_t)
        };
        self.fill_rr(thumb, radius, thumb_col);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_button(
        &self,
        id: HitId,
        r: RectF,
        text: &str,
        fill: D2D1_COLOR_F,
        hover: D2D1_COLOR_F,
        border: D2D1_COLOR_F,
        fg: D2D1_COLOR_F,
        enabled: bool,
        bold: bool,
    ) {
        let ht = if enabled {
            self.state.hover_level(id)
        } else {
            0.0
        };
        let pt = if enabled {
            self.state.press_level(id)
        } else {
            0.0
        };
        let draw_r = if pt > 0.01 {
            RectF::new(r.x, r.y + pt * 1.0, r.w, r.h)
        } else {
            r
        };
        let (bg, bd, tc) = if !enabled {
            (
                self.pal.disabled_fill,
                self.pal.border,
                self.pal.disabled_text,
            )
        } else {
            let hover_fill = lerp_color(fill, hover, ht);
            let pressed_fill = lerp_color(hover_fill, self.pal.btn_pressed, pt * 0.35);
            let bd_col = lerp_color(border, self.pal.border_strong, ht * 0.45);
            (pressed_fill, bd_col, fg)
        };
        self.fill_rr(draw_r, 8.0, bg);
        self.stroke_rr(draw_r, 8.0, bd, 1.0);
        let fmt = if bold {
            &self.fmt.body_bold_center
        } else {
            &self.fmt.body_center
        };
        self.draw_text(text, draw_r.inset(6.0, 0.0), fmt, tc);
    }

    /// Barra desplegable estilo Windows 11 Fluent 2 con indicador lateral de acento y chevron rotado.
    fn draw_toggle_bar(&self, id: HitId, r: RectF, eased_expand: f32, text: &str) {
        let e = eased_expand.clamp(0.0, 1.0);
        let ht = self.state.hover_level(id);
        let pt = self.state.press_level(id);
        let bg = lerp_color(
            lerp_color(self.pal.card_alt, self.pal.btn_hover, ht),
            self.pal.btn_pressed,
            pt * 0.45,
        );
        let bd_base = lerp_color(self.pal.border, self.pal.border_strong, ht * 0.7);
        let bd = lerp_color(bd_base, self.pal.accent, e * 0.28);
        self.fill_rr(r, 8.0, bg);
        self.stroke_rr(r, 8.0, bd, 1.0);

        // Indicador vertical lateral estilo Windows 11 Fluent 2 Expander / NavigationView
        if e > 0.04 {
            let pill_h = 18.0 * e;
            let pill_r = RectF::new(r.x + 2.0, r.y + (r.h - pill_h) * 0.5, 3.0, pill_h);
            self.fill_rr(pill_r, 1.5, scale_alpha(self.pal.accent, e));
        }

        let cx = r.x + 17.0;
        let cy = r.y + r.h * 0.5;
        let angle = e * std::f32::consts::FRAC_PI_2;
        let chev_col = lerp_color(
            lerp_color(self.pal.text_sub, self.pal.text, ht),
            self.pal.accent,
            e * 0.55,
        );
        self.draw_rotated_chevron(cx, cy, angle, chev_col);

        let tr = RectF::new(r.x + 30.0, r.y, (r.w - 38.0).max(0.0), r.h);
        self.draw_text(text, tr, &self.fmt.small_bold, self.pal.text);
    }

    fn draw_rotated_chevron(&self, cx: f32, cy: f32, angle_rad: f32, color: D2D1_COLOR_F) {
        let (sin_a, cos_a) = angle_rad.sin_cos();
        let rot = |lx: f32, ly: f32| D2D_POINT_2F {
            x: cx + lx * cos_a - ly * sin_a,
            y: cy + lx * sin_a + ly * cos_a,
        };
        let p0 = rot(-2.2, -4.0);
        let tip = rot(2.8, 0.0);
        let p2 = rot(-2.2, 4.0);
        self.set_color(color);
        unsafe {
            self.rt.DrawLine(p0, tip, self.brush, 1.8, self.round_stroke);
            self.rt.DrawLine(tip, p2, self.brush, 1.8, self.round_stroke);
        }
    }

    fn draw_checkbox_animated(&self, id: HitId, r: RectF, check_t: f32, label: &str, alpha: f32) {
        let box_sz = 18.0;
        let bx = r.x;
        let by = r.y + (r.h - box_sz) * 0.5;
        let box_r = RectF::new(bx, by, box_sz, box_sz);
        let ht = self.state.hover_level(id);
        let ct = check_t.clamp(0.0, 1.0);

        let off_fill = lerp_color(self.pal.surface_input, self.pal.btn_hover, ht);
        let fill = scale_alpha(lerp_color(off_fill, self.pal.green, ct), alpha);
        let bd = scale_alpha(lerp_color(self.pal.border_strong, self.pal.green, ct), alpha);
        self.fill_rr(box_r, 4.0, fill);
        self.stroke_rr(box_r, 4.0, bd, if ct > 0.5 { 1.0 } else { 1.2 });

        if ct > 0.05 {
            self.set_color(scale_alpha(self.pal.white, ct * alpha));
            unsafe {
                self.rt.DrawLine(
                    D2D_POINT_2F {
                        x: bx + 4.2,
                        y: by + 9.2,
                    },
                    D2D_POINT_2F {
                        x: bx + 7.6,
                        y: by + 12.8,
                    },
                    self.brush,
                    2.0,
                    self.round_stroke,
                );
                self.rt.DrawLine(
                    D2D_POINT_2F {
                        x: bx + 7.6,
                        y: by + 12.8,
                    },
                    D2D_POINT_2F {
                        x: bx + 13.8,
                        y: by + 5.2,
                    },
                    self.brush,
                    2.0,
                    self.round_stroke,
                );
            }
        }

        let lr = RectF::new(
            bx + box_sz + 10.0,
            r.y,
            (r.w - box_sz - 12.0).max(0.0),
            r.h,
        );
        self.draw_text(label, lr, &self.fmt.body, scale_alpha(self.pal.text, alpha));
    }

    fn draw_checkbox(&self, id: HitId, r: RectF, checked: bool, label: &str) {
        self.draw_checkbox_animated(id, r, if checked { 1.0 } else { 0.0 }, label, 1.0);
    }

    fn draw_refresh_icon(&self, cx: f32, cy: f32, radius: f32, color: D2D1_COLOR_F) {
        self.set_color(color);
        if let Some(geo) = self.refresh_icon_geo {
            let r = radius.max(1.0);
            let mat = Matrix3x2 {
                M11: r,
                M12: 0.0,
                M21: 0.0,
                M22: r,
                M31: cx,
                M32: cy,
            };
            unsafe {
                self.rt.SetTransform(&mat);
                self.rt
                    .DrawGeometry(geo, self.brush, 2.0 / r, self.round_stroke);
                self.rt.SetTransform(&matrix_identity());
            }
        }
    }

    /// Halo giratorio estilo Windows 11 (ProgressRing Fluent) con matriz de rotación Direct2D.
    fn draw_win11_halo_matrix(
        &self,
        cx: f32,
        cy: f32,
        radius: f32,
        phase: f32,
        color: D2D1_COLOR_F,
    ) {
        let stroke_w = if radius >= 7.0 { 2.6 } else { 2.2 };

        let track_col = if self.pal.is_dark {
            rgba(255, 255, 255, 0.16)
        } else {
            rgba(0, 0, 0, 0.14)
        };
        self.set_color(track_col);
        let ring = D2D1_ELLIPSE {
            point: D2D_POINT_2F { x: cx, y: cy },
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            self.rt.DrawEllipse(&ring, self.brush, stroke_w * 0.85, None);
        }

        let breath = (phase * 0.72).sin() * 0.5 + 0.5;
        let sweep_rad = 1.15 + 2.75 * breath;
        let rot_rad = phase * 1.65 - 0.55 * breath;

        if let Ok(path) = unsafe { self.d2d.CreatePathGeometry() } {
            if let Ok(sink) = unsafe { path.Open() } {
                let p0 = D2D_POINT_2F {
                    x: cx + radius,
                    y: cy,
                };
                let p1 = D2D_POINT_2F {
                    x: cx + sweep_rad.cos() * radius,
                    y: cy + sweep_rad.sin() * radius,
                };
                let arc = D2D1_ARC_SEGMENT {
                    point: p1,
                    size: D2D_SIZE_F {
                        width: radius,
                        height: radius,
                    },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    arcSize: if sweep_rad > std::f32::consts::PI {
                        D2D1_ARC_SIZE_LARGE
                    } else {
                        D2D1_ARC_SIZE_SMALL
                    },
                };
                unsafe {
                    sink.BeginFigure(p0, D2D1_FIGURE_BEGIN_HOLLOW);
                    sink.AddArc(&arc);
                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    if sink.Close().is_ok() {
                        let rot_mat = matrix_rotation_around(rot_rad, cx, cy);
                        self.rt.SetTransform(&rot_mat);

                        let mut glow = color;
                        glow.a = if self.pal.is_dark { 0.26 } else { 0.20 };
                        self.set_color(glow);
                        self.rt
                            .DrawGeometry(&path, self.brush, stroke_w + 2.4, self.round_stroke);

                        self.set_color(color);
                        self.rt
                            .DrawGeometry(&path, self.brush, stroke_w, self.round_stroke);

                        self.rt.SetTransform(&matrix_identity());
                    }
                }
            }
        }
    }

    fn draw_gear_icon(&self, cx: f32, cy: f32, radius: f32, color: D2D1_COLOR_F) {
        self.set_color(color);
        let teeth = 8;
        let inner_r = radius * 0.72;
        let outer_r = radius * 1.05;
        for i in 0..teeth {
            let a = (i as f32) * (std::f32::consts::TAU / teeth as f32);
            let p0 = D2D_POINT_2F {
                x: cx + a.cos() * inner_r,
                y: cy + a.sin() * inner_r,
            };
            let p1 = D2D_POINT_2F {
                x: cx + a.cos() * outer_r,
                y: cy + a.sin() * outer_r,
            };
            unsafe { self.rt.DrawLine(p0, p1, self.brush, 2.5, self.round_stroke) };
        }
        let ring = D2D1_ELLIPSE {
            point: D2D_POINT_2F { x: cx, y: cy },
            radiusX: radius * 0.64,
            radiusY: radius * 0.64,
        };
        let hole = D2D1_ELLIPSE {
            point: D2D_POINT_2F { x: cx, y: cy },
            radiusX: radius * 0.28,
            radiusY: radius * 0.28,
        };
        unsafe {
            self.rt.DrawEllipse(&ring, self.brush, 2.2, None);
            self.rt.DrawEllipse(&hole, self.brush, 1.5, None);
        }
    }

    fn draw_icon_square_button(&self, id: HitId, r: RectF, active: bool) {
        let ht = self.state.hover_level(id);
        let pt = self.state.press_level(id);
        let draw_r = RectF::new(r.x, r.y + pt * 0.8, r.w, r.h);
        let base_fill = if active {
            lerp_color(self.pal.btn_fill, self.pal.btn_hover, 0.75)
        } else {
            lerp_color(self.pal.btn_fill, self.pal.btn_hover, ht)
        };
        let fill = lerp_color(base_fill, self.pal.btn_pressed, pt * 0.65);
        let border = if active {
            self.pal.accent
        } else {
            lerp_color(self.pal.border, self.pal.border_strong, ht)
        };
        self.fill_rr(draw_r, 8.0, fill);
        self.stroke_rr(draw_r, 8.0, border, 1.0);
    }

    /// Botón accionable aislado de tres puntos verticales (`⋮`) para abrir pasos recomendados.
    fn draw_three_dots_button(&self, id: HitId, r: RectF, accent: D2D1_COLOR_F, active: bool) {
        if r.w <= 1.0 || r.h <= 1.0 {
            return;
        }
        let ht = self.state.hover_level(id);
        let pt = self.state.press_level(id);
        let draw_r = RectF::new(r.x, r.y + pt * 0.6, r.w, r.h);
        let base_fill = if active {
            lerp_color(self.pal.btn_fill, self.pal.btn_hover, 0.80)
        } else {
            lerp_color(self.pal.btn_fill, self.pal.btn_hover, ht)
        };
        let fill = lerp_color(base_fill, self.pal.btn_pressed, pt * 0.60);
        let border = if active {
            accent
        } else {
            lerp_color(self.pal.border, accent, 0.35 + ht * 0.65)
        };
        self.fill_rr(draw_r, 6.0, fill);
        self.stroke_rr(draw_r, 6.0, border, 1.0);

        let cx = draw_r.x + draw_r.w * 0.5;
        let cy = draw_r.y + draw_r.h * 0.5;
        let dot_col = lerp_color(accent, self.pal.text, ht * 0.25);
        self.set_color(dot_col);
        for dy in [-4.5_f32, 0.0, 4.5] {
            unsafe {
                self.rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx, y: cy + dy },
                        radiusX: 1.6,
                        radiusY: 1.6,
                    },
                    self.brush,
                );
            }
        }
    }

    fn temp_badge_color(&self, temp_c: Option<i32>, warn_c: i32, crit_c: i32) -> D2D1_COLOR_F {
        match temp_c {
            Some(c) if c >= crit_c => self.pal.red_soft,
            Some(c) if c >= warn_c => self.pal.amber_soft,
            Some(_) => self.pal.text_sub,
            None => self.pal.text_muted,
        }
    }

    fn draw_header_card(&self) {
        let l = self.layout;
        self.draw_card(l.header_card);

        // Título limpio (versión mostrada dentro del menú Opciones)
        self.draw_text(self.s.app_title, l.title_rect, &self.fmt.title, self.pal.text);

        // Pastilla formalizada de estado del sistema con transición suave de color (semáforo)
        let pill_ht = self.state.hover_level(HitId::StatePill);
        self.fill_rr(l.state_pill_rect, 13.0, self.state.pill_bg_color);
        self.stroke_rr(
            l.state_pill_rect,
            13.0,
            self.state.pill_bd_color,
            1.0 + pill_ht * 0.6,
        );
        self.draw_text(
            state_label(self.state.lang(), self.state.health_state),
            l.state_pill_rect,
            &self.fmt.small_center,
            self.state.pill_fg_color,
        );

        // Botón `⋮` junto a la pastilla cuando el estado no es Óptimo
        if self.state.has_health_menu() && l.health_menu_btn.w > 0.0 {
            self.draw_three_dots_button(
                HitId::HealthActionMenu,
                l.health_menu_btn,
                self.state.pill_fg_color,
                self.state.active_flyout == Some(ActionFlyoutKind::Health),
            );
        }

        // Botón general Refrescar (estado y halo 100 % independientes del botón de disco)
        let refresh_spinning = self.state.is_refresh_spinning();
        self.draw_icon_square_button(HitId::BtnRefresh, l.btn_refresh, refresh_spinning);
        let r_pt = self.state.press_level(HitId::BtnRefresh);
        let r_cx = l.btn_refresh.x + l.btn_refresh.w * 0.5;
        let r_cy = l.btn_refresh.y + l.btn_refresh.h * 0.5 + r_pt * 0.8;
        let halo_col = if self.pal.is_dark {
            self.pal.accent
        } else {
            self.pal.status_blue
        };
        if refresh_spinning {
            self.draw_win11_halo_matrix(r_cx, r_cy, 8.8, self.state.refresh_spin_phase, halo_col);
        } else {
            self.draw_refresh_icon(r_cx, r_cy, 8.2, self.pal.text);
        }

        self.draw_icon_square_button(HitId::BtnOptions, l.btn_options, self.state.options_open);
        let o_pt = self.state.press_level(HitId::BtnOptions);
        self.draw_gear_icon(
            l.btn_options.x + l.btn_options.w * 0.5,
            l.btn_options.y + l.btn_options.h * 0.5 + o_pt * 0.8,
            8.6,
            if self.state.options_open {
                self.pal.accent
            } else {
                self.pal.text
            },
        );
        if self.state.update_badge_pending {
            // Punto sutil de acento Fluent junto al engranaje cuando hay actualización pendiente
            self.set_color(self.pal.accent);
            unsafe {
                self.rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: l.btn_options.right() - 7.0,
                            y: l.btn_options.y + 7.0 + o_pt * 0.8,
                        },
                        radiusX: 3.6,
                        radiusY: 3.6,
                    },
                    self.brush,
                );
            }
        }

        // Título del apartado "Información del sistema" con indicador Fluent 2 y regla separadora sutil
        let sh = l.sysinfo_header;
        self.fill_rr(
            RectF::new(sh.x, sh.y + 4.0, 3.0, 12.0),
            1.5,
            self.pal.accent,
        );
        let title_est_w =
            ((self.s.sysinfo_section_title.chars().count() as f32) * 6.8 + 14.0).min(sh.w - 20.0);
        self.draw_text(
            self.s.sysinfo_section_title,
            RectF::new(sh.x + 9.0, sh.y, title_est_w, sh.h),
            &self.fmt.small_bold,
            self.pal.accent,
        );
        let line_x = sh.x + 9.0 + title_est_w + 6.0;
        if line_x < sh.right() - 8.0 {
            let line_y = sh.y + sh.h * 0.5;
            self.set_color(scale_alpha(self.pal.border_strong, 0.45));
            unsafe {
                self.rt.DrawLine(
                    D2D_POINT_2F { x: line_x, y: line_y },
                    D2D_POINT_2F {
                        x: sh.right(),
                        y: line_y,
                    },
                    self.brush,
                    1.0,
                    None,
                );
            }
        }

        // 5 Monitores de hardware con doble barra etiquetada a 240 Hz:
        // (1) Uso/Actividad/Salud en tiempo real + (2) Temperatura enlazada al sensor con degradado blanco->amarillo->rojo
        let t = &self.state.telemetry;

        // 1. CPU (Uso + Temperatura PawnIO)
        let cpu_disp = self.state.cpu_display_pct();
        let (cpu_val, cpu_frac) = match t.cpu_pct {
            Some(_) => (format!("{:.0}%", cpu_disp.round()), cpu_disp / 100.0),
            None => (self.s.nd.to_string(), 0.0),
        };
        let cpu_temp_col = self.temp_badge_color(t.cpu_temp_c, CPU_TEMP_WARN_C, CPU_TEMP_CRIT_C);
        let cpu_temp_txt = t
            .cpu_temp_c
            .map(|c| format!("{c} °C"))
            .unwrap_or_else(|| self.s.nd.to_string());
        let cpu_alert = self.state.has_cpu_temp_alert() && l.cpu_warn_btn.w > 0.0;
        self.draw_hw_tile(
            l.hw_tiles[0],
            Some(HitId::HwTile(0)),
            self.s.hw_cpu,
            &cpu_val,
            &t.cpu_model,
            self.s.bar_usage,
            cpu_frac,
            self.metric_color_smooth(cpu_disp, 75.0, 90.0),
            None,
            &cpu_temp_txt,
            self.state.cpu_temp_norm_01(),
            t.cpu_temp_c.is_some(),
            true,
            if cpu_alert { 32.0 } else { 12.0 },
        );
        if cpu_alert {
            self.draw_three_dots_button(
                HitId::CpuTempWarnMenu,
                l.cpu_warn_btn,
                cpu_temp_col,
                self.state.active_flyout == Some(ActionFlyoutKind::CpuTemp),
            );
        }

        // 2. RAM (Uso + Temperatura máxima entre DIMMs SMBus vía PawnIO con índice base 1: DIMM 1..N)
        let ram_disp = self.state.ram_display_pct();
        let (ram_val, ram_frac) = match t.ram_pct {
            Some(_) => (format!("{:.0}%", ram_disp.round()), ram_disp / 100.0),
            None => (self.s.nd.to_string(), 0.0),
        };
        let ram_sub = if t.ram_total_gb > 0.1 {
            format!("{:.1} / {:.0} GB", t.ram_used_gb, t.ram_total_gb)
        } else {
            self.s.nd.to_string()
        };
        let ram_temp_col =
            self.temp_badge_color(t.ram_temp_avg_c, RAM_TEMP_WARN_C, RAM_TEMP_CRIT_C);
        let ram_temp_txt = t
            .ram_temp_avg_c
            .map(|c| format!("{c} °C"))
            .unwrap_or_else(|| self.s.nd.to_string());
        let ram_temp_lbl = t
            .ram_temp_max_dimm
            .filter(|_| t.ram_temp_avg_c.is_some())
            .map(|d| format!("{} · DIMM {d}", self.s.bar_temp_short));
        let ram_alert = self.state.has_ram_temp_alert() && l.ram_warn_btn.w > 0.0;
        self.draw_hw_tile(
            l.hw_tiles[1],
            Some(HitId::HwTile(1)),
            self.s.hw_ram,
            &ram_val,
            &ram_sub,
            self.s.bar_usage,
            ram_frac,
            self.metric_color_smooth(ram_disp, 80.0, 92.0),
            ram_temp_lbl.as_deref(),
            &ram_temp_txt,
            self.state.ram_temp_norm_01(),
            t.ram_temp_avg_c.is_some(),
            true,
            if ram_alert { 32.0 } else { 12.0 },
        );
        if ram_alert {
            self.draw_three_dots_button(
                HitId::RamTempWarnMenu,
                l.ram_warn_btn,
                ram_temp_col,
                self.state.active_flyout == Some(ActionFlyoutKind::RamTemp),
            );
        }

        // 3. Disco I/O (Solo Actividad; la temperatura NVMe vive únicamente en Salud del disco)
        let disk_disp = self.state.disk_display_pct();
        let (disk_val, disk_frac) = match t.disk_active_pct {
            Some(_) => (format!("{:.0}%", disk_disp.round()), disk_disp / 100.0),
            None => (self.s.nd.to_string(), 0.0),
        };
        // 3. GPU (Uso PDH real + Temperatura real NVML/ADL)
        let gpu_disp = self.state.gpu_display_pct();
        let (gpu_val, gpu_frac) = match t.gpu_usage_pct {
            Some(_) => (format!("{:.0}%", gpu_disp.round()), gpu_disp / 100.0),
            None => (self.s.nd.to_string(), 0.0),
        };
        let gpu_sub = if t.gpu_vram_gb > 0.1 {
            format!("{} · {:.0} GB", t.gpu_short_name, t.gpu_vram_gb.round())
        } else {
            t.gpu_short_name.clone()
        };
        let gpu_temp_col = self.temp_badge_color(t.gpu_temp_c, GPU_TEMP_WARN_C, GPU_TEMP_CRIT_C);
        let gpu_temp_txt = t
            .gpu_temp_c
            .map(|c| format!("{c} °C"))
            .unwrap_or_else(|| self.s.nd.to_string());
        let gpu_alert = self.state.has_gpu_temp_alert() && l.gpu_warn_btn.w > 0.0;
        self.draw_hw_tile(
            l.hw_tiles[2],
            Some(HitId::HwTile(2)),
            self.s.hw_gpu,
            &gpu_val,
            &gpu_sub,
            self.s.bar_usage,
            gpu_frac,
            self.metric_color_smooth(gpu_disp, 82.0, 95.0),
            None,
            &gpu_temp_txt,
            self.state.gpu_temp_norm_01(),
            t.gpu_temp_c.is_some(),
            true,
            if gpu_alert { 32.0 } else { 12.0 },
        );
        if gpu_alert {
            self.draw_three_dots_button(
                HitId::GpuTempWarnMenu,
                l.gpu_warn_btn,
                gpu_temp_col,
                self.state.active_flyout == Some(ActionFlyoutKind::GpuTemp),
            );
        }

        // 4. DISCO (Actividad IOCTL física, justo al lado de SALUD DEL DISCO; sin temperatura SSD duplicada)
        let disk_sub = if t.disk_model_label.is_empty() {
            self.s.hw_disk_fallback
        } else {
            t.disk_model_label.as_str()
        };
        let ssd_temp_txt = t
            .ssd_temp_c
            .filter(|&c| c > 0)
            .map(|c| format!("{c} °C"))
            .unwrap_or_else(|| self.s.nd.to_string());
        let ssd_has_temp = t.ssd_temp_c.map(|c| c > 0).unwrap_or(false);
        self.draw_hw_tile(
            l.hw_tiles[3],
            Some(HitId::HwTile(3)),
            self.s.hw_disk,
            &disk_val,
            disk_sub,
            self.s.bar_activity,
            disk_frac,
            self.pal.accent,
            None,
            "",
            0.0,
            false,
            hw_tile_shows_ssd_temp(3),
            12.0,
        );

        // 5. Salud del disco (Salud SMART + Temperatura NVMe degradada + botones aislados `↻` y `⋮`)
        let ssd_r = l.hw_tiles[4];
        let ssd_spinning = self.state.is_ssd_spinning();
        let ssd_alert = self.state.has_ssd_alert() && l.ssd_alert_btn.w > 0.0;
        self.fill_rr(ssd_r, 8.0, self.pal.card_alt);
        self.stroke_rr(ssd_r, 8.0, self.pal.border, 1.0);

        let ssd_disp = self.state.ssd_display_pct();
        let (ssd_val_txt, ssd_bar_col, ssd_frac) = match t.ssd_health_pct {
            Some(pct) => {
                let col = if pct >= 80 {
                    self.pal.green_soft
                } else if pct >= 50 {
                    self.pal.amber
                } else {
                    self.pal.red
                };
                (format!("{pct}%"), col, (ssd_disp / 100.0).clamp(0.0, 1.0))
            }
            None => (self.s.nd.to_string(), self.pal.text_muted, 0.0),
        };
        let ssd_sub = if ssd_spinning {
            self.s.hw_smart_reading
        } else {
            self.s.hw_smart_label
        };
        let ssd_hdr_reserve = if ssd_alert { 72.0 } else { 46.0 };

        self.draw_text(
            self.s.hw_disk_health,
            RectF::new(
                ssd_r.x + 12.0,
                ssd_r.y + 7.0,
                (ssd_r.w - ssd_hdr_reserve).max(32.0),
                15.0,
            ),
            &self.fmt.hw_label,
            self.pal.text_sub,
        );
        self.draw_text(
            &ssd_val_txt,
            RectF::new(
                ssd_r.x + 12.0,
                ssd_r.y + 22.0,
                (ssd_r.w - ssd_hdr_reserve).max(32.0),
                21.0,
            ),
            &self.fmt.hw_value,
            ssd_bar_col,
        );
        self.draw_text(
            ssd_sub,
            RectF::new(ssd_r.x + 12.0, ssd_r.y + 44.0, ssd_r.w - 24.0, 14.0),
            &self.fmt.hw_sub,
            self.pal.text_muted,
        );

        // Barra 1: Salud SMART etiquetada
        let bar_w = (ssd_r.w - 24.0).max(20.0);
        let ssd_lbl1_y = ssd_r.y + 61.0;
        self.draw_text(
            self.s.bar_health,
            RectF::new(ssd_r.x + 12.0, ssd_lbl1_y, bar_w * 0.62, 13.0),
            &self.fmt.micro_left,
            self.pal.text_sub,
        );
        self.draw_text(
            &ssd_val_txt,
            RectF::new(
                ssd_r.x + 12.0 + bar_w * 0.50,
                ssd_lbl1_y,
                bar_w * 0.50,
                13.0,
            ),
            &self.fmt.micro_right,
            ssd_bar_col,
        );
        let bar1_r = RectF::new(ssd_r.x + 12.0, ssd_r.y + 76.0, bar_w, 5.0);
        self.fill_rr(bar1_r, 2.5, self.pal.surface_input);
        if ssd_frac >= 0.005 {
            let fill_w = bar1_r.w * ssd_frac;
            if fill_w >= 2.0 {
                self.fill_rr(
                    RectF::new(bar1_r.x, bar1_r.y, fill_w, bar1_r.h),
                    2.5,
                    ssd_bar_col,
                );
            }
        }

        // Barra 2: Temperatura NVMe etiquetada con degradado blanco -> amarillo -> rojo
        let ssd_temp_norm = self.state.ssd_temp_norm_01();
        let ssd_temp_lbl = if ssd_r.w >= 152.0 {
            self.s.bar_temp
        } else {
            self.s.bar_temp_short
        };
        let ssd_lbl2_y = ssd_r.y + 85.0;
        self.draw_text(
            ssd_temp_lbl,
            RectF::new(ssd_r.x + 12.0, ssd_lbl2_y, bar_w * 0.62, 13.0),
            &self.fmt.micro_left,
            self.pal.text_sub,
        );
        self.draw_text(
            &ssd_temp_txt,
            RectF::new(
                ssd_r.x + 12.0 + bar_w * 0.50,
                ssd_lbl2_y,
                bar_w * 0.50,
                13.0,
            ),
            &self.fmt.micro_right,
            self.temp_text_color(ssd_temp_norm, ssd_has_temp),
        );
        let bar2_r = RectF::new(ssd_r.x + 12.0, ssd_r.y + 100.0, bar_w, 5.0);
        self.draw_temp_gradient_bar(bar2_r, ssd_temp_norm, ssd_has_temp);

        if ssd_alert {
            let ssd_alert_col = if self.state.metrics.ssd_critical_warning != 0
                || self.state.metrics.ssd_media_errors > 0
                || (self.state.metrics.ssd_health_pct >= 0 && self.state.metrics.ssd_health_pct < 50)
                || t.ssd_temp_c.map(|c| c >= NVME_TEMP_CRIT_C).unwrap_or(false)
            {
                self.pal.red_soft
            } else {
                self.pal.amber_soft
            };
            self.draw_three_dots_button(
                HitId::SsdAlertMenu,
                l.ssd_alert_btn,
                ssd_alert_col,
                self.state.active_flyout == Some(ActionFlyoutKind::SsdAlert),
            );
        }

        // Botón rápido actualizar disco: resaltado y halo 100 % aislados exclusivamente a este control
        let q_hover = self.state.hover_level(HitId::SsdQuickCheck);
        let q_press = self.state.press_level(HitId::SsdQuickCheck);
        let q_rect = RectF::new(
            l.ssd_quick_btn.x,
            l.ssd_quick_btn.y + q_press * 0.6,
            l.ssd_quick_btn.w,
            l.ssd_quick_btn.h,
        );
        let q_base = if ssd_spinning {
            lerp_color(self.pal.btn_fill, self.pal.btn_hover, 0.75)
        } else {
            lerp_color(self.pal.btn_fill, self.pal.btn_hover, q_hover)
        };
        let q_fill = lerp_color(q_base, self.pal.btn_pressed, q_press * 0.65);
        let q_border = if ssd_spinning {
            halo_col
        } else {
            lerp_color(self.pal.border, self.pal.accent, q_hover)
        };
        self.fill_rr(q_rect, 6.0, q_fill);
        self.stroke_rr(q_rect, 6.0, q_border, 1.0);
        let q_cx = q_rect.x + q_rect.w * 0.5;
        let q_cy = q_rect.y + q_rect.h * 0.5;
        if ssd_spinning {
            self.draw_win11_halo_matrix(q_cx, q_cy, 6.3, self.state.ssd_spin_phase, halo_col);
        } else {
            self.draw_refresh_icon(q_cx, q_cy, 5.8, self.pal.text);
        }

        // Barra desplegable de Especificaciones del sistema (Windows 11 Fluent 2 Motion)
        let specs_e = self.state.specs_tr.eased(self.state.specs_expanded);
        self.draw_toggle_bar(
            HitId::ToggleSpecs,
            l.btn_toggle_specs,
            specs_e,
            self.s.toggle_specs,
        );

        if self.state.specs_tr.is_visible() && l.specs_panel.h > 4.0 {
            let e = specs_e;
            let sp = l.specs_panel;
            self.fill_rr(sp, 8.0, self.pal.surface_input);
            self.stroke_rr(sp, 8.0, self.pal.border, 1.0);
            unsafe {
                self.rt.PushAxisAlignedClip(
                    &sp.inset(2.0, 2.0).to_d2d(),
                    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                );
            }
            let content_alpha = ((e - 0.14) / 0.86).clamp(0.0, 1.0);
            let slide_y = -(1.0 - e) * 10.0;
            let lines = [
                (self.s.spec_os, self.state.specs.os_line.as_str()),
                (self.s.spec_cpu, self.state.specs.cpu_line.as_str()),
                (self.s.spec_gpu, self.state.specs.gpu_line.as_str()),
                (self.s.spec_ram_mobo, self.state.specs.ram_mobo_line.as_str()),
                (self.s.spec_disks, self.state.specs.storage_line.as_str()),
                (
                    self.s.spec_system,
                    self.state.specs.firmware_reboot_line.as_str(),
                ),
                (self.s.spec_smart, self.state.specs.smart_line.as_str()),
            ];
            for (idx, (k, v)) in lines.iter().enumerate() {
                let ry = sp.y + 8.0 + slide_y + (idx as f32) * 20.5;
                self.draw_text(
                    k,
                    RectF::new(sp.x + 12.0, ry, 86.0, 20.0),
                    &self.fmt.small_bold,
                    scale_alpha(self.pal.accent, content_alpha),
                );
                self.draw_text(
                    v,
                    RectF::new(sp.x + 100.0, ry, (sp.w - 112.0).max(10.0), 20.0),
                    &self.fmt.small,
                    scale_alpha(self.pal.text, content_alpha),
                );
            }
            unsafe { self.rt.PopAxisAlignedClip() };
        }
    }

    /// Transición suave continua verde -> ámbar -> rojo para barras de rendimiento a 240 Hz.
    fn metric_color_smooth(&self, pct: f32, warn_at: f32, crit_at: f32) -> D2D1_COLOR_F {
        let warn_start = (warn_at - 8.0).max(0.0);
        let crit_start = (crit_at - 6.0).max(warn_at);
        if pct <= warn_start {
            self.pal.green_soft
        } else if pct < warn_at {
            let t = (pct - warn_start) / (warn_at - warn_start).max(1.0);
            lerp_color(self.pal.green_soft, self.pal.amber, t)
        } else if pct < crit_start {
            self.pal.amber
        } else if pct < crit_at {
            let t = (pct - crit_start) / (crit_at - crit_start).max(1.0);
            lerp_color(self.pal.amber, self.pal.red, t)
        } else {
            self.pal.red
        }
    }

    /// Color legible para la lectura numérica °C sincronizado con las bandas normal -> media -> alta.
    fn temp_text_color(&self, norm_01: f32, has_temp: bool) -> D2D1_COLOR_F {
        if !has_temp {
            return self.pal.text_muted;
        }
        let normal_txt = if self.pal.is_dark {
            self.pal.temp_norm
        } else {
            self.pal.text
        };
        let med_txt = if self.pal.is_dark {
            self.pal.temp_med
        } else {
            self.pal.amber
        };
        let high_txt = if self.pal.is_dark {
            self.pal.red_soft
        } else {
            self.pal.red
        };
        let n = norm_01.clamp(0.0, 1.0);
        if n <= 0.46 {
            normal_txt
        } else if n <= 0.74 {
            let t = (n - 0.46) / (0.74 - 0.46);
            lerp_color(normal_txt, med_txt, t)
        } else {
            let t = ((n - 0.74) / (0.96 - 0.74)).clamp(0.0, 1.0);
            lerp_color(med_txt, high_txt, t)
        }
    }

    /// Barra de temperatura Direct2D con degradado suave acelerado por GPU:
    /// normal (blanco) -> temperatura media (amarillo) -> temperatura alta (rojo).
    fn draw_temp_gradient_bar(&self, bar_r: RectF, norm_01: f32, has_temp: bool) {
        let radius = bar_r.h * 0.5;
        self.fill_rr(bar_r, radius, self.pal.temp_track);
        if !self.pal.is_dark {
            self.stroke_rr(bar_r, radius, rgba(112, 122, 138, 0.40), 0.7);
        }
        if !has_temp {
            return;
        }
        let f = norm_01.clamp(0.0, 1.0);
        if f < 0.005 {
            return;
        }
        let fill_w = (bar_r.w * f).max(2.5).min(bar_r.w);
        let fill_r = RectF::new(bar_r.x, bar_r.y, fill_w, bar_r.h);
        if let Some(grad) = self.temp_grad {
            unsafe {
                grad.SetStartPoint(D2D_POINT_2F {
                    x: bar_r.x,
                    y: bar_r.y,
                });
                grad.SetEndPoint(D2D_POINT_2F {
                    x: bar_r.right(),
                    y: bar_r.y,
                });
                let rr = D2D1_ROUNDED_RECT {
                    rect: fill_r.to_d2d(),
                    radiusX: radius,
                    radiusY: radius,
                };
                self.rt.FillRoundedRectangle(&rr, grad);
            }
        } else {
            let fallback = if f <= 0.46 {
                self.pal.temp_norm
            } else if f <= 0.74 {
                lerp_color(self.pal.temp_norm, self.pal.temp_med, (f - 0.46) / 0.28)
            } else {
                lerp_color(
                    self.pal.temp_med,
                    self.pal.temp_high,
                    ((f - 0.74) / 0.22).clamp(0.0, 1.0),
                )
            };
            self.fill_rr(fill_r, radius, fallback);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_hw_tile(
        &self,
        r: RectF,
        tile_hit: Option<HitId>,
        title: &str,
        value: &str,
        sub: &str,
        usage_label: &str,
        frac: f32,
        accent: D2D1_COLOR_F,
        temp_label_override: Option<&str>,
        temp_text: &str,
        temp_norm_01: f32,
        has_temp: bool,
        show_temp_bar: bool,
        right_reserve: f32,
    ) {
        let ht = tile_hit.map(|id| self.state.hover_level(id)).unwrap_or(0.0);
        let bg = lerp_color(self.pal.card_alt, self.pal.btn_fill, ht * 0.35);
        let bd = lerp_color(self.pal.border, self.pal.border_strong, ht * 0.75);
        self.fill_rr(r, 8.0, bg);
        self.stroke_rr(r, 8.0, bd, 1.0);

        let title_w = (r.w - 12.0 - right_reserve).max(32.0);
        self.draw_text(
            title,
            RectF::new(r.x + 12.0, r.y + 7.0, title_w, 15.0),
            &self.fmt.hw_label,
            self.pal.text_sub,
        );
        self.draw_text(
            value,
            RectF::new(
                r.x + 12.0,
                r.y + 22.0,
                (r.w - 12.0 - right_reserve).max(40.0),
                21.0,
            ),
            &self.fmt.hw_value,
            self.pal.text,
        );
        self.draw_text(
            sub,
            RectF::new(r.x + 12.0, r.y + 44.0, r.w - 24.0, 14.0),
            &self.fmt.hw_sub,
            self.pal.text_muted,
        );

        let bar_w = (r.w - 24.0).max(20.0);

        // Barra 1: Uso / Actividad en tiempo real (claramente etiquetada)
        let (lbl1_y, bar1_y) = if show_temp_bar {
            (r.y + 61.0, r.y + 76.0)
        } else {
            (r.y + 72.0, r.y + 88.0)
        };
        self.draw_text(
            usage_label,
            RectF::new(r.x + 12.0, lbl1_y, bar_w * 0.62, 13.0),
            &self.fmt.micro_left,
            self.pal.text_sub,
        );
        self.draw_text(
            value,
            RectF::new(r.x + 12.0 + bar_w * 0.50, lbl1_y, bar_w * 0.50, 13.0),
            &self.fmt.micro_right,
            self.pal.text,
        );
        let bar1_r = RectF::new(r.x + 12.0, bar1_y, bar_w, 5.0);
        self.fill_rr(bar1_r, 2.5, self.pal.surface_input);

        // Regla estricta: si < 0.5 % la barra queda completamente vacía/oscura sin pastilla residual
        let f = frac.clamp(0.0, 1.0);
        if f >= 0.005 {
            let fill_w = bar1_r.w * f;
            if fill_w >= 2.0 {
                self.fill_rr(
                    RectF::new(bar1_r.x, bar1_r.y, fill_w, bar1_r.h),
                    2.5,
                    accent,
                );
            }
        }

        if show_temp_bar {
            // Barra 2: Temperatura enlazada al sensor con degradado suave blanco -> amarillo -> rojo
            let default_lbl = if r.w >= 152.0 {
                self.s.bar_temp
            } else {
                self.s.bar_temp_short
            };
            let temp_lbl = temp_label_override.unwrap_or(default_lbl);
            let lbl2_y = r.y + 85.0;
            let val_w = 46.0_f32.min(bar_w * 0.44);
            let lbl_w = (bar_w - val_w - 4.0).max(36.0);
            self.draw_text(
                temp_lbl,
                RectF::new(r.x + 12.0, lbl2_y, lbl_w, 13.0),
                &self.fmt.micro_left,
                self.pal.text_sub,
            );
            self.draw_text(
                temp_text,
                RectF::new(r.x + 12.0 + bar_w - val_w, lbl2_y, val_w, 13.0),
                &self.fmt.micro_right,
                self.temp_text_color(temp_norm_01, has_temp),
            );
            let bar2_r = RectF::new(r.x + 12.0, r.y + 100.0, bar_w, 5.0);
            self.draw_temp_gradient_bar(bar2_r, temp_norm_01, has_temp);
        }
    }

    /// Tooltip Direct2D 100 % opaco al pasar el cursor sobre la pastilla de estado (ajuste multilínea sin recortes).
    fn draw_state_tooltip(&self, anim: f32) {
        let e = ease_out_cubic(anim);
        let l = self.layout;
        let reasons: Vec<&str> = if self.state.health_reasons.is_empty() {
            vec![self.s.tooltip_all_normal]
        } else {
            self.state
                .health_reasons
                .iter()
                .map(String::as_str)
                .collect()
        };

        let tip_w = 460.0_f32.min(l.viewport_w - 32.0);
        let text_w = (tip_w - 24.0).max(120.0);
        let wrapped_rows: Vec<(String, f32)> = reasons
            .iter()
            .map(|r| {
                let line = format!("• {r}");
                let n = estimate_wrapped_lines(&line, text_w, 6.4);
                let h = (n as f32) * 17.5 + 3.0;
                (line, h)
            })
            .collect();
        let rows_total_h: f32 = wrapped_rows.iter().map(|(_, h)| *h).sum();
        let tip_h = (40.0 + rows_total_h + 10.0).min(l.viewport_h - 24.0);
        let mut tip_x = l.state_pill_rect.x;
        if tip_x + tip_w > l.viewport_w - 16.0 {
            tip_x = (l.viewport_w - tip_w - 16.0).max(16.0);
        }
        let max_y = (l.viewport_h - tip_h - 8.0).max(8.0);
        let tip_y = (l.state_pill_rect.bottom() + 8.0).clamp(8.0, max_y);
        let slide = -(1.0 - e) * 6.0;
        let tip_r = RectF::new(tip_x, tip_y + slide, tip_w, tip_h);

        let accent = match self.state.health_state {
            SystemHealthState::Optimo => self.pal.green_soft,
            SystemHealthState::Advertencia => self.pal.amber_soft,
            SystemHealthState::NoOptimo => self.pal.orange_soft,
            SystemHealthState::Critico => self.pal.red_soft,
        };

        self.fill_rr(tip_r, 8.0, scale_alpha(self.pal.tooltip_bg, e));
        self.stroke_rr(tip_r, 8.0, scale_alpha(accent, e), 1.2);

        let hdr = format!(
            "{}: {} ({}/100)",
            self.s.tooltip_state_prefix,
            state_label(self.state.lang(), self.state.health_state),
            self.state.health_score
        );
        self.draw_text(
            &hdr,
            RectF::new(tip_r.x + 12.0, tip_r.y + 10.0, text_w, 22.0),
            &self.fmt.small_bold,
            scale_alpha(accent, e),
        );

        let mut ry = tip_r.y + 36.0;
        for (line, rh) in &wrapped_rows {
            if ry + 14.0 > tip_r.bottom() - 4.0 {
                break;
            }
            let avail_h = (*rh).min((tip_r.bottom() - 4.0 - ry).max(16.0));
            self.draw_text(
                line,
                RectF::new(tip_r.x + 12.0, ry, text_w, avail_h),
                &self.fmt.small_wrap,
                scale_alpha(self.pal.text, e),
            );
            ry += *rh;
        }
    }

    /// Tooltip Direct2D opaco con el desglose exacto del perfil seleccionado/previsualizado,
    /// siempre posicionado al lado derecho del selector/desplegable (jamás debajo ni solapado).
    fn draw_profile_tooltip(&self, anim: f32) {
        let e = ease_out_cubic(anim);
        let l = self.layout;
        let lang = self.state.lang();
        let prof = self.state.tooltip_profile_preview;
        let bullets = profile_tooltip_lines(lang, prof);

        let hdr = format!(
            "{}: {}",
            self.s.profile_tooltip_hdr,
            profile_label(lang, prof)
        );
        let tip = compute_profile_tooltip_layout(l, self.state.profile_dropdown_open, &hdr, bullets);
        let slide_x = -(1.0 - e) * 6.0;
        let tip_r = RectF::new(tip.rect.x + slide_x, tip.rect.y, tip.rect.w, tip.rect.h);

        let accent = match prof {
            Profile::Basico => self.pal.green_soft,
            Profile::Estandar => self.pal.accent,
            Profile::Profundo => self.pal.amber_soft,
        };

        self.fill_rr(tip_r, 8.0, scale_alpha(self.pal.tooltip_bg, e));
        self.stroke_rr(tip_r, 8.0, scale_alpha(accent, e), 1.2);

        let inner_w = (tip_r.w - 24.0).max(80.0);
        self.draw_text(
            &hdr,
            RectF::new(tip_r.x + 12.0, tip_r.y + 10.0, inner_w, tip.hdr_h),
            &self.fmt.body_bold_wrap,
            scale_alpha(accent, e),
        );

        let mut ry = tip_r.y + 10.0 + tip.hdr_h + 6.0;
        for (i, bullet) in bullets.iter().enumerate() {
            let bh = tip.bullet_heights.get(i).copied().unwrap_or(19.5);
            if ry + 14.0 > tip_r.bottom() - 4.0 {
                break;
            }
            let line = format!("• {bullet}");
            let draw_h = bh.min((tip_r.bottom() - 6.0 - ry).max(14.0));
            self.draw_text(
                &line,
                RectF::new(tip_r.x + 12.0, ry, inner_w, draw_h),
                &self.fmt.small_wrap,
                scale_alpha(self.pal.text, e),
            );
            ry += bh;
        }
    }

    fn draw_dev_card(&self) {
        let l = self.layout;
        if l.dev_card.h < 6.0 {
            return;
        }
        let e = self.state.dev_tr.eased(self.state.dev_tools_open);
        let slide_y = -(1.0 - e) * 10.0;
        self.draw_card(l.dev_card);
        unsafe {
            self.rt.PushAxisAlignedClip(
                &l.dev_card.inset(2.0, 2.0).to_d2d(),
                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            );
            self.rt.SetTransform(&matrix_translation(0.0, slide_y));
        }
        let content_alpha = ((e - 0.14) / 0.86).clamp(0.0, 1.0);
        self.draw_text(
            self.s.dev_header,
            l.dev_header,
            &self.fmt.section,
            scale_alpha(self.pal.accent, content_alpha),
        );
        self.draw_button(
            HitId::DevClose,
            l.dev_close,
            "×",
            self.pal.btn_fill,
            self.pal.btn_hover,
            self.pal.border,
            self.pal.text,
            true,
            true,
        );
        self.draw_checkbox_animated(
            HitId::DevSimMode,
            l.dev_chk_sim,
            if self.state.simulation_mode { 1.0 } else { 0.0 },
            self.s.dev_sim_mode,
            content_alpha,
        );
        self.draw_checkbox_animated(
            HitId::DevVerbose,
            l.dev_chk_verbose,
            if self.state.verbose { 1.0 } else { 0.0 },
            self.s.dev_verbose,
            content_alpha,
        );
        self.draw_checkbox_animated(
            HitId::DevSimNoPawnIo,
            l.dev_chk_no_pawnio,
            if self.state.dev_sim_no_pawnio { 1.0 } else { 0.0 },
            self.s.dev_sim_no_pawnio,
            content_alpha,
        );
        self.draw_button(
            HitId::DevOpenLogs,
            l.dev_btn_logs,
            self.s.dev_open_logs,
            self.pal.btn_fill,
            self.pal.btn_hover,
            self.pal.border,
            self.pal.text,
            true,
            false,
        );
        self.draw_button(
            HitId::DevForceSmart,
            l.dev_btn_smart,
            self.s.dev_reload_smart,
            self.pal.btn_fill,
            self.pal.btn_hover,
            self.pal.border,
            self.pal.text,
            true,
            false,
        );
        self.draw_button(
            HitId::DevExportDiag,
            l.dev_btn_export,
            self.s.dev_export_diag,
            self.pal.btn_fill,
            self.pal.btn_hover,
            self.pal.border,
            self.pal.text,
            true,
            false,
        );
        self.draw_button(
            HitId::DevTestError,
            l.dev_btn_err,
            if self.state.dev_error_test {
                self.s.dev_reset_error
            } else {
                self.s.dev_test_error
            },
            self.pal.red,
            self.pal.red_hover,
            self.pal.red,
            self.pal.white,
            true,
            true,
        );
        unsafe {
            self.rt.SetTransform(&matrix_identity());
            self.rt.PopAxisAlignedClip();
        }
    }

    fn draw_profile_card(&self) {
        let l = self.layout;
        let lang = self.state.lang();
        self.draw_card(l.profile_card);

        self.draw_text(
            self.s.profile_label,
            l.profile_label,
            &self.fmt.section,
            self.pal.text,
        );

        let dd = l.profile_dropdown;
        let dd_ht = self
            .state
            .hover_level(HitId::ProfileDropdown)
            .max(self.state.dropdown_tr.progress);
        let dd_pt = self.state.press_level(HitId::ProfileDropdown);
        let dd_bg = lerp_color(
            lerp_color(self.pal.surface_input, self.pal.btn_hover, dd_ht),
            self.pal.btn_pressed,
            dd_pt * 0.4,
        );
        let dd_bd = lerp_color(
            self.pal.border_strong,
            self.pal.accent,
            self.state.dropdown_tr.progress.max(dd_ht * 0.45),
        );
        self.fill_rr(dd, 8.0, dd_bg);
        self.stroke_rr(dd, 8.0, dd_bd, 1.0);
        self.draw_text(
            profile_label(lang, self.state.profile),
            RectF::new(dd.x + 12.0, dd.y, dd.w - 34.0, dd.h),
            &self.fmt.body_bold,
            self.pal.text,
        );
        let ax = dd.right() - 16.0;
        let ay = dd.y + dd.h * 0.5;
        let dd_angle = std::f32::consts::FRAC_PI_2
            + ease_out_cubic(self.state.dropdown_arrow_anim) * std::f32::consts::PI;
        self.draw_rotated_chevron(ax, ay, dd_angle, self.pal.text_sub);

        let badge_r = l.profile_tasks_badge;
        let badge_txt = fmt_active_tasks_badge(lang, self.state.selected_task_count(), 10);
        self.fill_rr(badge_r, 15.0, self.pal.surface_input);
        self.stroke_rr(badge_r, 15.0, self.pal.border, 1.0);
        self.draw_text(
            &badge_txt,
            badge_r.inset(8.0, 0.0),
            &self.fmt.small_center,
            self.pal.text_sub,
        );

        self.draw_text(
            profile_desc(lang, self.state.profile),
            l.profile_desc,
            &self.fmt.small,
            self.pal.text_sub,
        );

        // [MEJORA Fase 2] Banda compacta de áreas limpiadas por el perfil activo
        let (areas_bg, areas_fg) = match self.state.profile {
            Profile::Basico => (self.pal.green_pill_bg, self.pal.green_soft),
            Profile::Estandar => (self.pal.accent_pill_bg, self.pal.accent),
            Profile::Profundo => (self.pal.amber_pill_bg, self.pal.amber_soft),
        };
        self.fill_rr(l.profile_areas, 6.0, areas_bg);
        let areas_txt = fmt_profile_areas(
            lang,
            self.state.profile,
            self.state.estimated_profile_eta_sec(self.state.profile),
        );
        self.draw_text(
            &areas_txt,
            l.profile_areas.inset(10.0, 0.0),
            &self.fmt.small_bold,
            areas_fg,
        );

        let toggle_label = fmt_tasks_toggle(lang, self.state.selected_task_count());
        let tasks_e = self.state.tasks_tr.eased(self.state.tasks_expanded);
        self.draw_toggle_bar(
            HitId::ToggleTasks,
            l.btn_toggle_tasks,
            tasks_e,
            &toggle_label,
        );

        if self.state.tasks_tr.is_visible() && l.tasks_panel.h > 4.0 {
            let e = tasks_e;
            let content_alpha = ((e - 0.14) / 0.86).clamp(0.0, 1.0);
            let slide_y = -(1.0 - e) * 10.0;
            unsafe {
                self.rt.PushAxisAlignedClip(
                    &l.tasks_panel.to_d2d(),
                    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                );
                self.rt.SetTransform(&matrix_translation(0.0, slide_y));
            }
            self.draw_text(
                self.s.tasks_col_clean,
                l.task_col1_hdr,
                &self.fmt.small_bold,
                scale_alpha(self.pal.accent, content_alpha),
            );
            self.draw_text(
                self.s.tasks_col_repair,
                l.task_col2_hdr,
                &self.fmt.small_bold,
                scale_alpha(self.pal.accent, content_alpha),
            );
            for (i, &label) in self.s.task_labels.iter().enumerate() {
                self.draw_checkbox_animated(
                    HitId::TaskCheck(i),
                    l.task_checks[i],
                    self.state.task_check_anim[i],
                    label,
                    content_alpha,
                );
            }
            unsafe {
                self.rt.SetTransform(&matrix_identity());
                self.rt.PopAxisAlignedClip();
            }
        }
    }

    fn draw_log_card(&self) {
        let l = self.layout;
        let lang = self.state.lang();
        self.draw_card(l.log_card);

        let log_title = if self.state.log_lines.is_empty() {
            self.s.log_title.to_string()
        } else {
            format!("{} ({})", self.s.log_title, self.state.log_lines.len())
        };
        let log_e = self.state.log_tr.eased(self.state.log_expanded);
        self.draw_toggle_bar(HitId::ToggleLog, l.btn_toggle_log, log_e, &log_title);

        let ap = l.activity_pill;
        self.fill_rr(ap, 8.0, self.pal.surface_input);
        self.stroke_rr(ap, 8.0, self.pal.border, 1.0);
        let dot_col = match self.state.run_state {
            RunVisualState::Idle => self.pal.text_muted,
            RunVisualState::Running | RunVisualState::Completed => self.pal.green_soft,
            RunVisualState::Cancelled => self.pal.amber,
            RunVisualState::Error => self.pal.red,
        };
        let dot_cx = ap.x + 14.0;
        let dot_cy = ap.y + ap.h * 0.5;
        if self.state.is_running() && !self.state.background_mode {
            let pulse = (self.state.status_pulse.sin() * 0.5 + 0.5).clamp(0.0, 1.0);
            let mut glow = dot_col;
            glow.a = 0.30 * (1.0 - pulse * 0.65);
            self.set_color(glow);
            unsafe {
                self.rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: dot_cx,
                            y: dot_cy,
                        },
                        radiusX: 5.5 + 3.2 * pulse,
                        radiusY: 5.5 + 3.2 * pulse,
                    },
                    self.brush,
                );
            }
        }
        self.set_color(dot_col);
        unsafe {
            self.rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F {
                        x: dot_cx,
                        y: dot_cy,
                    },
                    radiusX: 4.5,
                    radiusY: 4.5,
                },
                self.brush,
            );
        }
        let pill_txt_col = match self.state.run_state {
            RunVisualState::Cancelled => self.pal.amber_soft,
            RunVisualState::Error => self.pal.red_soft,
            RunVisualState::Completed => self.pal.green_soft,
            _ => self.pal.text,
        };
        let has_op_warn =
            self.state.has_operational_warnings() && !self.state.is_running() && l.op_warn_menu_btn.w > 0.0;
        let act_right_reserve = if has_op_warn { 122.0 } else { 34.0 };
        self.draw_text(
            &self.state.activity_text,
            RectF::new(ap.x + 26.0, ap.y, (ap.w - act_right_reserve).max(10.0), ap.h),
            &self.fmt.small_bold,
            pill_txt_col,
        );
        if has_op_warn {
            let cnt = self.state.operational_warnings_count();
            let badge_txt = if cnt == 1 {
                self.s.op_warn_badge_one.to_string()
            } else {
                format!("{cnt} {}", self.s.op_warn_badge_many)
            };
            let badge_r = RectF::new(l.op_warn_menu_btn.x - 84.0, ap.y + 7.0, 78.0, 22.0);
            self.fill_rr(badge_r, 11.0, self.pal.amber_pill_bg);
            self.stroke_rr(badge_r, 11.0, self.pal.amber, 1.0);
            self.draw_text(&badge_txt, badge_r, &self.fmt.small_center, self.pal.amber_soft);
            self.draw_three_dots_button(
                HitId::OperationalWarnMenu,
                l.op_warn_menu_btn,
                self.pal.amber_soft,
                self.state.active_flyout == Some(ActionFlyoutKind::OperationalWarnings),
            );
        }

        // Viewport 100% OPACO Direct2D del Registro de actividad (Windows 11 Fluent 2 Motion)
        if self.state.log_tr.is_visible() && l.log_viewport.h > 8.0 {
            let e = log_e;
            let content_alpha = ((e - 0.14) / 0.86).clamp(0.0, 1.0);
            let slide_y = -(1.0 - e) * 10.0;
            let vp = l.log_viewport;
            self.fill_rr(vp, 8.0, self.pal.log_bg);
            self.stroke_rr(vp, 8.0, self.pal.border, 1.0);

            let clip_r = vp.inset(10.0, 8.0);
            if clip_r.h > 2.0 {
                unsafe {
                    self.rt
                        .PushAxisAlignedClip(&clip_r.to_d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                    self.rt.SetTransform(&matrix_translation(0.0, slide_y));
                }
                if self.state.log_lines.is_empty() {
                    self.draw_text(
                        self.s.log_empty,
                        RectF::new(clip_r.x, clip_r.y, clip_r.w, 22.0),
                        &self.fmt.mono,
                        scale_alpha(self.pal.text_muted, content_alpha),
                    );
                } else {
                    let line_h = 20.0;
                    let first_idx = ((self.state.log_scroll_y / line_h).floor() as usize)
                        .min(self.state.log_lines.len());
                    let max_visible = ((clip_r.h / line_h).ceil() as usize) + 2;
                    let end_idx = (first_idx + max_visible).min(self.state.log_lines.len());
                    for idx in first_idx..end_idx {
                        let entry = &self.state.log_lines[idx];
                        let y = clip_r.y + (idx as f32) * line_h - self.state.log_scroll_y;
                        let col = match entry.level {
                            LogLevel::Ok => self.pal.green_soft,
                            LogLevel::Warn => self.pal.amber_soft,
                            LogLevel::Error => self.pal.red_soft,
                            LogLevel::Section => self.pal.accent,
                            LogLevel::Info => self.pal.text,
                        };
                        entry.with_formatted_line(lang, |rendered| {
                            self.draw_text(
                                rendered,
                                RectF::new(clip_r.x, y, (clip_r.w - 16.0).max(10.0), line_h),
                                &self.fmt.mono,
                                scale_alpha(col, content_alpha),
                            );
                        });
                    }
                }
                unsafe {
                    self.rt.SetTransform(&matrix_identity());
                    self.rt.PopAxisAlignedClip();
                }
            }

            if l.log_scrollbar_thumb.h > 0.0 {
                self.draw_scrollbar(
                    l.log_scrollbar_track,
                    l.log_scrollbar_thumb,
                    HitId::LogScrollThumb,
                    HitId::LogScrollTrack,
                    ScrollKind::Log,
                );
            }
        }
    }

    fn draw_footer(&self) {
        let l = self.layout;

        // 1. Barra de progreso dinámica a 240 Hz con transición suave de color y shimmer en primer plano
        let pb = l.progress_bar;
        self.fill_rr(pb, 8.0, self.pal.surface_input);
        self.stroke_rr(pb, 8.0, self.pal.border, 1.0);

        let fill_col = self.state.progress_fill_color;
        let frac = (self.state.progress_display / 100.0).clamp(0.0, 1.0);
        let active_fg_shimmer = self.state.is_running() && !self.state.background_mode;

        if frac >= 0.005 {
            let fill_r = RectF::new(pb.x + 1.0, pb.y + 1.0, (pb.w - 2.0) * frac, pb.h - 2.0);
            if fill_r.w >= 2.0 {
                self.fill_rr(fill_r, 7.0, fill_col);

                if active_fg_shimmer {
                    unsafe {
                        self.rt.PushAxisAlignedClip(
                            &fill_r.to_d2d(),
                            D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                        );
                    }
                    let wave_w = (pb.w * 0.25).clamp(80.0, 210.0);
                    let wave_x = pb.x + (pb.w + wave_w) * self.state.shimmer_phase - wave_w;
                    let mut outer_glow = self.pal.shimmer_glow;
                    outer_glow.a *= 0.45;
                    self.fill_rr(
                        RectF::new(wave_x, fill_r.y, wave_w, fill_r.h),
                        6.0,
                        outer_glow,
                    );
                    self.fill_rr(
                        RectF::new(wave_x + wave_w * 0.28, fill_r.y, wave_w * 0.44, fill_r.h),
                        5.0,
                        self.pal.shimmer_glow,
                    );
                    let edge_w = 10.0_f32.min(fill_r.w);
                    let mut tip = self.pal.shimmer_glow;
                    tip.a *= 0.55;
                    self.fill_rr(
                        RectF::new(fill_r.right() - edge_w, fill_r.y, edge_w, fill_r.h),
                        4.0,
                        tip,
                    );
                    unsafe { self.rt.PopAxisAlignedClip() };
                }
            }
        } else if active_fg_shimmer {
            let inner = pb.inset(1.0, 1.0);
            unsafe {
                self.rt
                    .PushAxisAlignedClip(&inner.to_d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            }
            let wave_w = (pb.w * 0.22).clamp(68.0, 160.0);
            let wave_x = pb.x + (pb.w + wave_w) * self.state.shimmer_phase - wave_w;
            let mut soft = self.pal.green;
            soft.a = 0.30;
            self.fill_rr(RectF::new(wave_x, inner.y, wave_w, inner.h), 6.0, soft);
            unsafe { self.rt.PopAxisAlignedClip() };
        }

        let pct_int = self.state.progress_display.round() as i32;
        let pb_label = format_progress_bar_label(
            pct_int,
            &self.state.eta_text,
            self.state.run_state == RunVisualState::Cancelled,
            self.s.status_cancelled_label,
        );
        let pb_txt_col = if frac >= 0.45 {
            self.pal.white
        } else {
            self.pal.text
        };
        self.draw_text(&pb_label, pb, &self.fmt.small_center, pb_txt_col);

        // 2. Botonera inferior
        if self.state.is_running() && l.btn_background.w > 0.0 {
            if self.state.background_mode {
                self.draw_button(
                    HitId::BtnBackground,
                    l.btn_background,
                    self.s.btn_background_active,
                    self.pal.accent_pill_bg,
                    self.pal.btn_hover,
                    self.pal.accent,
                    self.pal.accent,
                    true,
                    true,
                );
            } else {
                self.draw_button(
                    HitId::BtnBackground,
                    l.btn_background,
                    self.s.btn_background,
                    self.pal.btn_fill,
                    self.pal.btn_hover,
                    self.pal.border_strong,
                    self.pal.text,
                    true,
                    false,
                );
            }
        } else if should_show_safe_close_notice(self.state.run_state) && l.safe_close_pill.w > 0.0 {
            let sr = l.safe_close_pill;
            self.fill_rr(sr, 14.0, self.pal.card);
            self.stroke_rr(sr, 14.0, self.pal.border, 1.0);
            self.draw_text(
                self.s.safe_to_close,
                sr.inset(8.0, 0.0),
                &self.fmt.small_center,
                self.pal.text_sub,
            );
        }

        self.draw_button(
            HitId::BtnCancel,
            l.btn_cancel,
            self.s.btn_cancel,
            self.pal.amber,
            self.pal.amber_hover,
            self.pal.amber,
            self.pal.white,
            self.state.is_running(),
            true,
        );

        let run_label = if self.state.simulation_mode {
            self.s.btn_sim_maint
        } else {
            self.s.btn_start_maint
        };
        self.draw_button(
            HitId::BtnRun,
            l.btn_run,
            run_label,
            self.pal.green,
            self.pal.green_hover,
            self.pal.green,
            self.pal.white,
            !self.state.is_running(),
            true,
        );

        // 3. Barra inferior azul Fluent Windows 11 con transición suave de color (Azul / Ámbar / Rojo)
        let sb = l.status_bar;
        let sb_fill = self.state.status_bg_color;
        let sb_bd = self.state.status_bd_color;
        let sb_fg = self.state.status_fg_color;
        self.fill_rr(sb, 8.0, sb_fill);
        self.stroke_rr(sb, 8.0, sb_bd, 1.0);

        self.set_color(sb_fg);
        unsafe {
            self.rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F {
                        x: sb.x + 16.0,
                        y: sb.y + sb.h * 0.5,
                    },
                    radiusX: 4.5,
                    radiusY: 4.5,
                },
                self.brush,
            );
        }

        let right_reserve = if self.state.status_right_text.is_empty() {
            14.0
        } else {
            200.0
        };
        self.draw_text(
            &self.state.status_text,
            RectF::new(
                sb.x + 28.0,
                sb.y,
                (sb.w - 28.0 - right_reserve).max(40.0),
                sb.h,
            ),
            &self.fmt.body_bold,
            sb_fg,
        );
        if !self.state.status_right_text.is_empty() {
            self.draw_text(
                &self.state.status_right_text,
                RectF::new(sb.right() - 196.0, sb.y, 184.0, sb.h),
                &self.fmt.small_right,
                sb_fg,
            );
        }
    }

    /// Desplegable de Perfil con transición Windows 11 Fluent 2 Popup/Flyout suave (escala + deslizamiento + opacidad GPU).
    fn draw_profile_dropdown_popup(&self, e: f32) {
        let e = e.clamp(0.0, 1.0);
        let l = self.layout;
        let lang = self.state.lang();
        let pop = l.dropdown_popup;
        let cur_h = (pop.h * (0.20 + 0.80 * e)).max(2.0);
        let clip_r = RectF::new(pop.x - 3.0, pop.y - 3.0, pop.w + 6.0, cur_h + 6.0);
        let slide = -(1.0 - e) * 11.0;
        let scale = 0.968 + 0.032 * e;
        let mat = matrix_scale_translate_around(scale, pop.x + pop.w * 0.5, pop.y, 0.0, slide);
        let layer_alpha = (e * 1.15).clamp(0.0, 1.0);

        unsafe {
            self.rt
                .PushAxisAlignedClip(&clip_r.to_d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            self.rt.SetTransform(&mat);
        }
        let layered = self.push_popup_opacity_layer(pop, layer_alpha);

        self.fill_rr(pop, 8.0, self.pal.card);
        self.stroke_rr(pop, 8.0, self.pal.border_strong, 1.2);
        let profiles = [Profile::Basico, Profile::Estandar, Profile::Profundo];
        for (i, prof) in profiles.iter().enumerate() {
            let item_r = l.dropdown_items[i];
            let selected = self.state.profile == *prof;
            let ht = self.state.hover_level(HitId::ProfileOption(i));
            let base = if selected {
                self.pal.green_pill_bg
            } else {
                self.pal.card
            };
            let bg = lerp_color(base, self.pal.btn_hover, ht);
            self.fill_rr(item_r, 6.0, bg);
            self.draw_text(
                profile_label(lang, *prof),
                RectF::new(item_r.x + 10.0, item_r.y, item_r.w - 20.0, item_r.h),
                if selected {
                    &self.fmt.body_bold
                } else {
                    &self.fmt.body
                },
                if selected {
                    self.pal.green_soft
                } else {
                    self.pal.text
                },
            );
        }

        self.pop_popup_opacity_layer(layered);
        unsafe {
            self.rt.SetTransform(&matrix_identity());
            self.rt.PopAxisAlignedClip();
        }
    }

    /// Flyout accionable (`⋮`) 100 % opaco con transición Windows 11 Fluent 2 suave y ajuste multilínea sin cortes.
    fn draw_action_flyout(&self, e: f32) {
        let e = e.clamp(0.0, 1.0);
        let l = self.layout;
        let lang = self.state.lang();
        let kind = self
            .state
            .active_flyout
            .unwrap_or(self.state.last_flyout_kind);

        // Sutil velo para enfocar el flyout sin perder visibilidad de la tarjeta origen
        let mut scrim = self.pal.scrim;
        scrim.a *= 0.35 * e;
        self.fill_rr(
            RectF::new(0.0, 0.0, l.viewport_w, l.viewport_h),
            0.0,
            scrim,
        );

        let f = l.action_flyout;
        let reveal_h = (f.h * (0.20 + 0.80 * e)).max(4.0);
        let clip_outer = if l.action_flyout_opens_upward {
            RectF::new(
                f.x - 4.0,
                f.bottom() - reveal_h - 3.0,
                f.w + 8.0,
                reveal_h + 7.0,
            )
        } else {
            RectF::new(f.x - 4.0, f.y - 4.0, f.w + 8.0, reveal_h + 7.0)
        };
        let slide_y = if l.action_flyout_opens_upward {
            (1.0 - e) * 12.0
        } else {
            -(1.0 - e) * 12.0
        };
        let scale = 0.962 + 0.038 * e;
        let pivot_y = if l.action_flyout_opens_upward {
            f.bottom()
        } else {
            f.y
        };
        let mat = matrix_scale_translate_around(scale, f.x + f.w * 0.5, pivot_y, 0.0, slide_y);
        let layer_alpha = (e * 1.15).clamp(0.0, 1.0);

        unsafe {
            self.rt
                .PushAxisAlignedClip(&clip_outer.to_d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            self.rt.SetTransform(&mat);
        }
        let layered = self.push_popup_opacity_layer(f, layer_alpha);

        let items = self.state.active_flyout_items();
        let border_col = match kind {
            ActionFlyoutKind::Health => match self.state.health_state {
                SystemHealthState::Optimo => self.pal.green,
                SystemHealthState::Advertencia => self.pal.amber,
                SystemHealthState::NoOptimo => self.pal.orange,
                SystemHealthState::Critico => self.pal.red,
            },
            ActionFlyoutKind::OperationalWarnings => self.pal.amber,
            ActionFlyoutKind::CpuTemp
            | ActionFlyoutKind::RamTemp
            | ActionFlyoutKind::GpuTemp
            | ActionFlyoutKind::SsdAlert => {
                if items
                    .iter()
                    .any(|it| it.severity == HealthRuleSeverity::Critical)
                {
                    self.pal.red
                } else if items
                    .iter()
                    .any(|it| it.severity == HealthRuleSeverity::Suboptimal)
                {
                    self.pal.orange
                } else {
                    self.pal.amber
                }
            }
        };
        self.fill_rr(f, 10.0, self.pal.card);
        self.stroke_rr(f, 10.0, border_col, 1.3);

        let title = match kind {
            ActionFlyoutKind::Health => self.s.flyout_health_title,
            ActionFlyoutKind::OperationalWarnings => self.s.flyout_op_warn_title,
            ActionFlyoutKind::CpuTemp
            | ActionFlyoutKind::RamTemp
            | ActionFlyoutKind::GpuTemp
            | ActionFlyoutKind::SsdAlert => self.s.flyout_thermal_title,
        };
        self.draw_text(
            title,
            RectF::new(f.x + 16.0, f.y + 12.0, f.w - 64.0, 28.0),
            &self.fmt.section,
            scale_alpha(self.pal.text, e),
        );
        self.draw_button(
            HitId::ActionFlyoutClose,
            l.action_flyout_close,
            "×",
            self.pal.btn_fill,
            self.pal.btn_hover,
            self.pal.border,
            self.pal.text,
            true,
            true,
        );

        let vp = l.action_flyout_viewport;
        self.fill_rr(vp, 8.0, self.pal.log_bg);
        self.stroke_rr(vp, 8.0, self.pal.border, 1.0);

        let clip_vp = vp.inset(6.0, 6.0);
        if clip_vp.h > 4.0 {
            unsafe {
                self.rt
                    .PushAxisAlignedClip(&clip_vp.to_d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            }
            let card_w = if l.action_flyout_scrollbar_thumb.h > 0.0 {
                (clip_vp.w - 14.0).max(80.0)
            } else {
                clip_vp.w.max(80.0)
            };
            if items.is_empty() {
                self.draw_text(
                    self.s.flyout_no_warnings,
                    RectF::new(clip_vp.x + 8.0, clip_vp.y + 10.0, card_w - 16.0, 28.0),
                    &self.fmt.body_wrap,
                    scale_alpha(self.pal.text_muted, e),
                );
            } else {
                let mut cy = clip_vp.y - self.state.flyout_scroll_y;
                for item in &items {
                    let guide = action_guide_content(lang, item.guide);
                    let trace_line =
                        format!("{} {}", self.s.flyout_trace_prefix, item.traceability);
                    let m = measure_flyout_card(
                        guide.title,
                        &trace_line,
                        guide.summary,
                        guide.steps,
                        card_w,
                    );
                    let card_h = m.total_h;
                    if cy + card_h >= clip_vp.y - 20.0 && cy <= clip_vp.bottom() + 20.0 {
                        let card_r = RectF::new(clip_vp.x, cy, card_w, card_h);
                        let (sev_bg, sev_fg, sev_lbl) = match item.severity {
                            HealthRuleSeverity::Critical => {
                                (self.pal.red_pill_bg, self.pal.red_soft, self.s.sev_critical)
                            }
                            HealthRuleSeverity::Suboptimal => (
                                self.pal.orange_pill_bg,
                                self.pal.orange_soft,
                                self.s.sev_suboptimal,
                            ),
                            HealthRuleSeverity::Warning => {
                                (self.pal.amber_pill_bg, self.pal.amber_soft, self.s.sev_warning)
                            }
                            HealthRuleSeverity::Info => {
                                (self.pal.accent_pill_bg, self.pal.accent, self.s.sev_info)
                            }
                        };
                        self.fill_rr(card_r, 8.0, self.pal.card);
                        self.stroke_rr(card_r, 8.0, scale_alpha(sev_fg, 0.55 * e), 1.0);

                        let pill_r = RectF::new(card_r.x + 10.0, card_r.y + 9.0, 84.0, 20.0);
                        self.fill_rr(pill_r, 10.0, sev_bg);
                        self.draw_text(
                            sev_lbl,
                            pill_r,
                            &self.fmt.small_center,
                            scale_alpha(sev_fg, e),
                        );

                        // Título con ajuste multilínea real (nunca se recorta con ...)
                        self.draw_text(
                            guide.title,
                            RectF::new(
                                pill_r.right() + 8.0,
                                card_r.y + 9.0,
                                (card_r.w - 114.0).max(80.0),
                                m.title_h,
                            ),
                            &self.fmt.body_bold_wrap,
                            scale_alpha(self.pal.text, e),
                        );

                        // Trazabilidad exacta con ajuste multilínea real (nunca corta "11 eventos...")
                        let mut cur_y = card_r.y + 9.0 + m.title_h + 6.0;
                        let body_w = (card_r.w - 22.0).max(100.0);
                        self.draw_text(
                            &trace_line,
                            RectF::new(card_r.x + 11.0, cur_y, body_w, m.trace_h),
                            &self.fmt.small_wrap,
                            scale_alpha(self.pal.text_muted, e),
                        );
                        cur_y += m.trace_h + 5.0;

                        self.draw_text(
                            guide.summary,
                            RectF::new(card_r.x + 11.0, cur_y, body_w, m.summary_h),
                            &self.fmt.small_wrap,
                            scale_alpha(self.pal.text_sub, e),
                        );
                        cur_y += m.summary_h + 6.0;

                        self.draw_text(
                            self.s.flyout_steps_hdr,
                            RectF::new(card_r.x + 11.0, cur_y, body_w, 18.0),
                            &self.fmt.small_bold,
                            scale_alpha(self.pal.accent, e),
                        );
                        cur_y += 21.0;

                        let step_w = (card_r.w - 26.0).max(100.0);
                        for (sidx, step) in guide.steps.iter().enumerate() {
                            let line = format!("{}. {step}", sidx + 1);
                            let sh = m.step_heights.get(sidx).copied().unwrap_or(28.0);
                            self.draw_text(
                                &line,
                                RectF::new(card_r.x + 13.0, cur_y, step_w, sh),
                                &self.fmt.small_wrap,
                                scale_alpha(self.pal.text, e),
                            );
                            cur_y += sh;
                        }
                    }
                    cy += card_h + 10.0;
                }
            }
            unsafe { self.rt.PopAxisAlignedClip() };
        }

        if l.action_flyout_scrollbar_thumb.h > 0.0 {
            self.draw_scrollbar(
                l.action_flyout_scrollbar_track,
                l.action_flyout_scrollbar_thumb,
                HitId::ActionFlyoutScrollThumb,
                HitId::ActionFlyoutScrollTrack,
                ScrollKind::Flyout,
            );
        }

        self.pop_popup_opacity_layer(layered);
        unsafe {
            self.rt.SetTransform(&matrix_identity());
            self.rt.PopAxisAlignedClip();
        }
    }

    /// Menú popup de Opciones con animación Windows 11 Fluent 2 Motion:
    /// escala suave + deslizamiento descendente sedoso + opacidad atómica GPU.
    fn draw_options_modal(&self, e: f32) {
        let e = e.clamp(0.0, 1.0);
        let l = self.layout;
        let mut scrim = self.pal.scrim;
        scrim.a *= e;
        self.fill_rr(
            RectF::new(0.0, 0.0, l.viewport_w, l.viewport_h),
            0.0,
            scrim,
        );

        let om = l.options_modal;
        let scale = 0.945 + 0.055 * e;
        let slide_y = -(1.0 - e) * 16.0;
        let mat = matrix_scale_translate_around(
            scale,
            om.x + om.w * 0.5,
            om.y + om.h * 0.35,
            0.0,
            slide_y,
        );
        let layer_alpha = (e * 1.18).clamp(0.0, 1.0);
        unsafe {
            self.rt.SetTransform(&mat);
        }
        let layered = self.push_popup_opacity_layer(om, layer_alpha);

        let bd_col = lerp_color(self.pal.accent, self.pal.border_strong, (e * 1.25).clamp(0.0, 1.0));
        self.fill_rr(om, 12.0, self.pal.card);
        self.stroke_rr(om, 12.0, bd_col, 1.2);

        let mx = om.x + 22.0;
        let mw = om.w - 44.0;
        let my = om.y + 18.0;
        self.draw_text(
            self.s.options_title,
            RectF::new(mx, my, mw - 40.0, 28.0),
            &self.fmt.title,
            self.pal.text,
        );
        self.draw_button(
            HitId::OptionsClose,
            l.options_close,
            "×",
            self.pal.btn_fill,
            self.pal.btn_hover,
            self.pal.border,
            self.pal.text,
            true,
            true,
        );

        self.draw_text(
            self.s.options_theme_hdr,
            RectF::new(mx, l.opt_theme_auto.y - 22.0, mw, 20.0),
            &self.fmt.small_bold,
            self.pal.accent,
        );
        self.draw_segment_btn(
            HitId::OptThemeAuto,
            l.opt_theme_auto,
            self.s.theme_auto,
            self.state.settings.theme_mode == ThemeMode::Auto,
        );
        self.draw_segment_btn(
            HitId::OptThemeDark,
            l.opt_theme_dark,
            self.s.theme_dark,
            self.state.settings.theme_mode == ThemeMode::Dark,
        );
        self.draw_segment_btn(
            HitId::OptThemeLight,
            l.opt_theme_light,
            self.s.theme_light,
            self.state.settings.theme_mode == ThemeMode::Light,
        );

        self.draw_text(
            self.s.options_lang_hdr,
            RectF::new(mx, l.opt_lang_auto.y - 22.0, mw, 20.0),
            &self.fmt.small_bold,
            self.pal.accent,
        );
        self.draw_segment_btn(
            HitId::OptLangAuto,
            l.opt_lang_auto,
            self.s.lang_auto,
            self.state.settings.language == LanguagePreference::Auto,
        );
        self.draw_segment_btn(
            HitId::OptLangEs,
            l.opt_lang_es,
            Language::Es.display_name(),
            self.state.settings.language == LanguagePreference::Es,
        );
        self.draw_segment_btn(
            HitId::OptLangEn,
            l.opt_lang_en,
            Language::En.display_name(),
            self.state.settings.language == LanguagePreference::En,
        );

        self.draw_text(
            self.s.options_prefs_hdr,
            RectF::new(mx, l.opt_chk_notify.y - 22.0, mw, 20.0),
            &self.fmt.small_bold,
            self.pal.accent,
        );
        self.draw_checkbox(
            HitId::OptNotifyDone,
            l.opt_chk_notify,
            self.state.settings.notify_on_complete,
            self.s.opt_notify_done,
        );
        self.draw_checkbox(
            HitId::OptAutoCheckUpdates,
            l.opt_chk_auto_updates,
            self.state.settings.auto_check_updates,
            self.s.opt_auto_check_updates,
        );

        self.draw_text(
            self.s.options_logs_hdr,
            RectF::new(mx, l.opt_btn_open_logs.y - 20.0, mw, 18.0),
            &self.fmt.small_bold,
            self.pal.accent,
        );
        self.draw_button(
            HitId::OptOpenLogs,
            l.opt_btn_open_logs,
            self.s.opt_open_logs,
            self.pal.btn_fill,
            self.pal.btn_hover,
            self.pal.border,
            self.pal.text,
            true,
            false,
        );
        self.draw_button(
            HitId::OptPurgeLogs,
            l.opt_btn_purge_logs,
            self.s.opt_purge_logs,
            self.pal.btn_fill,
            self.pal.btn_hover,
            self.pal.border,
            self.pal.text,
            true,
            false,
        );
        self.draw_button(
            HitId::OptExportDiag,
            l.opt_btn_export_diag,
            self.s.opt_export_diag,
            self.pal.btn_fill,
            self.pal.btn_hover,
            self.pal.border,
            self.pal.text,
            true,
            false,
        );
        self.draw_button(
            HitId::OptToggleDevTools,
            l.opt_btn_devtools,
            if self.state.dev_tools_open {
                self.s.opt_hide_devtools
            } else {
                self.s.opt_show_devtools
            },
            self.pal.btn_fill,
            self.pal.btn_hover,
            self.pal.border,
            self.pal.text,
            true,
            false,
        );

        let (upd_lbl, upd_bg, upd_bd, upd_fg, upd_enabled, upd_bold) =
            match &self.state.update_check_status {
                UpdateCheckUiStatus::Idle => (
                    self.s.opt_check_updates.to_string(),
                    self.pal.btn_fill,
                    self.pal.border,
                    self.pal.text,
                    true,
                    false,
                ),
                UpdateCheckUiStatus::Checking => (
                    self.s.opt_checking_updates.to_string(),
                    self.pal.accent_pill_bg,
                    self.pal.accent,
                    self.pal.accent,
                    false,
                    true,
                ),
                UpdateCheckUiStatus::UpToDate => (
                    format!("✓ {}", self.s.opt_updates_up_to_date),
                    self.pal.green_pill_bg,
                    self.pal.green,
                    self.pal.green_soft,
                    true,
                    true,
                ),
                UpdateCheckUiStatus::Available(ver) => (
                    format!("{} · v{ver}", self.s.update_modal_title),
                    self.pal.accent_pill_bg,
                    self.pal.accent,
                    self.pal.accent,
                    true,
                    true,
                ),
                UpdateCheckUiStatus::Failed => (
                    self.s.opt_updates_failed.to_string(),
                    self.pal.amber_pill_bg,
                    self.pal.amber,
                    self.pal.amber_soft,
                    true,
                    false,
                ),
            };
        self.draw_button(
            HitId::OptCheckUpdates,
            l.opt_btn_check_updates,
            &upd_lbl,
            upd_bg,
            self.pal.btn_hover,
            upd_bd,
            upd_fg,
            upd_enabled,
            upd_bold,
        );

        if l.opt_btn_install_pawnio.w > 0.0 {
            self.draw_button(
                HitId::OptInstallPawnIo,
                l.opt_btn_install_pawnio,
                self.s.opt_install_pawnio,
                self.pal.accent_pill_bg,
                self.pal.btn_hover,
                self.pal.accent,
                self.pal.accent,
                true,
                true,
            );
        }

        let chg_r = l.opt_btn_changelog;
        let chg_ht = self.state.hover_level(HitId::OptViewChangelog);
        let chg_pt = self.state.press_level(HitId::OptViewChangelog);
        let draw_chg = RectF::new(chg_r.x, chg_r.y + chg_pt * 0.8, chg_r.w, chg_r.h);
        let chg_bg = lerp_color(
            lerp_color(self.pal.btn_fill, self.pal.btn_hover, chg_ht),
            self.pal.btn_pressed,
            chg_pt * 0.55,
        );
        self.fill_rr(draw_chg, 8.0, chg_bg);
        self.stroke_rr(draw_chg, 8.0, self.pal.border, 1.0);
        self.draw_text(
            self.s.opt_view_changes,
            RectF::new(draw_chg.x + 8.0, draw_chg.y + 6.0, draw_chg.w - 16.0, 20.0),
            &self.fmt.body_center,
            self.pal.text,
        );
        let ver_line = fmt_version_label(self.state.lang(), APP_VERSION);
        self.draw_text(
            &ver_line,
            RectF::new(draw_chg.x + 8.0, draw_chg.y + 27.0, draw_chg.w - 16.0, 17.0),
            &self.fmt.version_center,
            self.pal.text_muted,
        );

        self.pop_popup_opacity_layer(layered);
        unsafe {
            self.rt.SetTransform(&matrix_identity());
        }
    }

    fn draw_segment_btn(&self, id: HitId, r: RectF, label: &str, active: bool) {
        if active {
            self.draw_button(
                id,
                r,
                label,
                self.pal.green,
                self.pal.green_hover,
                self.pal.green,
                self.pal.white,
                true,
                true,
            );
        } else {
            self.draw_button(
                id,
                r,
                label,
                self.pal.btn_fill,
                self.pal.btn_hover,
                self.pal.border,
                self.pal.text,
                true,
                false,
            );
        }
    }

    /// Modal 100 % opaco del visor de novedades embebido (`Changelog-1.3.4.json` localizado) con Fluent 2 Motion.
    fn draw_changelog_modal(&self, e: f32) {
        let e = e.clamp(0.0, 1.0);
        let l = self.layout;
        let doc = &self.state.changelog;
        let mut scrim = self.pal.scrim;
        scrim.a *= e;
        self.fill_rr(
            RectF::new(0.0, 0.0, l.viewport_w, l.viewport_h),
            0.0,
            scrim,
        );

        let cm = l.changelog_modal;
        let scale = 0.950 + 0.050 * e;
        let slide_y = (1.0 - e) * 14.0;
        let mat = matrix_scale_translate_around(
            scale,
            cm.x + cm.w * 0.5,
            cm.y + cm.h * 0.5,
            0.0,
            slide_y,
        );
        let layer_alpha = (e * 1.18).clamp(0.0, 1.0);
        unsafe {
            self.rt.SetTransform(&mat);
        }
        let layered = self.push_popup_opacity_layer(cm, layer_alpha);

        self.fill_rr(cm, 12.0, self.pal.card);
        self.stroke_rr(cm, 12.0, self.pal.border_strong, 1.2);

        let hdr = if doc.date.is_empty() {
            format!("{}{}", self.s.changelog_modal_prefix, doc.version)
        } else {
            format!(
                "{}{} ({})",
                self.s.changelog_modal_prefix, doc.version, doc.date
            )
        };
        self.draw_text(
            &hdr,
            RectF::new(cm.x + 20.0, cm.y + 16.0, cm.w - 76.0, 28.0),
            &self.fmt.title,
            self.pal.text,
        );
        self.draw_button(
            HitId::ChangelogClose,
            l.changelog_close,
            "×",
            self.pal.btn_fill,
            self.pal.btn_hover,
            self.pal.border,
            self.pal.text,
            true,
            true,
        );

        let sum_r = RectF::new(cm.x + 20.0, cm.y + 52.0, cm.w - 40.0, 50.0);
        self.fill_rr(sum_r, 8.0, self.pal.surface_input);
        self.stroke_rr(sum_r, 8.0, self.pal.border, 1.0);
        self.draw_text(
            &doc.summary,
            sum_r.inset(12.0, 8.0),
            &self.fmt.small_wrap,
            self.pal.text_sub,
        );

        let vp = l.changelog_viewport;
        self.fill_rr(vp, 8.0, self.pal.log_bg);
        self.stroke_rr(vp, 8.0, self.pal.border, 1.0);

        let clip_r = vp.inset(10.0, 8.0);
        unsafe {
            self.rt
                .PushAxisAlignedClip(&clip_r.to_d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }

        let item_stride = 102.0;
        let card_w = (clip_r.w - 16.0).max(80.0);
        for (idx, entry) in doc.entries.iter().enumerate() {
            let y = clip_r.y + (idx as f32) * item_stride - self.state.changelog_scroll_y;
            if y + item_stride < clip_r.y - 20.0 || y > clip_r.bottom() + 20.0 {
                continue;
            }
            let card_r = RectF::new(clip_r.x, y, card_w, 92.0);
            self.fill_rr(card_r, 8.0, self.pal.card);
            self.stroke_rr(card_r, 8.0, self.pal.border, 1.0);

            let (cat_bg, cat_fg) = match entry.category.as_str() {
                "performance" => (self.pal.green_pill_bg, self.pal.green_soft),
                "bugfix" => (self.pal.amber_pill_bg, self.pal.amber_soft),
                _ => (self.pal.accent_pill_bg, self.pal.accent),
            };
            let cat_r = RectF::new(card_r.x + 10.0, card_r.y + 8.0, 92.0, 20.0);
            self.fill_rr(cat_r, 10.0, cat_bg);
            self.draw_text(
                category_label(self.state.lang(), &entry.category),
                cat_r,
                &self.fmt.small_center,
                cat_fg,
            );

            self.draw_text(
                &entry.title,
                RectF::new(
                    cat_r.right() + 10.0,
                    card_r.y + 7.0,
                    (card_r.w - 122.0).max(20.0),
                    22.0,
                ),
                &self.fmt.body_bold,
                self.pal.text,
            );
            self.draw_text(
                &entry.detail,
                RectF::new(card_r.x + 12.0, card_r.y + 33.0, card_r.w - 24.0, 54.0),
                &self.fmt.body_wrap,
                self.pal.text_sub,
            );
        }

        unsafe { self.rt.PopAxisAlignedClip() };

        if l.changelog_scrollbar_thumb.h > 0.0 {
            self.draw_scrollbar(
                l.changelog_scrollbar_track,
                l.changelog_scrollbar_thumb,
                HitId::ChangelogScrollThumb,
                HitId::ChangelogScrollTrack,
                ScrollKind::Changelog,
            );
        }

        self.pop_popup_opacity_layer(layered);
        unsafe {
            self.rt.SetTransform(&matrix_identity());
        }
    }

    /// Modal de confirmación automática con Fluent 2 Motion (acciones de riesgo / limpieza profunda).
    fn draw_confirm_modal(&self, e: f32) {
        let e = e.clamp(0.0, 1.0);
        let l = self.layout;
        let mut scrim = self.pal.scrim;
        scrim.a *= e;
        self.fill_rr(
            RectF::new(0.0, 0.0, l.viewport_w, l.viewport_h),
            0.0,
            scrim,
        );

        let cm = l.confirm_modal;
        let scale = 0.950 + 0.050 * e;
        let slide_y = (1.0 - e) * 14.0;
        let mat = matrix_scale_translate_around(
            scale,
            cm.x + cm.w * 0.5,
            cm.y + cm.h * 0.5,
            0.0,
            slide_y,
        );
        let layer_alpha = (e * 1.18).clamp(0.0, 1.0);
        unsafe {
            self.rt.SetTransform(&mat);
        }
        let layered = self.push_popup_opacity_layer(cm, layer_alpha);

        self.fill_rr(cm, 12.0, self.pal.card);
        self.stroke_rr(cm, 12.0, self.pal.amber, 1.3);

        let body = fmt_confirm_risk_body(
            self.state.lang(),
            self.state.selected_task_count(),
            self.state.profile,
        );
        self.draw_text(
            self.s.confirm_risk_title,
            RectF::new(cm.x + 22.0, cm.y + 20.0, cm.w - 44.0, 28.0),
            &self.fmt.section,
            self.pal.amber_soft,
        );
        self.draw_text(
            &body,
            RectF::new(cm.x + 22.0, cm.y + 58.0, cm.w - 44.0, 76.0),
            &self.fmt.body_wrap,
            self.pal.text_sub,
        );
        self.draw_button(
            HitId::ConfirmCancel,
            l.confirm_btn_cancel,
            self.s.btn_cancel,
            self.pal.amber,
            self.pal.amber_hover,
            self.pal.amber,
            self.pal.white,
            true,
            true,
        );
        self.draw_button(
            HitId::ConfirmAccept,
            l.confirm_btn_ok,
            self.s.confirm_accept,
            self.pal.green,
            self.pal.green_hover,
            self.pal.green,
            self.pal.white,
            true,
            true,
        );

        self.pop_popup_opacity_layer(layered);
        unsafe {
            self.rt.SetTransform(&matrix_identity());
        }
    }

    /// Modal 100 % opaco de instalación opcional de PawnIO con Fluent 2 Motion.
    fn draw_pawnio_modal(&self, e: f32) {
        let e = e.clamp(0.0, 1.0);
        let l = self.layout;
        let mut scrim = self.pal.scrim;
        scrim.a *= e;
        self.fill_rr(
            RectF::new(0.0, 0.0, l.viewport_w, l.viewport_h),
            0.0,
            scrim,
        );

        let pm = l.pawnio_modal;
        let scale = 0.950 + 0.050 * e;
        let slide_y = (1.0 - e) * 14.0;
        let mat = matrix_scale_translate_around(
            scale,
            pm.x + pm.w * 0.5,
            pm.y + pm.h * 0.5,
            0.0,
            slide_y,
        );
        let layer_alpha = (e * 1.18).clamp(0.0, 1.0);
        unsafe {
            self.rt.SetTransform(&mat);
        }
        let layered = self.push_popup_opacity_layer(pm, layer_alpha);

        self.fill_rr(pm, 12.0, self.pal.card);
        self.stroke_rr(pm, 12.0, self.pal.accent, 1.3);

        self.draw_text(
            self.s.pawnio_modal_title,
            RectF::new(pm.x + 22.0, pm.y + 16.0, pm.w - 74.0, 28.0),
            &self.fmt.section,
            self.pal.accent,
        );
        self.draw_button(
            HitId::PawnIoClose,
            l.pawnio_close,
            "×",
            self.pal.btn_fill,
            self.pal.btn_hover,
            self.pal.border,
            self.pal.text,
            !self.state.pawnio_install_busy,
            true,
        );

        self.draw_text(
            self.s.pawnio_modal_body,
            RectF::new(pm.x + 22.0, pm.y + 52.0, pm.w - 44.0, 68.0),
            &self.fmt.body_wrap,
            self.pal.text,
        );

        let info_r = RectF::new(pm.x + 22.0, pm.y + 124.0, pm.w - 44.0, 64.0);
        if let Some(status) = self.state.pawnio_modal_status {
            let (bg, bd, fg, txt) = match status {
                PawnIoModalStatus::Installing => (
                    self.pal.accent_pill_bg,
                    self.pal.accent,
                    self.pal.accent,
                    self.s.pawnio_installing,
                ),
                PawnIoModalStatus::InstalledOk => (
                    self.pal.green_pill_bg,
                    self.pal.green,
                    self.pal.green_soft,
                    self.s.pawnio_installed_ok,
                ),
                PawnIoModalStatus::InstalledNeedsReboot => (
                    self.pal.amber_pill_bg,
                    self.pal.amber,
                    self.pal.amber_soft,
                    self.s.pawnio_installed_reboot,
                ),
                PawnIoModalStatus::BrowserFallback => (
                    self.pal.amber_pill_bg,
                    self.pal.amber,
                    self.pal.amber_soft,
                    self.s.pawnio_fallback_browser,
                ),
            };
            self.fill_rr(info_r, 8.0, bg);
            self.stroke_rr(info_r, 8.0, bd, 1.0);
            self.draw_text(txt, info_r.inset(12.0, 10.0), &self.fmt.small_wrap, fg);

            if status == PawnIoModalStatus::Installing {
                let prog_r = RectF::new(info_r.x + 12.0, info_r.bottom() - 10.0, info_r.w - 24.0, 4.0);
                self.fill_rr(prog_r, 2.0, self.pal.surface_input);
                unsafe {
                    self.rt
                        .PushAxisAlignedClip(&prog_r.to_d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                }
                let wave_w = (prog_r.w * 0.34).max(60.0);
                let wave_x = prog_r.x + (prog_r.w + wave_w) * self.state.shimmer_phase - wave_w;
                self.fill_rr(
                    RectF::new(wave_x, prog_r.y, wave_w, prog_r.h),
                    2.0,
                    self.pal.accent,
                );
                unsafe { self.rt.PopAxisAlignedClip() };
            }
        } else {
            self.fill_rr(info_r, 8.0, self.pal.surface_input);
            self.stroke_rr(info_r, 8.0, self.pal.border, 1.0);
            self.draw_text(
                self.s.pawnio_modal_note,
                info_r.inset(12.0, 10.0),
                &self.fmt.small_wrap,
                self.pal.text_sub,
            );
        }

        self.draw_checkbox(
            HitId::PawnIoDismissChk,
            l.pawnio_chk_dismiss,
            self.state.settings.pawnio_prompt_dismissed,
            self.s.pawnio_chk_dismiss,
        );

        self.draw_button(
            HitId::PawnIoLater,
            l.pawnio_btn_later,
            self.s.pawnio_btn_later,
            self.pal.btn_fill,
            self.pal.btn_hover,
            self.pal.border_strong,
            self.pal.text,
            !self.state.pawnio_install_busy,
            false,
        );
        self.draw_button(
            HitId::PawnIoInstall,
            l.pawnio_btn_install,
            self.s.pawnio_btn_install,
            self.pal.green,
            self.pal.green_hover,
            self.pal.green,
            self.pal.white,
            !self.state.pawnio_install_busy,
            true,
        );

        self.pop_popup_opacity_layer(layered);
        unsafe {
            self.rt.SetTransform(&matrix_identity());
        }
    }

    /// Modal 100 % opaco "Actualización disponible" (GitHub Releases) con Fluent 2 Motion y scroll propio.
    fn draw_update_modal(&self, e: f32) {
        let e = e.clamp(0.0, 1.0);
        let l = self.layout;
        let mut scrim = self.pal.scrim;
        scrim.a *= e;
        self.fill_rr(
            RectF::new(0.0, 0.0, l.viewport_w, l.viewport_h),
            0.0,
            scrim,
        );

        let um = l.update_modal;
        let scale = 0.950 + 0.050 * e;
        let slide_y = (1.0 - e) * 14.0;
        let mat = matrix_scale_translate_around(
            scale,
            um.x + um.w * 0.5,
            um.y + um.h * 0.5,
            0.0,
            slide_y,
        );
        let layer_alpha = (e * 1.18).clamp(0.0, 1.0);
        unsafe {
            self.rt.SetTransform(&mat);
        }
        let layered = self.push_popup_opacity_layer(um, layer_alpha);

        self.fill_rr(um, 12.0, self.pal.card);
        self.stroke_rr(um, 12.0, self.pal.accent, 1.3);

        let mx = um.x + 22.0;
        let mw = um.w - 44.0;
        self.draw_text(
            self.s.update_modal_title,
            RectF::new(mx, um.y + 16.0, mw - 42.0, 26.0),
            &self.fmt.section,
            self.pal.text,
        );
        self.draw_button(
            HitId::UpdateClose,
            l.update_close,
            "×",
            self.pal.btn_fill,
            self.pal.btn_hover,
            self.pal.border,
            self.pal.text,
            true,
            true,
        );

        // Insignia de versión v1.3.4 -> vX.Y.Z + título de la release
        let remote_ver = self
            .state
            .update_available
            .as_ref()
            .map(|u| u.version.as_str())
            .unwrap_or("?");
        let badge_txt = format!("v{APP_VERSION} → v{remote_ver}");
        let badge_w = ((badge_txt.chars().count() as f32) * 7.6 + 22.0).clamp(132.0, 220.0);
        let badge_r = RectF::new(mx, um.y + 48.0, badge_w, 26.0);
        self.fill_rr(badge_r, 13.0, self.pal.green_pill_bg);
        self.stroke_rr(badge_r, 13.0, self.pal.green, 1.0);
        self.draw_text(&badge_txt, badge_r, &self.fmt.small_center, self.pal.green_soft);

        if let Some(rel) = &self.state.update_available {
            let name_x = badge_r.right() + 10.0;
            let name_w = (um.right() - 22.0 - name_x).max(40.0);
            self.draw_text(
                &rel.name,
                RectF::new(name_x, um.y + 51.0, name_w, 22.0),
                &self.fmt.small_bold,
                self.pal.text_sub,
            );
        }

        self.draw_text(
            self.s.update_modal_notes_hdr,
            RectF::new(mx, um.y + 84.0, mw, 20.0),
            &self.fmt.small_bold,
            self.pal.accent,
        );

        // Panel scrolleable con las notas de la release
        let vp = l.update_notes_viewport;
        self.fill_rr(vp, 8.0, self.pal.surface_input);
        self.stroke_rr(vp, 8.0, self.pal.border, 1.0);

        let notes_txt = self
            .state
            .update_available
            .as_ref()
            .map(|u| u.notes.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(self.s.update_modal_no_notes);
        let text_w = if l.update_scrollbar_thumb.h > 0.0 {
            (vp.w - 30.0).max(80.0)
        } else {
            (vp.w - 22.0).max(80.0)
        };
        let clip_r = vp.inset(2.0, 2.0);
        unsafe {
            self.rt
                .PushAxisAlignedClip(&clip_r.to_d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
        self.draw_text(
            notes_txt,
            RectF::new(
                vp.x + 11.0,
                vp.y + 10.0 - self.state.update_scroll_y,
                text_w,
                l.update_content_h.max(vp.h),
            ),
            &self.fmt.small_wrap,
            self.pal.text,
        );
        unsafe { self.rt.PopAxisAlignedClip() };

        if l.update_scrollbar_thumb.h > 0.0 {
            self.draw_scrollbar(
                l.update_scrollbar_track,
                l.update_scrollbar_thumb,
                HitId::UpdateScrollThumb,
                HitId::UpdateScrollTrack,
                ScrollKind::UpdateNotes,
            );
        }

        // Estado en vivo de descarga directa del ZIP (sin navegador)
        let status_y = vp.bottom() + 6.0;
        match &self.state.update_download_status {
            UpdateDownloadStatus::Idle => {}
            UpdateDownloadStatus::Downloading { downloaded, total } => {
                let pct = if *total > 0 {
                    ((*downloaded as f64 / *total as f64) * 100.0).clamp(0.0, 100.0)
                } else {
                    0.0
                };
                let dl_mb = (*downloaded as f64) / (1024.0 * 1024.0);
                let txt = if *total > 0 {
                    let tot_mb = (*total as f64) / (1024.0 * 1024.0);
                    format!(
                        "{} {:.0}% ({dl_mb:.2} / {tot_mb:.2} MB)",
                        self.s.update_modal_downloading, pct
                    )
                } else {
                    format!("{} ({dl_mb:.2} MB)", self.s.update_modal_downloading)
                };
                self.draw_text(
                    &txt,
                    RectF::new(mx, status_y, mw, 16.0),
                    &self.fmt.small_bold,
                    self.pal.accent,
                );
                let pb = RectF::new(mx, status_y + 18.0, mw, 5.0);
                self.fill_rr(pb, 2.5, self.pal.surface_input);
                if *total > 0 {
                    let fw = (pb.w * (pct as f32 / 100.0)).clamp(0.0, pb.w);
                    if fw >= 2.0 {
                        self.fill_rr(RectF::new(pb.x, pb.y, fw, pb.h), 2.5, self.pal.green);
                    }
                }
            }
            UpdateDownloadStatus::Completed(path) => {
                let fname = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("LimpiaWindows.zip");
                let txt = format!("{} {fname}", self.s.update_modal_downloaded_prefix);
                self.draw_text(
                    &txt,
                    RectF::new(mx, status_y + 4.0, mw, 18.0),
                    &self.fmt.small_bold,
                    self.pal.green_soft,
                );
            }
            UpdateDownloadStatus::Failed(err) => {
                let txt = format!("{} ({err})", self.s.update_modal_download_failed);
                self.draw_text(
                    &txt,
                    RectF::new(mx, status_y + 4.0, mw, 18.0),
                    &self.fmt.small_bold,
                    self.pal.amber,
                );
            }
        }

        // Botón discreto "Omitir esta versión" (izquierda) + "Más tarde" + acción principal directa (derecha)
        let skip_ht = self.state.hover_level(HitId::UpdateSkip);
        let skip_bg = lerp_color(rgba(0, 0, 0, 0.0), self.pal.btn_hover, skip_ht);
        let skip_fg = lerp_color(self.pal.text_muted, self.pal.text, skip_ht);
        if skip_ht > 0.01 {
            self.fill_rr(l.update_btn_skip, 6.0, skip_bg);
        }
        self.draw_text(
            self.s.update_modal_skip,
            l.update_btn_skip.inset(6.0, 0.0),
            &self.fmt.small,
            skip_fg,
        );

        self.draw_button(
            HitId::UpdateLater,
            l.update_btn_later,
            self.s.update_modal_later,
            self.pal.btn_fill,
            self.pal.btn_hover,
            self.pal.border_strong,
            self.pal.text,
            true,
            false,
        );
        let (dl_label, dl_enabled, dl_fill, dl_hover) = match &self.state.update_download_status {
            UpdateDownloadStatus::Idle => (
                self.s.update_modal_download,
                true,
                self.pal.green,
                self.pal.green_hover,
            ),
            UpdateDownloadStatus::Downloading { .. } => (
                self.s.update_modal_downloading,
                false,
                self.pal.btn_fill,
                self.pal.btn_fill,
            ),
            UpdateDownloadStatus::Completed(_) => (
                self.s.update_modal_open_folder,
                true,
                self.pal.accent,
                lerp_color(self.pal.accent, self.pal.white, 0.14),
            ),
            UpdateDownloadStatus::Failed(_) => (
                self.s.update_modal_retry_download,
                true,
                self.pal.green,
                self.pal.green_hover,
            ),
        };
        let dl_fg = if dl_enabled {
            self.pal.white
        } else {
            self.pal.text_muted
        };
        self.draw_button(
            HitId::UpdateDownload,
            l.update_btn_download,
            dl_label,
            dl_fill,
            dl_hover,
            dl_fill,
            dl_fg,
            dl_enabled,
            true,
        );

        self.pop_popup_opacity_layer(layered);
        unsafe {
            self.rt.SetTransform(&matrix_identity());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssd_temperature_is_shown_exclusively_on_disk_health_tile() {
        assert!(!hw_tile_shows_ssd_temp(0));
        assert!(!hw_tile_shows_ssd_temp(1));
        assert!(!hw_tile_shows_ssd_temp(2), "GPU tile does not use SSD temperature slot");
        assert!(!hw_tile_shows_ssd_temp(3), "DISCO tile (next to SALUD DEL DISCO) must not duplicate SSD temperature");
        assert!(hw_tile_shows_ssd_temp(4), "SALUD DEL DISCO tile must display SSD temperature");
    }
}
