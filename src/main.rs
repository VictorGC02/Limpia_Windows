#![cfg_attr(not(test), windows_subsystem = "windows")]

mod changelog;
mod core;
mod eta;
mod hardware;
mod i18n;
mod metrics;
mod ui;

use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, LPARAM, WPARAM};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, PostMessageW, SetForegroundWindow, ShowWindow, SW_RESTORE, WM_APP,
};

pub const APP_VERSION: &str = "1.3.2";
pub const WINDOW_CLASS: &str = "LimpiaWindowsNativeD2DClass";
pub const WINDOW_TITLE: &str = "Limpia Windows";
pub const WM_APP_RESTORE_FROM_TRAY: u32 = WM_APP + 3;

fn main() {
    // Activar DPI Per-Monitor V2 antes de crear cualquier ventana
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    // Garantizar instancia única
    let mutex = unsafe { CreateMutexW(None, false, w!("Local\\LimpiaWindows_v1_SingleInstance")) };
    if let Ok(handle) = mutex {
        let already = unsafe { GetLastError() == ERROR_ALREADY_EXISTS };
        if already {
            unsafe {
                if let Ok(existing) = FindWindowW(w!("LimpiaWindowsNativeD2DClass"), None) {
                    if !existing.0.is_null() {
                        let _ = PostMessageW(
                            existing,
                            WM_APP_RESTORE_FROM_TRAY,
                            WPARAM(0),
                            LPARAM(0),
                        );
                        let _ = ShowWindow(existing, SW_RESTORE);
                        let _ = SetForegroundWindow(existing);
                    }
                }
                let _ = CloseHandle(handle);
            }
            return;
        }

        let _ = ui::run_app();
        unsafe {
            let _ = CloseHandle(handle);
        }
    } else {
        let _ = ui::run_app();
    }
}
