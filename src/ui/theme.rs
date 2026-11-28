use std::ffi::c_void;
use windows::Win32::Foundation::{BOOL, HWND};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};

#[inline]
pub const fn rgb(r: u8, g: u8, b: u8) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: (r as f32) / 255.0,
        g: (g as f32) / 255.0,
        b: (b as f32) / 255.0,
        a: 1.0,
    }
}

#[inline]
pub const fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: (r as f32) / 255.0,
        g: (g as f32) / 255.0,
        b: (b as f32) / 255.0,
        a,
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub is_dark: bool,
    pub bg: D2D1_COLOR_F,
    pub bg_colorref: u32,
    pub card: D2D1_COLOR_F,
    pub card_alt: D2D1_COLOR_F,
    pub surface_input: D2D1_COLOR_F,
    pub log_bg: D2D1_COLOR_F,
    pub tooltip_bg: D2D1_COLOR_F,
    pub border: D2D1_COLOR_F,
    pub border_strong: D2D1_COLOR_F,
    pub text: D2D1_COLOR_F,
    pub text_sub: D2D1_COLOR_F,
    pub text_muted: D2D1_COLOR_F,
    pub btn_fill: D2D1_COLOR_F,
    pub btn_hover: D2D1_COLOR_F,
    pub btn_pressed: D2D1_COLOR_F,
    pub disabled_fill: D2D1_COLOR_F,
    pub disabled_text: D2D1_COLOR_F,
    pub accent: D2D1_COLOR_F,
    pub accent_pill_bg: D2D1_COLOR_F,
    // Barra inferior azul Fluent de Windows 11 (#60CDFF oscuro / #0067C0 claro)
    pub status_blue: D2D1_COLOR_F,
    pub status_blue_border: D2D1_COLOR_F,
    pub status_blue_text: D2D1_COLOR_F,
    // Semáforo: Verde (acción/óptimo), Ámbar (Cancelar/Cancelado/advertencia), Rojo (solo errores)
    pub green: D2D1_COLOR_F,
    pub green_hover: D2D1_COLOR_F,
    pub green_soft: D2D1_COLOR_F,
    pub green_pill_bg: D2D1_COLOR_F,
    pub amber: D2D1_COLOR_F,
    pub amber_hover: D2D1_COLOR_F,
    pub amber_soft: D2D1_COLOR_F,
    pub amber_pill_bg: D2D1_COLOR_F,
    pub orange: D2D1_COLOR_F,
    pub orange_soft: D2D1_COLOR_F,
    pub orange_pill_bg: D2D1_COLOR_F,
    pub red: D2D1_COLOR_F,
    pub red_hover: D2D1_COLOR_F,
    pub red_soft: D2D1_COLOR_F,
    pub red_pill_bg: D2D1_COLOR_F,
    // Barra térmica degradada: normal (blanco) -> media (amarillo) -> alta (rojo)
    pub temp_track: D2D1_COLOR_F,
    pub temp_norm: D2D1_COLOR_F,
    pub temp_med: D2D1_COLOR_F,
    pub temp_high: D2D1_COLOR_F,
    pub scroll_track: D2D1_COLOR_F,
    pub scroll_thumb: D2D1_COLOR_F,
    pub scroll_thumb_hover: D2D1_COLOR_F,
    pub scroll_thumb_active: D2D1_COLOR_F,
    pub shimmer_glow: D2D1_COLOR_F,
    pub scrim: D2D1_COLOR_F,
    pub white: D2D1_COLOR_F,
}

impl Palette {
    pub const fn dark() -> Self {
        Self {
            is_dark: true,
            bg: rgb(32, 32, 32),           // Windows 11 Dark Mica base (#202020)
            bg_colorref: 0x0020_2020,      // BGR COLORREF
            card: rgb(43, 43, 43),         // #2B2B2B strictly opaque
            card_alt: rgb(52, 52, 52),     // #343434
            surface_input: rgb(28, 28, 28),
            log_bg: rgb(23, 24, 27),       // Fondo opaco oscuro para Registro de Actividad
            tooltip_bg: rgb(36, 38, 42),   // Tooltip 100 % opaco
            border: rgb(66, 66, 66),
            border_strong: rgb(92, 96, 104),
            text: rgb(245, 245, 245),
            text_sub: rgb(196, 196, 196),
            text_muted: rgb(150, 154, 162),
            btn_fill: rgb(56, 56, 56),
            btn_hover: rgb(68, 68, 68),
            btn_pressed: rgb(48, 48, 48),
            disabled_fill: rgb(46, 46, 46),
            disabled_text: rgb(118, 118, 118),
            accent: rgb(96, 205, 255),
            accent_pill_bg: rgb(24, 52, 68),
            // Azul claro Windows 11 (#60CDFF) con texto oscuro de alto contraste (WCAG AAA)
            status_blue: rgb(96, 205, 255),
            status_blue_border: rgb(134, 220, 255),
            status_blue_text: rgb(10, 22, 34),
            // Verde Windows 11
            green: rgb(22, 136, 42),
            green_hover: rgb(30, 158, 52),
            green_soft: rgb(74, 210, 98),
            green_pill_bg: rgb(22, 56, 30),
            // Ámbar (Cancelar, Cancelado, Advertencia)
            amber: rgb(206, 134, 12),
            amber_hover: rgb(226, 154, 28),
            amber_soft: rgb(246, 188, 68),
            amber_pill_bg: rgb(64, 48, 18),
            // Naranja (No Óptimo — diferenciado de Advertencia ámbar y Crítico rojo)
            orange: rgb(230, 106, 28),
            orange_soft: rgb(255, 152, 82),
            orange_pill_bg: rgb(74, 38, 16),
            // Rojo (Solo errores críticos)
            red: rgb(196, 43, 28),
            red_hover: rgb(216, 62, 46),
            red_soft: rgb(255, 114, 102),
            red_pill_bg: rgb(68, 24, 22),
            // Barra térmica (normal: blanco -> media: amarillo -> alta: rojo)
            temp_track: rgb(26, 28, 33),
            temp_norm: rgb(244, 247, 252),
            temp_med: rgb(252, 206, 48),
            temp_high: rgb(238, 60, 48),
            scroll_track: rgb(38, 39, 43),
            scroll_thumb: rgb(104, 108, 116),
            scroll_thumb_hover: rgb(138, 144, 156),
            scroll_thumb_active: rgb(96, 205, 255),
            shimmer_glow: rgba(255, 255, 255, 0.28),
            scrim: rgba(0, 0, 0, 0.54),
            white: rgb(255, 255, 255),
        }
    }

    pub const fn light() -> Self {
        Self {
            is_dark: false,
            bg: rgb(243, 243, 243),        // Windows 11 Light Mica base (#F3F3F3)
            bg_colorref: 0x00F3_F3F3,
            card: rgb(252, 252, 252),      // #FCFCFC strictly opaque
            card_alt: rgb(245, 246, 248),
            surface_input: rgb(238, 240, 243),
            log_bg: rgb(248, 249, 251),    // Fondo opaco claro para Registro de Actividad
            tooltip_bg: rgb(255, 255, 255),
            border: rgb(218, 221, 226),
            border_strong: rgb(180, 186, 196),
            text: rgb(26, 26, 26),
            text_sub: rgb(92, 96, 104),
            text_muted: rgb(122, 126, 134),
            btn_fill: rgb(247, 247, 247),
            btn_hover: rgb(236, 238, 242),
            btn_pressed: rgb(226, 229, 234),
            disabled_fill: rgb(235, 235, 235),
            disabled_text: rgb(156, 156, 156),
            accent: rgb(0, 103, 192),
            accent_pill_bg: rgb(225, 240, 254),
            // Azul Fluent Windows 11 (#0067C0) con texto blanco nítido
            status_blue: rgb(0, 103, 192),
            status_blue_border: rgb(0, 84, 158),
            status_blue_text: rgb(255, 255, 255),
            // Verde Windows 11
            green: rgb(15, 123, 15),
            green_hover: rgb(21, 146, 21),
            green_soft: rgb(15, 123, 15),
            green_pill_bg: rgb(223, 244, 225),
            // Ámbar (Cancelar, Cancelado, Advertencia)
            amber: rgb(194, 118, 0),
            amber_hover: rgb(214, 134, 8),
            amber_soft: rgb(168, 100, 0),
            amber_pill_bg: rgb(254, 242, 214),
            // Naranja (No Óptimo — diferenciado de Advertencia ámbar y Crítico rojo)
            orange: rgb(214, 86, 14),
            orange_soft: rgb(186, 68, 8),
            orange_pill_bg: rgb(254, 234, 218),
            // Rojo (Solo errores críticos)
            red: rgb(196, 43, 28),
            red_hover: rgb(174, 34, 20),
            red_soft: rgb(182, 34, 22),
            red_pill_bg: rgb(253, 231, 228),
            // Barra térmica (pista con contraste para que el blanco normal destaque también en modo claro)
            temp_track: rgb(196, 204, 216),
            temp_norm: rgb(255, 255, 255),
            temp_med: rgb(234, 174, 8),
            temp_high: rgb(216, 42, 30),
            scroll_track: rgb(232, 234, 239),
            scroll_thumb: rgb(172, 178, 188),
            scroll_thumb_hover: rgb(132, 139, 152),
            scroll_thumb_active: rgb(0, 103, 192),
            shimmer_glow: rgba(255, 255, 255, 0.36),
            scrim: rgba(16, 20, 26, 0.36),
            white: rgb(255, 255, 255),
        }
    }

    pub const fn for_dark(dark: bool) -> Self {
        if dark {
            Self::dark()
        } else {
            Self::light()
        }
    }
}

/// Sincroniza la barra de título DWM de Windows 11 y las esquinas redondeadas con el tema activo.
pub fn apply_dwm_window_theme(hwnd: HWND, pal: &Palette) {
    let dark_val = BOOL::from(pal.is_dark);
    let corner_pref = DWMWCP_ROUND;
    let caption_color: u32 = pal.bg_colorref;
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_val as *const _ as *const c_void,
            std::mem::size_of::<BOOL>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner_pref as *const _ as *const c_void,
            std::mem::size_of_val(&corner_pref) as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR,
            &caption_color as *const _ as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );
    }
}
