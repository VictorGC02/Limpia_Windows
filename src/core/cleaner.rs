use rayon::prelude::*;
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};
use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, SetFileAttributesW, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAGS_AND_ATTRIBUTES, INVALID_FILE_ATTRIBUTES,
};

use crate::core::safety::{
    is_protected_relative, is_reparse_point, to_extended_win32_path, SafeWhitelist,
};

#[derive(Debug, Clone, Default)]
pub struct CleanStats {
    pub affected_files: usize,
    pub affected_dirs: usize,
    pub skipped_recent: usize,
    pub skipped_protected: usize,
    pub skipped_locked: usize,
    pub bytes_total: u64,
    pub cancelled: bool,
}

impl CleanStats {
    pub fn skipped_non_locked(&self) -> usize {
        self.skipped_recent + self.skipped_protected
    }
}

#[derive(Debug, Clone, Default)]
pub struct CleanExecOptions<'a> {
    pub max_threads_override: Option<usize>,
    pub skip_readonly_retry_subpaths: &'a [String],
    pub prioritize_subpaths: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileDeleteOutcome {
    Deleted,
    Locked,
    ProtectedOrDenied,
}

fn is_sharing_or_lock_error(err: &std::io::Error) -> bool {
    matches!(err.raw_os_error(), Some(32 | 33))
}

/// Elimina un temporal elegible (ya validado por `SafeWhitelist` y sin reparse points).
/// Verifica `!is_reparse_point` sobre cada archivo individual justo antes de `fs::remove_file`
/// y de `SetFileAttributesW` (inmunidad frente a *file symlinks*).
/// Si falla por `ERROR_ACCESS_DENIED (5)` debido únicamente al bit `FILE_ATTRIBUTE_READONLY`,
/// retira ese atributo y reintenta una sola vez salvo que la subruta esté en modo *fast-skip*.
fn remove_eligible_temp_file(path: &Path, allow_readonly_retry: bool) -> FileDeleteOutcome {
    let ext = to_extended_win32_path(path);
    if is_reparse_point(&ext) {
        return FileDeleteOutcome::ProtectedOrDenied;
    }
    match fs::remove_file(&ext) {
        Ok(()) => FileDeleteOutcome::Deleted,
        Err(err) => {
            if is_sharing_or_lock_error(&err) {
                return FileDeleteOutcome::Locked;
            }
            if allow_readonly_retry && err.raw_os_error() == Some(5) {
                let mut wide: Vec<u16> =
                    ext.as_os_str().to_string_lossy().encode_utf16().collect();
                wide.push(0);
                let attrs = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
                if attrs != INVALID_FILE_ATTRIBUTES
                    && (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) == 0
                    && (attrs & FILE_ATTRIBUTE_READONLY.0) != 0
                {
                    let cleared = attrs & !FILE_ATTRIBUTE_READONLY.0;
                    let safe_attrs = if cleared == 0 {
                        FILE_ATTRIBUTE_NORMAL.0
                    } else {
                        cleared
                    };
                    let set_ok = unsafe {
                        SetFileAttributesW(
                            PCWSTR(wide.as_ptr()),
                            FILE_FLAGS_AND_ATTRIBUTES(safe_attrs),
                        )
                        .is_ok()
                    };
                    if set_ok {
                        return match fs::remove_file(&ext) {
                            Ok(()) => FileDeleteOutcome::Deleted,
                            Err(retry_err) if is_sharing_or_lock_error(&retry_err) => {
                                FileDeleteOutcome::Locked
                            }
                            Err(_) => FileDeleteOutcome::ProtectedOrDenied,
                        };
                    }
                }
            }
            FileDeleteOutcome::ProtectedOrDenied
        }
    }
}

/// Motivos objetivos de corrupción física o estructural para localización limpia en `i18n.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CorruptReason {
    IoReadError,
    EmptyBinaryFile,
    AllZeroBytes,
    TruncatedHeader,
    InvalidPdfHeader,
    TruncatedPdfEof,
    InvalidZipOfficeHeader,
    TruncatedZipEocd,
    CorruptPngSignature,
    TruncatedPngIend,
    InvalidJpegHeader,
    TruncatedJpegEoi,
    InvalidImageHeader,
    InvalidArchiveHeader,
    InvalidMediaHeader,
    InvalidSqliteHeader,
}

impl CorruptReason {
    pub const fn as_code(self) -> &'static str {
        match self {
            CorruptReason::IoReadError => "IO_READ_ERROR",
            CorruptReason::EmptyBinaryFile => "EMPTY_BINARY_FILE",
            CorruptReason::AllZeroBytes => "ALL_ZERO_BYTES",
            CorruptReason::TruncatedHeader => "TRUNCATED_HEADER",
            CorruptReason::InvalidPdfHeader => "INVALID_PDF_HEADER",
            CorruptReason::TruncatedPdfEof => "TRUNCATED_PDF_EOF",
            CorruptReason::InvalidZipOfficeHeader => "INVALID_ZIP_OFFICE_HEADER",
            CorruptReason::TruncatedZipEocd => "TRUNCATED_ZIP_EOCD",
            CorruptReason::CorruptPngSignature => "CORRUPT_PNG_SIGNATURE",
            CorruptReason::TruncatedPngIend => "TRUNCATED_PNG_IEND",
            CorruptReason::InvalidJpegHeader => "INVALID_JPEG_HEADER",
            CorruptReason::TruncatedJpegEoi => "TRUNCATED_JPEG_EOI",
            CorruptReason::InvalidImageHeader => "INVALID_IMAGE_HEADER",
            CorruptReason::InvalidArchiveHeader => "INVALID_ARCHIVE_HEADER",
            CorruptReason::InvalidMediaHeader => "INVALID_MEDIA_HEADER",
            CorruptReason::InvalidSqliteHeader => "INVALID_SQLITE_HEADER",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "IO_READ_ERROR" => Some(CorruptReason::IoReadError),
            "EMPTY_BINARY_FILE" => Some(CorruptReason::EmptyBinaryFile),
            "ALL_ZERO_BYTES" => Some(CorruptReason::AllZeroBytes),
            "TRUNCATED_HEADER" => Some(CorruptReason::TruncatedHeader),
            "INVALID_PDF_HEADER" => Some(CorruptReason::InvalidPdfHeader),
            "TRUNCATED_PDF_EOF" => Some(CorruptReason::TruncatedPdfEof),
            "INVALID_ZIP_OFFICE_HEADER" => Some(CorruptReason::InvalidZipOfficeHeader),
            "TRUNCATED_ZIP_EOCD" => Some(CorruptReason::TruncatedZipEocd),
            "CORRUPT_PNG_SIGNATURE" => Some(CorruptReason::CorruptPngSignature),
            "TRUNCATED_PNG_IEND" => Some(CorruptReason::TruncatedPngIend),
            "INVALID_JPEG_HEADER" => Some(CorruptReason::InvalidJpegHeader),
            "TRUNCATED_JPEG_EOI" => Some(CorruptReason::TruncatedJpegEoi),
            "INVALID_IMAGE_HEADER" => Some(CorruptReason::InvalidImageHeader),
            "INVALID_ARCHIVE_HEADER" => Some(CorruptReason::InvalidArchiveHeader),
            "INVALID_MEDIA_HEADER" => Some(CorruptReason::InvalidMediaHeader),
            "INVALID_SQLITE_HEADER" => Some(CorruptReason::InvalidSqliteHeader),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CorruptFileEntry {
    pub path: PathBuf,
    pub reason: CorruptReason,
}

#[derive(Debug, Clone)]
pub struct ScanRoot {
    pub path: PathBuf,
    pub max_depth: usize,
}

#[derive(Debug, Clone, Default)]
pub struct IntegrityScanSummary {
    pub total_scanned: usize,
    pub skipped_locked: usize,
    pub excluded_dirs: usize,
    pub corrupt_files: Vec<CorruptFileEntry>,
    pub cancelled: bool,
}

/// Calcula automáticamente el número óptimo de hilos para un `rayon::ThreadPool` dedicado:
/// - En primer plano usa todos los hilos lógicos disponibles si la carga de CPU es normal,
///   y escala a la baja (`max - 2`, mínimo `2`) si la carga supera el 75 %.
/// - En modo segundo plano limita agresivamente a 1–2 hilos (`(max / 2).clamp(1, 2)`, o `1` si CPU > 60 %)
///   para permitir multitarea fluida en Windows.
pub fn compute_optimal_threads_for_mode(
    logical_cpus: usize,
    cpu_load_pct: f32,
    estimated_items: usize,
    background_mode: bool,
) -> usize {
    let max_cpus = logical_cpus.max(1);
    if background_mode {
        if cpu_load_pct > 60.0 || max_cpus <= 2 {
            return 1;
        }
        return (max_cpus / 2).clamp(1, 2);
    }
    if max_cpus <= 2 {
        return max_cpus;
    }
    if estimated_items > 0 && estimated_items < 32 {
        return 2.min(max_cpus);
    }
    if cpu_load_pct > 75.0 {
        max_cpus.saturating_sub(2).max(2)
    } else {
        max_cpus
    }
}

fn with_dedicated_pool_override<T, F>(
    cpu_load_pct: f32,
    estimated_items: usize,
    background_mode: bool,
    max_threads_override: Option<usize>,
    f: F,
) -> T
where
    T: Send,
    F: FnOnce() -> T + Send,
{
    let logical = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    let base_threads =
        compute_optimal_threads_for_mode(logical, cpu_load_pct, estimated_items, background_mode);
    let threads = match max_threads_override {
        Some(cap) => base_threads.min(cap.max(1)).max(1),
        None => base_threads,
    };
    if threads <= 1 || estimated_items < 24 {
        return f();
    }
    if let Ok(pool) = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .thread_name(|idx| format!("limpia-worker-{idx}"))
        .build()
    {
        pool.install(f)
    } else {
        f()
    }
}

/// Limpieza paralela segura con `rayon::ThreadPool` dedicado, soporte de rutas largas `\\?\`,
/// retirada controlada de `ReadOnly`, poda *bottom-up* de subcarpetas vacías, validación estricta
/// de lista blanca, bloqueo de reparse points (symlinks/junctions) y cancelación atómica.
#[cfg(test)]
pub fn clean_directories_parallel(
    whitelist: &SafeWhitelist,
    min_age_hours: u64,
    simulation_mode: bool,
    cpu_load_pct: f32,
    cancel: &AtomicBool,
    background_mode: &AtomicBool,
) -> CleanStats {
    clean_directories_parallel_with_progress(
        whitelist,
        min_age_hours,
        simulation_mode,
        cpu_load_pct,
        cancel,
        background_mode,
        None,
    )
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn clean_directories_parallel_with_progress(
    whitelist: &SafeWhitelist,
    min_age_hours: u64,
    simulation_mode: bool,
    cpu_load_pct: f32,
    cancel: &AtomicBool,
    background_mode: &AtomicBool,
    progress_cb: Option<&(dyn Fn(f64) + Sync)>,
) -> CleanStats {
    clean_directories_parallel_with_options(
        whitelist,
        min_age_hours,
        simulation_mode,
        cpu_load_pct,
        cancel,
        background_mode,
        progress_cb,
        &CleanExecOptions::default(),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn clean_directories_parallel_with_options(
    whitelist: &SafeWhitelist,
    min_age_hours: u64,
    simulation_mode: bool,
    cpu_load_pct: f32,
    cancel: &AtomicBool,
    background_mode: &AtomicBool,
    progress_cb: Option<&(dyn Fn(f64) + Sync)>,
    options: &CleanExecOptions<'_>,
) -> CleanStats {
    let mut stats = CleanStats::default();
    if whitelist.roots().is_empty() {
        return stats;
    }

    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(min_age_hours.saturating_mul(3600)))
        .unwrap_or(SystemTime::UNIX_EPOCH);

    let mut files: Vec<(usize, PathBuf)> = Vec::with_capacity(2048);
    let mut dirs: Vec<(usize, PathBuf, usize)> = Vec::with_capacity(256);
    let mut skipped_protected_walk = 0usize;
    let mut walked = 0usize;

    // Fase 1: Recorrido iterativo seguro con prefijo extendido \\?\ sin seguir jamás reparse points
    for (root_idx, root) in whitelist.roots().iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            stats.cancelled = true;
            return stats;
        }
        let ext_root = to_extended_win32_path(root);
        if !ext_root.is_dir() || is_reparse_point(&ext_root) {
            skipped_protected_walk += 1;
            continue;
        }

        let mut stack: Vec<(PathBuf, usize)> = vec![(ext_root, 0)];
        while let Some((cur, depth)) = stack.pop() {
            if cancel.load(Ordering::Relaxed) {
                stats.cancelled = true;
                return stats;
            }
            if depth > 0 && (is_reparse_point(&cur) || is_protected_relative(root, &cur)) {
                skipped_protected_walk += 1;
                continue;
            }
            let Ok(rd) = fs::read_dir(&cur) else {
                continue;
            };
            for entry in rd.flatten() {
                if cancel.load(Ordering::Relaxed) {
                    stats.cancelled = true;
                    return stats;
                }
                walked += 1;
                if walked.is_multiple_of(256) && background_mode.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                let path = to_extended_win32_path(&entry.path());
                if is_reparse_point(&path) || is_protected_relative(root, &path) {
                    skipped_protected_walk += 1;
                    continue;
                }
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if ft.is_symlink() {
                    skipped_protected_walk += 1;
                } else if ft.is_dir() {
                    let next_depth = depth + 1;
                    dirs.push((root_idx, path.clone(), next_depth));
                    stack.push((path, next_depth));
                } else if ft.is_file() {
                    files.push((root_idx, path));
                }
            }
        }
    }

    // Si el motor adaptativo solicita priorizar subrutas con menor contención primero
    if options.prioritize_subpaths && !options.skip_readonly_retry_subpaths.is_empty() && files.len() > 1 {
        files.sort_by_key(|(_, path)| {
            let low = path.to_string_lossy().to_ascii_lowercase();
            let contended = options
                .skip_readonly_retry_subpaths
                .iter()
                .any(|sub| !sub.is_empty() && low.contains(sub.as_str()));
            if contended { 1u8 } else { 0u8 }
        });
    }

    // Fase 2: Procesamiento paralelo con Rayon (o secuencial si el lote es pequeño / 1 hilo)
    let affected_files = AtomicUsize::new(0);
    let skipped_recent = AtomicUsize::new(0);
    let skipped_protected = AtomicUsize::new(skipped_protected_walk);
    let skipped_locked = AtomicUsize::new(0);
    let processed_files = AtomicUsize::new(0);
    let bytes_total = AtomicU64::new(0);
    let total_files_count = files.len().max(1);

    let bg_now = background_mode.load(Ordering::Relaxed);
    let skip_retry_subpaths = options.skip_readonly_retry_subpaths;
    with_dedicated_pool_override(
        cpu_load_pct,
        files.len(),
        bg_now,
        options.max_threads_override,
        || {
            files.par_chunks(64).for_each(|chunk| {
                for (root_idx, file) in chunk {
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    if !whitelist.is_safe_walked_descendant(*root_idx, file) {
                        skipped_protected.fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                    let Ok(meta) = fs::symlink_metadata(file) else {
                        continue;
                    };
                    if meta.file_type().is_symlink() {
                        skipped_protected.fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                    if min_age_hours > 0 {
                        if let Ok(mtime) = meta.modified() {
                            if mtime > cutoff {
                                skipped_recent.fetch_add(1, Ordering::Relaxed);
                                continue;
                            }
                        }
                    }
                    let len = meta.len();
                    if simulation_mode {
                        affected_files.fetch_add(1, Ordering::Relaxed);
                        bytes_total.fetch_add(len, Ordering::Relaxed);
                    } else {
                        let allow_ro_retry = if skip_retry_subpaths.is_empty() {
                            true
                        } else {
                            let low = file.to_string_lossy().to_ascii_lowercase();
                            !skip_retry_subpaths
                                .iter()
                                .any(|sub| !sub.is_empty() && low.contains(sub.as_str()))
                        };
                        match remove_eligible_temp_file(file, allow_ro_retry) {
                            FileDeleteOutcome::Deleted => {
                                affected_files.fetch_add(1, Ordering::Relaxed);
                                bytes_total.fetch_add(len, Ordering::Relaxed);
                            }
                            FileDeleteOutcome::Locked => {
                                skipped_locked.fetch_add(1, Ordering::Relaxed);
                            }
                            FileDeleteOutcome::ProtectedOrDenied => {
                                skipped_protected.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                }
                let done = processed_files.fetch_add(chunk.len(), Ordering::Relaxed) + chunk.len();
                if let Some(cb) = progress_cb {
                    if total_files_count >= 128 {
                        cb((done as f64 / total_files_count as f64).clamp(0.05, 0.96));
                    }
                }
                if background_mode.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(2));
                }
            });
        },
    );

    if cancel.load(Ordering::Relaxed) {
        stats.cancelled = true;
        stats.affected_files = affected_files.load(Ordering::Relaxed);
        stats.skipped_recent = skipped_recent.load(Ordering::Relaxed);
        stats.skipped_protected = skipped_protected.load(Ordering::Relaxed);
        stats.skipped_locked = skipped_locked.load(Ordering::Relaxed);
        stats.bytes_total = bytes_total.load(Ordering::Relaxed);
        return stats;
    }

    // Fase 3: Poda bottom-up de subdirectorios vacíos (profundidad descendente, nunca raíces ni reparse points)
    let mut affected_dirs = 0usize;
    if !simulation_mode && !dirs.is_empty() {
        dirs.sort_by(|a, b| {
            b.2.cmp(&a.2)
                .then_with(|| b.1.as_os_str().len().cmp(&a.1.as_os_str().len()))
        });
        for (idx, (root_idx, dir, _depth)) in dirs.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                stats.cancelled = true;
                break;
            }
            if idx % 128 == 0 && background_mode.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(1));
            }
            if !whitelist.is_root(dir)
                && whitelist.is_safe_walked_descendant(*root_idx, dir)
                && fs::remove_dir(dir).is_ok()
            {
                affected_dirs += 1;
            }
        }
    }

    stats.affected_files = affected_files.load(Ordering::Relaxed);
    stats.affected_dirs = affected_dirs;
    stats.skipped_recent = skipped_recent.load(Ordering::Relaxed);
    stats.skipped_protected = skipped_protected.load(Ordering::Relaxed);
    stats.skipped_locked = skipped_locked.load(Ordering::Relaxed);
    stats.bytes_total = bytes_total.load(Ordering::Relaxed);
    stats
}

/// Limpia archivos por prefijo/extensión dentro de una carpeta concreta autorizada (ej. thumbcache_*.db).
pub fn clean_matching_files_parallel(
    dir: &Path,
    prefixes: &[&str],
    extension: &str,
    whitelist: &SafeWhitelist,
    dry_run: bool,
    cancel: &AtomicBool,
    background_mode: &AtomicBool,
) -> CleanStats {
    let mut stats = CleanStats::default();
    let ext_dir = to_extended_win32_path(dir);
    if !ext_dir.is_dir() || is_reparse_point(&ext_dir) {
        return stats;
    }
    let Ok(rd) = fs::read_dir(&ext_dir) else {
        return stats;
    };

    for (idx, entry) in rd.flatten().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            stats.cancelled = true;
            return stats;
        }
        if idx % 64 == 0 && background_mode.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let path = to_extended_win32_path(&entry.path());
        if !path.is_file() || !whitelist.is_safe_target(&path) {
            continue;
        }
        let name_lower = path
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let matches_prefix = prefixes.iter().any(|p| name_lower.starts_with(p));
        let matches_ext = name_lower.ends_with(extension);
        if !(matches_prefix && matches_ext) {
            continue;
        }
        let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
        if dry_run {
            stats.affected_files += 1;
            stats.bytes_total += len;
        } else {
            match remove_eligible_temp_file(&path, true) {
                FileDeleteOutcome::Deleted => {
                    stats.affected_files += 1;
                    stats.bytes_total += len;
                }
                FileDeleteOutcome::Locked => {
                    stats.skipped_locked += 1;
                }
                FileDeleteOutcome::ProtectedOrDenied => {
                    stats.skipped_protected += 1;
                }
            }
        }
    }
    stats
}

/// Construye la lista de raíces personales sensibles del usuario con profundidad acotada:
/// - `Desktop`, `Documents`, `Pictures`, `Videos`, `Music`: hasta profundidad 8.
/// - `Downloads`: profundidad acotada a nivel 2 para evitar sumergirse en SDKs/instaladores extraídos.
pub fn default_personal_scan_roots() -> Vec<ScanRoot> {
    let mut roots = Vec::new();
    if let Ok(profile_dir) = std::env::var("USERPROFILE") {
        let base = PathBuf::from(profile_dir);
        for (sub, max_depth) in [
            ("Desktop", 8usize),
            ("Documents", 8),
            ("Pictures", 8),
            ("Videos", 8),
            ("Music", 8),
            ("Downloads", 2),
        ] {
            let d = base.join(sub);
            if d.is_dir() && !is_reparse_point(&d) {
                roots.push(ScanRoot { path: d, max_depth });
            }
        }
    }
    roots
}

const EXCLUDED_DIR_NAMES: &[&str] = &[
    "windowspowershell",
    "powershell",
    "my games",
    "rockstar games",
    "electronic arts",
    "paradox interactive",
    "saved games",
    "iisexpress",
    "node_modules",
    ".git",
    ".svn",
    ".hg",
    ".venv",
    "venv",
    "__pycache__",
    "target",
    "build",
    "dist",
    "out",
    "bin",
    "obj",
    "cache",
    "caches",
    "code cache",
    "gpucache",
    "renderer",
    "firstpartysetspreloaded",
    "temp",
    "logs",
    "sdk",
];

fn is_excluded_scan_dir(path: &Path, extra_excludes: &[String]) -> bool {
    let name_lower = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if name_lower.is_empty() {
        return false;
    }
    if EXCLUDED_DIR_NAMES.contains(&name_lower.as_str())
        || name_lower.starts_with("visual studio")
        || name_lower.contains("-sdk-")
        || name_lower.contains("_sdk_")
    {
        return true;
    }
    if !extra_excludes.is_empty() {
        let full_lower = path.to_string_lossy().to_ascii_lowercase();
        for ex in extra_excludes {
            let clean = ex.trim().to_ascii_lowercase();
            if clean.is_empty() {
                continue;
            }
            if name_lower == clean || full_lower.contains(&clean) {
                return true;
            }
        }
    }
    false
}

/// Detecta repositorios de código fuente o SDKs por ficheros marcador para no analizar nunca proyectos.
fn is_dev_project_or_sdk_dir(dir: &Path) -> bool {
    for marker in [
        ".git",
        "Cargo.toml",
        "package.json",
        "CMakeLists.txt",
        "pyproject.toml",
    ] {
        if dir.join(marker).exists() {
            return true;
        }
    }
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten().take(96) {
            let name = entry.file_name();
            if name.to_string_lossy().to_ascii_lowercase().ends_with(".sln") {
                return true;
            }
        }
    }
    false
}

/// Escáner paralelo v2 de solo lectura para detectar corrupción física/estructural real en archivos personales (T10).
#[cfg(test)]
pub fn scan_personal_files_parallel(
    roots: &[ScanRoot],
    extra_excludes: &[String],
    cpu_load_pct: f32,
    cancel: &AtomicBool,
    background_mode: &AtomicBool,
    progress_cb: Option<&(dyn Fn(f64) + Sync)>,
) -> IntegrityScanSummary {
    scan_personal_files_parallel_with_threads(
        roots,
        extra_excludes,
        cpu_load_pct,
        cancel,
        background_mode,
        None,
        progress_cb,
    )
}

/// Variante con límite opcional de hilos recomendado por el motor adaptativo (`DefensiveLowImpact` / `FastIoPool`).
pub fn scan_personal_files_parallel_with_threads(
    roots: &[ScanRoot],
    extra_excludes: &[String],
    cpu_load_pct: f32,
    cancel: &AtomicBool,
    background_mode: &AtomicBool,
    max_threads_override: Option<usize>,
    progress_cb: Option<&(dyn Fn(f64) + Sync)>,
) -> IntegrityScanSummary {
    let mut candidates = Vec::new();
    let mut excluded_dirs = 0usize;

    for root in roots {
        if cancel.load(Ordering::Relaxed) {
            return IntegrityScanSummary {
                cancelled: true,
                excluded_dirs,
                ..Default::default()
            };
        }
        if !root.path.is_dir() || is_reparse_point(&root.path) {
            continue;
        }
        let mut stack: Vec<(PathBuf, usize)> = vec![(root.path.clone(), 0)];
        while let Some((cur, depth)) = stack.pop() {
            if cancel.load(Ordering::Relaxed) {
                return IntegrityScanSummary {
                    cancelled: true,
                    excluded_dirs,
                    ..Default::default()
                };
            }
            if is_reparse_point(&cur) {
                continue;
            }
            if depth > 0
                && (is_excluded_scan_dir(&cur, extra_excludes) || is_dev_project_or_sdk_dir(&cur))
            {
                excluded_dirs += 1;
                continue;
            }
            let Ok(rd) = fs::read_dir(&cur) else {
                continue;
            };
            for entry in rd.flatten() {
                let path = entry.path();
                if is_reparse_point(&path) {
                    continue;
                }
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if ft.is_dir() {
                    if depth < root.max_depth {
                        stack.push((path, depth + 1));
                    } else {
                        excluded_dirs += 1;
                    }
                } else if ft.is_file() && is_supported_integrity_file(&path) {
                    candidates.push(path);
                    if candidates.len() >= 15_000 {
                        break;
                    }
                }
            }
        }
    }

    let total = AtomicUsize::new(0);
    let skipped_locked = AtomicUsize::new(0);
    let cand_total = candidates.len().max(1);
    let bg_now = background_mode.load(Ordering::Relaxed);
    let corrupt: Vec<CorruptFileEntry> = with_dedicated_pool_override(
        cpu_load_pct,
        candidates.len(),
        bg_now,
        max_threads_override,
        || {
            candidates
                .par_chunks(32)
                .flat_map_iter(|chunk| {
                    let mut local = Vec::new();
                    for path in chunk {
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let done = total.fetch_add(1, Ordering::Relaxed) + 1;
                        if done.is_multiple_of(64) {
                            if let Some(cb) = progress_cb {
                                cb((done as f64 / cand_total as f64).clamp(0.05, 0.96));
                            }
                        }
                        match validate_file_integrity(path) {
                            FileCheckResult::Ok => {}
                            FileCheckResult::SkippedInUse => {
                                skipped_locked.fetch_add(1, Ordering::Relaxed);
                            }
                            FileCheckResult::Corrupt(reason) => {
                                local.push(CorruptFileEntry {
                                    path: path.clone(),
                                    reason,
                                });
                            }
                        }
                    }
                    if background_mode.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    local
                })
                .collect()
        });

    IntegrityScanSummary {
        total_scanned: total.load(Ordering::Relaxed),
        skipped_locked: skipped_locked.load(Ordering::Relaxed),
        excluded_dirs,
        corrupt_files: corrupt,
        cancelled: cancel.load(Ordering::Relaxed),
    }
}

/// Revalida una ruta previamente registrada bajo el motor v2 (usado al pulsar `↻`).
/// Devuelve `None` si el archivo ya no existe, está en uso o es íntegro; `Some(reason)` si sigue corrupto.
pub fn revalidate_file_integrity(path: &Path) -> Option<CorruptReason> {
    if !path.is_file() || is_reparse_point(path) {
        return None;
    }
    if !is_supported_integrity_file(path) {
        return None;
    }
    match validate_file_integrity(path) {
        FileCheckResult::Corrupt(reason) => Some(reason),
        FileCheckResult::Ok | FileCheckResult::SkippedInUse => None,
    }
}

fn is_supported_integrity_file(path: &Path) -> bool {
    let fname_lower = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    // Omitir archivos de caché de miniaturas de Windows
    if matches!(fname_lower.as_str(), "thumbs.db" | "ehthumbs.db" | "desktop.ini") {
        return false;
    }
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "pdf"
            | "docx"
            | "xlsx"
            | "pptx"
            | "odt"
            | "ods"
            | "odp"
            | "zip"
            | "7z"
            | "rar"
            | "png"
            | "jpg"
            | "jpeg"
            | "webp"
            | "gif"
            | "bmp"
            | "tif"
            | "tiff"
            | "mp4"
            | "mov"
            | "m4a"
            | "mkv"
            | "webm"
            | "mp3"
            | "flac"
            | "sqlite"
            | "sqlite3"
            | "json"
            | "xml"
    )
}

fn is_binary_non_empty_ext(ext: &str) -> bool {
    matches!(
        ext,
        "pdf"
            | "docx"
            | "xlsx"
            | "pptx"
            | "odt"
            | "ods"
            | "odp"
            | "zip"
            | "7z"
            | "rar"
            | "png"
            | "jpg"
            | "jpeg"
            | "webp"
            | "gif"
            | "bmp"
            | "tif"
            | "tiff"
            | "mp4"
            | "mov"
            | "m4a"
            | "mkv"
            | "webm"
            | "mp3"
            | "flac"
            | "sqlite"
            | "sqlite3"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileCheckResult {
    Ok,
    SkippedInUse,
    Corrupt(CorruptReason),
}

fn is_in_use_or_permission_err(err: &std::io::Error) -> bool {
    if err.kind() == ErrorKind::PermissionDenied {
        return true;
    }
    // Windows: ERROR_ACCESS_DENIED (5), ERROR_SHARING_VIOLATION (32), ERROR_LOCK_VIOLATION (33)
    matches!(err.raw_os_error(), Some(5 | 32 | 33))
}

fn read_slice_at(f: &mut File, offset: u64, max_len: usize) -> std::io::Result<Vec<u8>> {
    f.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0u8; max_len];
    let mut total = 0usize;
    while total < max_len {
        match f.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    buf.truncate(total);
    Ok(buf)
}

/// Detecta relleno íntegro de bytes nulos `0x00` (corrupción clásica NTFS tras BSOD o corte eléctrico)
/// sin cargar archivos grandes en RAM: lectura completa si `<= 64 KB`, o muestreo cabeza/centro/cola de 4 KB.
fn is_all_zero_file(f: &mut File, len: u64) -> std::io::Result<bool> {
    if len == 0 {
        return Ok(false);
    }
    if len <= 65_536 {
        let all = read_slice_at(f, 0, len as usize)?;
        return Ok(!all.is_empty() && all.iter().all(|&b| b == 0));
    }
    let sample_sz = 4096usize;
    let head = read_slice_at(f, 0, sample_sz)?;
    if head.iter().any(|&b| b != 0) {
        return Ok(false);
    }
    let mid_off = (len / 2).saturating_sub((sample_sz / 2) as u64);
    let mid = read_slice_at(f, mid_off, sample_sz)?;
    if mid.iter().any(|&b| b != 0) {
        return Ok(false);
    }
    let tail_off = len.saturating_sub(sample_sz as u64);
    let tail = read_slice_at(f, tail_off, sample_sz)?;
    Ok(!tail.is_empty() && tail.iter().all(|&b| b == 0))
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn validate_file_integrity(path: &Path) -> FileCheckResult {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if is_in_use_or_permission_err(&e) => return FileCheckResult::SkippedInUse,
        Err(e) if e.kind() == ErrorKind::NotFound => return FileCheckResult::Ok,
        Err(_) => return FileCheckResult::Corrupt(CorruptReason::IoReadError),
    };
    let len = meta.len();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();

    if len == 0 {
        return if is_binary_non_empty_ext(&ext) {
            FileCheckResult::Corrupt(CorruptReason::EmptyBinaryFile)
        } else {
            FileCheckResult::Ok
        };
    }

    let mut f = match File::open(path) {
        Ok(file) => file,
        Err(e) if is_in_use_or_permission_err(&e) => return FileCheckResult::SkippedInUse,
        Err(e) if e.kind() == ErrorKind::NotFound => return FileCheckResult::Ok,
        Err(_) => return FileCheckResult::Corrupt(CorruptReason::IoReadError),
    };

    // 1. Verificar relleno íntegro de bytes nulos 0x00 (aplica a todos los formatos incluyendo texto/XML/JSON)
    match is_all_zero_file(&mut f, len) {
        Ok(true) => return FileCheckResult::Corrupt(CorruptReason::AllZeroBytes),
        Ok(false) => {}
        Err(e) if is_in_use_or_permission_err(&e) => return FileCheckResult::SkippedInUse,
        Err(_) => return FileCheckResult::Corrupt(CorruptReason::IoReadError),
    }

    // 2. Archivos de texto/XML/JSON: solo fallan ante I/O o relleno 0x00 (cero falsos positivos por UTF-16/JSONC/NDJSON)
    if matches!(ext.as_str(), "json" | "xml") {
        return FileCheckResult::Ok;
    }

    let head_len = (len.min(4096)) as usize;
    let head = match read_slice_at(&mut f, 0, head_len) {
        Ok(b) => b,
        Err(e) if is_in_use_or_permission_err(&e) => return FileCheckResult::SkippedInUse,
        Err(_) => return FileCheckResult::Corrupt(CorruptReason::IoReadError),
    };
    if head.len() < 4 {
        return FileCheckResult::Corrupt(CorruptReason::TruncatedHeader);
    }

    match ext.as_str() {
        "pdf" => {
            let probe = &head[..head.len().min(1024)];
            if !contains_bytes(probe, b"%PDF-") {
                return FileCheckResult::Corrupt(CorruptReason::InvalidPdfHeader);
            }
            let tail_off = len.saturating_sub(4096);
            let tail = match read_slice_at(&mut f, tail_off, 4096) {
                Ok(b) => b,
                Err(e) if is_in_use_or_permission_err(&e) => return FileCheckResult::SkippedInUse,
                Err(_) => return FileCheckResult::Corrupt(CorruptReason::IoReadError),
            };
            if !contains_bytes(&tail, b"%%EOF") {
                return FileCheckResult::Corrupt(CorruptReason::TruncatedPdfEof);
            }
        }
        "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp" | "zip" => {
            // Documentos Office cifrados con contraseña usan contenedor OLE2 (D0 CF 11 E0 A1 B1 1A E1)
            let is_ole2 = head.len() >= 8
                && head[..8] == [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
            if is_ole2 && matches!(ext.as_str(), "docx" | "xlsx" | "pptx") {
                return FileCheckResult::Ok;
            }
            let valid_pk = &head[..4] == b"PK\x03\x04"
                || (ext == "zip" && &head[..4] == b"PK\x05\x06");
            if !valid_pk {
                return FileCheckResult::Corrupt(CorruptReason::InvalidZipOfficeHeader);
            }
            // End of Central Directory (PK\x05\x06) en los últimos 65.557 bytes
            let tail_sz = (len.min(65_557)) as usize;
            let tail_off = len.saturating_sub(tail_sz as u64);
            let tail = match read_slice_at(&mut f, tail_off, tail_sz) {
                Ok(b) => b,
                Err(e) if is_in_use_or_permission_err(&e) => return FileCheckResult::SkippedInUse,
                Err(_) => return FileCheckResult::Corrupt(CorruptReason::IoReadError),
            };
            if !contains_bytes(&tail, b"PK\x05\x06") {
                return FileCheckResult::Corrupt(CorruptReason::TruncatedZipEocd);
            }
        }
        "png" => {
            let sig = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
            if head.len() < 8 || head[..8] != sig {
                return FileCheckResult::Corrupt(CorruptReason::CorruptPngSignature);
            }
            let tail_sz = (len.min(64)) as usize;
            let tail_off = len.saturating_sub(tail_sz as u64);
            let tail = match read_slice_at(&mut f, tail_off, tail_sz) {
                Ok(b) => b,
                Err(e) if is_in_use_or_permission_err(&e) => return FileCheckResult::SkippedInUse,
                Err(_) => return FileCheckResult::Corrupt(CorruptReason::IoReadError),
            };
            if !contains_bytes(&tail, b"IEND") {
                return FileCheckResult::Corrupt(CorruptReason::TruncatedPngIend);
            }
        }
        "jpg" | "jpeg" => {
            if head[0] != 0xFF || head[1] != 0xD8 || head[2] != 0xFF {
                return FileCheckResult::Corrupt(CorruptReason::InvalidJpegHeader);
            }
            // Buscar marcador EOI (FF D9) en los últimos 4096 B (cubre trailers EXIF/XMP/Motion Photo)
            let tail_sz = (len.min(4096)) as usize;
            let tail_off = len.saturating_sub(tail_sz as u64);
            let tail = match read_slice_at(&mut f, tail_off, tail_sz) {
                Ok(b) => b,
                Err(e) if is_in_use_or_permission_err(&e) => return FileCheckResult::SkippedInUse,
                Err(_) => return FileCheckResult::Corrupt(CorruptReason::IoReadError),
            };
            if !contains_bytes(&tail, &[0xFF, 0xD9]) {
                return FileCheckResult::Corrupt(CorruptReason::TruncatedJpegEoi);
            }
        }
        "gif" => {
            if head.len() < 6 || (&head[..6] != b"GIF87a" && &head[..6] != b"GIF89a") {
                return FileCheckResult::Corrupt(CorruptReason::InvalidImageHeader);
            }
        }
        "webp" => {
            if head.len() < 12 || &head[..4] != b"RIFF" || &head[8..12] != b"WEBP" {
                return FileCheckResult::Corrupt(CorruptReason::InvalidImageHeader);
            }
        }
        "bmp" => {
            if head.len() < 14 || &head[..2] != b"BM" {
                return FileCheckResult::Corrupt(CorruptReason::InvalidImageHeader);
            }
            let declared = u32::from_le_bytes([head[2], head[3], head[4], head[5]]) as u64;
            if declared > 0 && declared > len.saturating_add(64) {
                return FileCheckResult::Corrupt(CorruptReason::InvalidImageHeader);
            }
        }
        "tif" | "tiff" => {
            if &head[..4] != b"II\x2A\x00" && &head[..4] != b"MM\x00\x2A" {
                return FileCheckResult::Corrupt(CorruptReason::InvalidImageHeader);
            }
        }
        "7z" => {
            if head.len() < 6 || head[..6] != [0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C] {
                return FileCheckResult::Corrupt(CorruptReason::InvalidArchiveHeader);
            }
        }
        "rar" => {
            if head.len() < 7
                || (head[..7] != [0x52, 0x61, 0x72, 0x21, 0x1A, 0x07, 0x00]
                    && head[..7] != [0x52, 0x61, 0x72, 0x21, 0x1A, 0x07, 0x01])
            {
                return FileCheckResult::Corrupt(CorruptReason::InvalidArchiveHeader);
            }
        }
        "mp4" | "m4a" => {
            let probe = &head[..head.len().min(32)];
            if !contains_bytes(probe, b"ftyp") {
                return FileCheckResult::Corrupt(CorruptReason::InvalidMediaHeader);
            }
        }
        "mov" => {
            let probe = &head[..head.len().min(32)];
            let valid_qt = [b"ftyp", b"moov", b"mdat", b"wide", b"free"]
                .iter()
                .any(|atom| contains_bytes(probe, *atom));
            if !valid_qt {
                return FileCheckResult::Corrupt(CorruptReason::InvalidMediaHeader);
            }
        }
        "mkv" | "webm" => {
            if head[..4] != [0x1A, 0x45, 0xDF, 0xA3] {
                return FileCheckResult::Corrupt(CorruptReason::InvalidMediaHeader);
            }
        }
        "flac" => {
            if &head[..4] != b"fLaC" {
                return FileCheckResult::Corrupt(CorruptReason::InvalidMediaHeader);
            }
        }
        "mp3" => {
            let has_id3 = head.len() >= 3 && &head[..3] == b"ID3";
            let has_sync = head
                .windows(2)
                .any(|w| w[0] == 0xFF && (w[1] & 0xE0) == 0xE0);
            if !has_id3 && !has_sync {
                return FileCheckResult::Corrupt(CorruptReason::InvalidMediaHeader);
            }
        }
        "sqlite" | "sqlite3" if head.len() < 16 || &head[..16] != b"SQLite format 3\0" => {
            return FileCheckResult::Corrupt(CorruptReason::InvalidSqliteHeader);
        }
        _ => {}
    }

    FileCheckResult::Ok
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    #[test]
    fn parallel_cleaner_dry_run_real_delete_and_gpu_junction_protection() {
        let base = std::env::temp_dir().join("limpia_win_test_cleaner_v100");
        let _ = fs::remove_dir_all(&base);
        let root = base.join("TempSandbox");
        let outside = base.join("OutsideSafe");
        fs::create_dir_all(root.join("ok_dir")).unwrap();
        fs::create_dir_all(root.join("NV_Cache")).unwrap();
        fs::create_dir_all(root.join("D3DSCache")).unwrap();
        fs::create_dir_all(&outside).unwrap();

        let f1 = root.join("ok_dir\\a.tmp");
        let f2 = root.join("b.log");
        let gpu = root.join("NV_Cache\\shader.bin");
        let d3d = root.join("D3DSCache\\cache.bin");
        let ext_file = outside.join("keep.txt");
        fs::write(&f1, vec![1u8; 2048]).unwrap();
        fs::write(&f2, vec![2u8; 1024]).unwrap();
        fs::write(&gpu, vec![3u8; 4096]).unwrap();
        fs::write(&d3d, vec![4u8; 4096]).unwrap();
        fs::write(&ext_file, b"important").unwrap();

        let junction = root.join("junc_out");
        let _ = Command::new("cmd.exe")
            .args([
                "/C",
                "mklink",
                "/J",
                &junction.to_string_lossy(),
                &outside.to_string_lossy(),
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output();

        let wl = SafeWhitelist::from_roots(std::slice::from_ref(&root));
        let cancel = AtomicBool::new(false);
        let bg = AtomicBool::new(false);

        let dry = clean_directories_parallel(&wl, 0, true, 15.0, &cancel, &bg);
        assert!(!dry.cancelled);
        assert_eq!(dry.affected_files, 2);
        assert_eq!(dry.bytes_total, 3072);
        assert!(f1.exists() && f2.exists());

        let real = clean_directories_parallel(&wl, 0, false, 15.0, &cancel, &bg);
        assert!(!real.cancelled);
        assert_eq!(real.affected_files, 2);
        assert!(!f1.exists() && !f2.exists());
        assert!(gpu.exists() && d3d.exists());
        assert!(ext_file.exists());

        if junction.exists() {
            let _ = Command::new("cmd.exe")
                .args(["/C", "rmdir", &junction.to_string_lossy()])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
        }
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn atomic_cancellation_aborts_cleanly_without_errors() {
        let base = std::env::temp_dir().join("limpia_win_test_cancel_v100");
        let _ = fs::remove_dir_all(&base);
        let root = base.join("CancelRoot");
        fs::create_dir_all(&root).unwrap();
        let f = root.join("file.tmp");
        fs::write(&f, b"data").unwrap();

        let wl = SafeWhitelist::from_roots(&[root]);
        let cancel = AtomicBool::new(true);
        let bg = AtomicBool::new(false);
        let stats = clean_directories_parallel(&wl, 0, false, 10.0, &cancel, &bg);

        assert!(stats.cancelled);
        assert_eq!(stats.affected_files, 0);
        assert!(f.exists());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn automatic_thread_calculation_scales_with_cpu_load_and_workload() {
        assert_eq!(compute_optimal_threads_for_mode(8, 20.0, 500, false), 8);
        assert_eq!(compute_optimal_threads_for_mode(16, 45.0, 1200, false), 16);
        assert_eq!(compute_optimal_threads_for_mode(8, 82.0, 500, false), 6);
        assert_eq!(compute_optimal_threads_for_mode(4, 90.0, 500, false), 2);
        assert_eq!(compute_optimal_threads_for_mode(3, 85.0, 500, false), 2);
        assert_eq!(compute_optimal_threads_for_mode(16, 10.0, 12, false), 2);
        assert_eq!(compute_optimal_threads_for_mode(1, 95.0, 500, false), 1);
        assert_eq!(compute_optimal_threads_for_mode(2, 95.0, 500, false), 2);
        assert_eq!(compute_optimal_threads_for_mode(16, 20.0, 1000, true), 2);
        assert_eq!(compute_optimal_threads_for_mode(8, 70.0, 1000, true), 1);
        assert_eq!(compute_optimal_threads_for_mode(2, 10.0, 1000, true), 1);
    }

    #[test]
    fn t12_v2_reproduces_v113_false_positives_and_exclusions_with_zero_corrupt() {
        let base = std::env::temp_dir().join("limpia_win_test_t12_v114_clean");
        let _ = fs::remove_dir_all(&base);
        let docs = base.join("Documents");
        let downloads = base.join("Downloads");
        fs::create_dir_all(&docs).unwrap();
        fs::create_dir_all(&downloads).unwrap();

        // 1. Reproducir los falsos positivos exactos de v1.1.3 (tanto en subcarpetas excluidas como en raíz)
        let ps_dir = docs.join("WindowsPowerShell\\Modules\\ps2exe\\1.0.18");
        fs::create_dir_all(&ps_dir).unwrap();
        let mut utf16_xml = vec![0xFF, 0xFE];
        for cu in "<Objs Version=\"1.1.0.1\"></Objs>".encode_utf16() {
            utf16_xml.extend_from_slice(&cu.to_le_bytes());
        }
        fs::write(ps_dir.join("PSGetModuleInfo.xml"), &utf16_xml).unwrap();
        // También directamente en raíz personal: UTF-16 XML válido jamás debe marcarse dañado
        fs::write(docs.join("direct_utf16.xml"), &utf16_xml).unwrap();

        let rockstar_dir = docs.join("Rockstar Games\\Social Club\\Launcher\\Renderer\\FirstPartySetsPreloaded\\1");
        fs::create_dir_all(&rockstar_dir).unwrap();
        let ndjson = b"{\"primary\":\"https://a.example\"}\n{\"primary\":\"https://b.example\"}\n";
        fs::write(rockstar_dir.join("sets.json"), ndjson).unwrap();
        fs::write(docs.join("direct_ndjson.json"), ndjson).unwrap();

        let sdk_dir = downloads.join("streamline-sdk-v2.14.16\\project\\vs2019");
        fs::create_dir_all(&sdk_dir).unwrap();
        let jsonc = b"// comment\n{\"name\": \"sdk\", /* trailing comma */ }\n";
        fs::write(sdk_dir.join("template.json"), jsonc).unwrap();
        fs::write(docs.join("direct_jsonc.json"), jsonc).unwrap();

        // 2. Carpeta de repositorio con marcador .git / Cargo.toml + exclusión personalizada del usuario
        let repo_dir = docs.join("MyRustRepo");
        fs::create_dir_all(repo_dir.join(".git")).unwrap();
        fs::write(repo_dir.join("Cargo.toml"), b"[package]\nname=\"demo\"\n").unwrap();
        fs::write(repo_dir.join("corrupt_inside_repo.pdf"), b"not-a-pdf").unwrap();

        let custom_excl = docs.join("MiCarpetaExcluida");
        fs::create_dir_all(&custom_excl).unwrap();
        fs::write(custom_excl.join("corrupt_ignored.pdf"), b"not-a-pdf").unwrap();

        // 3. thumbs.db / .db genéricos (omitidos en v1.1.4)
        fs::write(docs.join("Thumbs.db"), b"NOT_SQLITE_THUMB_CACHE").unwrap();
        fs::write(docs.join("ehthumbs.db"), b"NOT_SQLITE_THUMB_CACHE").unwrap();
        fs::write(docs.join("legacy_app.db"), b"CUSTOM_BINARY_DB_FORMAT").unwrap();

        // 4. .docx cifrado con contraseña (firma OLE2 D0 CF 11 E0 A1 B1 1A E1)
        let mut ole2_docx = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
        ole2_docx.extend_from_slice(&[0x01; 256]);
        fs::write(docs.join("encrypted_office.docx"), &ole2_docx).unwrap();

        // 5. .mov con átomo QuickTime válido (moov / wide)
        let mut qt_mov = vec![0x00, 0x00, 0x00, 0x20];
        qt_mov.extend_from_slice(b"moov");
        qt_mov.extend_from_slice(&[0x11; 64]);
        fs::write(docs.join("clip.mov"), &qt_mov).unwrap();

        // 6. .jpg válido con EOI (FF D9) seguido de 512 B de trailer XMP/Motion Photo (< 4096 B)
        let mut jpg_xmp = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
        jpg_xmp.extend_from_slice(&[0x42; 128]);
        jpg_xmp.extend_from_slice(&[0xFF, 0xD9]);
        jpg_xmp.extend_from_slice(&[0x58; 512]);
        fs::write(docs.join("motion_photo.jpg"), &jpg_xmp).unwrap();

        // 7. Archivos sanos estándar: PDF, ZIP/DOCX, PNG, SQLite3
        fs::write(docs.join("ok.pdf"), b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\n%%EOF\n").unwrap();
        fs::write(
            docs.join("ok.zip"),
            b"PK\x03\x04\x14\x00\x00\x00dataPK\x05\x06\x00\x00\x00\x00\x00\x00",
        )
        .unwrap();
        let mut ok_png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x01];
        ok_png.extend_from_slice(b"IEND\xAE\x42\x60\x82");
        fs::write(docs.join("ok.png"), &ok_png).unwrap();
        let mut ok_sqlite = b"SQLite format 3\0".to_vec();
        ok_sqlite.extend_from_slice(&[0x01; 64]);
        fs::write(docs.join("ok.sqlite3"), &ok_sqlite).unwrap();

        let roots = vec![
            ScanRoot {
                path: docs,
                max_depth: 8,
            },
            ScanRoot {
                path: downloads,
                max_depth: 2,
            },
        ];
        let extra = vec!["MiCarpetaExcluida".to_string()];
        let cancel = AtomicBool::new(false);
        let bg = AtomicBool::new(false);
        let summary = scan_personal_files_parallel(&roots, &extra, 15.0, &cancel, &bg, None);

        assert!(!summary.cancelled);
        assert!(summary.excluded_dirs >= 4, "Expected app/SDK/repo/user exclusions, got {}", summary.excluded_dirs);
        assert!(
            summary.corrupt_files.is_empty(),
            "Expected ZERO false positives, got: {:?}",
            summary.corrupt_files
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn t12_v2_detects_real_physical_and_structural_corruption() {
        let base = std::env::temp_dir().join("limpia_win_test_t12_v114_corrupt");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        // 1. PDF truncado sin %%EOF
        let trunc_pdf = base.join("trunc.pdf");
        fs::write(&trunc_pdf, b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog >>\n").unwrap();
        assert_eq!(
            revalidate_file_integrity(&trunc_pdf),
            Some(CorruptReason::TruncatedPdfEof)
        );

        // 2. DOCX/ZIP truncado sin EOCD (PK\x05\x06)
        let trunc_docx = base.join("trunc.docx");
        fs::write(&trunc_docx, b"PK\x03\x04\x14\x00\x00\x00partial_stream_without_eocd").unwrap();
        assert_eq!(
            revalidate_file_integrity(&trunc_docx),
            Some(CorruptReason::TruncatedZipEocd)
        );

        // 3. PNG truncado sin chunk IEND
        let trunc_png = base.join("trunc.png");
        fs::write(
            &trunc_png,
            [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R'],
        )
        .unwrap();
        assert_eq!(
            revalidate_file_integrity(&trunc_png),
            Some(CorruptReason::TruncatedPngIend)
        );

        // 4. Relleno íntegro de bytes nulos 0x00 (> 0 B, incluyendo .json y .pdf)
        let zero_json = base.join("bsod_zeroed.json");
        fs::write(&zero_json, vec![0u8; 4096]).unwrap();
        assert_eq!(
            revalidate_file_integrity(&zero_json),
            Some(CorruptReason::AllZeroBytes)
        );

        // 5. Binario 0 B (JPEG vacío)
        let empty_jpg = base.join("empty.jpg");
        fs::write(&empty_jpg, b"").unwrap();
        assert_eq!(
            revalidate_file_integrity(&empty_jpg),
            Some(CorruptReason::EmptyBinaryFile)
        );

        // 6. SQLite con cabecera corrupta
        let bad_sqlite = base.join("broken.sqlite");
        fs::write(&bad_sqlite, b"NOT_A_SQLITE_HEADER_1234567890").unwrap();
        assert_eq!(
            revalidate_file_integrity(&bad_sqlite),
            Some(CorruptReason::InvalidSqliteHeader)
        );

        // 7. MOV sin átomos QuickTime válidos
        let bad_mov = base.join("broken.mov");
        fs::write(&bad_mov, b"\x12\x34\x56\x78GARBAGE_BYTES_NO_QT_ATOMS_HERE").unwrap();
        assert_eq!(
            revalidate_file_integrity(&bad_mov),
            Some(CorruptReason::InvalidMediaHeader)
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn hardened_cleaner_handles_readonly_long_paths_bottom_up_pruning_and_exact_stats() {
        let base = std::env::temp_dir().join("limpia_win_test_hardened_v130");
        let _ = fs::remove_dir_all(&base);
        let root = base.join("TempRoot");
        let outside = base.join("OutsideJunctionTarget");
        fs::create_dir_all(root.join("level1\\level2\\level3")).unwrap();
        fs::create_dir_all(root.join("NV_Cache")).unwrap();
        fs::create_dir_all(&outside).unwrap();

        // 1. Archivo temporal elegible con atributo FILE_ATTRIBUTE_READONLY
        let ro_file = root.join("level1\\level2\\level3\\readonly_temp.tmp");
        fs::write(&ro_file, vec![7u8; 512]).unwrap();
        let mut perms = fs::metadata(&ro_file).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&ro_file, perms).unwrap();

        // 2. Ruta larga (> 260 caracteres) bajo \\?\
        let mut deep_dir = to_extended_win32_path(&root);
        for i in 0..8 {
            deep_dir = deep_dir.join(format!("long_nested_folder_segment_{i:02}_abcdef0123456789"));
        }
        fs::create_dir_all(&deep_dir).unwrap();
        let long_file = deep_dir.join("deep_payload.tmp");
        assert!(
            long_file.to_string_lossy().len() > 260,
            "Expected path > 260 chars, got {}",
            long_file.to_string_lossy().len()
        );
        fs::write(&long_file, vec![9u8; 256]).unwrap();

        // 3. Archivo protegido (shader GPU) y junction externa
        let gpu_file = root.join("NV_Cache\\shader.bin");
        fs::write(&gpu_file, b"gpu_shader_keep").unwrap();
        let outside_file = outside.join("precious.txt");
        fs::write(&outside_file, b"keep_outside").unwrap();
        let junction = root.join("junc_link");
        let _ = Command::new("cmd.exe")
            .args([
                "/C",
                "mklink",
                "/J",
                &junction.to_string_lossy(),
                &outside.to_string_lossy(),
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output();

        let wl = SafeWhitelist::from_roots(std::slice::from_ref(&root));
        let cancel = AtomicBool::new(false);
        let bg = AtomicBool::new(false);

        // Primero probar ventana de antigüedad (min_age_hours = 12): archivos recién creados -> skipped_recent
        let recent_pass = clean_directories_parallel(&wl, 12, false, 15.0, &cancel, &bg);
        assert_eq!(recent_pass.affected_files, 0);
        assert_eq!(recent_pass.skipped_recent, 2);
        assert!(recent_pass.skipped_protected >= 1);
        assert!(ro_file.exists() && long_file.exists());

        // Ahora limpieza real sin ventana de edad: borra ReadOnly + ruta >260 + poda subcarpetas bottom-up
        let stats = clean_directories_parallel(&wl, 0, false, 15.0, &cancel, &bg);
        assert!(!stats.cancelled);
        assert_eq!(stats.affected_files, 2);
        assert_eq!(stats.bytes_total, 768);
        assert!(
            stats.affected_dirs >= 11,
            "Expected bottom-up pruning of level1..3 + 8 long dirs, got {}",
            stats.affected_dirs
        );
        assert_eq!(stats.skipped_recent, 0);
        assert!(stats.skipped_protected >= 1);
        assert!(!ro_file.exists());
        assert!(!long_file.exists());
        assert!(root.exists(), "Root directory must never be deleted");
        assert!(gpu_file.exists(), "Protected GPU shader must survive");
        assert!(outside_file.exists(), "Junction target must never be touched");

        if junction.exists() {
            let _ = Command::new("cmd.exe")
                .args(["/C", "rmdir", &junction.to_string_lossy()])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
        }
        let _ = fs::remove_dir_all(&base);
    }
}
