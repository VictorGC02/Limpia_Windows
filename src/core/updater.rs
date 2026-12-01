use serde::Deserialize;
use std::ffi::c_void;
use windows::core::PCWSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOW;

use crate::APP_VERSION;

pub const GITHUB_RELEASES_URL_PREFIX: &str = "https://github.com/VictorGC02/Limpia_Windows/releases";
const GITHUB_API_HOST: &str = "api.github.com";
const GITHUB_API_LATEST_PATH: &str = "/repos/VictorGC02/Limpia_Windows/releases/latest";

/// Cooldown de 6 horas para comprobaciones automáticas al iniciar (protege rate limit anónimo).
pub const AUTO_CHECK_COOLDOWN_SECS: u64 = 6 * 3600;
/// Límite estricto de lectura HTTP (256 KB) para respuestas JSON de GitHub Releases.
const MAX_HTTP_BODY_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SemVer {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl SemVer {
    /// Parsea `major.minor.patch` limpiando prefijo `v`/`V` y sufijos `-rc.1` / `+build`.
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim().trim_start_matches(['v', 'V']);
        let core = trimmed.split(['-', '+', ' ']).next()?;
        let mut parts = core.split('.');
        let major = parts.next()?.parse::<u32>().ok()?;
        let minor = parts.next()?.parse::<u32>().ok()?;
        let patch = parts.next().unwrap_or("0").parse::<u32>().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
        })
    }

    pub fn canonical(self) -> String {
        format!("{}.{}.{}", self.major, self.minor, self.patch)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateReleaseInfo {
    pub version: String,
    pub tag_name: String,
    pub name: String,
    pub html_url: String,
    pub notes: String,
    pub simulated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheckOutcome {
    Available(UpdateReleaseInfo),
    UpToDate { latest: String },
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct UpdateCheckResult {
    pub manual: bool,
    pub checked_epoch: u64,
    pub outcome: UpdateCheckOutcome,
}

#[derive(Debug, Deserialize)]
struct GitHubReleasePayload {
    #[serde(default)]
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

/// Guard RAII estricto para handles WinHTTP (`HINTERNET`), liberados deterministamente en `Drop`.
struct WinHttpHandle(*mut c_void);

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

/// Comprueba si `WCLEAN_SIMULATE_UPDATE` está configurada para pruebas QA inmediatas (ej. `9.9.9`).
pub fn simulated_update_version() -> Option<String> {
    std::env::var("WCLEAN_SIMULATE_UPDATE")
        .ok()
        .and_then(|v| SemVer::parse(&v).map(|sv| sv.canonical()))
}

/// Valida estrictamente que la URL de descarga pertenece a las Releases oficiales de este repositorio.
pub fn is_valid_release_url(url: &str) -> bool {
    let trimmed = url.trim();
    if !trimmed.starts_with(GITHUB_RELEASES_URL_PREFIX) {
        return false;
    }
    let rest = &trimmed[GITHUB_RELEASES_URL_PREFIX.len()..];
    if !rest.is_empty() && !rest.starts_with('/') {
        return false;
    }
    !trimmed
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
}

/// Decide si procede lanzar la comprobación automática al iniciar la aplicación.
/// Si `WCLEAN_SIMULATE_UPDATE` está presente, salta el cooldown de 6 h para QA inmediato.
pub fn should_run_auto_update_check(
    auto_check_enabled: bool,
    last_check_epoch: u64,
    now_epoch: u64,
    simulate_override: bool,
) -> bool {
    if simulate_override {
        return true;
    }
    if !auto_check_enabled {
        return false;
    }
    if last_check_epoch == 0 {
        return true;
    }
    now_epoch.saturating_sub(last_check_epoch) >= AUTO_CHECK_COOLDOWN_SECS
}

/// Decide si debe abrirse el modal automático "Actualización disponible" ante una release detectada.
/// Respeta `skipped_version` salvo cuando es manual o simulado por `WCLEAN_SIMULATE_UPDATE`.
pub fn should_show_update_popup(
    release: &UpdateReleaseInfo,
    current_version: &str,
    skipped_version: Option<&str>,
    manual: bool,
) -> bool {
    let (Some(remote_sv), Some(local_sv)) = (
        SemVer::parse(&release.version),
        SemVer::parse(current_version),
    ) else {
        return false;
    };
    if remote_sv <= local_sv {
        return false;
    }
    if !is_valid_release_url(&release.html_url) {
        return false;
    }
    if manual || release.simulated {
        return true;
    }
    if let Some(skip) = skipped_version.and_then(SemVer::parse) {
        if remote_sv <= skip {
            return false;
        }
    }
    true
}

/// Parsea el JSON de GitHub Releases `/releases/latest` y compara SemVer estrictamente contra `current_version`.
pub fn evaluate_release_json(body: &str, current_version: &str) -> UpdateCheckOutcome {
    let payload: GitHubReleasePayload = match serde_json::from_str(body) {
        Ok(p) => p,
        Err(e) => return UpdateCheckOutcome::Failed(format!("JSON inválido: {e}")),
    };
    if payload.draft || payload.prerelease {
        return UpdateCheckOutcome::UpToDate {
            latest: current_version.to_string(),
        };
    }
    let Some(remote_sv) = SemVer::parse(&payload.tag_name) else {
        return UpdateCheckOutcome::Failed("tag_name SemVer no reconocido".to_string());
    };
    let Some(local_sv) = SemVer::parse(current_version) else {
        return UpdateCheckOutcome::Failed("APP_VERSION SemVer inválido".to_string());
    };
    if remote_sv <= local_sv {
        return UpdateCheckOutcome::UpToDate {
            latest: remote_sv.canonical(),
        };
    }
    if !is_valid_release_url(&payload.html_url) {
        return UpdateCheckOutcome::Failed("URL de release fuera de dominio oficial".to_string());
    }
    let title = if payload.name.trim().is_empty() {
        format!("Limpia Windows v{}", remote_sv.canonical())
    } else {
        payload.name.trim().to_string()
    };
    let notes = sanitize_release_notes(&payload.body);
    UpdateCheckOutcome::Available(UpdateReleaseInfo {
        version: remote_sv.canonical(),
        tag_name: payload.tag_name.trim().to_string(),
        name: title,
        html_url: payload.html_url.trim().to_string(),
        notes,
        simulated: false,
    })
}

/// Limpia markdown básico de las notas de GitHub para lectura clara dentro del modal Direct2D.
pub fn sanitize_release_notes(raw: &str) -> String {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if !out.is_empty() && out.last().map(|s: &String| !s.is_empty()).unwrap_or(false) {
                out.push(String::new());
            }
            continue;
        }
        let cleaned = trimmed
            .trim_start_matches('#')
            .trim()
            .replace("**", "")
            .replace("__", "")
            .replace('`', "");
        if cleaned.is_empty() {
            continue;
        }
        if let Some(rest) = cleaned
            .strip_prefix("- ")
            .or_else(|| cleaned.strip_prefix("* "))
        {
            out.push(format!("• {}", rest.trim()));
        } else {
            out.push(cleaned);
        }
        if out.len() >= 48 {
            break;
        }
    }
    let joined = out.join("\n").trim().to_string();
    if joined.len() > 3500 {
        let mut end = 3500;
        while !joined.is_char_boundary(end) && end > 0 {
            end -= 1;
        }
        format!("{}...", &joined[..end])
    } else {
        joined
    }
}

/// Abre la URL oficial de la release en el navegador predeterminado previa validación estricta de prefijo.
pub fn open_release_url_in_browser(url: &str) -> bool {
    if !is_valid_release_url(url) {
        return false;
    }
    let url_w: Vec<u16> = format!("{url}\0").encode_utf16().collect();
    let op_w: Vec<u16> = "open\0".encode_utf16().collect();
    let res = unsafe {
        ShellExecuteW(
            HWND::default(),
            PCWSTR(op_w.as_ptr()),
            PCWSTR(url_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOW,
        )
    };
    (res.0 as isize) > 32
}

/// Ejecuta la consulta HTTPS a GitHub Releases (o devuelve el payload simulado si `WCLEAN_SIMULATE_UPDATE` está activa).
/// Diseñado para correr exclusivamente en un hilo secundario.
pub fn check_latest_release(current_version: &str) -> UpdateCheckOutcome {
    if let Some(sim_ver) = simulated_update_version() {
        let local_sv = SemVer::parse(current_version);
        let sim_sv = SemVer::parse(&sim_ver);
        if let (Some(rem), Some(loc)) = (sim_sv, local_sv) {
            if rem > loc {
                return UpdateCheckOutcome::Available(UpdateReleaseInfo {
                    version: rem.canonical(),
                    tag_name: format!("v{}", rem.canonical()),
                    name: format!("Limpia Windows v{} (QA Simulation)", rem.canonical()),
                    html_url: format!("{GITHUB_RELEASES_URL_PREFIX}/tag/v{}", rem.canonical()),
                    notes: "• QA simulated release triggered via WCLEAN_SIMULATE_UPDATE.\n• Verifies native updater modal, scroll area, Skip version, and browser launch guard.\n• No real network request was required.".to_string(),
                    simulated: true,
                });
            }
            return UpdateCheckOutcome::UpToDate {
                latest: rem.canonical(),
            };
        }
    }

    match fetch_github_latest_release_json() {
        Ok(json) => evaluate_release_json(&json, current_version),
        Err(e) => UpdateCheckOutcome::Failed(e),
    }
}

fn fetch_github_latest_release_json() -> Result<String, String> {
    let ua_w: Vec<u16> = format!("LimpiaWindows/{APP_VERSION}\0")
        .encode_utf16()
        .collect();
    let session = WinHttpHandle(unsafe {
        WinHttpOpen(
            PCWSTR(ua_w.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    });
    if session.0.is_null() {
        return Err("WinHttpOpen failed".to_string());
    }

    // Timeouts estrictos: resolve=4s, connect=4s, send=4s, receive=6s
    unsafe {
        let _ = WinHttpSetTimeouts(session.0, 4000, 4000, 4000, 6000);
    }

    let host_w: Vec<u16> = format!("{GITHUB_API_HOST}\0").encode_utf16().collect();
    let conn = WinHttpHandle(unsafe { WinHttpConnect(session.0, PCWSTR(host_w.as_ptr()), 443, 0) });
    if conn.0.is_null() {
        return Err("WinHttpConnect failed".to_string());
    }

    let verb_w: Vec<u16> = "GET\0".encode_utf16().collect();
    let path_w: Vec<u16> = format!("{GITHUB_API_LATEST_PATH}\0")
        .encode_utf16()
        .collect();
    let req = WinHttpHandle(unsafe {
        WinHttpOpenRequest(
            conn.0,
            PCWSTR(verb_w.as_ptr()),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        )
    });
    if req.0.is_null() {
        return Err("WinHttpOpenRequest failed".to_string());
    }

    let headers_w: Vec<u16> = "Accept: application/vnd.github+json\r\n"
        .encode_utf16()
        .collect();
    unsafe {
        WinHttpSendRequest(req.0, Some(&headers_w), None, 0, 0, 0)
            .map_err(|e| format!("WinHttpSendRequest: {e}"))?;
        WinHttpReceiveResponse(req.0, std::ptr::null_mut())
            .map_err(|e| format!("WinHttpReceiveResponse: {e}"))?;
    }

    let mut status_code = 0u32;
    let mut status_len = std::mem::size_of::<u32>() as u32;
    let ok_status = unsafe {
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status_code as *mut u32 as *mut c_void),
            &mut status_len,
            std::ptr::null_mut(),
        )
    };
    if ok_status.is_err() || status_code != 200 {
        return Err(format!("HTTP {status_code}"));
    }

    let mut body = Vec::with_capacity(8192);
    let mut chunk = [0u8; 8192];
    loop {
        let mut avail = 0u32;
        unsafe {
            WinHttpQueryDataAvailable(req.0, &mut avail)
                .map_err(|e| format!("WinHttpQueryDataAvailable: {e}"))?;
        }
        if avail == 0 {
            break;
        }
        let remaining_cap = MAX_HTTP_BODY_BYTES.saturating_sub(body.len());
        if remaining_cap == 0 {
            return Err("Response exceeds 256 KB safety limit".to_string());
        }
        let to_read = (avail as usize).min(chunk.len()).min(remaining_cap) as u32;
        let mut read = 0u32;
        unsafe {
            WinHttpReadData(req.0, chunk.as_mut_ptr() as *mut c_void, to_read, &mut read)
                .map_err(|e| format!("WinHttpReadData: {e}"))?;
        }
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read as usize]);
    }

    String::from_utf8(body).map_err(|e| format!("UTF-8 decode error: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_parsing_and_comparison_handles_prefixes_and_suffixes() {
        let cur = SemVer::parse("1.3.2").unwrap();
        assert!(SemVer::parse("v1.3.3").unwrap() > cur);
        assert!(SemVer::parse("V1.4.0").unwrap() > cur);
        assert!(SemVer::parse("2.0.0").unwrap() > cur);
        assert_eq!(SemVer::parse("v1.3.2").unwrap(), cur);
        assert!(SemVer::parse("v1.3.1").unwrap() < cur);
        assert_eq!(SemVer::parse("v1.3.3-rc.1+build5").unwrap(), SemVer::parse("1.3.3").unwrap());
        assert!(SemVer::parse("not-a-version").is_none());
    }

    #[test]
    fn release_json_filters_drafts_prereleases_and_invalid_urls() {
        let valid_newer = r###"{
            "tag_name": "v1.4.0",
            "name": "Limpia Windows v1.4.0",
            "html_url": "https://github.com/VictorGC02/Limpia_Windows/releases/tag/v1.4.0",
            "body": "## Changes\n- Faster scan\n- Cleaner UI",
            "draft": false,
            "prerelease": false
        }"###;
        match evaluate_release_json(valid_newer, "1.3.2") {
            UpdateCheckOutcome::Available(info) => {
                assert_eq!(info.version, "1.4.0");
                assert!(info.notes.contains("• Faster scan"));
            }
            other => panic!("Expected Available, got {other:?}"),
        }

        // Igual o anterior -> UpToDate
        let same = valid_newer.replace("v1.4.0", "v1.3.2");
        assert!(matches!(
            evaluate_release_json(&same, "1.3.2"),
            UpdateCheckOutcome::UpToDate { .. }
        ));
        let older = valid_newer.replace("v1.4.0", "v1.3.1");
        assert!(matches!(
            evaluate_release_json(&older, "1.3.2"),
            UpdateCheckOutcome::UpToDate { .. }
        ));

        // Draft y prerelease son ignorados
        let draft = valid_newer.replace("\"draft\": false", "\"draft\": true");
        assert!(matches!(
            evaluate_release_json(&draft, "1.3.2"),
            UpdateCheckOutcome::UpToDate { .. }
        ));
        let pre = valid_newer.replace("\"prerelease\": false", "\"prerelease\": true");
        assert!(matches!(
            evaluate_release_json(&pre, "1.3.2"),
            UpdateCheckOutcome::UpToDate { .. }
        ));

        // URL maliciosa/ajena al repositorio oficial es rechazada
        let evil_url = valid_newer.replace(
            "https://github.com/VictorGC02/Limpia_Windows/releases/tag/v1.4.0",
            "https://evil.example.com/Limpia_Windows/releases/tag/v1.4.0",
        );
        assert!(matches!(
            evaluate_release_json(&evil_url, "1.3.2"),
            UpdateCheckOutcome::Failed(_)
        ));
    }

    #[test]
    fn popup_policy_respects_cooldown_skipped_version_manual_and_simulation_override() {
        // Cooldown de 6 horas
        assert!(should_run_auto_update_check(true, 0, 1_800_000_000, false));
        assert!(!should_run_auto_update_check(
            true,
            1_800_000_000,
            1_800_003_600,
            false
        ));
        assert!(should_run_auto_update_check(
            true,
            1_800_000_000,
            1_800_000_000 + AUTO_CHECK_COOLDOWN_SECS,
            false
        ));
        assert!(!should_run_auto_update_check(false, 0, 1_800_000_000, false));
        // Simulación QA salta el cooldown incluso si auto_check_enabled=false
        assert!(should_run_auto_update_check(
            false,
            1_800_000_000,
            1_800_000_010,
            true
        ));

        // Validación estricta de URL
        assert!(is_valid_release_url(
            "https://github.com/VictorGC02/Limpia_Windows/releases/tag/v1.4.0"
        ));
        assert!(is_valid_release_url(
            "https://github.com/VictorGC02/Limpia_Windows/releases"
        ));
        assert!(!is_valid_release_url(
            "https://github.com/VictorGC02/Limpia_Windows/releases-evil.com"
        ));
        assert!(!is_valid_release_url("javascript:alert(1)"));

        // skippedUpdateVersion suprime automático hasta una versión superior, pero no manual ni simulado
        let rel = UpdateReleaseInfo {
            version: "1.4.0".to_string(),
            tag_name: "v1.4.0".to_string(),
            name: "Limpia Windows v1.4.0".to_string(),
            html_url: "https://github.com/VictorGC02/Limpia_Windows/releases/tag/v1.4.0"
                .to_string(),
            notes: "• Mejoras".to_string(),
            simulated: false,
        };
        assert!(should_show_update_popup(&rel, "1.3.2", None, false));
        assert!(!should_show_update_popup(&rel, "1.3.2", Some("1.4.0"), false));
        assert!(should_show_update_popup(&rel, "1.3.2", Some("1.3.9"), false));
        assert!(should_show_update_popup(&rel, "1.3.2", Some("1.4.0"), true));

        let mut sim_rel = rel.clone();
        sim_rel.simulated = true;
        assert!(should_show_update_popup(&sim_rel, "1.3.2", Some("9.9.9"), false));
    }
}
