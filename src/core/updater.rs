use serde::Deserialize;
use std::ffi::c_void;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::PCWSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOW;

use crate::APP_VERSION;

pub const GITHUB_RELEASES_URL_PREFIX: &str = "https://github.com/VictorGC02/Limpia_Windows/releases";
pub const GITHUB_RELEASES_DOWNLOAD_PREFIX: &str =
    "https://github.com/VictorGC02/Limpia_Windows/releases/download/";
const GITHUB_WEB_ORIGIN: &str = "https://github.com";
const GITHUB_WEB_HOST: &str = "github.com";
const GITHUB_API_HOST: &str = "api.github.com";
const GITHUB_API_LATEST_PATH: &str = "/repos/VictorGC02/Limpia_Windows/releases/latest";

/// Cooldown de 6 horas para comprobaciones automáticas al iniciar (protege rate limit anónimo).
pub const AUTO_CHECK_COOLDOWN_SECS: u64 = 6 * 3600;
/// Límite estricto de lectura HTTP (256 KB) para respuestas JSON de GitHub Releases.
const MAX_HTTP_BODY_BYTES: usize = 256 * 1024;
/// Límite de seguridad para descarga directa del archivo portable ZIP (64 MB).
const MAX_RELEASE_ZIP_BYTES: usize = 64 * 1024 * 1024;
const MIN_RELEASE_ZIP_BYTES: usize = 64 * 1024;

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
    pub download_url: Option<String>,
    pub asset_name: Option<String>,
    pub asset_size: u64,
    pub notes: String,
    pub simulated: bool,
}

#[derive(Debug, Clone)]
pub enum UpdateDownloadEvent {
    Progress { downloaded: u64, total: u64 },
    Completed(PathBuf),
    Failed(String),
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
struct GitHubReleaseAsset {
    #[serde(default)]
    name: String,
    #[serde(default)]
    browser_download_url: String,
    #[serde(default)]
    size: u64,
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
    #[serde(default)]
    assets: Vec<GitHubReleaseAsset>,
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

/// Guard RAII que garantiza la eliminación del archivo temporal `.part` si la descarga
/// se cancela, falla o aborta antes de completar el `rename` atómico al `.zip` final.
struct PartFileGuard {
    path: PathBuf,
    armed: bool,
}

impl PartFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for PartFileGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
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

/// Valida estrictamente que la URL de descarga directa apunta a un `.zip` dentro de
/// `https://github.com/VictorGC02/Limpia_Windows/releases/download/`.
pub fn is_valid_asset_download_url(url: &str) -> bool {
    let trimmed = url.trim();
    if !trimmed.starts_with(GITHUB_RELEASES_DOWNLOAD_PREFIX) {
        return false;
    }
    if !trimmed.to_ascii_lowercase().ends_with(".zip") {
        return false;
    }
    if trimmed.contains("..") {
        return false;
    }
    !trimmed
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
}

/// Valida que el nombre de archivo del asset `.zip` es un único segmento seguro sin separadores de ruta.
pub fn sanitize_asset_filename(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.contains(':')
        || !trimmed.to_ascii_lowercase().ends_with(".zip")
    {
        return None;
    }
    if trimmed
        .chars()
        .any(|c| c.is_control() || matches!(c, '<' | '>' | '"' | '|' | '?' | '*'))
    {
        return None;
    }
    Some(trimmed.to_string())
}

fn select_portable_zip_asset(assets: &[GitHubReleaseAsset]) -> Option<(String, String, u64)> {
    let mut fallback: Option<(String, String, u64)> = None;
    for a in assets {
        let Some(clean_name) = sanitize_asset_filename(&a.name) else {
            continue;
        };
        let url = a.browser_download_url.trim();
        if !is_valid_asset_download_url(url) {
            continue;
        }
        let lower = clean_name.to_ascii_lowercase();
        if lower.contains("limpiawindows") {
            return Some((url.to_string(), clean_name, a.size));
        }
        if fallback.is_none() {
            fallback = Some((url.to_string(), clean_name, a.size));
        }
    }
    fallback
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
    let (download_url, asset_name, asset_size) = match select_portable_zip_asset(&payload.assets) {
        Some((url, name, size)) => (Some(url), Some(name), size),
        None => (None, None, 0),
    };
    UpdateCheckOutcome::Available(UpdateReleaseInfo {
        version: remote_sv.canonical(),
        tag_name: payload.tag_name.trim().to_string(),
        name: title,
        html_url: payload.html_url.trim().to_string(),
        download_url,
        asset_name,
        asset_size,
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

/// Abre la URL oficial de la release en el navegador predeterminado previa validación estricta de prefijo
/// (solo usado como fallback si la release no incluye un `.zip` descargable directamente).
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

/// Resuelve la carpeta de Descargas del usuario (`%USERPROFILE%\Downloads`), con fallback seguro a `fallback_dir`.
pub fn resolve_downloads_dir(fallback_dir: &Path) -> PathBuf {
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let dl = PathBuf::from(profile).join("Downloads");
        if dl.is_dir() {
            return dl;
        }
    }
    fallback_dir.to_path_buf()
}

/// Abre el Explorador de Windows seleccionando directamente el archivo descargado (sin abrir navegador).
pub fn reveal_file_in_explorer(path: &Path) -> bool {
    if !path.exists() {
        return false;
    }
    Command::new("explorer.exe")
        .arg(format!("/select,{}", path.display()))
        .spawn()
        .is_ok()
}

fn run_part_download<N, F>(
    part_path: &Path,
    final_path: &Path,
    total_expected: u64,
    cancel: &AtomicBool,
    mut next_chunk: N,
    on_progress: F,
) -> Result<PathBuf, String>
where
    N: FnMut(&mut [u8]) -> Result<usize, String>,
    F: Fn(u64, u64),
{
    if cancel.load(Ordering::Relaxed) {
        return Err("Descarga cancelada".to_string());
    }
    let _ = fs::remove_file(part_path);
    let mut part_guard = PartFileGuard::new(part_path.to_path_buf());

    let write_res: Result<usize, String> = (|| {
        let mut file = fs::File::create(part_path).map_err(|e| format!("File create: {e}"))?;
        let mut buf = vec![0u8; 32_768];
        let mut total_written = 0usize;
        let mut magic = [0u8; 4];
        let mut magic_len = 0usize;

        on_progress(0, total_expected);
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("Descarga cancelada".to_string());
            }
            let read = next_chunk(&mut buf)?;
            if read == 0 {
                break;
            }
            let slice = &buf[..read];
            if magic_len < 4 {
                let take = (4 - magic_len).min(slice.len());
                magic[magic_len..magic_len + take].copy_from_slice(&slice[..take]);
                magic_len += take;
            }
            file.write_all(slice)
                .map_err(|e| format!("File write: {e}"))?;
            total_written += slice.len();
            if total_written > MAX_RELEASE_ZIP_BYTES {
                return Err("El paquete excede el límite de seguridad de 64 MB".to_string());
            }
            on_progress(total_written as u64, total_expected);
        }
        file.flush().map_err(|e| format!("File flush: {e}"))?;
        if cancel.load(Ordering::Relaxed) {
            return Err("Descarga cancelada".to_string());
        }
        if total_written < MIN_RELEASE_ZIP_BYTES {
            return Err("El archivo descargado es demasiado pequeño".to_string());
        }
        if magic != *b"PK\x03\x04" {
            return Err("El archivo descargado no tiene cabecera ZIP válida".to_string());
        }
        Ok(total_written)
    })();

    // `file` ya está cerrado al salir del closure; si hay error, `part_guard` borra `part_path` en Drop.
    write_res?;

    if final_path.exists() {
        let _ = fs::remove_file(final_path);
    }
    fs::rename(part_path, final_path)
        .map_err(|e| format!("No se pudo guardar el ZIP final: {e}"))?;
    part_guard.disarm();
    Ok(final_path.to_path_buf())
}

/// Descarga directamente el `.zip` portable oficial de GitHub Releases vía WinHTTP nativo (siguiendo
/// redirecciones HTTPS de GitHub CDN) sin abrir ningún navegador, verificando cabecera ZIP (`PK\x03\x04`)
/// y escribiendo atómicamente vía archivo temporal `.part` con limpieza RAII y cancelación atómica.
pub fn download_release_zip_direct<F>(
    download_url: &str,
    asset_name: &str,
    expected_size: u64,
    fallback_dir: &Path,
    cancel: &AtomicBool,
    on_progress: F,
) -> Result<PathBuf, String>
where
    F: Fn(u64, u64),
{
    if cancel.load(Ordering::Relaxed) {
        return Err("Descarga cancelada".to_string());
    }
    if !is_valid_asset_download_url(download_url) {
        return Err("URL de descarga fuera del repositorio oficial".to_string());
    }
    let clean_name =
        sanitize_asset_filename(asset_name).ok_or_else(|| "Nombre de asset inválido".to_string())?;
    let rel_path = download_url
        .trim()
        .strip_prefix(GITHUB_WEB_ORIGIN)
        .ok_or_else(|| "Prefijo de origen GitHub inválido".to_string())?;

    let dest_dir = resolve_downloads_dir(fallback_dir);
    let _ = fs::create_dir_all(&dest_dir);
    let final_path = dest_dir.join(&clean_name);
    let part_path = dest_dir.join(format!("{clean_name}.part"));
    let _ = fs::remove_file(&part_path);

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
    unsafe {
        let _ = WinHttpSetTimeouts(session.0, 6000, 6000, 6000, 30_000);
    }

    let host_w: Vec<u16> = format!("{GITHUB_WEB_HOST}\0").encode_utf16().collect();
    let conn = WinHttpHandle(unsafe { WinHttpConnect(session.0, PCWSTR(host_w.as_ptr()), 443, 0) });
    if conn.0.is_null() {
        return Err("WinHttpConnect failed".to_string());
    }

    let verb_w: Vec<u16> = "GET\0".encode_utf16().collect();
    let path_w: Vec<u16> = format!("{rel_path}\0").encode_utf16().collect();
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

    unsafe {
        WinHttpSendRequest(req.0, None, None, 0, 0, 0)
            .map_err(|e| format!("WinHttpSendRequest: {e}"))?;
        WinHttpReceiveResponse(req.0, std::ptr::null_mut())
            .map_err(|e| format!("WinHttpReceiveResponse: {e}"))?;
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("Descarga cancelada".to_string());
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

    let mut content_len = 0u32;
    let mut cl_size = std::mem::size_of::<u32>() as u32;
    let total_expected = unsafe {
        if WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut content_len as *mut u32 as *mut c_void),
            &mut cl_size,
            std::ptr::null_mut(),
        )
        .is_ok()
            && content_len > 0
        {
            u64::from(content_len)
        } else {
            expected_size
        }
    };

    run_part_download(
        &part_path,
        &final_path,
        total_expected,
        cancel,
        |buf| {
            if cancel.load(Ordering::Relaxed) {
                return Err("Descarga cancelada".to_string());
            }
            let mut avail = 0u32;
            unsafe {
                WinHttpQueryDataAvailable(req.0, &mut avail)
                    .map_err(|e| format!("WinHttpQueryDataAvailable: {e}"))?;
            }
            if avail == 0 {
                return Ok(0);
            }
            if cancel.load(Ordering::Relaxed) {
                return Err("Descarga cancelada".to_string());
            }
            let to_read = (avail as usize).min(buf.len()) as u32;
            let mut read = 0u32;
            unsafe {
                WinHttpReadData(req.0, buf.as_mut_ptr() as *mut c_void, to_read, &mut read)
                    .map_err(|e| format!("WinHttpReadData: {e}"))?;
            }
            Ok(read as usize)
        },
        on_progress,
    )
}

/// Ejecuta la consulta HTTPS a GitHub Releases (o devuelve el payload simulado si `WCLEAN_SIMULATE_UPDATE` está activa).
/// Diseñado para correr exclusivamente en un hilo secundario.
pub fn check_latest_release(current_version: &str) -> UpdateCheckOutcome {
    if let Some(sim_ver) = simulated_update_version() {
        let local_sv = SemVer::parse(current_version);
        let sim_sv = SemVer::parse(&sim_ver);
        if let (Some(rem), Some(loc)) = (sim_sv, local_sv) {
            if rem > loc {
                let ver_s = rem.canonical();
                return UpdateCheckOutcome::Available(UpdateReleaseInfo {
                    version: ver_s.clone(),
                    tag_name: format!("v{ver_s}"),
                    name: format!("Limpia Windows v{ver_s} (QA Simulation)"),
                    html_url: format!("{GITHUB_RELEASES_URL_PREFIX}/tag/v{ver_s}"),
                    download_url: None,
                    asset_name: Some(format!("LimpiaWindows-v{ver_s}-win64.zip")),
                    asset_size: 0,
                    notes: "• QA simulated release triggered via WCLEAN_SIMULATE_UPDATE.\n• Verifies native updater modal, scroll area, Skip version, and direct download flow.\n• No real network request was required.".to_string(),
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
            download_url: Some(
                "https://github.com/VictorGC02/Limpia_Windows/releases/download/v1.4.0/LimpiaWindows-v1.4.0-win64.zip"
                    .to_string(),
            ),
            asset_name: Some("LimpiaWindows-v1.4.0-win64.zip".to_string()),
            asset_size: 800_000,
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

    #[test]
    fn release_asset_direct_download_selection_and_validation_are_strict() {
        let with_assets = r###"{
            "tag_name": "v1.4.0",
            "name": "Limpia Windows v1.4.0",
            "html_url": "https://github.com/VictorGC02/Limpia_Windows/releases/tag/v1.4.0",
            "body": "- Direct download test",
            "draft": false,
            "prerelease": false,
            "assets": [
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://github.com/VictorGC02/Limpia_Windows/releases/download/v1.4.0/SHA256SUMS.txt",
                    "size": 213
                },
                {
                    "name": "LimpiaWindows-v1.4.0-win64.zip",
                    "browser_download_url": "https://github.com/VictorGC02/Limpia_Windows/releases/download/v1.4.0/LimpiaWindows-v1.4.0-win64.zip",
                    "size": 795000
                }
            ]
        }"###;
        match evaluate_release_json(with_assets, "1.3.4") {
            UpdateCheckOutcome::Available(info) => {
                assert_eq!(
                    info.download_url.as_deref(),
                    Some("https://github.com/VictorGC02/Limpia_Windows/releases/download/v1.4.0/LimpiaWindows-v1.4.0-win64.zip")
                );
                assert_eq!(info.asset_name.as_deref(), Some("LimpiaWindows-v1.4.0-win64.zip"));
                assert_eq!(info.asset_size, 795_000);
            }
            other => panic!("Expected Available with direct zip asset, got {other:?}"),
        }

        assert!(is_valid_asset_download_url(
            "https://github.com/VictorGC02/Limpia_Windows/releases/download/v1.4.0/LimpiaWindows-v1.4.0-win64.zip"
        ));
        assert!(!is_valid_asset_download_url(
            "https://evil.example/LimpiaWindows-v1.4.0-win64.zip"
        ));
        assert!(!is_valid_asset_download_url(
            "https://github.com/VictorGC02/Limpia_Windows/releases/download/v1.4.0/SHA256SUMS.txt"
        ));
        assert_eq!(
            sanitize_asset_filename("LimpiaWindows-v1.4.0-win64.zip").as_deref(),
            Some("LimpiaWindows-v1.4.0-win64.zip")
        );
        assert_eq!(sanitize_asset_filename("..\\evil.zip"), None);
        assert_eq!(sanitize_asset_filename("readme.txt"), None);
    }

    #[test]
    fn part_file_is_always_deleted_on_cancel_or_mid_download_failure() {
        let dir = std::env::temp_dir().join("limpia_win_test_updater_part_cleanup");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let final_path = dir.join("LimpiaWindows-v1.3.5-win64.zip");
        let part_path = dir.join("LimpiaWindows-v1.3.5-win64.zip.part");

        // 1. Pre-cancelada en download_release_zip_direct -> retorna Err inmediato sin tocar red ni dejar .part
        let pre_cancel = AtomicBool::new(true);
        let pre_res = download_release_zip_direct(
            "https://github.com/VictorGC02/Limpia_Windows/releases/download/v1.3.5/LimpiaWindows-v1.3.5-win64.zip",
            "LimpiaWindows-v1.3.5-win64.zip",
            128_000,
            &dir,
            &pre_cancel,
            |_, _| {},
        );
        assert!(pre_res.is_err());
        assert!(!part_path.exists());
        assert!(!final_path.exists());

        // 2. Cancelación a mitad de descarga (tras escribir primer bloque al .part) -> elimina .part y no crea .zip
        let mid_cancel = AtomicBool::new(false);
        let mut chunks_sent = 0usize;
        let cancel_res = run_part_download(
            &part_path,
            &final_path,
            131_072,
            &mid_cancel,
            |buf| {
                chunks_sent += 1;
                if chunks_sent == 1 {
                    buf[..4].copy_from_slice(b"PK\x03\x04");
                    buf[4..32_768].fill(0xAA);
                    Ok(32_768)
                } else {
                    Ok(32_768)
                }
            },
            |downloaded, _| {
                if downloaded > 0 {
                    mid_cancel.store(true, Ordering::SeqCst);
                }
            },
        );
        assert!(cancel_res.is_err());
        assert!(!part_path.exists(), "Cancelled download must remove .part");
        assert!(!final_path.exists());

        // 3. Fallo de red a mitad de descarga -> elimina .part
        let no_cancel = AtomicBool::new(false);
        let mut err_chunks = 0usize;
        let net_err = run_part_download(
            &part_path,
            &final_path,
            131_072,
            &no_cancel,
            |buf| {
                err_chunks += 1;
                if err_chunks == 1 {
                    buf[..4].copy_from_slice(b"PK\x03\x04");
                    Ok(32_768)
                } else {
                    Err("Simulated connection reset".to_string())
                }
            },
            |_, _| {},
        );
        assert!(net_err.is_err());
        assert!(!part_path.exists(), "Network failure must remove .part");
        assert!(!final_path.exists());

        // 4. Cabecera ZIP inválida -> elimina .part
        let mut bad_chunks = 0usize;
        let bad_magic = run_part_download(
            &part_path,
            &final_path,
            98_304,
            &no_cancel,
            |buf| {
                bad_chunks += 1;
                if bad_chunks <= 3 {
                    buf.fill(0x41);
                    Ok(32_768)
                } else {
                    Ok(0)
                }
            },
            |_, _| {},
        );
        assert!(bad_magic.is_err());
        assert!(!part_path.exists(), "Invalid ZIP magic must remove .part");
        assert!(!final_path.exists());

        // 5. Descarga válida (>= 64 KB + PK\x03\x04) -> renombra a .zip y no deja .part
        let mut ok_chunks = 0usize;
        let ok_res = run_part_download(
            &part_path,
            &final_path,
            98_304,
            &no_cancel,
            |buf| {
                ok_chunks += 1;
                if ok_chunks == 1 {
                    buf[..4].copy_from_slice(b"PK\x03\x04");
                    buf[4..32_768].fill(0x55);
                    Ok(32_768)
                } else if ok_chunks <= 3 {
                    buf.fill(0x55);
                    Ok(32_768)
                } else {
                    Ok(0)
                }
            },
            |_, _| {},
        );
        assert_eq!(ok_res.as_deref(), Ok(final_path.as_path()));
        assert!(final_path.is_file());
        assert!(!part_path.exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
