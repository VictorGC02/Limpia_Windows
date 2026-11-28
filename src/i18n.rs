use serde::{Deserialize, Serialize};
use windows::Win32::Globalization::{GetUserDefaultLocaleName, GetUserDefaultUILanguage};

use crate::core::{CorruptReason, LogLevel, Profile};
use crate::hardware::PendingRebootReason;
use crate::metrics::{ActionGuideId, PurgeReport, SystemHealthState, ThemeMode};

/// Idioma activo resuelto en tiempo de ejecución (extensible añadiendo nuevas variantes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Es,
    En,
}

impl Language {
    pub fn code(self) -> &'static str {
        match self {
            Language::Es => "es",
            Language::En => "en",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Language::Es => "Español",
            Language::En => "English",
        }
    }
}

/// Preferencia de idioma persistida en `settings.json`:
/// por defecto `Auto` (detecta el idioma del sistema operativo Windows).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LanguagePreference {
    #[default]
    Auto,
    Es,
    En,
}

impl LanguagePreference {
    pub fn resolve(self) -> Language {
        match self {
            LanguagePreference::Auto => detect_os_language(),
            LanguagePreference::Es => Language::Es,
            LanguagePreference::En => Language::En,
        }
    }
}

/// Resuelve el idioma a partir del `LANGID` de interfaz de usuario de Windows (prioritario: idioma
/// real de pantalla de Windows) y del nombre de locale BCP-47 como respaldo si `ui_lang_id` no es
/// uno de los idiomas soportados. Si el idioma del SO no está soportado, aplica *fallback* limpio a inglés.
pub fn resolve_language_from_os(locale_name: Option<&str>, ui_lang_id: u16) -> Language {
    // 1. Priorizar idioma real de interfaz de usuario de Windows (bits 0..9 de LANGID Win32)
    match ui_lang_id & 0x03FF {
        0x0A => return Language::Es, // LANG_SPANISH
        0x09 => return Language::En, // LANG_ENGLISH
        _ => {}
    }
    // 2. Respaldo por locale BCP-47 (p. ej. `es-ES`, `en-US`)
    if let Some(raw) = locale_name {
        let trimmed = raw.trim().to_ascii_lowercase();
        let primary = trimmed.split(['-', '_']).next().unwrap_or_default();
        match primary {
            "es" => return Language::Es,
            "en" => return Language::En,
            _ => {}
        }
    }
    Language::En
}

/// Detecta el idioma activo del sistema operativo Windows sin bloqueos ni `.unwrap()`.
pub fn detect_os_language() -> Language {
    let ui_lang_id = unsafe { GetUserDefaultUILanguage() };
    let mut buf = [0u16; 85]; // LOCALE_NAME_MAX_LENGTH
    let len = unsafe { GetUserDefaultLocaleName(&mut buf) };
    let locale_str = if len > 1 && (len as usize) <= buf.len() {
        let slice = &buf[..(len as usize - 1)];
        let s = String::from_utf16_lossy(slice);
        if s.trim().is_empty() { None } else { Some(s) }
    } else {
        None
    };
    resolve_language_from_os(locale_str.as_deref(), ui_lang_id)
}

/// Etapas estructuradas de mantenimiento y optimización para traducción y re-traducción en caliente.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageId {
    T01,
    T02,
    T03,
    T04,
    T05,
    T06,
    T07,
    T08,
    T09,
    T10,
    T11,
    T12,
    Rpt,
    Opt01,
    Opt02,
    Opt03,
    Opt04,
}

impl StageId {
    pub fn key(self) -> &'static str {
        match self {
            StageId::T01 => "T01",
            StageId::T02 => "T02",
            StageId::T03 => "T03",
            StageId::T04 => "T04",
            StageId::T05 => "T05",
            StageId::T06 => "T06",
            StageId::T07 => "T07",
            StageId::T08 => "T08",
            StageId::T09 => "T09",
            StageId::T10 => "T10",
            StageId::T11 => "T11",
            StageId::T12 => "T12",
            StageId::Rpt => "RPT",
            StageId::Opt01 => "OPT01",
            StageId::Opt02 => "OPT02",
            StageId::Opt03 => "OPT03",
            StageId::Opt04 => "OPT04",
        }
    }

    pub fn short_title(self, lang: Language) -> &'static str {
        match (lang, self) {
            (Language::Es, StageId::T01) => "Temporales de usuario",
            (Language::Es, StageId::T02) => "Cachés ligeras de usuario",
            (Language::Es, StageId::T03) => "Temporales y cachés de Windows",
            (Language::Es, StageId::T04) => "Papelera y caché DNS",
            (Language::Es, StageId::T05) => "Caché de Windows Update",
            (Language::Es, StageId::T06) => "TRIM SSD y salud SMART",
            (Language::Es, StageId::T07) => "Respaldo preventivo del Registro",
            (Language::Es, StageId::T08) => "Discos NTFS, volcados y Firewall",
            (Language::Es, StageId::T09) => "Imagen de Windows (DISM)",
            (Language::Es, StageId::T10) => "Limpieza de componentes WinSxS",
            (Language::Es, StageId::T11) => "Archivos de sistema (SFC) y WMI",
            (Language::Es, StageId::T12) => "Escáner de archivos personales",
            (Language::Es, StageId::Rpt) => "Generando informe",
            (Language::Es, StageId::Opt01) => "Miniaturas e iconos",
            (Language::Es, StageId::Opt02) => "Cachés generales",
            (Language::Es, StageId::Opt03) => "DNS e iconos",
            (Language::Es, StageId::Opt04) => "Ajustes seguros",

            (Language::En, StageId::T01) => "User temporary files",
            (Language::En, StageId::T02) => "Light user caches",
            (Language::En, StageId::T03) => "System temp & Windows caches",
            (Language::En, StageId::T04) => "Recycle Bin & DNS cache",
            (Language::En, StageId::T05) => "Windows Update cache",
            (Language::En, StageId::T06) => "SSD TRIM & SMART health",
            (Language::En, StageId::T07) => "Preventive Registry backup",
            (Language::En, StageId::T08) => "NTFS drives, minidumps & Firewall",
            (Language::En, StageId::T09) => "Windows image (DISM)",
            (Language::En, StageId::T10) => "WinSxS component cleanup",
            (Language::En, StageId::T11) => "System files (SFC) & WMI",
            (Language::En, StageId::T12) => "Personal file integrity scan",
            (Language::En, StageId::Rpt) => "Generating report",
            (Language::En, StageId::Opt01) => "Thumbnails & icons",
            (Language::En, StageId::Opt02) => "General caches",
            (Language::En, StageId::Opt03) => "DNS & icons",
            (Language::En, StageId::Opt04) => "Safe tweaks",
        }
    }

    pub fn label_with_step(self, lang: Language, step_idx: usize, total_steps: usize) -> String {
        let title = self.short_title(lang);
        if self == StageId::Rpt || total_steps == 0 || step_idx == 0 {
            return title.to_string();
        }
        let is_opt = matches!(
            self,
            StageId::Opt01 | StageId::Opt02 | StageId::Opt03 | StageId::Opt04
        );
        match (lang, is_opt) {
            (Language::Es, false) => format!("Paso {step_idx}/{total_steps} · {title}"),
            (Language::En, false) => format!("Step {step_idx}/{total_steps} · {title}"),
            (_, true) => format!("Opt. {step_idx}/{total_steps} · {title}"),
        }
    }

    pub fn status_body(self, lang: Language) -> &'static str {
        match (lang, self) {
            (Language::Es, StageId::T01) => "Limpiando archivos temporales del usuario...",
            (Language::Es, StageId::T02) => "Limpiando cachés ligeras inocuas del usuario...",
            (Language::Es, StageId::T03) => "Limpiando temporales de sistema y cachés de Windows...",
            (Language::Es, StageId::T04) => "Vaciando Papelera de reciclaje y caché DNS...",
            (Language::Es, StageId::T05) => "Renovando caché de Windows Update...",
            (Language::Es, StageId::T06) => "Leyendo salud SMART NVMe y ejecutando TRIM...",
            (Language::Es, StageId::T07) => "Creando copia de seguridad preventiva del Registro...",
            (Language::Es, StageId::T08) => "Comprobando volúmenes NTFS, volcados y Firewall...",
            (Language::Es, StageId::T09) => "Verificando y reparando imagen de Windows (DISM)...",
            (Language::Es, StageId::T10) => "Limpiando componentes obsoletos WinSxS...",
            (Language::Es, StageId::T11) => "Analizando archivos del sistema (SFC), WMI y red...",
            (Language::Es, StageId::T12) => "Analizando integridad de archivos personales...",
            (Language::Es, StageId::Rpt) => "Guardando informe en ./logs y actualizando métricas...",
            (Language::Es, StageId::Opt01) => "Revisando caché de miniaturas e iconos...",
            (Language::Es, StageId::Opt02) => "Limpiando cachés generales seguras...",
            (Language::Es, StageId::Opt03) => "Vaciando caché DNS y refrescando iconos...",
            (Language::Es, StageId::Opt04) => "Aplicando ajustes seguros y guardando informe...",

            (Language::En, StageId::T01) => "Cleaning user temporary files...",
            (Language::En, StageId::T02) => "Cleaning safe lightweight user caches...",
            (Language::En, StageId::T03) => "Cleaning system temp files and safe Windows caches...",
            (Language::En, StageId::T04) => "Emptying Recycle Bin and flushing DNS cache...",
            (Language::En, StageId::T05) => "Refreshing Windows Update cache...",
            (Language::En, StageId::T06) => "Reading NVMe SMART health and running SSD TRIM...",
            (Language::En, StageId::T07) => "Creating preventive Registry backup...",
            (Language::En, StageId::T08) => "Checking NTFS volumes, crash minidumps, and Firewall...",
            (Language::En, StageId::T09) => "Verifying and repairing Windows image (DISM)...",
            (Language::En, StageId::T10) => "Cleaning obsolete WinSxS components...",
            (Language::En, StageId::T11) => "Scanning protected system files (SFC), WMI, and Winsock...",
            (Language::En, StageId::T12) => "Scanning personal file integrity...",
            (Language::En, StageId::Rpt) => "Saving report to ./logs and updating metrics...",
            (Language::En, StageId::Opt01) => "Checking thumbnail and icon cache...",
            (Language::En, StageId::Opt02) => "Cleaning safe general caches...",
            (Language::En, StageId::Opt03) => "Flushing DNS cache and refreshing shell icons...",
            (Language::En, StageId::Opt04) => "Applying safe tweaks and saving report...",
        }
    }

    pub fn status_with_step(self, lang: Language, step_idx: usize, total_steps: usize) -> String {
        let body = self.status_body(lang);
        if self == StageId::Rpt || total_steps == 0 || step_idx == 0 {
            body.to_string()
        } else {
            format!("[{step_idx}/{total_steps}] {body}")
        }
    }
}

/// Eventos estructurados de registro de actividad que permiten traducción completa
/// y re-traducción instantánea en caliente al cambiar el idioma en Opciones.
#[derive(Debug, Clone)]
pub enum LogMessage {
    // Ciclo de vida y UI
    MaintenanceStart {
        version: &'static str,
        profile: Profile,
        simulation: bool,
    },
    MaintenanceStartCustom {
        version: &'static str,
        profile_label: String,
        simulation: bool,
    },
    GeneralOptStart {
        version: &'static str,
        simulation: bool,
    },
    Cancelled {
        elapsed: String,
    },
    MaintenanceFinished {
        simulation: bool,
        had_errors: bool,
        elapsed: String,
    },
    AdminRequiredSkipped,
    BackgroundModeOn,
    BackgroundModeOff,
    SmartLine {
        summary: String,
    },
    DevDiagSaved {
        path: String,
    },
    SmartPurgeSummary {
        report: PurgeReport,
    },

    // Cabeceras de sección con paso dinámico
    Section {
        stage: StageId,
        step_idx: usize,
        total_steps: usize,
    },

    // T01: Temporales de usuario
    T01VerboseRoots {
        count: usize,
    },
    T01Sim {
        files: usize,
        mb: f64,
        skipped: usize,
    },
    T01Ok {
        files: usize,
        dirs: usize,
        mb: f64,
        skipped: usize,
    },

    // T02: Cachés ligeras de usuario
    T02Sim {
        files: usize,
        mb: f64,
        skipped: usize,
    },
    T02Ok {
        files: usize,
        dirs: usize,
        mb: f64,
        skipped: usize,
        locked: usize,
    },

    // T03: Temporales de sistema y cachés seguras Windows
    T03Sim {
        files: usize,
        mb: f64,
        skipped: usize,
    },
    T03Ok {
        files: usize,
        dirs: usize,
        mb: f64,
        skipped: usize,
    },

    // T04: Papelera de reciclaje y caché DNS
    T04Sim {
        bin_items: u64,
        bin_mb: f64,
    },
    T04Ok {
        bin_items: u64,
        bin_mb: f64,
    },
    T04BinEmptyDnsOk,
    T04BinWarn {
        err: String,
    },
    T04DnsWarn {
        err: String,
    },

    // T05: Caché Windows Update
    T05Sim {
        mb: f64,
    },
    T05Ok {
        mb: f64,
        tag: String,
    },
    T05Locked,

    // T06: TRIM SSD y SMART NVMe
    T06TrimSim {
        letter: char,
    },
    T06TrimOk {
        letter: char,
    },
    T06TrimSkipped {
        letter: char,
        code: i32,
    },
    T06TrimWarn {
        letter: char,
        err: String,
    },

    // T07: Respaldo preventivo Registro
    T07Sim,
    T07Ok,
    T07AlreadyUpToDate,
    T07WarnCode {
        code: i32,
    },
    T07WarnErr {
        err: String,
    },

    // T08: Discos NTFS, Minidumps y Firewall
    T08DriveResult {
        letter: char,
        output: String,
    },
    T08DriveErr {
        letter: char,
        err: String,
    },
    T08Minidumps {
        total: i32,
        recent_7d: i32,
    },
    T08FirewallSim,
    T08FirewallOk,
    T08FirewallWarn,

    // T09: DISM /RestoreHealth
    T09Sim,
    T09Ok,
    T09ErrCode {
        code: i32,
    },
    T09ErrExec {
        err: String,
    },

    // T10: WinSxS /StartComponentCleanup
    T10Sim,
    T10Ok,
    T10ErrCode {
        code: i32,
    },
    T10ErrExec {
        err: String,
    },

    // T11: SFC /scannow, WMI y Winsock
    T11SfcSim,
    T11SfcOk,
    T11SfcWarnCode {
        code: i32,
    },
    T11SfcErrExec {
        err: String,
    },
    T11WmiStatus {
        output: String,
    },
    T11WmiCountersOk,
    T11WmiWarnErr {
        err: String,
    },
    T11WinsockSim,
    T11WinsockOk,

    // T12: Escáner paralelo de integridad
    T12CorruptFile {
        path: String,
        reason: CorruptReason,
    },
    T12Summary {
        corrupt: i32,
        scanned: usize,
    },

    // Optimización general
    Opt01Summary {
        simulation: bool,
        files: usize,
        mb: f64,
        locked: usize,
    },
    Opt02Summary {
        simulation: bool,
        files: usize,
        mb: f64,
        skipped: usize,
    },
    Opt03Sim,
    Opt03Ok,
    Opt04Sim,
    Opt04Ok,
    // Instalación opcional de PawnIO (sensores térmicos CPU/RAM)
    PawnIoInstalledHotReloaded,
    PawnIoInstallNeedsReboot,
    PawnIoInstallFallback {
        detail: String,
    },
}

impl LogMessage {
    pub fn render(&self, lang: Language) -> String {
        let en = lang == Language::En;
        match self {
            LogMessage::MaintenanceStart {
                version,
                profile,
                simulation,
            } => {
                let p = profile_short(lang, *profile);
                if en {
                    let sim = if *simulation { " (simulation mode)" } else { "" };
                    format!("Starting Limpia Windows {version} | Profile: {p}{sim}")
                } else {
                    let sim = if *simulation { " (modo simulado)" } else { "" };
                    format!("Iniciando Limpia Windows {version} | Perfil: {p}{sim}")
                }
            }
            LogMessage::MaintenanceStartCustom {
                version,
                profile_label,
                simulation,
            } => {
                if en {
                    let sim = if *simulation { " (simulation mode)" } else { "" };
                    format!("Starting Limpia Windows {version} | Profile: {profile_label}{sim}")
                } else {
                    let sim = if *simulation { " (modo simulado)" } else { "" };
                    format!("Iniciando Limpia Windows {version} | Perfil: {profile_label}{sim}")
                }
            }
            LogMessage::GeneralOptStart {
                version,
                simulation,
            } => {
                if en {
                    let sim = if *simulation { " (simulation mode)" } else { "" };
                    format!("Starting Safe General Optimization ({version}){sim}")
                } else {
                    let sim = if *simulation { " (modo simulado)" } else { "" };
                    format!("Iniciando Optimización General Segura ({version}){sim}")
                }
            }
            LogMessage::Cancelled { elapsed } => {
                if en {
                    format!("Operation cancelled by user ({elapsed}). Partial EMA timings are not saved.")
                } else {
                    format!("Operación cancelada por el usuario ({elapsed}). No se guardan tiempos EMA parciales.")
                }
            }
            LogMessage::MaintenanceFinished {
                simulation,
                had_errors,
                elapsed,
            } => {
                if en {
                    let prefix = if *simulation {
                        "Completed (simulation mode)"
                    } else if *had_errors {
                        "Finished with errors"
                    } else {
                        "Maintenance completed"
                    };
                    format!("{prefix} in {elapsed}.")
                } else {
                    let prefix = if *simulation {
                        "Completado (modo simulado)"
                    } else if *had_errors {
                        "Finalizado con errores"
                    } else {
                        "Mantenimiento completado"
                    };
                    format!("{prefix} en {elapsed}.")
                }
            }
            LogMessage::AdminRequiredSkipped => {
                if en {
                    "Skipped: requires Administrator privileges.".to_string()
                } else {
                    "Omitido: requiere permisos de Administrador.".to_string()
                }
            }
            LogMessage::BackgroundModeOn => tr(lang).status_background_on.to_string(),
            LogMessage::BackgroundModeOff => tr(lang).status_background_off.to_string(),
            LogMessage::SmartLine { summary } => format!("SMART: {summary}"),
            LogMessage::DevDiagSaved { path } => {
                if en {
                    format!("[DEV] Diagnostics saved to {path}")
                } else {
                    format!("[DEV] Diagnóstico guardado en {path}")
                }
            }
            LogMessage::SmartPurgeSummary { report } => fmt_smart_purge_result(lang, report),
            LogMessage::Section {
                stage,
                step_idx,
                total_steps,
            } => {
                let title = stage.short_title(lang);
                if *stage == StageId::Rpt || *total_steps == 0 || *step_idx == 0 {
                    format!("--- {title} ---")
                } else {
                    format!("--- [{step_idx}/{total_steps}] {title} ---")
                }
            }
            LogMessage::T01VerboseRoots { count } => {
                if en {
                    format!("[VERBOSE] Whitelisted user temp roots: {count}")
                } else {
                    format!("[DETALLE] Raíces de temporales de usuario en lista blanca: {count}")
                }
            }
            LogMessage::T01Sim { files, mb, skipped } => {
                if en {
                    format!(
                        "(simulation mode) Eligible user temp files (>12h, GPU shaders & symlinks protected): {files} files ({mb:.2} MB); {skipped} protected/recent."
                    )
                } else {
                    format!(
                        "(modo simulado) Temporales de usuario elegibles (>12h, shaders GPU y enlaces protegidos): {files} archivos ({mb:.2} MB); {skipped} protegidos/recientes."
                    )
                }
            }
            LogMessage::T01Ok {
                files,
                dirs,
                mb,
                skipped,
            } => {
                if en {
                    format!(
                        "User temporary files cleaned: {files} files and {dirs} empty folders removed ({mb:.2} MB freed; {skipped} protected/recent)."
                    )
                } else {
                    format!(
                        "Temporales de usuario limpiados: {files} archivos y {dirs} carpetas vacías eliminados ({mb:.2} MB liberados; {skipped} protegidos/recientes)."
                    )
                }
            }
            LogMessage::T02Sim { files, mb, skipped } => {
                if en {
                    format!(
                        "(simulation mode) Lightweight user caches (thumbnails, INetCache, UWP TempState): {files} files ({mb:.2} MB); {skipped} protected/recent."
                    )
                } else {
                    format!(
                        "(modo simulado) Cachés ligeras de usuario (miniaturas, INetCache, TempState UWP): {files} archivos ({mb:.2} MB); {skipped} protegidos/recientes."
                    )
                }
            }
            LogMessage::T02Ok {
                files,
                dirs,
                mb,
                skipped,
                locked,
            } => {
                if en {
                    format!(
                        "Light user caches cleaned: {files} files and {dirs} empty folders ({mb:.2} MB freed; {locked} in-use, {skipped} protected/recent)."
                    )
                } else {
                    format!(
                        "Cachés ligeras de usuario limpiadas: {files} archivos y {dirs} carpetas vacías ({mb:.2} MB liberados; {locked} en uso, {skipped} protegidos/recientes)."
                    )
                }
            }
            LogMessage::T03Sim { files, mb, skipped } => {
                if en {
                    format!(
                        "(simulation mode) System temp & safe Windows caches (WER, Delivery Optimization): {files} files ({mb:.2} MB); {skipped} protected/recent."
                    )
                } else {
                    format!(
                        "(modo simulado) Temporales de sistema y cachés Windows (WER, Optimización de entrega): {files} archivos ({mb:.2} MB); {skipped} protegidos/recientes."
                    )
                }
            }
            LogMessage::T03Ok {
                files,
                dirs,
                mb,
                skipped,
            } => {
                if en {
                    format!(
                        "System temp & Windows caches cleaned: {files} files and {dirs} empty folders ({mb:.2} MB freed; {skipped} protected/recent)."
                    )
                } else {
                    format!(
                        "Temporales de sistema y cachés Windows limpiados: {files} archivos y {dirs} carpetas vacías ({mb:.2} MB liberados; {skipped} protegidos/recientes)."
                    )
                }
            }
            LogMessage::T04Sim { bin_items, bin_mb } => {
                if en {
                    format!(
                        "(simulation mode) Would empty Recycle Bin ({bin_items} items, {bin_mb:.2} MB) and flush DNS cache."
                    )
                } else {
                    format!(
                        "(modo simulado) Se vaciaría la Papelera ({bin_items} elementos, {bin_mb:.2} MB) y la caché DNS."
                    )
                }
            }
            LogMessage::T04Ok { bin_items, bin_mb } => {
                if en {
                    format!(
                        "Recycle Bin emptied ({bin_items} items, {bin_mb:.2} MB freed) and DNS cache flushed."
                    )
                } else {
                    format!(
                        "Papelera vaciada ({bin_items} elementos, {bin_mb:.2} MB liberados) y caché DNS limpiada."
                    )
                }
            }
            LogMessage::T04BinEmptyDnsOk => {
                if en {
                    "Recycle Bin already empty; DNS cache flushed.".to_string()
                } else {
                    "Papelera ya vacía; caché DNS limpiada.".to_string()
                }
            }
            LogMessage::T04BinWarn { err } => {
                if en {
                    format!("Recycle Bin notice: {err} (DNS cache flushed).")
                } else {
                    format!("Aviso en Papelera: {err} (caché DNS limpiada).")
                }
            }
            LogMessage::T04DnsWarn { err } => {
                if en {
                    format!("DNS cache flush warning: {err}")
                } else {
                    format!("Aviso al vaciar caché DNS: {err}")
                }
            }
            LogMessage::T05Sim { mb } => {
                if en {
                    format!("(simulation mode) Current Windows Update cache size: {mb:.1} MB.")
                } else {
                    format!("(modo simulado) Caché de Windows Update actual: {mb:.1} MB.")
                }
            }
            LogMessage::T05Ok { mb, tag } => {
                if en {
                    format!("Windows Update cache refreshed ({mb:.1} MB -> .bak_{tag}).")
                } else {
                    format!("Caché de Windows Update renovada ({mb:.1} MB -> .bak_{tag}).")
                }
            }
            LogMessage::T05Locked => {
                if en {
                    "Could not rename SoftwareDistribution (in use); services restored.".to_string()
                } else {
                    "No se pudo renombrar SoftwareDistribution (en uso); servicios restaurados.".to_string()
                }
            }
            LogMessage::T06TrimSim { letter } => {
                if en {
                    format!("(simulation mode) Would run TRIM on drive {letter}:.")
                } else {
                    format!("(modo simulado) Se ejecutaría TRIM en unidad {letter}:.")
                }
            }
            LogMessage::T06TrimOk { letter } => {
                if en {
                    format!("TRIM completed on drive {letter}:.")
                } else {
                    format!("TRIM completado en unidad {letter}:.")
                }
            }
            LogMessage::T06TrimSkipped { letter, code } => {
                if en {
                    format!("TRIM skipped or deferred on {letter}: (code {code}).")
                } else {
                    format!("TRIM omitido o pospuesto en {letter}: (código {code}).")
                }
            }
            LogMessage::T06TrimWarn { letter, err } => {
                if en {
                    format!("TRIM warning on {letter}:: {err}")
                } else {
                    format!("Aviso TRIM en {letter}:: {err}")
                }
            }
            LogMessage::T07Sim => {
                if en {
                    "(simulation mode) Would export FirewallPolicy to ./logs/Backup_Reg_*.reg.".to_string()
                } else {
                    "(modo simulado) Se exportaría FirewallPolicy a ./logs/Backup_Reg_*.reg.".to_string()
                }
            }
            LogMessage::T07Ok => {
                if en {
                    "Preventive Registry backup verified.".to_string()
                } else {
                    "Copia de seguridad preventiva del Registro verificada.".to_string()
                }
            }
            LogMessage::T07AlreadyUpToDate => {
                if en {
                    "Registry backup already up to date (no changes since last backup).".to_string()
                } else {
                    "Respaldo del Registro ya actualizado (sin cambios respecto al último backup).".to_string()
                }
            }
            LogMessage::T07WarnCode { code } => {
                if en {
                    format!("Warning: reg.exe returned exit code {code} exporting FirewallPolicy.")
                } else {
                    format!("Aviso: reg.exe devolvió código {code} al exportar FirewallPolicy.")
                }
            }
            LogMessage::T07WarnErr { err } => {
                if en {
                    format!("Preventive backup warning: {err}")
                } else {
                    format!("Aviso en respaldo preventivo: {err}")
                }
            }
            LogMessage::T08DriveResult { letter, output } => {
                if en {
                    format!("Drive {letter}: -> {output}")
                } else {
                    format!("Unidad {letter}: -> {output}")
                }
            }
            LogMessage::T08DriveErr { letter, err } => {
                if en {
                    format!("Could not query drive {letter}:: {err}")
                } else {
                    format!("No se pudo consultar {letter}:: {err}")
                }
            }
            LogMessage::T08Minidumps { total, recent_7d } => {
                if en {
                    if *total == 0 {
                        "No crash Minidumps found.".to_string()
                    } else if *recent_7d > 0 {
                        format!(
                            "Crash Minidumps detected (preserved): {recent_7d} recent (<=7d) / {total} total."
                        )
                    } else {
                        format!(
                            "Old crash Minidumps preserved (informational, >7d): {total}."
                        )
                    }
                } else if *total == 0 {
                    "Sin volcados Minidump detectados.".to_string()
                } else if *recent_7d > 0 {
                    format!(
                        "Volcados Minidump detectados (conservados): {recent_7d} recientes (<=7d) / {total} en total."
                    )
                } else {
                    format!(
                        "Volcados Minidump antiguos conservados (informativo, >7d): {total}."
                    )
                }
            }
            LogMessage::T08FirewallSim => {
                if en {
                    "(simulation mode) Firewall service check simulated without changes.".to_string()
                } else {
                    "(modo simulado) Revisión de Firewall simulada sin cambios.".to_string()
                }
            }
            LogMessage::T08FirewallOk => {
                if en {
                    "Windows Firewall service (mpssvc) verified running.".to_string()
                } else {
                    "Servicio de Firewall (mpssvc) verificado en ejecución.".to_string()
                }
            }
            LogMessage::T08FirewallWarn => {
                if en {
                    "Windows Firewall service (mpssvc) does not appear to be running.".to_string()
                } else {
                    "El servicio de Firewall de Windows (mpssvc) no parece estar en ejecución.".to_string()
                }
            }
            LogMessage::T09Sim => {
                if en {
                    "(simulation mode) Would run DISM /Online /Cleanup-Image /RestoreHealth.".to_string()
                } else {
                    "(modo simulado) Se ejecutaría DISM /Online /Cleanup-Image /RestoreHealth.".to_string()
                }
            }
            LogMessage::T09Ok => {
                if en {
                    "Windows image verified and repaired successfully.".to_string()
                } else {
                    "Imagen de Windows verificada y reparada correctamente.".to_string()
                }
            }
            LogMessage::T09ErrCode { code } => {
                if en {
                    format!("DISM finished with error (code: {code}).")
                } else {
                    format!("DISM finalizó con error (código: {code}).")
                }
            }
            LogMessage::T09ErrExec { err } => {
                if en {
                    format!("Error running DISM: {err}")
                } else {
                    format!("Error ejecutando DISM: {err}")
                }
            }
            LogMessage::T10Sim => {
                if en {
                    "(simulation mode) Would run DISM /StartComponentCleanup.".to_string()
                } else {
                    "(modo simulado) Se ejecutaría DISM /StartComponentCleanup.".to_string()
                }
            }
            LogMessage::T10Ok => {
                if en {
                    "WinSxS component cleanup completed successfully.".to_string()
                } else {
                    "Limpieza WinSxS completada correctamente.".to_string()
                }
            }
            LogMessage::T10ErrCode { code } => {
                if en {
                    format!("WinSxS finished with exit code {code}.")
                } else {
                    format!("WinSxS finalizó con código {code}.")
                }
            }
            LogMessage::T10ErrExec { err } => {
                if en {
                    format!("Error during WinSxS cleanup: {err}")
                } else {
                    format!("Error en WinSxS: {err}")
                }
            }
            LogMessage::T11SfcSim => {
                if en {
                    "(simulation mode) Would run sfc.exe /scannow.".to_string()
                } else {
                    "(modo simulado) Se ejecutaría sfc.exe /scannow.".to_string()
                }
            }
            LogMessage::T11SfcOk => {
                if en {
                    "SFC completed cleanly (no pending integrity violations).".to_string()
                } else {
                    "SFC finalizado correctamente (sin infracciones pendientes).".to_string()
                }
            }
            LogMessage::T11SfcWarnCode { code } => {
                if en {
                    format!("SFC finished with exit code {code}.")
                } else {
                    format!("SFC finalizó con código {code}.")
                }
            }
            LogMessage::T11SfcErrExec { err } => {
                if en {
                    format!("Error running SFC: {err}")
                } else {
                    format!("Error ejecutando SFC: {err}")
                }
            }
            LogMessage::T11WmiStatus { output } => {
                if en {
                    format!("WMI status -> {output}")
                } else {
                    format!("Estado WMI -> {output}")
                }
            }
            LogMessage::T11WmiCountersOk => {
                if en {
                    "Performance counters verified.".to_string()
                } else {
                    "Contadores de rendimiento verificados.".to_string()
                }
            }
            LogMessage::T11WmiWarnErr { err } => {
                if en {
                    format!("WMI warning: {err}")
                } else {
                    format!("Aviso WMI: {err}")
                }
            }
            LogMessage::T11WinsockSim => {
                if en {
                    "(simulation mode) Would reset Winsock network catalog.".to_string()
                } else {
                    "(modo simulado) Se restablecería el catálogo de red Winsock.".to_string()
                }
            }
            LogMessage::T11WinsockOk => {
                if en {
                    "Winsock network catalog reset cleanly.".to_string()
                } else {
                    "Catálogo de red Winsock restablecido correctamente.".to_string()
                }
            }
            LogMessage::T12CorruptFile { path, reason } => {
                let reason_txt = corrupt_reason_label(lang, *reason);
                if en {
                    format!("CORRUPT: {path} | Reason: {reason_txt}")
                } else {
                    format!("DAÑADO: {path} | Motivo: {reason_txt}")
                }
            }
            LogMessage::T12Summary { corrupt, scanned } => {
                if en {
                    format!("Scan completed: {corrupt} corrupt file(s) out of {scanned} scanned.")
                } else {
                    format!("Escáner finalizado: {corrupt} dañado(s) de {scanned} analizados.")
                }
            }
            LogMessage::Opt01Summary {
                simulation,
                files,
                mb,
                locked,
            } => {
                if en {
                    let prefix = if *simulation { "(simulation mode) " } else { "" };
                    format!("{prefix}Thumbnails/icons: {files} files ({mb:.2} MB), {locked} in-use skipped.")
                } else {
                    let prefix = if *simulation { "(modo simulado) " } else { "" };
                    format!("{prefix}Miniaturas/iconos: {files} archivos ({mb:.2} MB), {locked} en uso omitidos.")
                }
            }
            LogMessage::Opt02Summary {
                simulation,
                files,
                mb,
                skipped,
            } => {
                if en {
                    let prefix = if *simulation { "(simulation mode) " } else { "" };
                    format!("{prefix}General caches (>24h): {files} files ({mb:.2} MB), {skipped} protected.")
                } else {
                    let prefix = if *simulation { "(modo simulado) " } else { "" };
                    format!("{prefix}Cachés generales (>24h): {files} archivos ({mb:.2} MB), {skipped} protegidos.")
                }
            }
            LogMessage::Opt03Sim => {
                if en {
                    "(simulation mode) Would run ipconfig /flushdns and ie4uinit -show.".to_string()
                } else {
                    "(modo simulado) Se ejecutaría ipconfig /flushdns e ie4uinit -show.".to_string()
                }
            }
            LogMessage::Opt03Ok => {
                if en {
                    "DNS cache flushed and soft icon refresh triggered.".to_string()
                } else {
                    "Caché DNS vaciada y refresco suave de iconos enviado.".to_string()
                }
            }
            LogMessage::Opt04Sim => {
                if en {
                    "(simulation mode) Would configure MenuShowDelay=100ms and MouseHoverTime=150ms.".to_string()
                } else {
                    "(modo simulado) Se ajustarían MenuShowDelay=100ms y MouseHoverTime=150ms.".to_string()
                }
            }
            LogMessage::Opt04Ok => {
                if en {
                    "MenuShowDelay (100ms) and MouseHoverTime (150ms) verified.".to_string()
                } else {
                    "MenuShowDelay (100ms) y MouseHoverTime (150ms) verificados.".to_string()
                }
            }
            LogMessage::PawnIoInstalledHotReloaded => {
                if en {
                    "PawnIO installed and verified. CPU/RAM thermal sensors hot-reloaded.".to_string()
                } else {
                    "PawnIO instalado y verificado. Sensores térmicos de CPU y RAM recargados en caliente.".to_string()
                }
            }
            LogMessage::PawnIoInstallNeedsReboot => {
                if en {
                    "PawnIO installed (exit 3010). Restart Windows to activate the driver.".to_string()
                } else {
                    "PawnIO instalado (código 3010). Reinicia Windows para activar el controlador.".to_string()
                }
            }
            LogMessage::PawnIoInstallFallback { detail } => {
                if en {
                    format!("Automatic PawnIO setup did not complete ({detail}). Opened official releases page.")
                } else {
                    format!("La instalación automática de PawnIO no pudo completarse ({detail}). Se abrió la página oficial de descargas.")
                }
            }
        }
    }
}

pub struct Strings {
    pub app_title: &'static str,
    // Estados formalizados
    pub state_optimal: &'static str,
    pub state_warning: &'static str,
    pub state_suboptimal: &'static str,
    pub state_critical: &'static str,
    pub tooltip_state_prefix: &'static str,
    pub tooltip_all_normal: &'static str,
    // Monitores de hardware y sección Información del sistema
    pub sysinfo_section_title: &'static str,
    pub bar_usage: &'static str,
    pub bar_activity: &'static str,
    pub bar_health: &'static str,
    pub bar_temp: &'static str,
    pub bar_temp_short: &'static str,
    pub hw_cpu: &'static str,
    pub hw_ram: &'static str,
    pub hw_disk: &'static str,
    pub hw_gpu: &'static str,
    pub hw_disk_health: &'static str,
    pub hw_disk_fallback: &'static str,
    pub hw_smart_reading: &'static str,
    pub hw_smart_label: &'static str,
    pub nd: &'static str,
    // Paneles desplegables y especificaciones
    pub toggle_specs: &'static str,
    pub spec_os: &'static str,
    pub spec_cpu: &'static str,
    pub spec_gpu: &'static str,
    pub spec_ram_mobo: &'static str,
    pub spec_disks: &'static str,
    pub spec_system: &'static str,
    pub spec_smart: &'static str,
    pub spec_loading_os: &'static str,
    pub spec_loading_cpu: &'static str,
    pub spec_loading_gpu: &'static str,
    pub spec_loading_ram_mobo: &'static str,
    pub spec_loading_storage: &'static str,
    pub spec_loading_reboot: &'static str,
    pub spec_loading_smart: &'static str,
    pub spec_cpu_fallback: &'static str,
    pub spec_storage_na: &'static str,
    pub spec_smart_unavailable: &'static str,
    // Opciones para desarrolladores
    pub dev_header: &'static str,
    pub dev_sim_mode: &'static str,
    pub dev_verbose: &'static str,
    pub dev_open_logs: &'static str,
    pub dev_reload_smart: &'static str,
    pub dev_export_diag: &'static str,
    pub dev_test_error: &'static str,
    pub dev_reset_error: &'static str,
    // Perfil y tareas
    pub profile_label: &'static str,
    pub profile_basic: &'static str,
    pub profile_standard: &'static str,
    pub profile_deep: &'static str,
    pub profile_basic_short: &'static str,
    pub profile_standard_short: &'static str,
    pub profile_deep_short: &'static str,
    pub profile_basic_desc: &'static str,
    pub profile_standard_desc: &'static str,
    pub profile_deep_desc: &'static str,
    pub profile_tooltip_hdr: &'static str,
    pub btn_general_opt: &'static str,
    pub tasks_col_clean: &'static str,
    pub tasks_col_repair: &'static str,
    pub task_labels: [&'static str; 12],
    // Registro de actividad
    pub log_title: &'static str,
    pub log_empty: &'static str,
    pub activity_idle: &'static str,
    pub activity_starting: &'static str,
    pub activity_cancelling: &'static str,
    // Pie y botones
    pub safe_to_close: &'static str,
    pub btn_background: &'static str,
    pub btn_background_active: &'static str,
    pub btn_cancel: &'static str,
    pub btn_start_maint: &'static str,
    pub btn_sim_maint: &'static str,
    // Menú Opciones
    pub options_title: &'static str,
    pub options_theme_hdr: &'static str,
    pub theme_auto: &'static str,
    pub theme_auto_long: &'static str,
    pub theme_dark: &'static str,
    pub theme_light: &'static str,
    pub options_lang_hdr: &'static str,
    pub lang_auto: &'static str,
    pub options_prefs_hdr: &'static str,
    pub opt_notify_done: &'static str,
    pub options_logs_hdr: &'static str,
    pub opt_open_logs: &'static str,
    pub opt_purge_logs: &'static str,
    pub opt_export_diag: &'static str,
    pub opt_view_changes: &'static str,
    pub opt_show_devtools: &'static str,
    pub opt_hide_devtools: &'static str,
    // Modal Novedades
    pub changelog_modal_prefix: &'static str,
    pub cat_architecture: &'static str,
    pub cat_performance: &'static str,
    pub cat_ui: &'static str,
    pub cat_bugfix: &'static str,
    pub cat_feature: &'static str,
    // Modal Confirmación automática (solo acciones de riesgo / limpieza profunda)
    pub confirm_risk_title: &'static str,
    pub confirm_accept: &'static str,
    // Mensajes de estado
    pub status_ready_suffix: &'static str,
    pub status_sim_tag: &'static str,
    pub status_smart_quick: &'static str,
    pub status_refreshing: &'static str,
    pub status_cancelling: &'static str,
    pub status_cancelled_label: &'static str,
    pub status_eta_calc: &'static str,
    pub status_dev_opened: &'static str,
    pub status_err_test_on: &'static str,
    pub status_err_test_off: &'static str,
    pub status_no_nvme: &'static str,
    pub status_start_maint: &'static str,
    pub status_start_opt: &'static str,
    pub status_completed: &'static str,
    pub status_completed_errors: &'static str,
    pub status_sim_completed: &'static str,
    pub status_background_on: &'static str,
    pub status_background_off: &'static str,
    // Desplegable accionable (⋮) de pasos recomendados y severidades
    pub flyout_health_title: &'static str,
    pub flyout_op_warn_title: &'static str,
    pub flyout_thermal_title: &'static str,
    pub flyout_trace_prefix: &'static str,
    pub flyout_steps_hdr: &'static str,
    pub flyout_no_warnings: &'static str,
    pub op_warn_badge_one: &'static str,
    pub op_warn_badge_many: &'static str,
    pub sev_critical: &'static str,
    pub sev_suboptimal: &'static str,
    pub sev_warning: &'static str,
    pub sev_info: &'static str,
    // Diálogo informativo de instalación opcional de PawnIO (temp. CPU y RAM)
    pub pawnio_modal_title: &'static str,
    pub pawnio_modal_body: &'static str,
    pub pawnio_modal_note: &'static str,
    pub pawnio_btn_install: &'static str,
    pub pawnio_btn_later: &'static str,
    pub pawnio_chk_dismiss: &'static str,
    pub pawnio_installing: &'static str,
    pub pawnio_installed_ok: &'static str,
    pub pawnio_installed_reboot: &'static str,
    pub pawnio_fallback_browser: &'static str,
    pub opt_install_pawnio: &'static str,
    pub dev_sim_no_pawnio: &'static str,
}

const STRINGS_ES: Strings = Strings {
    app_title: "Limpia Windows",
    state_optimal: "Óptimo",
    state_warning: "Advertencia",
    state_suboptimal: "No Óptimo",
    state_critical: "Crítico",
    tooltip_state_prefix: "Estado del sistema",
    tooltip_all_normal: "Todos los indicadores del sistema están en rango normal.",
    sysinfo_section_title: "Información del sistema",
    bar_usage: "Uso",
    bar_activity: "Actividad",
    bar_health: "Salud",
    bar_temp: "Temperatura",
    bar_temp_short: "Temp.",
    hw_cpu: "CPU",
    hw_ram: "RAM",
    hw_disk: "DISCO",
    hw_gpu: "GPU",
    hw_disk_health: "SALUD DEL DISCO",
    hw_disk_fallback: "Disco del sistema",
    hw_smart_reading: "Leyendo SMART...",
    hw_smart_label: "SMART NVMe",
    nd: "N/D",
    toggle_specs: "Especificaciones del sistema",
    spec_os: "SO:",
    spec_cpu: "CPU:",
    spec_gpu: "GPU:",
    spec_ram_mobo: "RAM / Placa:",
    spec_disks: "Discos:",
    spec_system: "Sistema:",
    spec_smart: "SMART:",
    spec_loading_os: "Detectando Windows...",
    spec_loading_cpu: "Detectando procesador...",
    spec_loading_gpu: "Detectando gráfica...",
    spec_loading_ram_mobo: "Detectando memoria y placa base...",
    spec_loading_storage: "Detectando almacenamiento...",
    spec_loading_reboot: "Reinicio pendiente: comprobando...",
    spec_loading_smart: "SMART NVMe: leyendo...",
    spec_cpu_fallback: "Procesador x64",
    spec_storage_na: "Almacenamiento: N/D",
    spec_smart_unavailable: "SMART NVMe: sin lectura disponible",
    dev_header: "Opciones para desarrolladores (Ctrl+Shift+D)",
    dev_sim_mode: "Modo Simulación",
    dev_verbose: "Registro detallado",
    dev_open_logs: "Abrir carpeta logs",
    dev_reload_smart: "Recargar SMART/HW",
    dev_export_diag: "Exportar diagnóstico",
    dev_test_error: "Probar estado error",
    dev_reset_error: "Restablecer error",
    profile_label: "Perfil:",
    profile_basic: "Básico (Rápido)",
    profile_standard: "Estándar (Recomendado)",
    profile_deep: "Profundo (Avanzado)",
    profile_basic_short: "Básico",
    profile_standard_short: "Estándar",
    profile_deep_short: "Profundo",
    profile_basic_desc: "Limpieza ultrarrápida y riesgo cero: solo temporales del usuario y cachés ligeras inocuas.",
    profile_standard_desc: "Mantenimiento habitual completo y seguro: temporales, cachés Windows, Papelera, DNS, Update y TRIM.",
    profile_deep_desc: "Mantenimiento integral exhaustivo: respaldo previo, DISM, WinSxS, SFC/WMI y escáner personal.",
    profile_tooltip_hdr: "Alcance del perfil seleccionado",
    btn_general_opt: "Optimización general",
    tasks_col_clean: "LIMPIEZA Y MANTENIMIENTO RÁPIDO",
    tasks_col_repair: "DIAGNÓSTICO, REPARACIÓN E INTEGRIDAD",
    task_labels: [
        "1. Temporales de usuario (%TEMP% >12h)",
        "2. Cachés ligeras (miniaturas, INetCache, UWP)",
        "3. Temporales de sistema y cachés Windows",
        "4. Papelera de reciclaje y caché DNS",
        "5. Caché de Windows Update (reversible)",
        "6. Optimización SSD (TRIM) y salud SMART",
        "7. Respaldo preventivo del Registro",
        "8. Comprobación NTFS, volcados y Firewall",
        "9. Reparación de imagen Windows (DISM)",
        "10. Limpieza de componentes antiguos (WinSxS)",
        "11. Archivos protegidos (SFC), WMI y red",
        "12. Escáner paralelo de archivos personales",
    ],
    log_title: "Registro de actividad",
    log_empty: "Sin eventos registrados todavía. Inicia un mantenimiento o una comprobación SMART.",
    activity_idle: "En espera",
    activity_starting: "Iniciando...",
    activity_cancelling: "Cancelando...",
    safe_to_close: "Es seguro cerrar el programa",
    btn_background: "Segundo plano",
    btn_background_active: "En segundo plano",
    btn_cancel: "Cancelar",
    btn_start_maint: "Iniciar mantenimiento",
    btn_sim_maint: "Simular mantenimiento",
    options_title: "Opciones",
    options_theme_hdr: "Tema de la interfaz",
    theme_auto: "Automático",
    theme_auto_long: "Automático (Windows 11)",
    theme_dark: "Modo oscuro",
    theme_light: "Modo claro",
    options_lang_hdr: "Idioma / Language",
    lang_auto: "Automático",
    options_prefs_hdr: "Preferencias",
    opt_notify_done: "Notificar con sonido al finalizar",
    options_logs_hdr: "Registros, diagnóstico y versión",
    opt_open_logs: "Abrir carpeta logs",
    opt_purge_logs: "Purgar logs antiguos",
    opt_export_diag: "Exportar diagnóstico",
    opt_view_changes: "Ver cambios de la última versión",
    opt_show_devtools: "Opciones desarrollador",
    opt_hide_devtools: "Ocultar opciones dev",
    changelog_modal_prefix: "Novedades · v",
    cat_architecture: "Arquitectura",
    cat_performance: "Rendimiento",
    cat_ui: "Interfaz",
    cat_bugfix: "Corrección",
    cat_feature: "Novedad",
    confirm_risk_title: "Confirmar limpieza profunda",
    confirm_accept: "Confirmar e iniciar",
    status_ready_suffix: "listo.",
    status_sim_tag: "(modo simulado)",
    status_smart_quick: "Comprobación rápida SMART NVMe en curso...",
    status_refreshing: "Actualizando sensores, SMART NVMe y especificaciones...",
    status_cancelling: "Cancelando operación de forma segura...",
    status_cancelled_label: "Cancelado",
    status_eta_calc: "ETA calculando...",
    status_dev_opened: "Opciones para desarrolladores activadas (Ctrl+Shift+D para ocultar).",
    status_err_test_on: "Prueba de estado de error activa (rojo) · Pulsa de nuevo para restablecer.",
    status_err_test_off: "listo · Estado normal restablecido.",
    status_no_nvme: "Datos actualizados · Sin lectura SMART NVMe directa (N/D).",
    status_start_maint: "Iniciando mantenimiento del sistema...",
    status_start_opt: "Iniciando optimización general segura...",
    status_completed: "Completado",
    status_completed_errors: "Finalizado con errores",
    status_sim_completed: "Completado (modo simulado)",
    status_background_on: "Modo segundo plano activo: prioridad e hilos limitados para multitarea.",
    status_background_off: "Prioridad normal restaurada (primer plano).",
    flyout_health_title: "Pasos recomendados del sistema",
    flyout_op_warn_title: "Avisos operativos de la última ejecución",
    flyout_thermal_title: "Guía de alerta térmica / hardware",
    flyout_trace_prefix: "Dato detectado:",
    flyout_steps_hdr: "Cómo solucionarlo:",
    flyout_no_warnings: "No hay advertencias activas en este momento.",
    op_warn_badge_one: "1 aviso",
    op_warn_badge_many: "avisos",
    sev_critical: "Crítico",
    sev_suboptimal: "No Óptimo",
    sev_warning: "Advertencia",
    sev_info: "Informativo",
    pawnio_modal_title: "Instalar PawnIO (temperaturas de CPU y RAM)",
    pawnio_modal_body: "PawnIO es un controlador firmado y open-source compatible con Secure Boot y HVCI. Limpia Windows lo usa únicamente en modo solo lectura para mostrar las temperaturas reales de CPU y RAM (en lugar de N/D).",
    pawnio_modal_note: "Es 100 % opcional: si eliges «Ahora no», la aplicación seguirá funcionando con total normalidad mostrando N/D en las temperaturas de CPU y RAM.",
    pawnio_btn_install: "Instalar PawnIO",
    pawnio_btn_later: "Ahora no",
    pawnio_chk_dismiss: "No volver a mostrar este aviso",
    pawnio_installing: "Descargando, verificando firma digital e instalando PawnIO...",
    pawnio_installed_ok: "PawnIO instalado correctamente. Sensores de CPU y RAM recargados en caliente.",
    pawnio_installed_reboot: "PawnIO instalado. Reinicia Windows para activar el controlador térmico.",
    pawnio_fallback_browser: "No se pudo completar la instalación automática. Se abrió la página oficial de descargas de PawnIO.",
    opt_install_pawnio: "Instalar PawnIO (temp. CPU/RAM)",
    dev_sim_no_pawnio: "Simular sin PawnIO",
};

const STRINGS_EN: Strings = Strings {
    app_title: "Limpia Windows",
    state_optimal: "Optimal",
    state_warning: "Warning",
    state_suboptimal: "Suboptimal",
    state_critical: "Critical",
    tooltip_state_prefix: "System status",
    tooltip_all_normal: "All system indicators are within normal ranges.",
    sysinfo_section_title: "System information",
    bar_usage: "Usage",
    bar_activity: "Activity",
    bar_health: "Health",
    bar_temp: "Temperature",
    bar_temp_short: "Temp.",
    hw_cpu: "CPU",
    hw_ram: "RAM",
    hw_disk: "DISK",
    hw_gpu: "GPU",
    hw_disk_health: "DISK HEALTH",
    hw_disk_fallback: "System drive",
    hw_smart_reading: "Reading SMART...",
    hw_smart_label: "NVMe SMART",
    nd: "N/A",
    toggle_specs: "System specifications",
    spec_os: "OS:",
    spec_cpu: "CPU:",
    spec_gpu: "GPU:",
    spec_ram_mobo: "RAM / Board:",
    spec_disks: "Drives:",
    spec_system: "System:",
    spec_smart: "SMART:",
    spec_loading_os: "Detecting Windows...",
    spec_loading_cpu: "Detecting processor...",
    spec_loading_gpu: "Detecting graphics adapter...",
    spec_loading_ram_mobo: "Detecting memory and motherboard...",
    spec_loading_storage: "Detecting storage...",
    spec_loading_reboot: "Pending reboot: checking...",
    spec_loading_smart: "NVMe SMART: reading...",
    spec_cpu_fallback: "x64 Processor",
    spec_storage_na: "Storage: N/A",
    spec_smart_unavailable: "NVMe SMART: unavailable",
    dev_header: "Developer Options (Ctrl+Shift+D)",
    dev_sim_mode: "Simulation Mode",
    dev_verbose: "Verbose Logging",
    dev_open_logs: "Open logs folder",
    dev_reload_smart: "Reload SMART/HW",
    dev_export_diag: "Export diagnostics",
    dev_test_error: "Test error state",
    dev_reset_error: "Reset error",
    profile_label: "Profile:",
    profile_basic: "Basic (Quick)",
    profile_standard: "Standard (Recommended)",
    profile_deep: "Deep (Advanced)",
    profile_basic_short: "Basic",
    profile_standard_short: "Standard",
    profile_deep_short: "Deep",
    profile_basic_desc: "Ultra-fast, zero-risk cleanup: user temp files and lightweight caches only.",
    profile_standard_desc: "Complete safe routine maintenance: user & system temps, Recycle Bin, DNS, Update cache, and TRIM.",
    profile_deep_desc: "Comprehensive deep maintenance: Registry backup, DISM, WinSxS, SFC/WMI, and personal file scan.",
    profile_tooltip_hdr: "Selected profile scope",
    btn_general_opt: "General optimization",
    tasks_col_clean: "CLEANUP & QUICK MAINTENANCE",
    tasks_col_repair: "DIAGNOSTICS, REPAIR & INTEGRITY",
    task_labels: [
        "1. User temporary files (%TEMP% >12h)",
        "2. Light user caches (thumbs, INetCache, UWP)",
        "3. System temp & safe Windows caches",
        "4. Recycle Bin & DNS cache flush",
        "5. Windows Update cache (reversible)",
        "6. SSD TRIM optimization & SMART health",
        "7. Preventive Registry backup",
        "8. NTFS check, minidumps & Firewall",
        "9. Windows image repair (DISM)",
        "10. Obsolete component cleanup (WinSxS)",
        "11. Protected system files (SFC), WMI & net",
        "12. Parallel personal file integrity scan",
    ],
    log_title: "Activity Log",
    log_empty: "No events logged yet. Start a maintenance run or quick SMART check.",
    activity_idle: "Idle",
    activity_starting: "Starting...",
    activity_cancelling: "Cancelling...",
    safe_to_close: "Safe to close the program",
    btn_background: "Background",
    btn_background_active: "In background",
    btn_cancel: "Cancel",
    btn_start_maint: "Start maintenance",
    btn_sim_maint: "Simulate maintenance",
    options_title: "Options",
    options_theme_hdr: "Interface theme",
    theme_auto: "Automatic",
    theme_auto_long: "Automatic (Windows 11)",
    theme_dark: "Dark mode",
    theme_light: "Light mode",
    options_lang_hdr: "Language / Idioma",
    lang_auto: "Automatic",
    options_prefs_hdr: "Preferences",
    opt_notify_done: "Play notification sound when finished",
    options_logs_hdr: "Logs, diagnostics & version",
    opt_open_logs: "Open logs folder",
    opt_purge_logs: "Purge old logs",
    opt_export_diag: "Export diagnostics",
    opt_view_changes: "View latest version changes",
    opt_show_devtools: "Developer Options",
    opt_hide_devtools: "Hide Dev Options",
    changelog_modal_prefix: "What's new · v",
    cat_architecture: "Architecture",
    cat_performance: "Performance",
    cat_ui: "UI",
    cat_bugfix: "Bugfix",
    cat_feature: "Feature",
    confirm_risk_title: "Confirm deep maintenance",
    confirm_accept: "Confirm & start",
    status_ready_suffix: "ready.",
    status_sim_tag: "(simulation mode)",
    status_smart_quick: "Running quick NVMe SMART check...",
    status_refreshing: "Refreshing sensors, NVMe SMART, and specifications...",
    status_cancelling: "Safely cancelling operation...",
    status_cancelled_label: "Cancelled",
    status_eta_calc: "Calculating ETA...",
    status_dev_opened: "Developer Options enabled (Ctrl+Shift+D to hide).",
    status_err_test_on: "Error state test active (red) · Click again to reset.",
    status_err_test_off: "ready · Normal state restored.",
    status_no_nvme: "Data updated · Direct NVMe SMART unavailable (N/A).",
    status_start_maint: "Starting system maintenance...",
    status_start_opt: "Starting safe general optimization...",
    status_completed: "Completed",
    status_completed_errors: "Completed with errors",
    status_sim_completed: "Completed (simulation mode)",
    status_background_on: "Background mode active: CPU priority and threads throttled for multitasking.",
    status_background_off: "Normal priority restored (foreground).",
    flyout_health_title: "Recommended system actions",
    flyout_op_warn_title: "Last run operational notices",
    flyout_thermal_title: "Thermal / hardware alert guidance",
    flyout_trace_prefix: "Measured trigger:",
    flyout_steps_hdr: "Recommended steps:",
    flyout_no_warnings: "There are no active warnings right now.",
    op_warn_badge_one: "1 notice",
    op_warn_badge_many: "notices",
    sev_critical: "Critical",
    sev_suboptimal: "Suboptimal",
    sev_warning: "Warning",
    sev_info: "Info",
    pawnio_modal_title: "Install PawnIO (CPU & RAM temperatures)",
    pawnio_modal_body: "PawnIO is a signed, open-source kernel driver compatible with Secure Boot and HVCI. Limpia Windows uses it strictly read-only to display real CPU and RAM temperatures (instead of N/A).",
    pawnio_modal_note: "Completely optional: if you choose \"Not now\", the app continues working normally with N/A for CPU and RAM temperatures.",
    pawnio_btn_install: "Install PawnIO",
    pawnio_btn_later: "Not now",
    pawnio_chk_dismiss: "Don't show this prompt again",
    pawnio_installing: "Downloading, verifying digital signature, and installing PawnIO...",
    pawnio_installed_ok: "PawnIO installed successfully. CPU and RAM sensors hot-reloaded.",
    pawnio_installed_reboot: "PawnIO installed. Restart Windows to activate the thermal driver.",
    pawnio_fallback_browser: "Automatic installation could not complete. Opened official PawnIO releases page.",
    opt_install_pawnio: "Install PawnIO (CPU/RAM temp)",
    dev_sim_no_pawnio: "Simulate missing PawnIO",
};

pub fn tr(lang: Language) -> &'static Strings {
    match lang {
        Language::Es => &STRINGS_ES,
        Language::En => &STRINGS_EN,
    }
}

pub fn state_label(lang: Language, state: SystemHealthState) -> &'static str {
    let s = tr(lang);
    match state {
        SystemHealthState::Optimo => s.state_optimal,
        SystemHealthState::Advertencia => s.state_warning,
        SystemHealthState::NoOptimo => s.state_suboptimal,
        SystemHealthState::Critico => s.state_critical,
    }
}

/// Normaliza cualquier token de estado heredado o serializado (p. ej. `"critical"`, `"No Óptimo"`,
/// `"suboptimal"`, `"warning"`, `"optimal"`) al texto localizado oficial en español o inglés.
/// Usa `.to_lowercase()` Unicode completo (evita el bug `to_ascii_lowercase()` con `'Ó'`).
#[allow(dead_code)]
pub fn localize_state_token(lang: Language, raw: &str) -> &'static str {
    let norm = raw.trim().to_lowercase();
    let state = match norm.as_str() {
        "critical" | "crítico" | "critico" => SystemHealthState::Critico,
        "suboptimal" | "no óptimo" | "no optimo" => SystemHealthState::NoOptimo,
        "warning" | "advertencia" => SystemHealthState::Advertencia,
        _ => SystemHealthState::Optimo,
    };
    state_label(lang, state)
}

pub fn theme_mode_label(lang: Language, mode: ThemeMode) -> &'static str {
    let s = tr(lang);
    match mode {
        ThemeMode::Auto => s.theme_auto_long,
        ThemeMode::Dark => s.theme_dark,
        ThemeMode::Light => s.theme_light,
    }
}

pub fn log_level_tag(lang: Language, level: LogLevel) -> &'static str {
    match (lang, level) {
        (_, LogLevel::Info) => "INFO",
        (_, LogLevel::Ok) => "OK",
        (Language::Es, LogLevel::Warn) => "AVISO",
        (Language::En, LogLevel::Warn) => "WARN",
        (_, LogLevel::Error) => "ERROR",
        (Language::Es, LogLevel::Section) => "SECCIÓN",
        (Language::En, LogLevel::Section) => "SECTION",
    }
}

pub fn profile_label(lang: Language, profile: Profile) -> &'static str {
    let s = tr(lang);
    match profile {
        Profile::Basico => s.profile_basic,
        Profile::Estandar => s.profile_standard,
        Profile::Profundo => s.profile_deep,
    }
}

pub fn profile_short(lang: Language, profile: Profile) -> &'static str {
    let s = tr(lang);
    match profile {
        Profile::Basico => s.profile_basic_short,
        Profile::Estandar => s.profile_standard_short,
        Profile::Profundo => s.profile_deep_short,
    }
}

pub fn profile_desc(lang: Language, profile: Profile) -> &'static str {
    let s = tr(lang);
    match profile {
        Profile::Basico => s.profile_basic_desc,
        Profile::Estandar => s.profile_standard_desc,
        Profile::Profundo => s.profile_deep_desc,
    }
}

pub fn fmt_profile_areas(lang: Language, profile: Profile, est_sec: f64) -> String {
    let dur = if est_sec < 1.0 {
        "< 1 s".to_string()
    } else if est_sec < 60.0 {
        format!("~{} s", est_sec.round().max(1.0) as u64)
    } else {
        format!("~{} min", (est_sec / 60.0).round().max(1.0) as u64)
    };
    match (lang, profile) {
        (Language::Es, Profile::Basico) => {
            format!("Áreas: Temporales de usuario · Miniaturas, INetCache y TempState UWP  |  2 tareas · {dur}")
        }
        (Language::Es, Profile::Estandar) => {
            format!("Áreas: Usuario + Windows Temp/WER · Papelera y DNS · Update · TRIM/SMART · NTFS  |  7 tareas · {dur}")
        }
        (Language::Es, Profile::Profundo) => {
            format!("Áreas: Todo Estándar + Respaldo Reg · DISM · WinSxS · SFC/WMI · Escáner personal  |  12 tareas · {dur}")
        }
        (Language::En, Profile::Basico) => {
            format!("Scope: User Temp · Thumbnails, INetCache & UWP TempState  |  2 tasks · {dur}")
        }
        (Language::En, Profile::Estandar) => {
            format!("Scope: User + Windows Temp/WER · Recycle Bin & DNS · Update · TRIM/SMART · NTFS  |  7 tasks · {dur}")
        }
        (Language::En, Profile::Profundo) => {
            format!("Scope: All Standard + Reg Backup · DISM · WinSxS · SFC/WMI · Personal scan  |  12 tasks · {dur}")
        }
    }
}

/// Barra inferior tras refresco manual: separa inequívocamente la salud del SSD del estado global del sistema.
pub fn fmt_manual_refresh_status(
    lang: Language,
    disk_label: &str,
    ssd_health_txt: &str,
    state: SystemHealthState,
) -> String {
    let st = state_label(lang, state);
    match lang {
        Language::Es => format!("{disk_label} ({ssd_health_txt}) · Estado del sistema: {st}"),
        Language::En => format!("{disk_label} ({ssd_health_txt}) · System status: {st}"),
    }
}

pub fn profile_tooltip_lines(lang: Language, profile: Profile) -> &'static [&'static str] {
    match (lang, profile) {
        (Language::Es, Profile::Basico) => &[
            "Temporales de usuario (%TEMP%, %LOCALAPPDATA%\\Temp >12h)",
            "Cachés ligeras inocuas (miniaturas, INetCache, TempState UWP)",
            "Riesgo cero · Sin comandos largos de sistema ni reinicios",
            "Shaders GPU y volcados crash dumps siempre protegidos",
        ],
        (Language::Es, Profile::Estandar) => &[
            "Temporales de usuario + sistema (%WINDIR%\\Temp) y cachés WER/DO",
            "Papelera de reciclaje y vaciado de caché DNS",
            "Caché de Windows Update (reversible .bak) + TRIM SSD / SMART",
            "Comprobación NTFS, volcados y Firewall (sin DISM/SFC pesados)",
        ],
        (Language::Es, Profile::Profundo) => &[
            "Incluye todas las limpiezas del perfil Estándar",
            "Respaldo preventivo del Registro (FirewallPolicy)",
            "Reparación de imagen DISM, limpieza WinSxS y SFC /scannow",
            "Repositorio WMI, Winsock y escáner paralelo de archivos personales",
        ],
        (Language::En, Profile::Basico) => &[
            "User temporary files (%TEMP%, %LOCALAPPDATA%\\Temp >12h)",
            "Safe lightweight caches (thumbnails, INetCache, UWP TempState)",
            "Zero risk · No long system commands or service restarts",
            "GPU shader caches and crash dumps always protected",
        ],
        (Language::En, Profile::Estandar) => &[
            "User + system temp (%WINDIR%\\Temp) and safe WER/DO caches",
            "Recycle Bin cleanup and DNS cache flush",
            "Reversible Windows Update cache (.bak) + SSD TRIM / SMART",
            "NTFS volume check, minidumps & Firewall (no slow DISM/SFC)",
        ],
        (Language::En, Profile::Profundo) => &[
            "Includes every task from the Standard profile",
            "Preventive Registry backup (FirewallPolicy)",
            "DISM image repair, WinSxS component cleanup, and SFC /scannow",
            "WMI repository, Winsock reset, and personal file integrity scan",
        ],
    }
}

pub fn category_label(lang: Language, cat: &str) -> &'static str {
    let s = tr(lang);
    match cat {
        "architecture" => s.cat_architecture,
        "performance" => s.cat_performance,
        "ui" => s.cat_ui,
        "bugfix" => s.cat_bugfix,
        _ => s.cat_feature,
    }
}

pub fn fmt_custom_profile_label(lang: Language, selected: usize, total: usize) -> String {
    match lang {
        Language::Es => format!("Personalizado ({selected}/{total})"),
        Language::En => format!("Custom ({selected}/{total})"),
    }
}

pub fn corrupt_reason_label(lang: Language, reason: CorruptReason) -> &'static str {
    match (lang, reason) {
        (Language::Es, CorruptReason::IoReadError) => "Error real de lectura I/O",
        (Language::Es, CorruptReason::EmptyBinaryFile) => "Truncado a 0 bytes",
        (Language::Es, CorruptReason::AllZeroBytes) => "Relleno íntegro de bytes nulos (0x00)",
        (Language::Es, CorruptReason::TruncatedHeader) => "Cabecera truncada",
        (Language::Es, CorruptReason::InvalidPdfHeader) => "Cabecera PDF inválida",
        (Language::Es, CorruptReason::TruncatedPdfEof) => "PDF truncado (sin %%EOF)",
        (Language::Es, CorruptReason::InvalidZipOfficeHeader) => "Cabecera ZIP/Office inválida",
        (Language::Es, CorruptReason::TruncatedZipEocd) => "ZIP/Office truncado (sin EOCD)",
        (Language::Es, CorruptReason::CorruptPngSignature) => "Firma PNG corrupta",
        (Language::Es, CorruptReason::TruncatedPngIend) => "PNG truncado (sin IEND)",
        (Language::Es, CorruptReason::InvalidJpegHeader) => "Cabecera JPEG inválida",
        (Language::Es, CorruptReason::TruncatedJpegEoi) => "JPEG truncado (sin FF D9)",
        (Language::Es, CorruptReason::InvalidImageHeader) => "Cabecera de imagen inválida",
        (Language::Es, CorruptReason::InvalidArchiveHeader) => "Cabecera de archivo comprimido inválida",
        (Language::Es, CorruptReason::InvalidMediaHeader) => "Cabecera multimedia inválida",
        (Language::Es, CorruptReason::InvalidSqliteHeader) => "Cabecera SQLite inválida",

        (Language::En, CorruptReason::IoReadError) => "OS I/O read error",
        (Language::En, CorruptReason::EmptyBinaryFile) => "Truncated to 0 bytes",
        (Language::En, CorruptReason::AllZeroBytes) => "Filled entirely with zero bytes (0x00)",
        (Language::En, CorruptReason::TruncatedHeader) => "Truncated header",
        (Language::En, CorruptReason::InvalidPdfHeader) => "Invalid PDF header",
        (Language::En, CorruptReason::TruncatedPdfEof) => "Truncated PDF (missing %%EOF)",
        (Language::En, CorruptReason::InvalidZipOfficeHeader) => "Invalid ZIP/Office header",
        (Language::En, CorruptReason::TruncatedZipEocd) => "Truncated ZIP/Office (missing EOCD)",
        (Language::En, CorruptReason::CorruptPngSignature) => "Corrupt PNG signature",
        (Language::En, CorruptReason::TruncatedPngIend) => "Truncated PNG (missing IEND)",
        (Language::En, CorruptReason::InvalidJpegHeader) => "Invalid JPEG header",
        (Language::En, CorruptReason::TruncatedJpegEoi) => "Truncated JPEG (missing FF D9)",
        (Language::En, CorruptReason::InvalidImageHeader) => "Invalid image header",
        (Language::En, CorruptReason::InvalidArchiveHeader) => "Invalid archive header",
        (Language::En, CorruptReason::InvalidMediaHeader) => "Invalid media header",
        (Language::En, CorruptReason::InvalidSqliteHeader) => "Invalid SQLite header",
    }
}

pub fn pending_reboot_reason_label(lang: Language, reason: PendingRebootReason) -> &'static str {
    match (lang, reason) {
        (Language::Es, PendingRebootReason::Cbs) => "Servicio de componentes (CBS)",
        (Language::Es, PendingRebootReason::WindowsUpdate) => "Windows Update",
        (Language::Es, PendingRebootReason::UpdateExeVolatile) => "Actualización de Windows (UpdateExeVolatile)",
        (Language::Es, PendingRebootReason::ComputerRename) => "Cambio pendiente de nombre de equipo",
        (Language::En, PendingRebootReason::Cbs) => "Component Based Servicing (CBS)",
        (Language::En, PendingRebootReason::WindowsUpdate) => "Windows Update",
        (Language::En, PendingRebootReason::UpdateExeVolatile) => "Windows Update (UpdateExeVolatile)",
        (Language::En, PendingRebootReason::ComputerRename) => "Pending computer rename",
    }
}

// ============================================================================
// Motivos de evaluación determinista de salud del sistema (metrics.rs)
// ============================================================================

pub fn health_reason_disk_smart_alert(lang: Language) -> String {
    match lang {
        Language::Es => "Alerta crítica SMART en el disco".to_string(),
        Language::En => "Critical SMART disk alert".to_string(),
    }
}

pub fn health_reason_disk_health_crit(lang: Language, pct: i32) -> String {
    match lang {
        Language::Es => format!("Salud del disco crítica ({pct}%)"),
        Language::En => format!("Critical disk health ({pct}%)"),
    }
}

pub fn health_reason_disk_health_wear(lang: Language, pct: i32) -> String {
    match lang {
        Language::Es => format!("Desgaste moderado del disco ({pct}% salud)"),
        Language::En => format!("Moderate disk wear ({pct}% health)"),
    }
}

pub fn health_reason_disk_media_errors(lang: Language, errs: i64) -> String {
    match lang {
        Language::Es => format!("Errores de medios en disco ({errs})"),
        Language::En => format!("Disk media errors ({errs})"),
    }
}

pub fn health_reason_disk_temp_crit(lang: Language, temp_c: i32) -> String {
    match lang {
        Language::Es => format!("Temperatura crítica del disco NVMe ({temp_c} °C)"),
        Language::En => format!("Critical NVMe drive temperature ({temp_c} °C)"),
    }
}

pub fn health_reason_disk_temp_high(lang: Language, temp_c: i32) -> String {
    match lang {
        Language::Es => format!("Temperatura elevada del disco NVMe ({temp_c} °C)"),
        Language::En => format!("Elevated NVMe drive temperature ({temp_c} °C)"),
    }
}

pub fn health_reason_gpu_temp_crit(lang: Language, temp_c: i32) -> String {
    match lang {
        Language::Es => format!("Temperatura crítica de la GPU ({temp_c} °C)"),
        Language::En => format!("Critical GPU temperature ({temp_c} °C)"),
    }
}

pub fn health_reason_gpu_temp_high(lang: Language, temp_c: i32) -> String {
    match lang {
        Language::Es => format!("Temperatura elevada de la GPU ({temp_c} °C)"),
        Language::En => format!("Elevated GPU temperature ({temp_c} °C)"),
    }
}

pub fn health_reason_cpu_temp_crit(lang: Language, temp_c: i32) -> String {
    match lang {
        Language::Es => format!("Temperatura crítica de la CPU ({temp_c} °C)"),
        Language::En => format!("Critical CPU temperature ({temp_c} °C)"),
    }
}

pub fn health_reason_cpu_temp_high(lang: Language, temp_c: i32) -> String {
    match lang {
        Language::Es => format!("Temperatura elevada de la CPU ({temp_c} °C)"),
        Language::En => format!("Elevated CPU temperature ({temp_c} °C)"),
    }
}

pub fn health_reason_ram_temp_crit(lang: Language, temp_c: i32) -> String {
    match lang {
        Language::Es => format!("Temperatura crítica de la memoria RAM ({temp_c} °C)"),
        Language::En => format!("Critical RAM temperature ({temp_c} °C)"),
    }
}

pub fn health_reason_ram_temp_high(lang: Language, temp_c: i32) -> String {
    match lang {
        Language::Es => format!("Temperatura elevada de la memoria RAM ({temp_c} °C)"),
        Language::En => format!("Elevated RAM temperature ({temp_c} °C)"),
    }
}

pub fn health_reason_disk_free_crit(lang: Language, pct: i32) -> String {
    match lang {
        Language::Es => format!("Espacio libre crítico en disco del sistema ({pct}%)"),
        Language::En => format!("Critical free space on system drive ({pct}%)"),
    }
}

pub fn health_reason_disk_free_low(lang: Language, pct: i32) -> String {
    match lang {
        Language::Es => format!("Poco espacio libre en disco del sistema ({pct}%)"),
        Language::En => format!("Low free space on system drive ({pct}%)"),
    }
}

pub fn health_reason_last_run_errors(lang: Language, count: i32) -> String {
    match lang {
        Language::Es => format!("Errores en última ejecución ({count})"),
        Language::En => format!("Errors in last maintenance run ({count})"),
    }
}

pub fn health_reason_pending_reboot(lang: Language, reasons: &[String]) -> String {
    let joined = reasons.join(", ");
    match lang {
        Language::Es => {
            if joined.is_empty() {
                "Reinicio real pendiente de Windows".to_string()
            } else {
                format!("Reinicio pendiente de Windows ({joined})")
            }
        }
        Language::En => {
            if joined.is_empty() {
                "Pending Windows reboot".to_string()
            } else {
                format!("Pending Windows reboot ({joined})")
            }
        }
    }
}

pub fn health_reason_pending_file_renames_info(lang: Language, count: usize) -> String {
    match lang {
        Language::Es => format!(
            "{count} operación(es) genérica(s) de archivo pendiente(s) (informativo, no requiere reinicio)"
        ),
        Language::En => format!(
            "{count} generic pending file rename entry(ies) (informational, no OS reboot required)"
        ),
    }
}

pub fn health_reason_ntfs_dirty(lang: Language, vols: &str) -> String {
    match lang {
        Language::Es => format!("Volumen NTFS marcado con errores pendientes ({vols})"),
        Language::En => format!("NTFS volume marked dirty ({vols})"),
    }
}

pub fn health_reason_firewall_inactive(lang: Language) -> String {
    match lang {
        Language::Es => "Servicio de Firewall de Windows (mpssvc) detenido".to_string(),
        Language::En => "Windows Firewall service (mpssvc) is not running".to_string(),
    }
}

pub fn health_reason_corrupt_files(lang: Language, count: i32) -> String {
    match lang {
        Language::Es => format!("{count} archivo(s) dañado(s) detectado(s)"),
        Language::En => format!("{count} corrupted file(s) detected"),
    }
}

pub fn health_reason_minidumps_recent(
    lang: Language,
    recent_count: i32,
    latest_age_days: Option<f64>,
) -> String {
    match lang {
        Language::Es => match latest_age_days {
            Some(d) if d < 1.0 => format!("{recent_count} volcado(s) Minidump reciente(s) (hoy)"),
            Some(d) => format!(
                "{recent_count} volcado(s) Minidump reciente(s) (último hace {:.0} d)",
                d.round().max(1.0)
            ),
            None => format!("{recent_count} volcado(s) Minidump reciente(s) (<= 7 días)"),
        },
        Language::En => match latest_age_days {
            Some(d) if d < 1.0 => format!("{recent_count} recent crash Minidump(s) (today)"),
            Some(d) => format!(
                "{recent_count} recent crash Minidump(s) (latest {:.0}d ago)",
                d.round().max(1.0)
            ),
            None => format!("{recent_count} recent crash Minidump(s) (<= 7 days)"),
        },
    }
}

pub fn health_reason_minidumps_isolated_info(
    lang: Language,
    count: i32,
    latest_age_days: Option<f64>,
) -> String {
    match (lang, latest_age_days) {
        (Language::Es, Some(d)) if d <= 7.0 => format!(
            "{count} volcado Minidump aislado (hace {:.1} d, > 48 h, informativo)",
            d
        ),
        (Language::Es, _) => format!(
            "{count} volcado(s) Minidump antiguo(s) conservado(s) (> 7 días, informativo)"
        ),
        (Language::En, Some(d)) if d <= 7.0 => format!(
            "{count} isolated crash Minidump ({:.1}d ago, > 48h, informational)",
            d
        ),
        (Language::En, _) => format!(
            "{count} old crash Minidump(s) preserved (> 7 days, informational)"
        ),
    }
}

pub fn health_reason_operational_warnings_info(lang: Language, count: usize) -> String {
    match lang {
        Language::Es => format!(
            "{count} aviso(s) operativo(s) benigno(s) en la última tarea (no degrada salud del sistema)"
        ),
        Language::En => format!(
            "{count} benign operational notice(s) in last run (does not degrade system health)"
        ),
    }
}

pub fn health_reason_critical_events_summary(
    lang: Language,
    count_7d: i32,
    count_48h: Option<i32>,
    top_source: Option<&str>,
) -> String {
    let src_part = top_source.map(|s| format!(" · {s}")).unwrap_or_default();
    match (lang, count_48h) {
        (Language::Es, Some(n48)) if n48 >= 3 => format!(
            "{n48} eventos críticos en últimas 48 h ({count_7d} en 7 d{src_part})"
        ),
        (Language::Es, _) => format!(
            "{count_7d} eventos críticos en Visor de eventos (7 d{src_part})"
        ),
        (Language::En, Some(n48)) if n48 >= 3 => format!(
            "{n48} critical system events in last 48h ({count_7d} in 7d{src_part})"
        ),
        (Language::En, _) => format!(
            "{count_7d} critical system events in Event Viewer (7d{src_part})"
        ),
    }
}

pub fn health_reason_critical_events_low_info(
    lang: Language,
    count_7d: i32,
    top_source: Option<&str>,
) -> String {
    let src_part = top_source.map(|s| format!(" · {s}")).unwrap_or_default();
    match lang {
        Language::Es => format!(
            "{count_7d} evento(s) crítico(s) aislado(s) en 7 d (informativo{src_part})"
        ),
        Language::En => format!(
            "{count_7d} isolated critical system event(s) in 7d (informational{src_part})"
        ),
    }
}

// ============================================================================
// Catálogo completo de guías resolutivas para desplegables accionables (⋮)
// ============================================================================

#[derive(Debug, Clone, Copy)]
pub struct ActionGuideContent {
    pub title: &'static str,
    pub summary: &'static str,
    pub steps: &'static [&'static str],
}

pub fn action_guide_content(lang: Language, id: ActionGuideId) -> ActionGuideContent {
    match (lang, id) {
        (Language::Es, ActionGuideId::RealPendingReboot) => ActionGuideContent {
            title: "Reinicio real pendiente de Windows",
            summary: "Windows tiene cambios críticos en cola (actualizaciones o componentes CBS) pendientes de aplicar al reiniciar.",
            steps: &[
                "Guarda tu trabajo abierto y cierra las aplicaciones activas.",
                "Abre Inicio -> Inicio/Apagado -> Reiniciar (no uses Apagar ni Suspender).",
                "Tras volver al escritorio, abre Limpia Windows y pulsa el botón de refrescar (↻).",
            ],
        },
        (Language::En, ActionGuideId::RealPendingReboot) => ActionGuideContent {
            title: "Pending Windows OS reboot",
            summary: "Windows has queued OS updates, CBS servicing changes, or a pending rename awaiting a full restart.",
            steps: &[
                "Save all open work and close active applications.",
                "Use Start -> Power -> Restart (avoid Shut down or Sleep, as Fast Startup skips reboot completion).",
                "After signing back in, reopen Limpia Windows and click Refresh (↻).",
            ],
        },

        (Language::Es, ActionGuideId::RecentMinidumps) => ActionGuideContent {
            title: "Volcados de error Minidump recientes (<= 7 días)",
            summary: "Windows registró al menos un bloqueo grave (BSOD) en la última semana.",
            steps: &[
                "Revisa los archivos recientes en C:\\Windows\\Minidump (con WinDbg o BlueScreenView) para identificar el driver causante.",
                "Actualiza controladores de GPU, chipset y almacenamiento, y comprueba la estabilidad de RAM/OC.",
                "Una vez revisados, mueve o archiva esos .dmp fuera de C:\\Windows\\Minidump y pulsa ↻ para limpiar el aviso.",
            ],
        },
        (Language::En, ActionGuideId::RecentMinidumps) => ActionGuideContent {
            title: "Recent crash Minidumps (<= 7 days)",
            summary: "Windows recorded one or more kernel crash dumps (BSOD) during the last 7 days.",
            steps: &[
                "Inspect recent .dmp files in C:\\Windows\\Minidump (using WinDbg or BlueScreenView) to identify the faulting driver.",
                "Update GPU, chipset, and storage drivers and verify RAM/overclock stability.",
                "Once reviewed, archive or move the .dmp files out of C:\\Windows\\Minidump and click ↻ to clear this warning.",
            ],
        },

        (Language::Es, ActionGuideId::CriticalEvents7d) => ActionGuideContent {
            title: "Eventos críticos en el Visor de eventos (7 días)",
            summary: "El registro Sistema acumula 5 o más eventos de nivel Crítico (p. ej. Kernel-Power 41) en la última semana.",
            steps: &[
                "Pulsa Win+R, ejecuta eventvwr.msc y abre Registros de Windows -> Sistema.",
                "Filtra por nivel «Crítico» para revisar si son apagados forzados (Kernel-Power 41) o fallos de hardware/drivers.",
                "Comprueba fuente de alimentación, cables, BIOS/drivers y evita cortes bruscos; el aviso desaparecerá al transcurrir 7 días estables.",
            ],
        },
        (Language::En, ActionGuideId::CriticalEvents7d) => ActionGuideContent {
            title: "Critical Event Viewer entries (last 7 days)",
            summary: "The Windows System event log recorded 5 or more Critical events (e.g., Kernel-Power 41) in the last 7 days.",
            steps: &[
                "Press Win+R, run eventvwr.msc, and open Windows Logs -> System.",
                "Filter by Level: Critical to check for unexpected power losses (Kernel-Power 41) or driver crashes.",
                "Check PSU cabling, BIOS/driver updates, and system stability; this notice clears automatically after 7 clean days.",
            ],
        },

        (Language::Es, ActionGuideId::SsdSmartCritical) => ActionGuideContent {
            title: "Alerta crítica SMART en disco NVMe",
            summary: "El controlador del SSD ha activado el campo Critical Warning del registro NVMe 0x02.",
            steps: &[
                "Realiza de inmediato una copia de seguridad de tus archivos importantes en otro disco o nube.",
                "Abre Especificaciones -> SMART o CrystalDiskInfo para comprobar repuesto disponible y errores.",
                "Planifica la sustitución de la unidad antes de que entre en modo solo lectura.",
            ],
        },
        (Language::En, ActionGuideId::SsdSmartCritical) => ActionGuideContent {
            title: "NVMe SMART critical warning flag",
            summary: "The SSD controller reported a non-zero Critical Warning bit in NVMe Health Log Page 0x02.",
            steps: &[
                "Back up important data immediately to another drive or cloud storage.",
                "Inspect full SMART details (available spare, temperature, media errors).",
                "Plan drive replacement before the controller enters read-only protection mode.",
            ],
        },

        (Language::Es, ActionGuideId::SsdHealthCritical) => ActionGuideContent {
            title: "Salud del disco crítica (< 50 %)",
            summary: "El desgaste acumulado de celdas NAND supera la mitad de la vida nominal del SSD.",
            steps: &[
                "Mantén copias de seguridad actualizadas de tus datos críticos.",
                "Reduce escrituras innecesarias y revisa los TBW acumulados en Especificaciones -> SMART.",
                "Evalúa sustituir el SSD preventivamente si sigue descendiendo.",
            ],
        },
        (Language::En, ActionGuideId::SsdHealthCritical) => ActionGuideContent {
            title: "Critical SSD health (< 50%)",
            summary: "Cumulative NAND wear has consumed more than half of the drive's rated endurance.",
            steps: &[
                "Keep up-to-date backups of all critical files.",
                "Check total TBW written under System specifications -> SMART.",
                "Consider proactive drive replacement if wear continues increasing.",
            ],
        },

        (Language::Es, ActionGuideId::SsdHealthWear) => ActionGuideContent {
            title: "Desgaste moderado del disco (50–79 %)",
            summary: "El SSD presenta desgaste apreciable pero aún operativo.",
            steps: &[
                "Mantén al menos un 15 % de espacio libre para facilitar la nivelación de desgaste (wear leveling).",
                "Ejecuta periódicamente el perfil Estándar (incluye TRIM) y vigila la evolución en SMART.",
                "Conserva respaldos regulares de tus documentos.",
            ],
        },
        (Language::En, ActionGuideId::SsdHealthWear) => ActionGuideContent {
            title: "Moderate SSD wear (50–79%)",
            summary: "The SSD shows noticeable wear but remains operational.",
            steps: &[
                "Keep at least 15% free space to assist controller wear-leveling.",
                "Run Standard maintenance periodically (includes TRIM) and monitor SMART trends.",
                "Maintain regular backups of personal files.",
            ],
        },

        (Language::Es, ActionGuideId::SsdMediaErrors) => ActionGuideContent {
            title: "Errores de medios en el disco NVMe",
            summary: "El SSD ha contabilizado errores de integridad o lectura/escritura no recuperables.",
            steps: &[
                "Haz copia de seguridad inmediata de tus datos.",
                "Ejecuta chkdsk C: /f en consola de Administrador y verifica si el contador sigue subiendo.",
                "Si los errores aumentan, tramita garantía o sustituye la unidad.",
            ],
        },
        (Language::En, ActionGuideId::SsdMediaErrors) => ActionGuideContent {
            title: "NVMe media and data integrity errors",
            summary: "The SSD controller logged unrecoverable media or data integrity errors.",
            steps: &[
                "Back up important files immediately.",
                "Run chkdsk C: /f from an elevated terminal and monitor whether the error count increases.",
                "If errors continue rising, RMA or replace the drive.",
            ],
        },

        (Language::Es, ActionGuideId::SsdTempHigh) => ActionGuideContent {
            title: "Temperatura alta del disco NVMe",
            summary: "El SSD supera el umbral térmico recomendado (>= 70 °C advertencia / >= 80 °C crítico).",
            steps: &[
                "Comprueba que el disipador M.2 de la placa base tenga bien colocado el pad térmico.",
                "Mejora el flujo de aire de la caja y limpia el polvo de filtros y ventiladores.",
                "Espera unos minutos tras cargas pesadas de escritura y pulsa ↻ en la tarjeta Salud del disco.",
            ],
        },
        (Language::En, ActionGuideId::SsdTempHigh) => ActionGuideContent {
            title: "High NVMe drive temperature",
            summary: "The SSD exceeded safe thermal thresholds (>= 70 °C warning / >= 80 °C critical).",
            steps: &[
                "Verify the motherboard M.2 heatsink and thermal pad make firm contact.",
                "Improve case airflow and clear dust from intake filters and fans.",
                "Allow heavy I/O loads to cool down and click ↻ on the Disk Health card.",
            ],
        },

        (Language::Es, ActionGuideId::GpuTempHigh) => ActionGuideContent {
            title: "Temperatura elevada de la GPU",
            summary: "La tarjeta gráfica supera el umbral térmico seguro (>= 85 °C advertencia / >= 92 °C crítico).",
            steps: &[
                "Cierra juegos o renders exigentes y verifica que los ventiladores de la GPU giren libremente.",
                "Limpia el polvo del radiador/filtros de la caja y revisa la curva de ventilación.",
                "Si persiste en reposo o baja carga, comprueba pasta/pads térmicos de la GPU.",
            ],
        },
        (Language::En, ActionGuideId::GpuTempHigh) => ActionGuideContent {
            title: "High GPU temperature",
            summary: "The graphics adapter exceeded safe thermal thresholds (>= 85 °C warning / >= 92 °C critical).",
            steps: &[
                "Close heavy 3D/compute workloads and verify all GPU fans are spinning.",
                "Clean dust from case filters and GPU heatsink, and check your fan curve.",
                "If temperatures remain high at idle, inspect GPU thermal paste/pads.",
            ],
        },

        (Language::Es, ActionGuideId::CpuTempHigh) => ActionGuideContent {
            title: "Temperatura elevada de la CPU",
            summary: "El procesador supera el umbral térmico seguro (>= 90 °C advertencia / >= 95 °C crítico).",
            steps: &[
                "Revisa el Administrador de tareas por si algún proceso mantiene la CPU al 100 %.",
                "Comprueba la bomba AIO o ventilador del disipador, limpieza de polvo y curva PWM.",
                "Si ocurre con poca carga, revisa el anclaje del disipador y renueva la pasta térmica.",
            ],
        },
        (Language::En, ActionGuideId::CpuTempHigh) => ActionGuideContent {
            title: "High CPU temperature",
            summary: "The processor exceeded safe thermal thresholds (>= 90 °C warning / >= 95 °C critical).",
            steps: &[
                "Check Task Manager for runaway processes pegging CPU usage.",
                "Verify CPU cooler fan / AIO pump operation, dust filters, and fan curves.",
                "If temperatures spike under light load, check cooler mounting and reapply thermal paste.",
            ],
        },

        (Language::Es, ActionGuideId::RamTempHigh) => ActionGuideContent {
            title: "Temperatura elevada de la memoria RAM",
            summary: "Los módulos DIMM superan el umbral térmico seguro (>= 58 °C advertencia / >= 65 °C crítico).",
            steps: &[
                "Mejora el flujo de aire directo sobre las ranuras de RAM (ventiladores frontales/superiores).",
                "Revisa en BIOS que los voltajes XMP/EXPO (VDD/VDDQ) no estén sobredimensionados.",
                "Evita acumular calor de la GPU sobre los DIMMs bajo carga prolongada.",
            ],
        },
        (Language::En, ActionGuideId::RamTempHigh) => ActionGuideContent {
            title: "High RAM module temperature",
            summary: "Memory DIMM thermal sensors exceeded safe thresholds (>= 58 °C warning / >= 65 °C critical).",
            steps: &[
                "Improve direct case airflow across the DIMM slots (front/top fans).",
                "Verify XMP/EXPO voltages (VDD/VDDQ) in BIOS are not excessively high.",
                "Reduce trapped GPU exhaust heat around the memory area during long loads.",
            ],
        },

        (Language::Es, ActionGuideId::DiskSpaceLow) => ActionGuideContent {
            title: "Poco espacio libre en el disco del sistema",
            summary: "La unidad del sistema dispone de menos del 12 % libre (o < 5 % crítico), lo que degrada el rendimiento de Windows y SSD.",
            steps: &[
                "Ejecuta el perfil Estándar (o Profundo para limpiar WinSxS) en Limpia Windows.",
                "Vacía Descargas, Papelera y desinstala juegos o programas grandes sin uso.",
                "Intenta mantener siempre al menos un 15 % libre en la unidad del sistema y pulsa ↻.",
            ],
        },
        (Language::En, ActionGuideId::DiskSpaceLow) => ActionGuideContent {
            title: "Low free space on system drive",
            summary: "The OS drive has under 12% free space (or < 5% critical), slowing Windows and SSD wear-leveling.",
            steps: &[
                "Run the Standard profile (or Deep profile for WinSxS cleanup) in Limpia Windows.",
                "Clear Downloads, Recycle Bin, and uninstall unused large apps or games.",
                "Keep at least 15% free space on the system drive and click ↻.",
            ],
        },

        (Language::Es, ActionGuideId::NtfsDirtyVolume) => ActionGuideContent {
            title: "Volumen NTFS con errores pendientes (bit dirty)",
            summary: "fsutil detectó al menos un volumen NTFS marcado para comprobación de integridad.",
            steps: &[
                "Abre Terminal/CMD como Administrador y ejecuta: chkdsk X: /f (sustituye X por la unidad afectada).",
                "Si es la unidad C:, acepta programarlo para el próximo reinicio (S) y reinicia Windows.",
                "Al volver, ejecuta la tarea 8 o pulsa ↻ para confirmar que el volumen queda limpio.",
            ],
        },
        (Language::En, ActionGuideId::NtfsDirtyVolume) => ActionGuideContent {
            title: "NTFS volume marked dirty",
            summary: "fsutil reported an NTFS volume flagged for filesystem consistency repair.",
            steps: &[
                "Open an elevated Terminal/CMD and run: chkdsk X: /f (replace X with the affected drive letter).",
                "For C:, confirm scheduling on next reboot (Y) and restart Windows.",
                "Re-run task 8 after restarting to confirm the volume is clean.",
            ],
        },

        (Language::Es, ActionGuideId::FirewallInactive) => ActionGuideContent {
            title: "Firewall de Windows (mpssvc) detenido",
            summary: "La comprobación de servicio indicó que mpssvc no está en ejecución.",
            steps: &[
                "Pulsa Win+R, escribe services.msc y busca «Firewall de Windows Defender».",
                "Asegúrate de que su tipo de inicio sea Automático y pulsa Iniciar.",
                "Si usas un firewall de terceros intencionadamente, verifica que su protección esté activa.",
            ],
        },
        (Language::En, ActionGuideId::FirewallInactive) => ActionGuideContent {
            title: "Windows Firewall service (mpssvc) not running",
            summary: "The service status check reported that mpssvc is stopped or unavailable.",
            steps: &[
                "Press Win+R, run services.msc, and locate \"Windows Defender Firewall\".",
                "Ensure Startup Type is set to Automatic and click Start.",
                "If you intentionally rely on a third-party firewall, verify its protection is active.",
            ],
        },

        (Language::Es, ActionGuideId::CorruptFiles) => ActionGuideContent {
            title: "Archivos personales dañados detectados",
            summary: "El escáner de integridad (tarea 12) encontró archivos con cabeceras o estructura corrupta.",
            steps: &[
                "Abre la carpeta logs (desde Opciones) y consulta el último Informe_*.log buscando líneas «DAÑADO:».",
                "Restaura esos archivos desde copia de seguridad, nube o vuelve a descargarlos.",
                "Vuelve a ejecutar la tarea 12 para confirmar 0 archivos dañados.",
            ],
        },
        (Language::En, ActionGuideId::CorruptFiles) => ActionGuideContent {
            title: "Corrupted personal files detected",
            summary: "The integrity scanner (task 12) detected files with invalid headers or malformed structure.",
            steps: &[
                "Open the logs folder (via Options) and inspect the latest Informe_*.log for \"CORRUPT:\" lines.",
                "Restore affected files from backup/cloud or re-download them.",
                "Re-run task 12 to confirm 0 corrupted files.",
            ],
        },

        (Language::Es, ActionGuideId::LastRunErrors) => ActionGuideContent {
            title: "Errores reales en la última ejecución",
            summary: "Al menos una tarea de reparación devolvió un código de error real.",
            steps: &[
                "Abre el Registro de actividad o el último informe en logs\\ y localiza las líneas [ERROR].",
                "Asegúrate de ejecutar Limpia Windows como Administrador y con conexión a internet (necesaria para DISM).",
                "Si hubo un reinicio pendiente, reinicia Windows primero y vuelve a ejecutar el mantenimiento.",
            ],
        },
        (Language::En, ActionGuideId::LastRunErrors) => ActionGuideContent {
            title: "Errors in last maintenance run",
            summary: "One or more repair tasks exited with a real error code.",
            steps: &[
                "Inspect the Activity Log or latest report in logs\\ for [ERROR] entries.",
                "Ensure Limpia Windows is running as Administrator with internet access (required by DISM).",
                "Restart Windows if updates were pending, then re-run maintenance.",
            ],
        },

        // Guías para avisos operativos benignos (NO degradan el estado global del sistema)
        (Language::Es, ActionGuideId::OperationalSoftwareDistribution) => ActionGuideContent {
            title: "SoftwareDistribution en uso (aviso operativo T05)",
            summary: "Windows Update mantenía bloqueada la carpeta mientras se intentaba renovar su caché. Los servicios se restauraron con seguridad y esto NO indica fallo del sistema.",
            steps: &[
                "Abre Configuración -> Windows Update y espera a que termine cualquier descarga/instalación en curso (o pulsa «Pausar 1 semana» temporalmente).",
                "Si el bloqueo persiste, reinicia Windows para liberar el identificador de archivo.",
                "Vuelve a ejecutar el perfil Estándar (o solo la tarea 5) para renovar la caché.",
            ],
        },
        (Language::En, ActionGuideId::OperationalSoftwareDistribution) => ActionGuideContent {
            title: "SoftwareDistribution in use (T05 operational notice)",
            summary: "Windows Update held a file lock while refreshing its cache. Services were safely restored and this does NOT indicate a system health fault.",
            steps: &[
                "Open Settings -> Windows Update and wait for any active download/install to finish (or temporarily pause updates).",
                "If the lock persists, restart Windows to release the open file handle.",
                "Re-run the Standard profile (or task 5 alone) to refresh the cache.",
            ],
        },

        (Language::Es, ActionGuideId::OperationalRecycleBin) => ActionGuideContent {
            title: "Aviso al vaciar la Papelera (T04)",
            summary: "Algún elemento de la Papelera estaba bloqueado o protegido por permisos temporales.",
            steps: &[
                "Cierra ventanas del Explorador de archivos que puedan mantener un archivo abierto.",
                "Vacía manualmente la Papelera desde el escritorio o reintenta la tarea 4.",
            ],
        },
        (Language::En, ActionGuideId::OperationalRecycleBin) => ActionGuideContent {
            title: "Recycle Bin notice (T04)",
            summary: "One or more Recycle Bin items were temporarily locked or protected.",
            steps: &[
                "Close any File Explorer windows holding handles inside the Recycle Bin.",
                "Empty the Recycle Bin manually from the desktop or re-run task 4.",
            ],
        },

        (Language::Es, ActionGuideId::OperationalDns) => ActionGuideContent {
            title: "Aviso al limpiar la caché DNS (T04)",
            summary: "ipconfig /flushdns devolvió un código distinto de 0 (p. ej. servicio Cliente DNS inactivo).",
            steps: &[
                "Comprueba en services.msc que el servicio «Cliente DNS» (Dnscache) esté en ejecución.",
                "Reintenta la tarea 4 tras verificar la conectividad de red.",
            ],
        },
        (Language::En, ActionGuideId::OperationalDns) => ActionGuideContent {
            title: "DNS cache flush notice (T04)",
            summary: "ipconfig /flushdns exited with a non-zero status (e.g. DNS Client service inactive).",
            steps: &[
                "Check services.msc to verify the \"DNS Client\" (Dnscache) service is running.",
                "Re-run task 4 after verifying network connectivity.",
            ],
        },

        (Language::Es, ActionGuideId::OperationalTrim) => ActionGuideContent {
            title: "Aviso al ejecutar TRIM en disco (T06)",
            summary: "defrag.exe /L no pudo optimizar alguna unidad (p. ej. unidad externa o controlador sin TRIM).",
            steps: &[
                "Verifica que la unidad sea un SSD interno conectado con controlador AHCI/NVMe estándar.",
                "Asegúrate de que el servicio «Optimizar unidades» (defragsvc) no esté deshabilitado.",
            ],
        },
        (Language::En, ActionGuideId::OperationalTrim) => ActionGuideContent {
            title: "SSD TRIM notice (T06)",
            summary: "defrag.exe /L could not trim a volume (e.g. external enclosure or unsupported controller).",
            steps: &[
                "Verify the target drive is an internal SSD using standard AHCI/NVMe drivers.",
                "Ensure the \"Optimize Drives\" (defragsvc) service is not disabled.",
            ],
        },

        (Language::Es, ActionGuideId::OperationalRegBackup) => ActionGuideContent {
            title: "Aviso en respaldo del Registro (T07)",
            summary: "reg.exe devolvió una advertencia al exportar FirewallPolicy.",
            steps: &[
                "Ejecuta Limpia Windows como Administrador.",
                "Comprueba que la carpeta logs\\ tenga permisos de escritura y espacio libre.",
            ],
        },
        (Language::En, ActionGuideId::OperationalRegBackup) => ActionGuideContent {
            title: "Registry backup notice (T07)",
            summary: "reg.exe reported a warning while exporting FirewallPolicy.",
            steps: &[
                "Run Limpia Windows as Administrator.",
                "Verify the logs\\ directory is writable and has free disk space.",
            ],
        },

        (Language::Es, ActionGuideId::OperationalDriveQuery) => ActionGuideContent {
            title: "No se pudo consultar un volumen NTFS (T08)",
            summary: "fsutil dirty query no pudo acceder a una de las unidades fijas.",
            steps: &[
                "Ejecuta Limpia Windows con permisos de Administrador.",
                "Verifica si la unidad está bloqueada por BitLocker o desconectada.",
            ],
        },
        (Language::En, ActionGuideId::OperationalDriveQuery) => ActionGuideContent {
            title: "Could not query NTFS volume (T08)",
            summary: "fsutil dirty query could not access one of the fixed volumes.",
            steps: &[
                "Run Limpia Windows with Administrator privileges.",
                "Check whether the drive is locked by BitLocker or offline.",
            ],
        },

        (Language::Es, ActionGuideId::OperationalSfc) => ActionGuideContent {
            title: "Aviso en comprobación SFC (T11)",
            summary: "sfc /scannow finalizó con un código informativo o reparaciones pendientes de reinicio.",
            steps: &[
                "Reinicia Windows si acabas de aplicar actualizaciones o DISM.",
                "Consulta C:\\Windows\\Logs\\CBS\\CBS.log si el aviso se repite tras reiniciar.",
            ],
        },
        (Language::En, ActionGuideId::OperationalSfc) => ActionGuideContent {
            title: "SFC scan notice (T11)",
            summary: "sfc /scannow finished with an informational status or pending reboot repairs.",
            steps: &[
                "Restart Windows if updates or DISM repairs were recently applied.",
                "Inspect C:\\Windows\\Logs\\CBS\\CBS.log if the warning repeats after restarting.",
            ],
        },

        (Language::Es, ActionGuideId::OperationalWmi) => ActionGuideContent {
            title: "Aviso en repositorio WMI (T11)",
            summary: "winmgmt informó de una advertencia al verificar el repositorio.",
            steps: &[
                "Reinicia Windows y vuelve a ejecutar la tarea 11 si persiste el aviso.",
                "Revisa que el servicio «Instrumental de administración de Windows» (winmgmt) no esté deshabilitado.",
            ],
        },
        (Language::En, ActionGuideId::OperationalWmi) => ActionGuideContent {
            title: "WMI repository notice (T11)",
            summary: "winmgmt reported a warning while verifying the WMI repository.",
            steps: &[
                "Restart Windows and re-run task 11 if the warning persists.",
                "Ensure the \"Windows Management Instrumentation\" (winmgmt) service is enabled.",
            ],
        },

        (Language::Es, ActionGuideId::OperationalAdminRequired) => ActionGuideContent {
            title: "Tarea omitida por falta de permisos de Administrador",
            summary: "Una tarea de sistema requiere elevación UAC para ejecutarse.",
            steps: &[
                "Cierra Limpia Windows y ejecútalo con clic derecho -> «Ejecutar como administrador».",
                "Vuelve a iniciar el perfil seleccionado.",
            ],
        },
        (Language::En, ActionGuideId::OperationalAdminRequired) => ActionGuideContent {
            title: "Task skipped: Administrator privileges required",
            summary: "A system task requires UAC elevation to run.",
            steps: &[
                "Close Limpia Windows and launch it via right-click -> \"Run as administrator\".",
                "Re-run the selected maintenance profile.",
            ],
        },
    }
}

// ============================================================================
// Formateadores localizados para NVMe SMART y Especificaciones del sistema
// ============================================================================

pub fn nvme_no_reference(lang: Language) -> &'static str {
    match lang {
        Language::Es => "Sin referencia",
        Language::En => "No reference",
    }
}

pub fn nvme_bus_label(lang: Language, bus_type_raw: u8) -> &'static str {
    match bus_type_raw {
        17 => "NVMe",
        11 => "SATA",
        7 => "USB",
        8 => "RAID",
        10 => "SAS",
        3 => "ATA",
        255 => match lang {
            Language::Es => "Desconocido",
            Language::En => "Unknown",
        },
        _ => match lang {
            Language::Es => "Disco",
            Language::En => "Drive",
        },
    }
}

#[allow(clippy::too_many_arguments)]
pub fn fmt_nvme_summary_line(
    lang: Language,
    display_model: &str,
    cap_str: &str,
    bus_type: &str,
    health_percent: u8,
    source_method: &str,
    percentage_used: u8,
    available_spare: u8,
    tbw_disp: &str,
    gib: u64,
    rated_tbw: Option<f64>,
    bytes_written: f64,
    temp_str: &str,
    power_on_hours: u64,
    media_errors: u64,
    error_info_log_entries: u64,
) -> String {
    match lang {
        Language::Es => {
            let ref_part = if let Some(rated) = rated_tbw {
                let pct_tbw = (bytes_written / (rated * 1_000_000_000_000.0)) * 100.0;
                format!("{tbw_disp} / {gib} GiB ({pct_tbw:.2}% de {} TBW)", rated as u64)
            } else {
                format!("{tbw_disp} / {gib} GiB ({})", nvme_no_reference(lang))
            };
            format!(
                "{display_model} [{cap_str}] ({bus_type}) | Salud: {health_percent}% [{source_method}] | Desgaste: {percentage_used}% · Repuesto: {available_spare}% | Escritos: {ref_part} | Temp: {temp_str} | Horas: {power_on_hours} h | Errores: {media_errors}/{error_info_log_entries}"
            )
        }
        Language::En => {
            let ref_part = if let Some(rated) = rated_tbw {
                let pct_tbw = (bytes_written / (rated * 1_000_000_000_000.0)) * 100.0;
                format!("{tbw_disp} / {gib} GiB ({pct_tbw:.2}% of {} TBW)", rated as u64)
            } else {
                format!("{tbw_disp} / {gib} GiB ({})", nvme_no_reference(lang))
            };
            format!(
                "{display_model} [{cap_str}] ({bus_type}) | Health: {health_percent}% [{source_method}] | Wear: {percentage_used}% · Spare: {available_spare}% | Written: {ref_part} | Temp: {temp_str} | Hours: {power_on_hours} h | Errors: {media_errors}/{error_info_log_entries}"
            )
        }
    }
}

pub fn fmt_nvme_unavailable_line(
    lang: Language,
    display_model: &str,
    cap_str: &str,
    bus_type: &str,
    ref_text: &str,
) -> String {
    match lang {
        Language::Es => format!(
            "{display_model} [{cap_str}] ({bus_type}) | Salud: N/D (sin lectura NVMe directa) | Ref: {ref_text}"
        ),
        Language::En => format!(
            "{display_model} [{cap_str}] ({bus_type}) | Health: N/A (no direct NVMe access) | Ref: {ref_text}"
        ),
    }
}

pub fn fmt_spec_os(
    lang: Language,
    os_name: &str,
    disp_ver: &str,
    build_str: &str,
    ubr: u32,
    uptime_txt: &str,
) -> String {
    match lang {
        Language::Es => format!(
            "{os_name} {disp_ver} (Compilación {build_str}.{ubr}) · 64 bits · Activo {uptime_txt}"
        ),
        Language::En => {
            format!("{os_name} {disp_ver} (Build {build_str}.{ubr}) · 64-bit · Uptime {uptime_txt}")
        }
    }
}

pub fn fmt_spec_cpu(lang: Language, cpu_brand: &str, logical: u32, mhz: u32) -> String {
    let threads_lbl = match lang {
        Language::Es => "hilos",
        Language::En => "threads",
    };
    if mhz > 0 {
        format!(
            "{cpu_brand} ({logical} {threads_lbl} @ {:.2} GHz)",
            (mhz as f64) / 1000.0
        )
    } else {
        format!("{cpu_brand} ({logical} {threads_lbl})")
    }
}

pub fn fmt_spec_gpu(lang: Language, gpu_name: &str, vram_gb: f64, driver: &str) -> String {
    match lang {
        Language::Es => format!(
            "{gpu_name} ({:.0} GB VRAM · Controlador {driver})",
            vram_gb.round()
        ),
        Language::En => format!(
            "{gpu_name} ({:.0} GB VRAM · Driver {driver})",
            vram_gb.round()
        ),
    }
}

pub fn fmt_spec_ram_mobo(lang: Language, ram_gb: f64, mobo: &str, bios_ver: &str) -> String {
    if mobo.is_empty() {
        match lang {
            Language::Es => format!("{:.0} GB RAM instalados", ram_gb.round()),
            Language::En => format!("{:.0} GB RAM installed", ram_gb.round()),
        }
    } else {
        format!("{:.0} GB RAM | {mobo} (BIOS {bios_ver})", ram_gb.round())
    }
}

pub fn fmt_spec_storage_entry(lang: Language, letter: char, free_gb: f64, tot_gb: f64) -> String {
    let free_lbl = match lang {
        Language::Es => "libres",
        Language::En => "free",
    };
    format!("{letter}: {:.0}/{:.0} GB {free_lbl}", free_gb, tot_gb)
}

pub fn fmt_spec_firmware_reboot(
    lang: Language,
    secure_boot: Option<u32>,
    reboot_reasons: &[String],
) -> String {
    let sb_txt = match (secure_boot, lang) {
        (Some(1), Language::En) => "UEFI · Secure Boot: Enabled",
        (Some(0), Language::En) => "UEFI · Secure Boot: Disabled",
        (_, Language::En) => "Standard firmware",
        (Some(1), Language::Es) => "UEFI · Secure Boot: Activado",
        (Some(0), Language::Es) => "UEFI · Secure Boot: Desactivado",
        (_, Language::Es) => "Firmware estándar",
    };
    let reb_txt = if reboot_reasons.is_empty() {
        match lang {
            Language::En => "Pending reboot: None".to_string(),
            Language::Es => "Reinicio pendiente: Ninguno".to_string(),
        }
    } else {
        match lang {
            Language::En => format!("Pending reboot: {}", reboot_reasons.join(", ")),
            Language::Es => format!("Reinicio pendiente: {}", reboot_reasons.join(", ")),
        }
    };
    format!("{sb_txt} | {reb_txt}")
}

// ============================================================================
// Formateadores de UI y acciones
// ============================================================================

pub fn fmt_version_label(lang: Language, version: &str) -> String {
    match lang {
        Language::Es => format!("Versión {version}"),
        Language::En => format!("Version {version}"),
    }
}

pub fn fmt_timeout_msg(lang: Language, timeout_sec: u64) -> String {
    match lang {
        Language::Es => format!("Tiempo de espera agotado ({timeout_sec}s)"),
        Language::En => format!("Operation timed out ({timeout_sec}s)"),
    }
}

pub fn fmt_tasks_toggle(lang: Language, selected: usize) -> String {
    match lang {
        Language::Es => format!("Personalizar tareas individuales ({selected} de 12 seleccionadas)"),
        Language::En => format!("Customize individual tasks ({selected} of 12 selected)"),
    }
}

pub fn fmt_confirm_risk_body(lang: Language, selected: usize, profile: Profile) -> String {
    let p_short = profile_short(lang, profile);
    match lang {
        Language::Es => {
            format!(
                "Se ejecutarán {selected} tarea(s) ({p_short}) incluyendo reparación e integridad avanzada del sistema (DISM / WinSxS / SFC). ¿Deseas continuar?"
            )
        }
        Language::En => {
            format!(
                "{selected} task(s) ({p_short}) include deep system repair and integrity actions (DISM / WinSxS / SFC). Do you want to continue?"
            )
        }
    }
}

pub fn fmt_status_start_maint(lang: Language, simulation: bool) -> String {
    let s = tr(lang);
    if simulation {
        format!("{} {}", s.status_start_maint, s.status_sim_tag)
    } else {
        s.status_start_maint.to_string()
    }
}

pub fn fmt_status_start_opt(lang: Language, simulation: bool) -> String {
    let s = tr(lang);
    if simulation {
        format!("{} {}", s.status_start_opt, s.status_sim_tag)
    } else {
        s.status_start_opt.to_string()
    }
}

pub fn fmt_cancelled_status(lang: Language, elapsed: &str) -> String {
    match lang {
        Language::Es => format!("Cancelado limpiamente ({elapsed}) · Sin errores."),
        Language::En => format!("Cleanly cancelled ({elapsed}) · No errors."),
    }
}

pub fn fmt_smart_purge_result(lang: Language, rep: &PurgeReport) -> String {
    let kb = (rep.bytes_freed as f64) / 1024.0;
    let size_txt = if kb >= 1024.0 {
        format!("{:.2} MB", kb / 1024.0)
    } else {
        format!("{kb:.0} KB")
    };
    match lang {
        Language::Es => {
            if rep.files_removed == 0 {
                format!(
                    "Purga inteligente: sin archivos irrelevantes ({} relevantes conservados).",
                    rep.kept_relevant
                )
            } else {
                format!(
                    "Purga inteligente: {} archivo(s) eliminados ({} duplicados, {size_txt} liberados).",
                    rep.files_removed, rep.duplicates_removed
                )
            }
        }
        Language::En => {
            if rep.files_removed == 0 {
                format!(
                    "Smart purge: no irrelevant files found ({} relevant kept).",
                    rep.kept_relevant
                )
            } else {
                format!(
                    "Smart purge: {} file(s) removed ({} duplicates, {size_txt} freed).",
                    rep.files_removed, rep.duplicates_removed
                )
            }
        }
    }
}

pub fn fmt_diag_exported(lang: Language, name: &str) -> String {
    match lang {
        Language::Es => format!("Diagnóstico exportado en logs/{name}."),
        Language::En => format!("Diagnostics exported to logs/{name}."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn critical_and_health_states_localize_cleanly_in_es_and_en() {
        assert_eq!(state_label(Language::Es, SystemHealthState::Optimo), "Óptimo");
        assert_eq!(state_label(Language::Es, SystemHealthState::NoOptimo), "No Óptimo");
        assert_eq!(state_label(Language::Es, SystemHealthState::Advertencia), "Advertencia");
        assert_eq!(state_label(Language::Es, SystemHealthState::Critico), "Crítico");

        assert_eq!(state_label(Language::En, SystemHealthState::Optimo), "Optimal");
        assert_eq!(state_label(Language::En, SystemHealthState::NoOptimo), "Suboptimal");
        assert_eq!(state_label(Language::En, SystemHealthState::Advertencia), "Warning");
        assert_eq!(state_label(Language::En, SystemHealthState::Critico), "Critical");

        // Normalización defensiva contra cadenas con acentos Unicode ("No Óptimo", "Crítico") o inglés
        assert_eq!(localize_state_token(Language::Es, "critical"), "Crítico");
        assert_eq!(localize_state_token(Language::Es, "Critical"), "Crítico");
        assert_eq!(localize_state_token(Language::En, "critical"), "Critical");
        assert_eq!(localize_state_token(Language::En, "Crítico"), "Critical");
        assert_eq!(localize_state_token(Language::Es, "No Óptimo"), "No Óptimo");
        assert_eq!(localize_state_token(Language::En, "No Óptimo"), "Suboptimal");
        assert_eq!(localize_state_token(Language::Es, "Suboptimal"), "No Óptimo");

        // Todas las guías de menú ⋮ existen y difieren entre ES y EN
        let guides = [
            ActionGuideId::RealPendingReboot,
            ActionGuideId::RecentMinidumps,
            ActionGuideId::CriticalEvents7d,
            ActionGuideId::SsdSmartCritical,
            ActionGuideId::SsdHealthCritical,
            ActionGuideId::SsdHealthWear,
            ActionGuideId::SsdMediaErrors,
            ActionGuideId::SsdTempHigh,
            ActionGuideId::GpuTempHigh,
            ActionGuideId::CpuTempHigh,
            ActionGuideId::RamTempHigh,
            ActionGuideId::DiskSpaceLow,
            ActionGuideId::NtfsDirtyVolume,
            ActionGuideId::FirewallInactive,
            ActionGuideId::CorruptFiles,
            ActionGuideId::LastRunErrors,
            ActionGuideId::OperationalSoftwareDistribution,
            ActionGuideId::OperationalRecycleBin,
            ActionGuideId::OperationalDns,
            ActionGuideId::OperationalTrim,
            ActionGuideId::OperationalRegBackup,
            ActionGuideId::OperationalDriveQuery,
            ActionGuideId::OperationalSfc,
            ActionGuideId::OperationalWmi,
            ActionGuideId::OperationalAdminRequired,
        ];
        for g in guides {
            let es = action_guide_content(Language::Es, g);
            let en = action_guide_content(Language::En, g);
            assert!(!es.title.is_empty() && !es.summary.is_empty() && !es.steps.is_empty());
            assert!(!en.title.is_empty() && !en.summary.is_empty() && !en.steps.is_empty());
            assert_ne!(es.title, en.title);
        }
    }

    #[test]
    fn i18n_v100_labels_and_clean_wording() {
        let es = tr(Language::Es);
        let en = tr(Language::En);

        assert_eq!(es.opt_open_logs, "Abrir carpeta logs");
        assert_eq!(en.opt_open_logs, "Open logs folder");
        assert!(!es.opt_view_changes.contains("Changelog"));
        assert!(!en.opt_view_changes.contains("Changelog"));
        assert!(!es.opt_hide_devtools.contains("DevTools"));
        assert_eq!(es.btn_background, "Segundo plano");
        assert_eq!(en.btn_background, "Background");
        assert_eq!(es.lang_auto, "Automático");
        assert_eq!(en.lang_auto, "Automatic");
        assert_eq!(es.lang_auto, es.theme_auto);
        assert_eq!(en.lang_auto, en.theme_auto);

        // Interfaz libre de menciones técnicas de implementación (Rust, Direct2D, etc.)
        for forbidden in ["rust", "direct2d", "directwrite", "win32"] {
            assert!(
                !es.status_ready_suffix.to_ascii_lowercase().contains(forbidden),
                "ES status_ready_suffix must not mention {forbidden}"
            );
            assert!(
                !en.status_ready_suffix.to_ascii_lowercase().contains(forbidden),
                "EN status_ready_suffix must not mention {forbidden}"
            );
        }

        // Perfiles rediseñados
        assert_eq!(profile_short(Language::Es, Profile::Basico), "Básico");
        assert_eq!(profile_short(Language::Es, Profile::Estandar), "Estándar");
        assert_eq!(profile_short(Language::Es, Profile::Profundo), "Profundo");
        assert_eq!(profile_short(Language::En, Profile::Basico), "Basic");
        assert_eq!(profile_short(Language::En, Profile::Estandar), "Standard");
        assert_eq!(profile_short(Language::En, Profile::Profundo), "Deep");

        let normal_msg = fmt_status_start_maint(Language::Es, false);
        assert!(!normal_msg.to_ascii_lowercase().contains("modo real"));
        assert!(!normal_msg.contains("modo simulado"));
        assert!(fmt_status_start_maint(Language::Es, true).contains("(modo simulado)"));

        // Barra inferior tras refresco manual: separa inequívocamente SSD de estado global
        let st_es = fmt_manual_refresh_status(
            Language::Es,
            "Samsung SSD 990 PRO 4TB",
            "99%",
            SystemHealthState::Advertencia,
        );
        assert_eq!(
            st_es,
            "Samsung SSD 990 PRO 4TB (99%) · Estado del sistema: Advertencia"
        );
        assert!(!st_es.contains("99% · Crítico"));

        let st_en = fmt_manual_refresh_status(
            Language::En,
            "Samsung SSD 990 PRO 4TB",
            "99%",
            SystemHealthState::Advertencia,
        );
        assert_eq!(
            st_en,
            "Samsung SSD 990 PRO 4TB (99%) · System status: Warning"
        );

        // Pastilla de perfil dinámica calibrada con EMA sub-segundo
        assert!(fmt_profile_areas(Language::Es, Profile::Basico, 0.56).ends_with("< 1 s"));
        assert!(fmt_profile_areas(Language::En, Profile::Basico, 0.56).ends_with("< 1 s"));
        assert!(fmt_profile_areas(Language::Es, Profile::Estandar, 17.3).ends_with("~17 s"));
        assert!(fmt_profile_areas(Language::En, Profile::Profundo, 396.8).ends_with("~7 min"));
    }

    #[test]
    fn os_language_detection_prioritizes_ui_language_with_locale_fallback() {
        // Prioriza idioma real de interfaz Windows (ui_lang_id)
        assert_eq!(resolve_language_from_os(Some("en-US"), 0x0C0A), Language::Es); // Windows ES + formato US -> ES
        assert_eq!(resolve_language_from_os(Some("es-ES"), 0x0409), Language::En); // Windows EN + formato ES -> EN

        // Respaldo por locale BCP-47 cuando ui_lang_id no es ES/EN o es 0
        assert_eq!(resolve_language_from_os(Some("es-MX"), 0x0000), Language::Es);
        assert_eq!(resolve_language_from_os(Some("en-GB"), 0x0000), Language::En);

        // Idiomas no soportados -> fallback limpio a English
        assert_eq!(resolve_language_from_os(Some("ja-JP"), 0x0411), Language::En);
        assert_eq!(resolve_language_from_os(Some("de-DE"), 0x0407), Language::En);
    }

    #[test]
    fn structured_log_messages_translate_cleanly_in_es_and_en() {
        let msg = LogMessage::T01Ok {
            files: 42,
            dirs: 3,
            mb: 12.5,
            skipped: 7,
        };
        let es = msg.render(Language::Es);
        let en = msg.render(Language::En);
        assert!(es.contains("42 archivos") && es.contains("12.50 MB"));
        assert!(en.contains("42 files") && en.contains("12.50 MB"));
        assert_ne!(es, en);

        let start = LogMessage::MaintenanceStart {
            version: "1.0.0",
            profile: Profile::Profundo,
            simulation: false,
        };
        assert!(start.render(Language::Es).contains("Profundo"));
        assert!(start.render(Language::En).contains("Deep"));

        let corrupt = LogMessage::T12CorruptFile {
            path: "C:\\doc.pdf".to_string(),
            reason: CorruptReason::InvalidPdfHeader,
        };
        assert!(corrupt.render(Language::Es).contains("Cabecera PDF inválida"));
        assert!(corrupt.render(Language::En).contains("Invalid PDF header"));
    }
}
