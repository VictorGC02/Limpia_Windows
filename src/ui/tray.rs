use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, LoadIconW, PostMessageW,
    RegisterWindowMessageW, SetForegroundWindow, ShowWindow, TrackPopupMenu, HICON, HMENU,
    IDI_APPLICATION, MF_SEPARATOR, MF_STRING, SW_HIDE, SW_RESTORE, SW_SHOW, TPM_BOTTOMALIGN,
    TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_NULL,
};

use crate::i18n::{tr, Language};

pub const WM_APP_TRAY: u32 = WM_APP + 2;
pub const TRAY_ICON_UID: u32 = 1;
pub const IDM_TRAY_RESTORE: u32 = 1001;
pub const IDM_TRAY_EXIT: u32 = 1002;

/// Máquina de estados pura de la bandeja del sistema (testeable sin abrir ventanas Win32).
#[derive(Debug, Clone, Default)]
pub struct TrayState {
    pub hidden_in_tray: bool,
    pub completed_while_hidden: bool,
    pub last_tooltip: String,
    last_tooltip_sent_at: Option<Instant>,
}

impl TrayState {
    pub fn should_suppress_render(&self) -> bool {
        self.hidden_in_tray
    }

    #[cfg(test)]
    pub fn should_suppress_ui_wake(&self) -> bool {
        self.hidden_in_tray
    }

    pub fn enter_tray(&mut self, tooltip: String, now: Instant) {
        self.hidden_in_tray = true;
        self.completed_while_hidden = false;
        self.last_tooltip = tooltip;
        self.last_tooltip_sent_at = Some(now);
    }

    pub fn restore_from_tray(&mut self) {
        self.hidden_in_tray = false;
        self.completed_while_hidden = false;
        self.last_tooltip_sent_at = None;
    }

    pub fn mark_completed_in_tray(&mut self, lang: Language, now: Instant) -> Option<String> {
        if !self.hidden_in_tray {
            return None;
        }
        self.completed_while_hidden = true;
        let tip = tr(lang).tray_tip_completed.to_string();
        self.last_tooltip = tip.clone();
        self.last_tooltip_sent_at = Some(now);
        Some(tip)
    }

    /// Limita las actualizaciones de `NIM_MODIFY` del tooltip a máx. 1 Hz salvo cambio relevante.
    pub fn should_update_tooltip(&mut self, next_tip: &str, now: Instant) -> bool {
        if !self.hidden_in_tray || next_tip == self.last_tooltip {
            return false;
        }
        if let Some(prev) = self.last_tooltip_sent_at {
            if now.duration_since(prev) < Duration::from_secs(1) {
                return false;
            }
        }
        self.last_tooltip = next_tip.to_string();
        self.last_tooltip_sent_at = Some(now);
        true
    }

    pub fn format_tooltip(
        lang: Language,
        running: bool,
        profile_short: &str,
        pct: i32,
        eta_txt: &str,
        completed_in_tray: bool,
    ) -> String {
        let s = tr(lang);
        if completed_in_tray && !running {
            return s.tray_tip_completed.to_string();
        }
        if running {
            let clean_pct = pct.clamp(0, 100);
            if eta_txt.is_empty() {
                format!("Limpia Windows · {profile_short} ({clean_pct}%)")
            } else {
                format!("Limpia Windows · {profile_short} ({clean_pct}% · {eta_txt})")
            }
        } else {
            s.tray_tip_idle.to_string()
        }
    }

    /// Codifica un texto en un buffer fijo `[u16; N]` de `NOTIFYICONDATAW` (`szTip`, `szInfoTitle`, `szInfo`)
    /// respetando siempre el terminador NUL final (`<= N-1` unidades UTF-16 + `0u16`) sin partir pares sustitutos.
    pub fn encode_nid_fixed<const N: usize>(text: &str) -> [u16; N] {
        let mut buf = [0u16; N];
        if N <= 1 {
            return buf;
        }
        let max_units = N - 1;
        let mut idx = 0usize;
        for ch in text.chars() {
            let mut tmp = [0u16; 2];
            let encoded = ch.encode_utf16(&mut tmp);
            if idx + encoded.len() > max_units {
                break;
            }
            for &unit in encoded.iter() {
                buf[idx] = unit;
                idx += 1;
            }
        }
        buf[idx] = 0;
        buf
    }

    /// Codifica un texto en el buffer fijo `szTip: [u16; 128]` de `NOTIFYICONDATAW`.
    pub fn encode_nid_tip(tip: &str) -> [u16; 128] {
        Self::encode_nid_fixed::<128>(tip)
    }
}

struct MenuGuard(HMENU);
impl Drop for MenuGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DestroyMenu(self.0);
            }
        }
    }
}

/// Controlador Win32 nativo de la bandeja del sistema (`Shell_NotifyIconW` + menú contextual RAII).
pub struct TrayController {
    hwnd: HWND,
    icon_added: bool,
    wm_taskbar_created: u32,
    pub state: TrayState,
}

impl TrayController {
    pub fn new() -> Self {
        let wm_taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        Self {
            hwnd: HWND::default(),
            icon_added: false,
            wm_taskbar_created,
            state: TrayState::default(),
        }
    }

    pub fn taskbar_created_msg(&self) -> u32 {
        self.wm_taskbar_created
    }

    fn load_app_icon() -> HICON {
        unsafe {
            if let Ok(hinst) = GetModuleHandleW(None) {
                #[allow(clippy::manual_dangling_ptr)]
                let icon_res_id = PCWSTR(1usize as *const u16);
                if let Ok(ico) = LoadIconW(hinst, icon_res_id) {
                    if !ico.is_invalid() {
                        return ico;
                    }
                }
            }
            LoadIconW(None, IDI_APPLICATION).unwrap_or_default()
        }
    }

    fn build_nid(hwnd: HWND, tip: &str) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ICON_UID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_APP_TRAY,
            hIcon: Self::load_app_icon(),
            szTip: TrayState::encode_nid_tip(tip),
            ..Default::default()
        }
    }

    /// Añade el icono a la bandeja del sistema y oculta la ventana principal (`SW_HIDE`,
    /// desapareciendo de la barra de tareas y de `Alt+Tab`).
    pub fn hide_to_tray(&mut self, hwnd: HWND, tip: &str) -> bool {
        self.hwnd = hwnd;
        let nid = Self::build_nid(hwnd, tip);
        let ok = unsafe {
            if self.icon_added {
                Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool()
            } else {
                Shell_NotifyIconW(NIM_ADD, &nid).as_bool()
            }
        };
        if ok {
            self.icon_added = true;
            self.state.enter_tray(tip.to_string(), Instant::now());
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
        ok
    }

    fn build_tip_only_nid(hwnd: HWND, tip: &str) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ICON_UID,
            uFlags: NIF_TIP,
            szTip: TrayState::encode_nid_tip(tip),
            ..Default::default()
        }
    }

    pub fn update_tooltip_throttled(&mut self, hwnd: HWND, tip: &str) {
        if !self.icon_added {
            return;
        }
        if self.state.should_update_tooltip(tip, Instant::now()) {
            let nid = Self::build_tip_only_nid(hwnd, tip);
            unsafe {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
            }
        }
    }

    pub fn force_tooltip(&mut self, hwnd: HWND, tip: &str) {
        if !self.icon_added {
            return;
        }
        self.state.last_tooltip = tip.to_string();
        let nid = Self::build_tip_only_nid(hwnd, tip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    /// Dispara una notificación nativa de Windows desde el icono de bandeja activo (sin crear iconos duplicados).
    pub fn show_completion_balloon(&mut self, hwnd: HWND, title: &str, body: &str) {
        if !self.icon_added {
            return;
        }
        self.state.last_tooltip = body.to_string();
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ICON_UID,
            uFlags: NIF_TIP | NIF_INFO,
            szTip: TrayState::encode_nid_tip(body),
            szInfoTitle: TrayState::encode_nid_fixed::<64>(title),
            szInfo: TrayState::encode_nid_fixed::<256>(body),
            dwInfoFlags: NIIF_INFO,
            ..Default::default()
        };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn restore_from_tray(&mut self, hwnd: HWND) {
        self.remove_icon();
        self.state.restore_from_tray();
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        }
    }

    /// Re-añade el icono automáticamente si `explorer.exe` se reinicia estando la app oculta.
    pub fn on_taskbar_created(&mut self, hwnd: HWND) {
        if self.state.hidden_in_tray {
            self.hwnd = hwnd;
            let nid = Self::build_nid(hwnd, &self.state.last_tooltip);
            let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid).as_bool() };
            self.icon_added = ok;
        }
    }

    /// Muestra el menú contextual nativo Win32 (`Abrir / Restaurar` y `Salir`) en la posición del cursor,
    /// liberando siempre el `HMENU` con `MenuGuard` (`DestroyMenu`).
    pub fn show_context_menu(&self, hwnd: HWND, lang: Language) -> Option<u32> {
        let s = tr(lang);
        let hmenu = unsafe { CreatePopupMenu() }.ok()?;
        let _guard = MenuGuard(hmenu);

        let mut open_w: Vec<u16> = s.tray_open_restore.encode_utf16().collect();
        open_w.push(0);
        let mut exit_w: Vec<u16> = s.tray_exit.encode_utf16().collect();
        exit_w.push(0);

        unsafe {
            let _ = AppendMenuW(
                hmenu,
                MF_STRING,
                IDM_TRAY_RESTORE as usize,
                PCWSTR(open_w.as_ptr()),
            );
            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(
                hmenu,
                MF_STRING,
                IDM_TRAY_EXIT as usize,
                PCWSTR(exit_w.as_ptr()),
            );

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd);
            let cmd = TrackPopupMenu(
                hmenu,
                TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_RETURNCMD | TPM_NONOTIFY,
                pt.x,
                pt.y,
                0,
                hwnd,
                None,
            );
            let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
            if cmd.0 != 0 {
                Some(cmd.0 as u32)
            } else {
                None
            }
        }
    }

    pub fn remove_icon(&mut self) {
        if self.icon_added && !self.hwnd.0.is_null() {
            let nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: TRAY_ICON_UID,
                ..Default::default()
            };
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
        }
        self.icon_added = false;
    }
}

impl Default for TrayController {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for TrayController {
    fn drop(&mut self) {
        self.remove_icon();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_state_transitions_suppress_render_and_localize_tooltips() {
        let mut st = TrayState::default();
        assert!(!st.hidden_in_tray);
        assert!(!st.should_suppress_render());
        assert!(!st.should_suppress_ui_wake());

        let t0 = Instant::now();
        let tip_es = TrayState::format_tooltip(Language::Es, true, "Estándar", 42, "ETA ~6s", false);
        assert!(tip_es.contains("Estándar") && tip_es.contains("42%") && tip_es.contains("ETA ~6s"));

        let tip_en = TrayState::format_tooltip(Language::En, true, "Standard", 75, "ETA ~2s", false);
        assert!(tip_en.contains("Standard") && tip_en.contains("75%") && tip_en.contains("ETA ~2s"));

        // Al entrar en bandeja -> 0 FPS y supresión de wakeups de telemetría UI
        st.enter_tray(tip_es, t0);
        assert!(st.hidden_in_tray);
        assert!(st.should_suppress_render());
        assert!(st.should_suppress_ui_wake());

        // Throttling de 1 Hz sobre tooltip
        assert!(!st.should_update_tooltip("Limpia Windows · Estándar (43%)", t0 + Duration::from_millis(200)));
        assert!(st.should_update_tooltip("Limpia Windows · Estándar (45%)", t0 + Duration::from_secs(2)));

        // Finalización estando oculta en bandeja -> actualiza tooltip a completado en ES/EN
        let done_es = st.mark_completed_in_tray(Language::Es, t0 + Duration::from_secs(5)).unwrap();
        assert!(done_es.contains("completado"));
        let done_en = st.mark_completed_in_tray(Language::En, t0 + Duration::from_secs(6)).unwrap();
        assert!(done_en.contains("completed"));
        assert!(st.completed_while_hidden);

        // Restauración -> reactiva renderizado y limpia estado
        st.restore_from_tray();
        assert!(!st.hidden_in_tray);
        assert!(!st.completed_while_hidden);
        assert!(!st.should_suppress_render());
    }

    #[test]
    fn tray_tip_utf16_encoding_truncates_safely_within_128_units() {
        let long = "Limpia Windows · ".to_string() + &"áéíóú🚀".repeat(40);
        let encoded = TrayState::encode_nid_tip(&long);
        assert_eq!(encoded[127], 0, "NUL terminator must be present within [u16; 128]");
        let nul_pos = encoded.iter().position(|&c| c == 0).unwrap();
        assert!(nul_pos <= 127);
        // Decodificar sin errores UTF-16 demuestra que ningún par sustituto fue partido
        assert!(String::from_utf16(&encoded[..nul_pos]).is_ok());

        let title64 = TrayState::encode_nid_fixed::<64>(&long);
        assert_eq!(title64[63], 0);
        let t_nul = title64.iter().position(|&c| c == 0).unwrap();
        assert!(t_nul <= 63 && String::from_utf16(&title64[..t_nul]).is_ok());

        let info256 = TrayState::encode_nid_fixed::<256>(&long);
        assert_eq!(info256[255], 0);
        let i_nul = info256.iter().position(|&c| c == 0).unwrap();
        assert!(i_nul <= 255 && String::from_utf16(&info256[..i_nul]).is_ok());

        // Verificar que las actualizaciones de tooltip jamás activan NIF_INFO (sin globos fantasma)
        let tip_nid = TrayController::build_tip_only_nid(HWND::default(), "Limpia Windows · 50%");
        assert_eq!(tip_nid.cbSize, std::mem::size_of::<NOTIFYICONDATAW>() as u32);
        assert_eq!(tip_nid.uFlags, NIF_TIP);
        assert_eq!(tip_nid.uFlags.0 & NIF_INFO.0, 0);
    }
}
