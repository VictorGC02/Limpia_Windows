use rayon::prelude::*;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use crate::core::safety::{is_protected_relative, is_reparse_point, SafeWhitelist};

#[derive(Debug, Clone, Default)]
pub struct CleanStats {
    pub affected_files: usize,
    pub affected_dirs: usize,
    pub skipped_protected_or_recent: usize,
    pub skipped_locked: usize,
    pub bytes_total: u64,
    pub cancelled: bool,
}

/// Motivos tipados de corrupción de archivo para localización limpia en `i18n.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CorruptReason {
    Inaccessible,
    EmptyFile,
    Unreadable,
    TruncatedHeader,
    InvalidJpegHeader,
    CorruptPngSignature,
    InvalidPdfHeader,
    InvalidZipOfficeHeader,
    InvalidJsonUtf8,
    MalformedJson,
    InvalidXmlUtf8,
    TruncatedXml,
}

#[derive(Debug, Clone)]
pub struct CorruptFileEntry {
    pub path: PathBuf,
    pub reason: CorruptReason,
}

#[derive(Debug, Clone, Default)]
pub struct IntegrityScanSummary {
    pub total_scanned: usize,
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

fn with_dedicated_pool<T, F>(
    cpu_load_pct: f32,
    estimated_items: usize,
    background_mode: bool,
    f: F,
) -> T
where
    T: Send,
    F: FnOnce() -> T + Send,
{
    let logical = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    let threads =
        compute_optimal_threads_for_mode(logical, cpu_load_pct, estimated_items, background_mode);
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

/// Limpieza paralela segura con `rayon::ThreadPool` dedicado, validación estricta de lista blanca,
/// bloqueo de reparse points (symlinks/junctions), limitación dinámica en segundo plano,
/// sub-progreso real opcional y cancelación atómica.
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
    let mut stats = CleanStats::default();
    if whitelist.roots().is_empty() {
        return stats;
    }

    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(min_age_hours.saturating_mul(3600)))
        .unwrap_or(SystemTime::UNIX_EPOCH);

    let mut files = Vec::with_capacity(4096);
    let mut dirs = Vec::with_capacity(512);
    let mut skipped_walk = 0usize;
    let mut walked = 0usize;

    // Fase 1: Recorrido iterativo seguro sin seguir jamás reparse points
    for root in whitelist.roots() {
        if cancel.load(Ordering::Relaxed) {
            stats.cancelled = true;
            return stats;
        }
        if !root.is_dir() || is_reparse_point(root) {
            skipped_walk += 1;
            continue;
        }

        let mut stack = vec![root.clone()];
        while let Some(cur) = stack.pop() {
            if cancel.load(Ordering::Relaxed) {
                stats.cancelled = true;
                return stats;
            }
            if cur != *root && (is_reparse_point(&cur) || is_protected_relative(root, &cur)) {
                skipped_walk += 1;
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
                let path = entry.path();
                if is_reparse_point(&path) || is_protected_relative(root, &path) {
                    skipped_walk += 1;
                    continue;
                }
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if ft.is_symlink() {
                    skipped_walk += 1;
                } else if ft.is_dir() {
                    dirs.push(path.clone());
                    stack.push(path);
                } else if ft.is_file() {
                    files.push(path);
                }
            }
        }
    }

    // Fase 2: Procesamiento paralelo con Rayon comprobando cancelación, segundo plano y lista blanca
    let affected_files = AtomicUsize::new(0);
    let skipped_prot = AtomicUsize::new(skipped_walk);
    let skipped_locked = AtomicUsize::new(0);
    let processed_files = AtomicUsize::new(0);
    let bytes_total = AtomicU64::new(0);
    let total_files_count = files.len().max(1);

    let bg_now = background_mode.load(Ordering::Relaxed);
    with_dedicated_pool(cpu_load_pct, files.len(), bg_now, || {
        files.par_chunks(64).for_each(|chunk| {
            for file in chunk {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                if !whitelist.is_safe_target(file) {
                    skipped_prot.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                let Ok(meta) = fs::symlink_metadata(file) else {
                    continue;
                };
                if meta.file_type().is_symlink() {
                    skipped_prot.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                if min_age_hours > 0 {
                    if let Ok(mtime) = meta.modified() {
                        if mtime > cutoff {
                            skipped_prot.fetch_add(1, Ordering::Relaxed);
                            continue;
                        }
                    }
                }
                let len = meta.len();
                if simulation_mode {
                    affected_files.fetch_add(1, Ordering::Relaxed);
                    bytes_total.fetch_add(len, Ordering::Relaxed);
                } else {
                    match fs::remove_file(file) {
                        Ok(()) => {
                            affected_files.fetch_add(1, Ordering::Relaxed);
                            bytes_total.fetch_add(len, Ordering::Relaxed);
                        }
                        Err(_) => {
                            skipped_locked.fetch_add(1, Ordering::Relaxed);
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
    });

    if cancel.load(Ordering::Relaxed) {
        stats.cancelled = true;
        stats.affected_files = affected_files.load(Ordering::Relaxed);
        stats.skipped_protected_or_recent = skipped_prot.load(Ordering::Relaxed);
        stats.skipped_locked = skipped_locked.load(Ordering::Relaxed);
        stats.bytes_total = bytes_total.load(Ordering::Relaxed);
        return stats;
    }

    // Fase 3: Eliminar subdirectorios vacíos de mayor a menor profundidad (solo si !simulation_mode)
    let mut affected_dirs = 0usize;
    if !simulation_mode && !dirs.is_empty() {
        dirs.sort_by_key(|a| std::cmp::Reverse(a.as_os_str().len()));
        for (idx, dir) in dirs.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                stats.cancelled = true;
                break;
            }
            if idx % 128 == 0 && background_mode.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(1));
            }
            if whitelist.is_safe_target(dir) && fs::remove_dir(dir).is_ok() {
                affected_dirs += 1;
            }
        }
    }

    stats.affected_files = affected_files.load(Ordering::Relaxed);
    stats.affected_dirs = affected_dirs;
    stats.skipped_protected_or_recent = skipped_prot.load(Ordering::Relaxed);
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
    if !dir.is_dir() || is_reparse_point(dir) {
        return stats;
    }
    let Ok(rd) = fs::read_dir(dir) else {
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
        let path = entry.path();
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
            match fs::remove_file(&path) {
                Ok(()) => {
                    stats.affected_files += 1;
                    stats.bytes_total += len;
                }
                Err(_) => {
                    stats.skipped_locked += 1;
                }
            }
        }
    }
    stats
}

/// Escáner paralelo de solo lectura para detectar archivos personales dañados (Tarea 12).
pub fn scan_personal_files_parallel(
    dirs: &[PathBuf],
    cpu_load_pct: f32,
    cancel: &AtomicBool,
    background_mode: &AtomicBool,
    progress_cb: Option<&(dyn Fn(f64) + Sync)>,
) -> IntegrityScanSummary {
    let mut candidates = Vec::new();
    for root in dirs {
        if cancel.load(Ordering::Relaxed) {
            return IntegrityScanSummary {
                cancelled: true,
                ..Default::default()
            };
        }
        if !root.is_dir() || is_reparse_point(root) {
            continue;
        }
        let mut stack = vec![root.clone()];
        while let Some(cur) = stack.pop() {
            if cancel.load(Ordering::Relaxed) {
                return IntegrityScanSummary {
                    cancelled: true,
                    ..Default::default()
                };
            }
            if is_reparse_point(&cur) {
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
                    stack.push(path);
                } else if ft.is_file() && is_supported_integrity_ext(&path) {
                    candidates.push(path);
                    if candidates.len() >= 15_000 {
                        break;
                    }
                }
            }
        }
    }

    let total = AtomicUsize::new(0);
    let cand_total = candidates.len().max(1);
    let bg_now = background_mode.load(Ordering::Relaxed);
    let corrupt: Vec<CorruptFileEntry> =
        with_dedicated_pool(cpu_load_pct, candidates.len(), bg_now, || {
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
                        if let Err(reason) = validate_file_magic(path) {
                            local.push(CorruptFileEntry {
                                path: path.clone(),
                                reason,
                            });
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
        corrupt_files: corrupt,
        cancelled: cancel.load(Ordering::Relaxed),
    }
}

fn is_supported_integrity_ext(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "jpg" | "jpeg" | "png" | "pdf" | "zip" | "docx" | "xlsx" | "pptx" | "json" | "xml"
    )
}

fn validate_file_magic(path: &Path) -> Result<(), CorruptReason> {
    let meta = fs::metadata(path).map_err(|_| CorruptReason::Inaccessible)?;
    let len = meta.len();
    if len == 0 {
        return Err(CorruptReason::EmptyFile);
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();

    let mut f = File::open(path).map_err(|_| CorruptReason::Unreadable)?;
    let mut head = [0u8; 16];
    let n = f.read(&mut head).unwrap_or(0);
    if n < 2 {
        return Err(CorruptReason::TruncatedHeader);
    }

    match ext.as_str() {
        "jpg" | "jpeg" => {
            if head[0] != 0xFF || head[1] != 0xD8 {
                return Err(CorruptReason::InvalidJpegHeader);
            }
        }
        "png" => {
            let sig = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
            if n < 8 || head[..8] != sig {
                return Err(CorruptReason::CorruptPngSignature);
            }
        }
        "pdf" => {
            if n < 4 || &head[..4] != b"%PDF" {
                return Err(CorruptReason::InvalidPdfHeader);
            }
        }
        "zip" | "docx" | "xlsx" | "pptx" => {
            if n < 4 || head[0] != b'P' || head[1] != b'K' {
                return Err(CorruptReason::InvalidZipOfficeHeader);
            }
        }
        "json" => {
            if len <= 2_097_152 {
                let raw = fs::read_to_string(path).map_err(|_| CorruptReason::InvalidJsonUtf8)?;
                serde_json::from_str::<serde_json::Value>(raw.trim_start_matches('\u{feff}'))
                    .map_err(|_| CorruptReason::MalformedJson)?;
            }
        }
        "xml" if len <= 2_097_152 => {
            let raw = fs::read_to_string(path).map_err(|_| CorruptReason::InvalidXmlUtf8)?;
            let t = raw.trim_start_matches('\u{feff}').trim();
            if !t.starts_with('<') || !t.ends_with('>') {
                return Err(CorruptReason::TruncatedXml);
            }
        }
        _ => {}
    }
    Ok(())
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
}
