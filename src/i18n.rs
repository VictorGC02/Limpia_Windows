use serde::{Deserialize, Serialize};
use windows::Win32::Globalization::{GetUserDefaultLocaleName, GetUserDefaultUILanguage};

use crate::core::{CorruptReason, LogLevel, Profile};
use crate::hardware::PendingRebootReason;
use crate::metrics::{PurgeReport, SystemHealthState, ThemeMode};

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
            (Language::Es, StageId::T06) => "Leyendo SMART NVMe nativo y ejecutando TRIM...",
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
            (Language::En, StageId::T06) => "Reading native NVMe SMART and running SSD TRIM...",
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
        count: i32,
    },
    T08FirewallSim,
    T08FirewallOk,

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
            LogMessage::T08Minidumps { count } => {
                if en {
                    format!("Crash Minidumps detected (preserved): {count}")
                } else {
                    format!("Volcados Minidump detectados (conservados): {count}")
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
                    "Windows Firewall service (mpssvc) verified.".to_string()
                } else {
                    "Servicio de Firewall (mpssvc) verificado.".to_string()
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
    // Monitores de hardware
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
    pub profile_basic_areas: &'static str,
    pub profile_standard_areas: &'static str,
    pub profile_deep_areas: &'static str,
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
}

const STRINGS_ES: Strings = Strings {
    app_title: "Limpia Windows",
    state_optimal: "Óptimo",
    state_warning: "Advertencia",
    state_suboptimal: "No Óptimo",
    state_critical: "Crítico",
    tooltip_state_prefix: "Estado del sistema",
    tooltip_all_normal: "Todos los indicadores del sistema están en rango normal.",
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
    profile_basic_areas: "Áreas: Temporales de usuario · Miniaturas, INetCache y TempState UWP  |  2 tareas · ~6 s",
    profile_standard_areas: "Áreas: Usuario + Windows Temp/WER · Papelera y DNS · Update · TRIM/SMART · NTFS  |  7 tareas · ~40 s",
    profile_deep_areas: "Áreas: Todo Estándar + Respaldo Reg · DISM · WinSxS · SFC/WMI · Escáner personal  |  12 tareas · ~10 min",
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
    status_ready_suffix: "listo · Motor nativo Rust + Direct2D.",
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
};

const STRINGS_EN: Strings = Strings {
    app_title: "Limpia Windows",
    state_optimal: "Optimal",
    state_warning: "Warning",
    state_suboptimal: "Suboptimal",
    state_critical: "Critical",
    tooltip_state_prefix: "System status",
    tooltip_all_normal: "All system indicators are within normal ranges.",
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
    profile_basic_areas: "Scope: User Temp · Thumbnails, INetCache & UWP TempState  |  2 tasks · ~6 s",
    profile_standard_areas: "Scope: User + Windows Temp/WER · Recycle Bin & DNS · Update · TRIM/SMART · NTFS  |  7 tasks · ~40 s",
    profile_deep_areas: "Scope: All Standard + Reg Backup · DISM · WinSxS · SFC/WMI · Personal scan  |  12 tasks · ~10 min",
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
    status_ready_suffix: "ready · Native Rust + Direct2D engine.",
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

/// Normaliza cualquier token de estado heredado o serializado (p. ej. `"critical"`, `"suboptimal"`,
/// `"warning"`, `"optimal"`) al texto localizado oficial en español o inglés.
pub fn localize_state_token(lang: Language, raw: &str) -> &'static str {
    let norm = raw.trim().to_ascii_lowercase();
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

pub fn profile_areas(lang: Language, profile: Profile) -> &'static str {
    let s = tr(lang);
    match profile {
        Profile::Basico => s.profile_basic_areas,
        Profile::Estandar => s.profile_standard_areas,
        Profile::Profundo => s.profile_deep_areas,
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

pub fn corrupt_reason_label(lang: Language, reason: CorruptReason) -> &'static str {
    match (lang, reason) {
        (Language::Es, CorruptReason::Inaccessible) => "Inaccesible",
        (Language::Es, CorruptReason::EmptyFile) => "Archivo vacío (0 bytes)",
        (Language::Es, CorruptReason::Unreadable) => "No legible",
        (Language::Es, CorruptReason::TruncatedHeader) => "Cabecera truncada",
        (Language::Es, CorruptReason::InvalidJpegHeader) => "Cabecera JPEG inválida",
        (Language::Es, CorruptReason::CorruptPngSignature) => "Firma PNG corrupta",
        (Language::Es, CorruptReason::InvalidPdfHeader) => "Cabecera PDF inválida",
        (Language::Es, CorruptReason::InvalidZipOfficeHeader) => "Cabecera ZIP/Office inválida",
        (Language::Es, CorruptReason::InvalidJsonUtf8) => "UTF-8 inválido en JSON",
        (Language::Es, CorruptReason::MalformedJson) => "JSON mal formado",
        (Language::Es, CorruptReason::InvalidXmlUtf8) => "UTF-8 inválido en XML",
        (Language::Es, CorruptReason::TruncatedXml) => "Estructura XML truncada",

        (Language::En, CorruptReason::Inaccessible) => "Inaccessible",
        (Language::En, CorruptReason::EmptyFile) => "Empty file (0 bytes)",
        (Language::En, CorruptReason::Unreadable) => "Unreadable",
        (Language::En, CorruptReason::TruncatedHeader) => "Truncated header",
        (Language::En, CorruptReason::InvalidJpegHeader) => "Invalid JPEG header",
        (Language::En, CorruptReason::CorruptPngSignature) => "Corrupt PNG signature",
        (Language::En, CorruptReason::InvalidPdfHeader) => "Invalid PDF header",
        (Language::En, CorruptReason::InvalidZipOfficeHeader) => "Invalid ZIP/Office header",
        (Language::En, CorruptReason::InvalidJsonUtf8) => "Invalid UTF-8 in JSON",
        (Language::En, CorruptReason::MalformedJson) => "Malformed JSON",
        (Language::En, CorruptReason::InvalidXmlUtf8) => "Invalid UTF-8 in XML",
        (Language::En, CorruptReason::TruncatedXml) => "Truncated XML structure",
    }
}

pub fn pending_reboot_reason_label(lang: Language, reason: PendingRebootReason) -> &'static str {
    match (lang, reason) {
        (Language::Es, PendingRebootReason::Cbs) => "Servicio de componentes (CBS)",
        (Language::Es, PendingRebootReason::WindowsUpdate) => "Windows Update",
        (Language::Es, PendingRebootReason::PendingFileRenames) => "Operaciones de archivos pendientes",
        (Language::En, PendingRebootReason::Cbs) => "Component Based Servicing (CBS)",
        (Language::En, PendingRebootReason::WindowsUpdate) => "Windows Update",
        (Language::En, PendingRebootReason::PendingFileRenames) => "Pending file rename operations",
    }
}

// ============================================================================
// Motivos de evaluación de salud del sistema (consumidos por metrics.rs)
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
        Language::Es => format!("Temperatura crítica del disco ({temp_c}°C)"),
        Language::En => format!("Critical disk temperature ({temp_c}°C)"),
    }
}

pub fn health_reason_disk_temp_high(lang: Language, temp_c: i32) -> String {
    match lang {
        Language::Es => format!("Temperatura elevada del disco ({temp_c}°C)"),
        Language::En => format!("Elevated disk temperature ({temp_c}°C)"),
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

pub fn health_reason_pending_reboot(lang: Language) -> String {
    match lang {
        Language::Es => "Reinicio pendiente de Windows".to_string(),
        Language::En => "Pending Windows reboot".to_string(),
    }
}

pub fn health_reason_corrupt_files(lang: Language, count: i32) -> String {
    match lang {
        Language::Es => format!("{count} archivo(s) dañado(s) detectado(s)"),
        Language::En => format!("{count} corrupted file(s) detected"),
    }
}

pub fn health_reason_minidumps(lang: Language, count: i32, many: bool) -> String {
    match (lang, many) {
        (Language::Es, true) => format!("{count} volcados de error Minidump recientes"),
        (Language::Es, false) => format!("{count} volcado(s) Minidump registrado(s)"),
        (Language::En, true) => format!("{count} recent crash Minidump files"),
        (Language::En, false) => format!("{count} crash Minidump file(s)"),
    }
}

pub fn health_reason_last_run_warnings(lang: Language, count: i32) -> String {
    match (lang, count == 1) {
        (Language::Es, true) => "1 aviso en última ejecución".to_string(),
        (Language::Es, false) => format!("{count} avisos en última ejecución"),
        (Language::En, true) => "1 warning in last run".to_string(),
        (Language::En, false) => format!("{count} warnings in last run"),
    }
}

pub fn health_reason_critical_events(lang: Language, count: i32) -> String {
    match lang {
        Language::Es => format!("{count} eventos críticos en registros (últimos 7 días)"),
        Language::En => format!("{count} critical system events (last 7 days)"),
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

        // Normalización defensiva contra cadenas "critical" en minúscula o inglés
        assert_eq!(localize_state_token(Language::Es, "critical"), "Crítico");
        assert_eq!(localize_state_token(Language::Es, "Critical"), "Crítico");
        assert_eq!(localize_state_token(Language::En, "critical"), "Critical");
        assert_eq!(localize_state_token(Language::En, "Crítico"), "Critical");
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
