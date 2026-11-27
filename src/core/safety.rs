use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, FILE_ATTRIBUTE_REPARSE_POINT, INVALID_FILE_ATTRIBUTES,
};

const PROTECTED_TOKENS: &[&str] = &[
    "nvidia",
    "nv_cache",
    "amd",
    "intel",
    "d3dscache",
    "dxcache",
    "computecache",
    "minidump",
    "crashdumps",
    "shader",
    "glcache",
    "vkcache",
    "directx",
    "radeon",
];

/// Comprueba mediante API Win32 (`GetFileAttributesW`) si la ruta tiene `FILE_ATTRIBUTE_REPARSE_POINT`
/// (symlinks, junctions NTFS o puntos de montaje). Jamás debemos seguir ni atravesar un reparse point.
pub fn is_reparse_point(path: &Path) -> bool {
    let mut wide: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().collect();
    wide.push(0);
    let attrs = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    if attrs == INVALID_FILE_ATTRIBUTES {
        return fs::symlink_metadata(path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);
    }
    (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
}

/// Comprueba si un segmento de ruta relativa pertenece a cachés protegidas (GPU shaders, volcados).
pub fn is_protected_relative(root: &Path, full_path: &Path) -> bool {
    let rel = match full_path.strip_prefix(root) {
        Ok(r) => r.to_string_lossy().to_ascii_lowercase(),
        Err(_) => full_path
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default(),
    };
    if rel.is_empty() {
        return false;
    }
    PROTECTED_TOKENS.iter().any(|tok| rel.contains(tok))
}

fn is_forbidden_system_root(canon: &Path) -> bool {
    let norm = canon.to_string_lossy().to_ascii_lowercase();
    let trimmed = norm.trim_end_matches(['\\', '/']);
    // Rechazar raíces de disco (e.g. \\?\c: o c:)
    if trimmed.len() <= 6 && trimmed.ends_with(':') {
        return true;
    }
    if let Ok(windir) = std::env::var("WINDIR") {
        let w = normalize_cmp_path(&PathBuf::from(windir));
        let sys32 = format!("{w}\\system32");
        if trimmed == w || trimmed == sys32 {
            return true;
        }
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let p = normalize_cmp_path(&PathBuf::from(profile));
        if trimmed == p
            || trimmed == format!("{p}\\desktop")
            || trimmed == format!("{p}\\documents")
        {
            return true;
        }
    }
    false
}

fn normalize_cmp_path(path: &Path) -> String {
    let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    canon
        .to_string_lossy()
        .to_ascii_lowercase()
        .trim_end_matches(['\\', '/'])
        .to_string()
}

/// Lista blanca estricta de raíces autorizadas para operaciones de borrado.
/// Toda ruta candidata debe:
/// 1. No contener componentes `..`.
/// 2. No ser un reparse point (ni ninguno de sus ancestros hasta la raíz permitida).
/// 3. Canonicalizar estrictamente DENTRO de una raíz en la lista blanca (nunca la raíz misma).
/// 4. No coincidir con cachés de shaders GPU ni volcados protegidos.
#[derive(Debug, Clone)]
pub struct SafeWhitelist {
    roots: Vec<PathBuf>,
    roots_lower: Vec<String>,
}

impl SafeWhitelist {
    pub fn from_roots(raw_roots: &[PathBuf]) -> Self {
        let mut seen = HashSet::new();
        let mut roots = Vec::new();
        let mut roots_lower = Vec::new();

        for r in raw_roots {
            if !r.is_dir() || is_reparse_point(r) {
                continue;
            }
            if let Ok(canon) = fs::canonicalize(r) {
                if is_forbidden_system_root(&canon) {
                    continue;
                }
                let lower = canon
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .trim_end_matches(['\\', '/'])
                    .to_string();
                if seen.insert(lower.clone()) {
                    roots.push(canon);
                    roots_lower.push(lower);
                }
            }
        }
        Self { roots, roots_lower }
    }

    /// Perfil Básico (T01): exclusivamente temporales del usuario actual (riesgo cero).
    pub fn user_temp_whitelist() -> Self {
        let mut candidates = Vec::new();
        if let Ok(t) = std::env::var("TEMP") {
            candidates.push(PathBuf::from(t));
        }
        candidates.push(std::env::temp_dir());
        if let Ok(la) = std::env::var("LOCALAPPDATA") {
            candidates.push(PathBuf::from(la).join("Temp"));
        }
        Self::from_roots(&candidates)
    }

    /// Perfil Básico (T02): cachés ligeras inocuas del usuario (Explorer thumbs/icons, INetCache, TempState UWP).
    pub fn user_light_cache_whitelist() -> Self {
        let mut candidates = Vec::new();
        if let Ok(la) = std::env::var("LOCALAPPDATA") {
            let la_path = PathBuf::from(&la);
            candidates.push(la_path.join("Microsoft\\Windows\\Explorer"));
            candidates.push(la_path.join("Microsoft\\Windows\\INetCache"));
            let pkg_root = la_path.join("Packages");
            if pkg_root.is_dir() && !is_reparse_point(&pkg_root) {
                if let Ok(rd) = fs::read_dir(&pkg_root) {
                    for entry in rd.flatten() {
                        let p = entry.path();
                        if !is_reparse_point(&p) && p.is_dir() {
                            let ts = p.join("TempState");
                            if ts.is_dir() && !is_reparse_point(&ts) {
                                candidates.push(ts);
                            }
                        }
                    }
                }
            }
        }
        Self::from_roots(&candidates)
    }

    /// Perfil Estándar (T03): temporales de sistema (`%WINDIR%\Temp`) y cachés seguras de Windows
    /// (`WER\ReportArchive`, `WER\ReportQueue`, caché de Optimización de entrega).
    pub fn system_temp_whitelist() -> Self {
        let mut candidates = Vec::new();
        if let Ok(wd) = std::env::var("WINDIR") {
            candidates.push(PathBuf::from(wd).join("Temp"));
        }
        Self::from_roots(&candidates)
    }

    pub fn system_safe_cache_whitelist() -> Self {
        let mut candidates = Vec::new();
        if let Ok(pd) = std::env::var("PROGRAMDATA") {
            let pd_path = PathBuf::from(pd);
            candidates.push(pd_path.join("Microsoft\\Windows\\WER\\ReportArchive"));
            candidates.push(pd_path.join("Microsoft\\Windows\\WER\\ReportQueue"));
        }
        if let Ok(wd) = std::env::var("WINDIR") {
            candidates.push(
                PathBuf::from(wd)
                    .join("ServiceProfiles\\NetworkService\\AppData\\Local\\Microsoft\\Windows\\DeliveryOptimization\\Cache"),
            );
        }
        Self::from_roots(&candidates)
    }

    /// Lista completa de cachés generales para Optimización general (usuario + sistema seguras).
    pub fn default_general_cache_whitelist() -> Self {
        let mut combined = Vec::new();
        combined.extend(Self::user_light_cache_whitelist().roots);
        combined.extend(Self::system_safe_cache_whitelist().roots);
        Self::from_roots(&combined)
    }

    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    /// Valida estrictamente que `candidate` es seguro para lectura/eliminación dentro de la lista blanca.
    pub fn is_safe_target(&self, candidate: &Path) -> bool {
        if self.roots.is_empty() {
            return false;
        }
        if candidate
            .components()
            .any(|c| matches!(c, Component::ParentDir))
        {
            return false;
        }
        if is_reparse_point(candidate) {
            return false;
        }

        let parent = match candidate.parent() {
            Some(p) => p,
            None => return false,
        };
        if is_reparse_point(parent) {
            return false;
        }

        let Ok(canon_parent) = fs::canonicalize(parent) else {
            return false;
        };
        let Ok(canon_target) = fs::canonicalize(candidate) else {
            return false;
        };
        if is_forbidden_system_root(&canon_target) {
            return false;
        }

        let target_lower = canon_target
            .to_string_lossy()
            .to_ascii_lowercase()
            .trim_end_matches(['\\', '/'])
            .to_string();
        let parent_lower = canon_parent
            .to_string_lossy()
            .to_ascii_lowercase()
            .trim_end_matches(['\\', '/'])
            .to_string();

        // Debe residir estrictamente DENTRO de una raíz permitida (nunca ser la raíz misma)
        for (idx, root_lower) in self.roots_lower.iter().enumerate() {
            let prefix = format!("{root_lower}\\");
            if target_lower.starts_with(&prefix)
                && (parent_lower == *root_lower || parent_lower.starts_with(&prefix))
            {
                let mut cur = candidate;
                while let Some(anc) = cur.parent() {
                    let anc_norm = anc
                        .to_string_lossy()
                        .to_ascii_lowercase()
                        .trim_end_matches(['\\', '/'])
                        .to_string();
                    if anc_norm == *root_lower {
                        break;
                    }
                    if is_reparse_point(anc) {
                        return false;
                    }
                    if anc == cur {
                        break;
                    }
                    cur = anc;
                }
                if is_protected_relative(&self.roots[idx], &canon_target) {
                    return false;
                }
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    #[test]
    fn whitelist_allows_safe_files_and_rejects_traversal_gpu_and_junctions() {
        let base = std::env::temp_dir().join("limpia_win_test_safety_v100");
        let _ = fs::remove_dir_all(&base);
        let safe_root = base.join("SafeTemp");
        let outside_dir = base.join("OutsideProtected");
        fs::create_dir_all(safe_root.join("sub")).unwrap();
        fs::create_dir_all(safe_root.join("NV_Cache")).unwrap();
        fs::create_dir_all(safe_root.join("D3DSCache")).unwrap();
        fs::create_dir_all(safe_root.join("CrashDumps")).unwrap();
        fs::create_dir_all(&outside_dir).unwrap();

        let safe_file = safe_root.join("sub\\old.tmp");
        let gpu_file = safe_root.join("NV_Cache\\blob.bin");
        let d3d_file = safe_root.join("D3DSCache\\cache.dat");
        let dump_file = safe_root.join("CrashDumps\\app.dmp");
        let outside_file = outside_dir.join("precious.txt");
        fs::write(&safe_file, b"temp").unwrap();
        fs::write(&gpu_file, b"gpu").unwrap();
        fs::write(&d3d_file, b"d3d").unwrap();
        fs::write(&dump_file, b"dmp").unwrap();
        fs::write(&outside_file, b"do not touch").unwrap();

        let junction_path = safe_root.join("evil_junction");
        let _ = Command::new("cmd.exe")
            .args([
                "/C",
                "mklink",
                "/J",
                &junction_path.to_string_lossy(),
                &outside_dir.to_string_lossy(),
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output();

        let wl = SafeWhitelist::from_roots(std::slice::from_ref(&safe_root));

        assert!(wl.is_safe_target(&safe_file));
        assert!(!wl.is_safe_target(&safe_root));
        assert!(!wl.is_safe_target(&safe_root.join("..\\OutsideProtected\\precious.txt")));
        assert!(!wl.is_safe_target(&outside_file));
        assert!(!wl.is_safe_target(&gpu_file));
        assert!(!wl.is_safe_target(&d3d_file));
        assert!(!wl.is_safe_target(&dump_file));

        if junction_path.exists() {
            assert!(is_reparse_point(&junction_path));
            assert!(!wl.is_safe_target(&junction_path));
            assert!(!wl.is_safe_target(&junction_path.join("precious.txt")));
            let _ = Command::new("cmd.exe")
                .args(["/C", "rmdir", &junction_path.to_string_lossy()])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
        }

        assert!(outside_file.exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn user_temp_whitelist_excludes_windows_system_temp() {
        let user_wl = SafeWhitelist::user_temp_whitelist();
        if let Ok(wd) = std::env::var("WINDIR") {
            let sys_temp = PathBuf::from(wd)
                .join("Temp")
                .to_string_lossy()
                .to_ascii_lowercase();
            for r in user_wl.roots() {
                assert!(
                    !r.to_string_lossy().to_ascii_lowercase().ends_with(&sys_temp),
                    "user_temp_whitelist must not include Windows\\Temp"
                );
            }
        }
    }
}
