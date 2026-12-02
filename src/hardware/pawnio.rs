use std::ffi::c_void;
use std::fs;
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use windows::core::{PCSTR, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, FreeLibrary, HANDLE, HMODULE, HWND, INVALID_HANDLE_VALUE, WAIT_ABANDONED,
    WAIT_OBJECT_0,
};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE,
};
use windows::Win32::Security::WinTrust::{
    WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0,
    WINTRUST_FILE_INFO, WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE,
    WTD_STATEACTION_VERIFY, WTD_UI_NONE,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOW;

use crate::hardware::telemetry::reg_read_sz;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const MUTEX_TIMEOUT_MS: u32 = 80;
const MUTEX_SMBUS: &str = "Global\\Access_SMBUS.HTP.Method";
const MUTEX_PCI: &str = "Global\\Access_PCI";

const MSR_IA32_TEMPERATURE_TARGET: u64 = 0x0000_01A2;
const MSR_IA32_PACKAGE_THERM_STATUS: u64 = 0x0000_01B1;
const MSR_IA32_THERM_STATUS: u64 = 0x0000_019C;
const AMD_SMN_THM_TCON_CUR_TMP: u64 = 0x0005_9800;

const I2C_SMBUS_READ: u64 = 1;
const I2C_SMBUS_BYTE_DATA: u64 = 2;
const I2C_SMBUS_WORD_DATA: u64 = 3;
const I2C_SMBUS_I2C_BLOCK_DATA: u64 = 8;

pub const PAWNIO_RELEASES_URL: &str = "https://github.com/namazso/PawnIO.Setup/releases/latest";
const PAWNIO_SETUP_HOST: &str = "github.com";
const PAWNIO_SETUP_PATH: &str = "/namazso/PawnIO.Setup/releases/latest/download/PawnIO_setup.exe";

/// Firmas exactas verificadas en `C:\Program Files\PawnIO\PawnIOLib.h` (`STDAPICALLTYPE`).
type FnPawnioVersion = unsafe extern "system" fn(version: *mut u32) -> i32;
type FnPawnioOpen = unsafe extern "system" fn(handle: *mut HANDLE) -> i32;
type FnPawnioLoad = unsafe extern "system" fn(handle: HANDLE, blob: *const u8, size: usize) -> i32;
type FnPawnioExecute = unsafe extern "system" fn(
    handle: HANDLE,
    name: *const u8,
    in_buf: *const u64,
    in_size: usize,
    out_buf: *mut u64,
    out_size: usize,
    return_size: *mut usize,
) -> i32;
type FnPawnioClose = unsafe extern "system" fn(handle: HANDLE) -> i32;

#[derive(Debug, Clone, Default)]
pub struct PawnIoThermalSample {
    pub pawnio_available: bool,
    pub cpu_temp_c: Option<i32>,
    pub cpu_temp_source: Option<&'static str>,
    pub ram_temp_avg_c: Option<i32>,
    pub ram_temp_max_dimm: Option<u8>,
    pub ram_dimms_temp_c: Vec<i32>,
    pub ram_temp_source: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PawnIoInstallOutcome {
    Installed,
    InstalledNeedsReboot,
    OpenedBrowserFallback(String),
}

/// Comprueba si el modo QA local está simulando ausencia de PawnIO en memoria.
pub fn is_pawnio_simulated_absent(dev_override: bool) -> bool {
    if dev_override {
        return true;
    }
    std::env::var("WCLEAN_SIMULATE_NO_PAWNIO")
        .map(|v| {
            let t = v.trim();
            t == "1" || t.eq_ignore_ascii_case("true")
        })
        .unwrap_or(false)
}

/// Política determinista de disparo del modal informativo de instalación de PawnIO.
pub fn should_show_pawnio_prompt(pawnio_installed: bool, prompt_dismissed: bool) -> bool {
    !pawnio_installed && !prompt_dismissed
}

/// Busca `PawnIOLib.dll` en la instalación oficial (`C:\Program Files\PawnIO`), registro de
/// desinstalación o `PATH`, devolviendo `Some(PathBuf)` si existe físicamente o es cargable.
pub fn find_pawnio_dll_path() -> Option<PathBuf> {
    let default_path = PathBuf::from("C:\\Program Files\\PawnIO\\PawnIOLib.dll");
    if default_path.is_file() {
        return Some(default_path);
    }

    for sub in [
        "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\PawnIO",
        "SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\PawnIO",
    ] {
        if let Some(loc) = reg_read_sz(HKEY_LOCAL_MACHINE, sub, "InstallLocation") {
            let p = PathBuf::from(loc.trim_matches('"')).join("PawnIOLib.dll");
            if p.is_file() {
                return Some(p);
            }
        }
    }

    if let Ok(path_env) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_env) {
            let cand = dir.join("PawnIOLib.dll");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

/// Comprueba si PawnIO está instalado en el sistema (respetando simulación QA en memoria).
pub fn is_pawnio_installed(simulate_absent: bool) -> bool {
    if is_pawnio_simulated_absent(simulate_absent) {
        return false;
    }
    find_pawnio_dll_path().is_some()
}

/// Resuelve la ruta de un módulo firmado `.bin` de `namazso/PawnIO.Modules`:
/// 1. Primero busca en `<exe_dir>\modules\<filename>`.
/// 2. Solo si el binario corre desde `target\debug` o `target\release` (o sus subcarpetas `deps`),
///    hace *fallback* a `<repo_root>\assets\pawnio_modules\<filename>`.
pub fn resolve_pawnio_module_path(exe_dir: &Path, filename: &str) -> Option<PathBuf> {
    let primary = exe_dir.join("modules").join(filename);
    if primary.is_file() {
        return Some(primary);
    }

    if let Some(repo_root) = detect_cargo_target_repo_root(exe_dir) {
        let dev_fallback = repo_root
            .join("assets")
            .join("pawnio_modules")
            .join(filename);
        if dev_fallback.is_file() {
            return Some(dev_fallback);
        }
    }
    None
}

fn detect_cargo_target_repo_root(exe_dir: &Path) -> Option<PathBuf> {
    let mut cur = exe_dir;
    for _ in 0..3 {
        let is_target_dir = cur
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.eq_ignore_ascii_case("target"))
            .unwrap_or(false);
        if is_target_dir {
            if let Some(parent) = cur.parent() {
                if parent.join("Cargo.toml").is_file() {
                    return Some(parent.to_path_buf());
                }
            }
        }
        cur = cur.parent()?;
    }
    None
}

fn current_exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Guard RAII para mutex nombrados globales de Windows (`Global\Access_SMBUS.HTP.Method`,
/// `Global\Access_PCI`) usando `CreateMutexW`. Trata `WAIT_OBJECT_0` y `WAIT_ABANDONED` como
/// adquiridos para evitar bloqueos permanentes si otro software cerró de forma abrupta.
struct NamedMutexGuard {
    handle: HANDLE,
    acquired: bool,
}

impl NamedMutexGuard {
    fn try_acquire(name: &str, timeout_ms: u32) -> Option<Self> {
        let wide: Vec<u16> = format!("{name}\0").encode_utf16().collect();
        let handle = unsafe { CreateMutexW(None, false, PCWSTR(wide.as_ptr())) }.ok()?;
        if handle.is_invalid() || handle == INVALID_HANDLE_VALUE || handle.0.is_null() {
            return None;
        }
        let wait = unsafe { WaitForSingleObject(handle, timeout_ms) };
        if wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED {
            Some(Self {
                handle,
                acquired: true,
            })
        } else {
            unsafe {
                let _ = CloseHandle(handle);
            }
            None
        }
    }
}

impl Drop for NamedMutexGuard {
    fn drop(&mut self) {
        if !self.handle.is_invalid()
            && self.handle != INVALID_HANDLE_VALUE
            && !self.handle.0.is_null()
        {
            unsafe {
                if self.acquired {
                    let _ = ReleaseMutex(self.handle);
                }
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

/// Wrapper RAII de `PawnIOLib.dll` cargada dinámicamente con `LoadLibraryW`.
struct PawnIoLibrary {
    lib: HMODULE,
    _version: u32,
    fn_open: FnPawnioOpen,
    fn_load: FnPawnioLoad,
    fn_execute: FnPawnioExecute,
    fn_close: FnPawnioClose,
}

unsafe impl Send for PawnIoLibrary {}

impl PawnIoLibrary {
    fn load() -> Option<Self> {
        let dll_path = find_pawnio_dll_path()?;
        let wide: Vec<u16> = format!("{}\0", dll_path.to_string_lossy())
            .encode_utf16()
            .collect();
        let lib = unsafe { LoadLibraryW(PCWSTR(wide.as_ptr())) }.ok()?;
        if lib.is_invalid() || lib.0.is_null() {
            return None;
        }

        macro_rules! resolve_sym {
            ($name:literal, $ty:ty) => {
                match unsafe { GetProcAddress(lib, PCSTR($name.as_ptr())) } {
                    Some(f) => unsafe {
                        std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(f)
                    },
                    None => {
                        unsafe {
                            let _ = FreeLibrary(lib);
                        }
                        return None;
                    }
                }
            };
        }

        let fn_version = resolve_sym!(b"pawnio_version\0", FnPawnioVersion);
        let fn_open = resolve_sym!(b"pawnio_open\0", FnPawnioOpen);
        let fn_load = resolve_sym!(b"pawnio_load\0", FnPawnioLoad);
        let fn_execute = resolve_sym!(b"pawnio_execute\0", FnPawnioExecute);
        let fn_close = resolve_sym!(b"pawnio_close\0", FnPawnioClose);

        let mut version = 0u32;
        if unsafe { fn_version(&mut version) } < 0 {
            unsafe {
                let _ = FreeLibrary(lib);
            }
            return None;
        }

        Some(Self {
            lib,
            _version: version,
            fn_open,
            fn_load,
            fn_execute,
            fn_close,
        })
    }

    fn open_module(&self, exe_dir: &Path, filename: &str) -> Option<PawnIoModuleHandle> {
        let path = resolve_pawnio_module_path(exe_dir, filename)?;
        let blob = fs::read(&path).ok()?;
        if blob.is_empty() {
            return None;
        }
        let mut handle = HANDLE::default();
        if unsafe { (self.fn_open)(&mut handle) } < 0
            || handle.is_invalid()
            || handle == INVALID_HANDLE_VALUE
            || handle.0.is_null()
        {
            return None;
        }
        if unsafe { (self.fn_load)(handle, blob.as_ptr(), blob.len()) } < 0 {
            unsafe {
                let _ = (self.fn_close)(handle);
            }
            return None;
        }
        Some(PawnIoModuleHandle {
            handle,
            fn_execute: self.fn_execute,
            fn_close: self.fn_close,
        })
    }
}

impl Drop for PawnIoLibrary {
    fn drop(&mut self) {
        if !self.lib.is_invalid() && !self.lib.0.is_null() {
            unsafe {
                let _ = FreeLibrary(self.lib);
            }
        }
    }
}

/// Handle RAII de un módulo cargado en PawnIO (se cierra antes de liberar `PawnIOLib.dll`).
struct PawnIoModuleHandle {
    handle: HANDLE,
    fn_execute: FnPawnioExecute,
    fn_close: FnPawnioClose,
}

unsafe impl Send for PawnIoModuleHandle {}

impl PawnIoModuleHandle {
    fn execute(&self, ioctl_name_nul: &[u8], input: &[u64], output: &mut [u64]) -> Option<usize> {
        let mut returned = 0usize;
        let in_ptr = if input.is_empty() {
            std::ptr::null()
        } else {
            input.as_ptr()
        };
        let out_ptr = if output.is_empty() {
            std::ptr::null_mut()
        } else {
            output.as_mut_ptr()
        };
        let hr = unsafe {
            (self.fn_execute)(
                self.handle,
                ioctl_name_nul.as_ptr(),
                in_ptr,
                input.len(),
                out_ptr,
                output.len(),
                &mut returned,
            )
        };
        if hr >= 0 {
            Some(returned)
        } else {
            None
        }
    }
}

impl Drop for PawnIoModuleHandle {
    fn drop(&mut self) {
        if !self.handle.is_invalid()
            && self.handle != INVALID_HANDLE_VALUE
            && !self.handle.0.is_null()
        {
            unsafe {
                let _ = (self.fn_close)(self.handle);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RamSensorKind {
    /// DDR4 JEDEC TSE2004 / JC-42.4 (`0x18..=0x1F`, reg `0x05` word big-endian).
    Ddr4Jc42,
    /// DDR5 JEDEC SPD5118 (`0x50..=0x57`, MR49/MR50 `0x31`/`0x32`).
    Ddr5Spd5118,
}

#[derive(Debug, Clone, Copy)]
struct DiscoveredRamSensor {
    address: u8,
    kind: RamSensorKind,
}

enum CpuModule {
    Intel {
        handle: PawnIoModuleHandle,
        tj_max_cached: Option<i32>,
    },
    Amd {
        handle: PawnIoModuleHandle,
        brand: String,
    },
    None,
}

struct SmbusModule {
    handle: PawnIoModuleHandle,
    source_name: &'static str,
    sensors: Vec<DiscoveredRamSensor>,
}

/// Proveedor térmico completo vía PawnIO (CPU + RAM SMBus multi-sensor solo lectura).
/// Orden estricto de campos para `Drop`: primero se cierran los handles de módulos (`cpu_mod`,
/// `smbus_mod`) y por último se descarga `PawnIOLib.dll` (`_lib`).
pub struct PawnIoThermalProvider {
    cpu_mod: CpuModule,
    smbus_mod: Option<SmbusModule>,
    _lib: Option<PawnIoLibrary>,
    cpu_brand: String,
    last_ram_avg_c: Option<i32>,
    last_ram_max_dimm: Option<u8>,
    last_ram_dimms_c: Vec<i32>,
    available: bool,
}

impl std::fmt::Debug for PawnIoThermalProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PawnIoThermalProvider")
            .field("available", &self.available)
            .field("last_ram_avg_c", &self.last_ram_avg_c)
            .finish()
    }
}

impl PawnIoThermalProvider {
    pub fn open(cpu_brand: &str, simulate_absent: bool) -> Self {
        let mut prov = Self {
            cpu_mod: CpuModule::None,
            smbus_mod: None,
            _lib: None,
            cpu_brand: cpu_brand.to_string(),
            last_ram_avg_c: None,
            last_ram_max_dimm: None,
            last_ram_dimms_c: Vec::new(),
            available: false,
        };
        prov.reload(simulate_absent);
        prov
    }

    /// Recarga en caliente `PawnIOLib.dll` y redescubre módulos/sensores (sin reiniciar la app).
    pub fn reload(&mut self, simulate_absent: bool) {
        // Cerrar primero los handles antes de soltar la DLL
        self.cpu_mod = CpuModule::None;
        self.smbus_mod = None;
        self._lib = None;
        self.last_ram_avg_c = None;
        self.last_ram_max_dimm = None;
        self.last_ram_dimms_c = Vec::new();
        self.available = false;

        if is_pawnio_simulated_absent(simulate_absent) {
            return;
        }

        let Some(lib) = PawnIoLibrary::load() else {
            return;
        };
        self.available = true;
        let exe_dir = current_exe_dir();

        // 1. CPU: IntelMSR o AMDFamily17 según el procesador real
        let upper_brand = self.cpu_brand.to_ascii_uppercase();
        if upper_brand.contains("AMD") {
            if let Some(h) = lib.open_module(&exe_dir, "AMDFamily17.bin") {
                self.cpu_mod = CpuModule::Amd {
                    handle: h,
                    brand: self.cpu_brand.clone(),
                };
            }
        } else if let Some(h) = lib.open_module(&exe_dir, "IntelMSR.bin") {
            let mut out = [0u64; 1];
            let tj_max_cached = h
                .execute(b"ioctl_read_msr\0", &[MSR_IA32_TEMPERATURE_TARGET], &mut out)
                .and_then(|n| if n >= 1 { extract_intel_tj_max(out[0]) } else { None });
            self.cpu_mod = CpuModule::Intel {
                handle: h,
                tj_max_cached,
            };
        } else if let Some(h) = lib.open_module(&exe_dir, "AMDFamily17.bin") {
            self.cpu_mod = CpuModule::Amd {
                handle: h,
                brand: self.cpu_brand.clone(),
            };
        }

        // 2. SMBus solo lectura: SmbusI801 (Intel) o SmbusPIIX4 (AMD) + descubrimiento único
        let smbus_candidate = if upper_brand.contains("AMD") {
            lib.open_module(&exe_dir, "SmbusPIIX4.bin")
                .map(|h| (h, "PawnIO SMBus PIIX4"))
                .or_else(|| {
                    lib.open_module(&exe_dir, "SmbusI801.bin")
                        .map(|h| (h, "PawnIO SMBus I801"))
                })
        } else {
            lib.open_module(&exe_dir, "SmbusI801.bin")
                .map(|h| (h, "PawnIO SMBus I801"))
                .or_else(|| {
                    lib.open_module(&exe_dir, "SmbusPIIX4.bin")
                        .map(|h| (h, "PawnIO SMBus PIIX4"))
                })
        };

        if let Some((handle, source_name)) = smbus_candidate {
            let sensors = discover_ram_sensors_readonly(&handle);
            self.smbus_mod = Some(SmbusModule {
                handle,
                source_name,
                sensors,
            });
        }

        self._lib = Some(lib);
    }

    /// Re-escanea sensores SMBus (solo lectura) en un refresco manual de hardware.
    pub fn rediscover_ram_sensors(&mut self) {
        if let Some(sm) = &mut self.smbus_mod {
            sm.sensors = discover_ram_sensors_readonly(&sm.handle);
        }
    }

    /// Toma una muestra térmica a 1 Hz (sincronizada con el bucle de telemetría de 1000 ms):
    /// - CPU vía MSR/SMN.
    /// - RAM solo en los sensores ya validados en modo solo lectura bajo mutex SMBus.
    pub fn sample(&mut self) -> PawnIoThermalSample {
        if !self.available {
            return PawnIoThermalSample::default();
        }

        let (cpu_temp_c, cpu_temp_source) = match &self.cpu_mod {
            CpuModule::Intel {
                handle,
                tj_max_cached,
            } => {
                let c = read_intel_cpu_temp(handle, *tj_max_cached);
                (c, c.map(|_| "PawnIO IntelMSR"))
            }
            CpuModule::Amd { handle, brand } => {
                let c = read_amd_cpu_temp(handle, brand);
                (c, c.map(|_| "PawnIO AMDFamily17"))
            }
            CpuModule::None => (None, None),
        };

        let mut ram_temp_source = None;
        if let Some(sm) = &self.smbus_mod {
            if !sm.sensors.is_empty() {
                ram_temp_source = Some(sm.source_name);
                if let Some((max_c, max_dimm, dimms)) =
                    poll_ram_sensors_readonly(&sm.handle, &sm.sensors)
                {
                    self.last_ram_avg_c = max_c;
                    self.last_ram_max_dimm = max_dimm;
                    self.last_ram_dimms_c = dimms;
                }
                // Si el mutex estaba ocupado (`None`), conservamos la última lectura válida
            }
        }

        PawnIoThermalSample {
            pawnio_available: true,
            cpu_temp_c,
            cpu_temp_source,
            ram_temp_avg_c: self.last_ram_avg_c,
            ram_temp_max_dimm: self.last_ram_max_dimm,
            ram_dimms_temp_c: self.last_ram_dimms_c.clone(),
            ram_temp_source: self.last_ram_avg_c.and(ram_temp_source),
        }
    }
}

fn read_intel_cpu_temp(handle: &PawnIoModuleHandle, tj_max_cached: Option<i32>) -> Option<i32> {
    let tj_msr = match tj_max_cached {
        Some(tj) => (tj as u64) << 16,
        None => {
            let mut out = [0u64; 1];
            handle
                .execute(b"ioctl_read_msr\0", &[MSR_IA32_TEMPERATURE_TARGET], &mut out)
                .map(|_| out[0])
                .unwrap_or(100u64 << 16)
        }
    };

    let mut pkg_out = [0u64; 1];
    if let Some(n) = handle.execute(
        b"ioctl_read_msr\0",
        &[MSR_IA32_PACKAGE_THERM_STATUS],
        &mut pkg_out,
    ) {
        if n >= 1 {
            if let Some(c) = decode_intel_msr_temp_c(tj_msr, pkg_out[0]) {
                return Some(c);
            }
        }
    }

    // Fallback a IA32_THERM_STATUS (0x19C)
    let mut core_out = [0u64; 1];
    if let Some(n) = handle.execute(b"ioctl_read_msr\0", &[MSR_IA32_THERM_STATUS], &mut core_out) {
        if n >= 1 {
            return decode_intel_msr_temp_c(tj_msr, core_out[0]);
        }
    }
    None
}

fn read_amd_cpu_temp(handle: &PawnIoModuleHandle, cpu_brand: &str) -> Option<i32> {
    let _pci_guard = NamedMutexGuard::try_acquire(MUTEX_PCI, MUTEX_TIMEOUT_MS)?;
    let mut out = [0u64; 1];
    let n = handle.execute(b"ioctl_read_smn\0", &[AMD_SMN_THM_TCON_CUR_TMP], &mut out)?;
    if n < 1 {
        return None;
    }
    decode_amd_smn_tctl_temp_c(out[0] as u32, cpu_brand)
}

fn smbus_read_byte(handle: &PawnIoModuleHandle, addr: u8, reg: u8) -> Option<u8> {
    let input = [u64::from(addr), I2C_SMBUS_READ, u64::from(reg), I2C_SMBUS_BYTE_DATA];
    let mut out = [0u64; 1];
    let n = handle.execute(b"ioctl_smbus_xfer\0", &input, &mut out)?;
    if n >= 1 {
        Some((out[0] & 0xFF) as u8)
    } else {
        None
    }
}

fn smbus_read_word(handle: &PawnIoModuleHandle, addr: u8, reg: u8) -> Option<u16> {
    let input = [u64::from(addr), I2C_SMBUS_READ, u64::from(reg), I2C_SMBUS_WORD_DATA];
    let mut out = [0u64; 1];
    let n = handle.execute(b"ioctl_smbus_xfer\0", &input, &mut out)?;
    if n >= 1 {
        Some((out[0] & 0xFFFF) as u16)
    } else {
        None
    }
}

/// Extrae una palabra big-endian de 16 bits desde la respuesta de `I2C_SMBUS_I2C_BLOCK_DATA`
/// (`out[0]` = longitud en bytes, `out[1]` = bytes empaquetados en orden de recepción: MSB en bits 0..8, LSB en bits 8..16).
pub fn unpack_i2c_block_word_be(out: &[u64], returned: usize) -> Option<u16> {
    if returned < 2 || out.len() < 2 || out[0] < 2 {
        return None;
    }
    let msb = (out[1] & 0xFF) as u8;
    let lsb = ((out[1] >> 8) & 0xFF) as u8;
    Some(u16::from_be_bytes([msb, lsb]))
}

/// Lee un registro JEDEC de 16 bits (big-endian en el bus) de forma estrictamente solo lectura.
///
/// Prioriza `I2C_SMBUS_I2C_BLOCK_DATA` de 2 bytes (que lee `SMBBLKDAT` byte a byte) para evitar
/// el bug de lectura MMIO de 16 bits no alineada en `SMBHSTDAT0` (`SMBMBAR + 5`) presente en
/// `SmbusI801` en chipsets Intel PCH, donde `I2C_SMBUS_WORD_DATA` corrompe `SMBHSTDAT1` (LSB).
/// Si el controlador no soporta bloque I2C (p. ej. algunos SMBus AMD), hace fallback automático a `WORD_DATA`.
fn smbus_read_word_be(handle: &PawnIoModuleHandle, addr: u8, reg: u8) -> Option<u16> {
    let block_input = [
        u64::from(addr),
        I2C_SMBUS_READ,
        u64::from(reg),
        I2C_SMBUS_I2C_BLOCK_DATA,
        2,
    ];
    let mut block_out = [0u64; 5];
    if let Some(n) = handle.execute(b"ioctl_smbus_xfer\0", &block_input, &mut block_out) {
        if let Some(be) = unpack_i2c_block_word_be(&block_out, n) {
            return Some(be);
        }
    }
    smbus_read_word(handle, addr, reg).map(u16::swap_bytes)
}

/// Descubrimiento único, estrictamente solo lectura, de sensores térmicos DIMM:
/// - DDR4 JEDEC TSE2004 / JC-42.4 (`0x18..=0x1F`)
/// - DDR5 JEDEC SPD5118 (`0x50..=0x57`)
///
/// Protegido por `Global\Access_SMBUS.HTP.Method`. Jamás escribe ni cambia páginas SPD.
fn discover_ram_sensors_readonly(handle: &PawnIoModuleHandle) -> Vec<DiscoveredRamSensor> {
    let mut found = Vec::new();
    let Some(_guard) = NamedMutexGuard::try_acquire(MUTEX_SMBUS, MUTEX_TIMEOUT_MS) else {
        return found;
    };

    // 1. DDR4 JEDEC TSOD / TSE2004 (0x18..=0x1F)
    for addr in 0x18u8..=0x1Fu8 {
        let Some(cap) = smbus_read_word_be(handle, addr, 0x00) else {
            continue;
        };
        let Some(mfg) = smbus_read_word_be(handle, addr, 0x06) else {
            continue;
        };
        let Some(dev) = smbus_read_word_be(handle, addr, 0x07) else {
            continue;
        };
        if !looks_like_jc42_sensor(cap, mfg, dev) {
            continue;
        }
        if let Some(temp_be) = smbus_read_word_be(handle, addr, 0x05) {
            if decode_jc42_temp_be_c(temp_be).is_some() {
                found.push(DiscoveredRamSensor {
                    address: addr,
                    kind: RamSensorKind::Ddr4Jc42,
                });
            }
        }
    }

    // 2. DDR5 SPD5118 (0x50..=0x57) — solo si no se detectaron sensores DDR4
    if found.is_empty() {
        for addr in 0x50u8..=0x57u8 {
            let Some(mr0) = smbus_read_byte(handle, addr, 0x00) else {
                continue;
            };
            let Some(mr1) = smbus_read_byte(handle, addr, 0x01) else {
                continue;
            };
            if mr0 == 0x51 && mr1 == 0x18 {
                if let (Some(lsb), Some(msb)) = (
                    smbus_read_byte(handle, addr, 0x31),
                    smbus_read_byte(handle, addr, 0x32),
                ) {
                    if decode_spd5118_temp_c(lsb, msb).is_some() {
                        found.push(DiscoveredRamSensor {
                            address: addr,
                            kind: RamSensorKind::Ddr5Spd5118,
                        });
                    }
                }
            }
        }
    }

    found
}

/// Lee únicamente las direcciones ya validadas en modo solo lectura bajo mutex SMBus.
/// Devuelve `None` si el mutex está ocupado (para conservar la última lectura válida).
fn poll_ram_sensors_readonly(
    handle: &PawnIoModuleHandle,
    sensors: &[DiscoveredRamSensor],
) -> Option<(Option<i32>, Option<u8>, Vec<i32>)> {
    let _guard = NamedMutexGuard::try_acquire(MUTEX_SMBUS, MUTEX_TIMEOUT_MS)?;
    let mut slot_readings = Vec::with_capacity(sensors.len());
    for s in sensors {
        let reading = match s.kind {
            RamSensorKind::Ddr4Jc42 => smbus_read_word_be(handle, s.address, 0x05)
                .and_then(decode_jc42_temp_be_c),
            RamSensorKind::Ddr5Spd5118 => {
                match (
                    smbus_read_byte(handle, s.address, 0x31),
                    smbus_read_byte(handle, s.address, 0x32),
                ) {
                    (Some(lsb), Some(msb)) => decode_spd5118_temp_c(lsb, msb),
                    _ => None,
                }
            }
        };
        slot_readings.push(reading);
    }
    Some(compute_ram_temp_max(&slot_readings))
}

// ============================================================================
// Funciones puras de decodificación térmica (100 % unit-testables)
// ============================================================================

pub fn extract_intel_tj_max(temp_target_msr: u64) -> Option<i32> {
    let tj = ((temp_target_msr >> 16) & 0xFF) as i32;
    if (50..=125).contains(&tj) {
        Some(tj)
    } else {
        None
    }
}

/// Decodifica temperatura Intel a partir de `MSR_IA32_TEMPERATURE_TARGET` (`0x1A2`) y
/// `MSR_IA32_PACKAGE_THERM_STATUS` (`0x1B1`) o `IA32_THERM_STATUS` (`0x19C`).
pub fn decode_intel_msr_temp_c(temp_target_msr: u64, therm_status_msr: u64) -> Option<i32> {
    // Bit 31 = Reading Valid
    if (therm_status_msr & (1u64 << 31)) == 0 {
        return None;
    }
    let tj_max = extract_intel_tj_max(temp_target_msr).unwrap_or(100);
    let digital_readout = ((therm_status_msr >> 16) & 0x7F) as i32;
    let temp = tj_max - digital_readout;
    if (5..=125).contains(&temp) {
        Some(temp)
    } else {
        None
    }
}

/// Decodifica temperatura AMD Family 17h–1Ah desde SMN `0x0005_9800` (`THM_TCON_CUR_TMP`).
pub fn decode_amd_smn_tctl_temp_c(cur_tmp_reg: u32, cpu_brand: &str) -> Option<i32> {
    let raw_steps = (cur_tmp_reg >> 21) & 0x7FF;
    let mut temp_c = (raw_steps as f32) * 0.125;
    if (cur_tmp_reg & (1u32 << 19)) != 0 {
        temp_c -= 49.0;
    }
    let upper = cpu_brand.to_ascii_uppercase();
    if upper.contains("1600X") || upper.contains("1700X") || upper.contains("1800X") {
        temp_c -= 20.0;
    } else if upper.contains("2700X") {
        temp_c -= 10.0;
    } else if upper.contains("1900X")
        || upper.contains("1920X")
        || upper.contains("1950X")
        || upper.contains("2920X")
        || upper.contains("2950X")
        || upper.contains("2970WX")
        || upper.contains("2990WX")
    {
        temp_c -= 27.0;
    }
    let rounded = temp_c.round() as i32;
    if (5..=125).contains(&rounded) {
        Some(rounded)
    } else {
        None
    }
}

/// Valida si los registros `0x00` (Capabilities), `0x06` (Manufacturer ID) y `0x07` (Device ID)
/// corresponden a un sensor térmico JEDEC JC-42.4 / TSE2004 genuino.
pub fn looks_like_jc42_sensor(cap_be: u16, mfg_be: u16, dev_be: u16) -> bool {
    if mfg_be == 0x0000 || mfg_be == 0xFFFF || dev_be == 0xFFFF {
        return false;
    }
    // Bits reservados altos 15..8 de Capabilities suelen ser 0 en TSE2004/JC-42.4, y bit 0 = Alarm/Temp
    if (cap_be & 0xFF00) != 0 {
        return false;
    }
    let _ = cap_be;
    true
}

/// Decodifica el registro `0x05` (Ambient Temperature) de DDR4 JEDEC JC-42.4 / TSE2004
/// ya normalizado a orden big-endian (`MSB << 8 | LSB`).
pub fn decode_jc42_temp_be_c(be_word: u16) -> Option<f32> {
    let raw13 = be_word & 0x1FFF;
    let signed = if (raw13 & 0x1000) != 0 {
        (raw13 | 0xE000) as i16
    } else {
        raw13 as i16
    };
    let c = f32::from(signed) * 0.0625;
    if (5.0..=105.0).contains(&c) {
        Some(c)
    } else {
        None
    }
}

/// Decodifica el registro `0x05` (Ambient Temperature) de DDR4 JEDEC JC-42.4 / TSE2004
/// a partir de una palabra SMBus cruda en orden little-endian (`WORD_DATA`).
#[cfg(test)]
pub fn decode_jc42_temp_c(raw_smbus_word: u16) -> Option<f32> {
    decode_jc42_temp_be_c(raw_smbus_word.swap_bytes())
}

/// Decodifica los registros `MR49` (`0x31`, LSB) y `MR50` (`0x32`, MSB) de DDR5 JEDEC SPD5118.
pub fn decode_spd5118_temp_c(mr49_lsb: u8, mr50_msb: u8) -> Option<f32> {
    let raw = u16::from_le_bytes([mr49_lsb, mr50_msb]) & 0x1FFC;
    let signed = if (raw & 0x1000) != 0 {
        (raw | 0xE000) as i16
    } else {
        raw as i16
    };
    let c = f32::from(signed) * 0.0625;
    if (5.0..=105.0).contains(&c) {
        Some(c)
    } else {
        None
    }
}

/// Filtra lecturas válidas de RAM (`5..=105 °C`) preservando la posición física por ranura y devuelve:
/// - La temperatura máxima redondeada (`Option<i32>`),
/// - El número de módulo en base 1 (`DIMM 1..=N`, jamás 0) que registra esa temperatura máxima,
/// - El vector de lecturas redondeadas individuales por módulo válido.
pub fn compute_ram_temp_max(slot_readings: &[Option<f32>]) -> (Option<i32>, Option<u8>, Vec<i32>) {
    let mut best: Option<(f32, u8)> = None;
    let mut per_dimm = Vec::with_capacity(slot_readings.len());
    for (idx, opt) in slot_readings.iter().enumerate() {
        let Some(c) = *opt else {
            continue;
        };
        if !c.is_finite() || !(5.0..=105.0).contains(&c) {
            continue;
        }
        let dimm_1based = (idx + 1).min(u8::MAX as usize) as u8;
        per_dimm.push(c.round() as i32);
        match best {
            Some((best_c, _)) if c <= best_c => {}
            _ => best = Some((c, dimm_1based)),
        }
    }
    match best {
        Some((max_c, dimm_1based)) => (Some(max_c.round() as i32), Some(dimm_1based), per_dimm),
        None => (None, None, Vec::new()),
    }
}

/// Filtra lecturas válidas de RAM (`5..=105 °C`) y calcula la media aritmética junto con los
/// valores redondeados individuales por módulo DIMM.
#[cfg(test)]
pub fn compute_ram_temp_average(readings: &[f32]) -> (Option<i32>, Vec<i32>) {
    let valid: Vec<f32> = readings
        .iter()
        .copied()
        .filter(|c| c.is_finite() && (5.0..=105.0).contains(c))
        .collect();
    if valid.is_empty() {
        return (None, Vec::new());
    }
    let sum: f32 = valid.iter().sum();
    let avg = (sum / (valid.len() as f32)).round() as i32;
    let per_dimm: Vec<i32> = valid.into_iter().map(|c| c.round() as i32).collect();
    (Some(avg), per_dimm)
}

// ============================================================================
// Instalador oficial seguro de PawnIO (solo bajo clic explícito del usuario)
// ============================================================================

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

fn download_https_winhttp(host: &str, path: &str, dest: &Path) -> Result<(), String> {
    let ua_w: Vec<u16> = format!("LimpiaWindows/{}\0", crate::APP_VERSION)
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

    let host_w: Vec<u16> = format!("{host}\0").encode_utf16().collect();
    let conn = WinHttpHandle(unsafe { WinHttpConnect(session.0, PCWSTR(host_w.as_ptr()), 443, 0) });
    if conn.0.is_null() {
        return Err("WinHttpConnect failed".to_string());
    }

    let verb_w: Vec<u16> = "GET\0".encode_utf16().collect();
    let path_w: Vec<u16> = format!("{path}\0").encode_utf16().collect();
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

    let mut file = fs::File::create(dest).map_err(|e| format!("File create: {e}"))?;
    let mut total_written = 0usize;
    let mut buf = vec![0u8; 32_768];
    loop {
        let mut avail = 0u32;
        unsafe {
            WinHttpQueryDataAvailable(req.0, &mut avail)
                .map_err(|e| format!("WinHttpQueryDataAvailable: {e}"))?;
        }
        if avail == 0 {
            break;
        }
        let to_read = (avail as usize).min(buf.len()) as u32;
        let mut read = 0u32;
        unsafe {
            WinHttpReadData(req.0, buf.as_mut_ptr() as *mut c_void, to_read, &mut read)
                .map_err(|e| format!("WinHttpReadData: {e}"))?;
        }
        if read == 0 {
            break;
        }
        file.write_all(&buf[..read as usize])
            .map_err(|e| format!("File write: {e}"))?;
        total_written += read as usize;
        if total_written > 32 * 1024 * 1024 {
            return Err("Downloaded payload exceeds safety cap".to_string());
        }
    }
    if total_written < 64 * 1024 {
        return Err("Downloaded installer is unexpectedly small".to_string());
    }
    Ok(())
}

/// Valida la firma Authenticode de un ejecutable mediante la API nativa Win32 `WinVerifyTrust`.
pub fn verify_authenticode_signature(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    let mut path_w: Vec<u16> = path.to_string_lossy().encode_utf16().collect();
    path_w.push(0);

    let mut file_info = WINTRUST_FILE_INFO {
        cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(path_w.as_ptr()),
        hFile: HANDLE::default(),
        pgKnownSubject: std::ptr::null_mut(),
    };

    let mut trust_data = WINTRUST_DATA {
        cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 {
            pFile: &mut file_info,
        },
        dwStateAction: WTD_STATEACTION_VERIFY,
        ..Default::default()
    };

    let mut action_guid = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let status = unsafe {
        WinVerifyTrust(
            HWND::default(),
            &mut action_guid,
            &mut trust_data as *mut _ as *mut c_void,
        )
    };

    trust_data.dwStateAction = WTD_STATEACTION_CLOSE;
    unsafe {
        let _ = WinVerifyTrust(
            HWND::default(),
            &mut action_guid,
            &mut trust_data as *mut _ as *mut c_void,
        );
    }

    status == 0
}

pub fn open_pawnio_releases_in_browser() {
    let url_w: Vec<u16> = format!("{PAWNIO_RELEASES_URL}\0").encode_utf16().collect();
    let op_w: Vec<u16> = "open\0".encode_utf16().collect();
    unsafe {
        let _ = ShellExecuteW(
            HWND::default(),
            PCWSTR(op_w.as_ptr()),
            PCWSTR(url_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOW,
        );
    }
}

/// Instala PawnIO de forma segura en un hilo secundario (SOLO tras confirmación explícita):
/// 1. Descarga HTTPS directa de `PawnIO_setup.exe` desde GitHub Releases + verificación criptográfica
///    Authenticode (`WinVerifyTrust`) + ejecución `-install -silent` (códigos 0 / 3010).
/// 2. Respaldo oficial vía `winget install --exact --id namazso.PawnIO --silent`.
/// 3. Fallback seguro abriendo la página oficial de releases en el navegador si falla o no hay red.
pub fn install_pawnio_official() -> PawnIoInstallOutcome {
    let temp_setup = std::env::temp_dir().join("LimpiaWindows_PawnIO_setup.exe");
    let _ = fs::remove_file(&temp_setup);

    // Vía 1: Descarga HTTPS directa + WinVerifyTrust + -install -silent
    let tier1_err = match download_https_winhttp(PAWNIO_SETUP_HOST, PAWNIO_SETUP_PATH, &temp_setup)
    {
        Ok(()) => {
            if !verify_authenticode_signature(&temp_setup) {
                let _ = fs::remove_file(&temp_setup);
                Some("Authenticode signature check failed".to_string())
            } else {
                let res = run_with_timeout(&temp_setup, &["-install", "-silent"], 90);
                let _ = fs::remove_file(&temp_setup);
                match res {
                    Ok(0) => return PawnIoInstallOutcome::Installed,
                    Ok(3010) => return PawnIoInstallOutcome::InstalledNeedsReboot,
                    Ok(code) => Some(format!("Installer exited with code {code}")),
                    Err(e) => Some(e),
                }
            }
        }
        Err(e) => {
            let _ = fs::remove_file(&temp_setup);
            Some(e)
        }
    };

    // Vía 2: Respaldo oficial mediante winget (`namazso.PawnIO`)
    if let Ok(code) = run_with_timeout(
        Path::new("winget.exe"),
        &[
            "install",
            "--exact",
            "--id",
            "namazso.PawnIO",
            "--silent",
            "--accept-package-agreements",
            "--accept-source-agreements",
            "--disable-interactivity",
        ],
        120,
    ) {
        if code == 0 || find_pawnio_dll_path().is_some() {
            return PawnIoInstallOutcome::Installed;
        }
        if code == 3010 {
            return PawnIoInstallOutcome::InstalledNeedsReboot;
        }
    }

    // Vía 3: Fallback seguro abriendo la página oficial de GitHub Releases
    open_pawnio_releases_in_browser();
    PawnIoInstallOutcome::OpenedBrowserFallback(
        tier1_err.unwrap_or_else(|| "Manual download required".to_string()),
    )
}

fn run_with_timeout(exe: &Path, args: &[&str], timeout_sec: u64) -> Result<i32, String> {
    let mut child = Command::new(exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(timeout_sec);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status.code().unwrap_or(-1)),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("Timeout after {timeout_sec}s"));
                }
                std::thread::sleep(Duration::from_millis(80));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intel_msr_decoding_validates_reading_bit_tjmax_and_range() {
        // TjMax = 100°C (0x64 << 16), DigitalReadout = 55°C (0x37 << 16), bit 31 valid -> 45°C
        let target_100 = 100u64 << 16;
        let status_valid = (1u64 << 31) | (55u64 << 16);
        assert_eq!(decode_intel_msr_temp_c(target_100, status_valid), Some(45));

        // Bit 31 en 0 (lectura no válida) -> None
        let status_invalid = 55u64 << 16;
        assert_eq!(decode_intel_msr_temp_c(target_100, status_invalid), None);

        // TjMax = 105°C, DigitalReadout = 10 -> 95°C
        assert_eq!(
            decode_intel_msr_temp_c(105u64 << 16, (1u64 << 31) | (10u64 << 16)),
            Some(95)
        );

        // Fuera de rango físico (TjMax=100, readout=98 -> 2°C) -> None
        assert_eq!(
            decode_intel_msr_temp_c(target_100, (1u64 << 31) | (98u64 << 16)),
            None
        );

        // Fallback TjMax=100 si target MSR es 0
        assert_eq!(
            decode_intel_msr_temp_c(0, (1u64 << 31) | (40u64 << 16)),
            Some(60)
        );
    }

    #[test]
    fn amd_smn_decoding_handles_range_offset_and_zen1_x_skus() {
        // 56.0 °C sin bit 19: 56 / 0.125 = 448 = 0x1C0 -> << 21
        let reg_56 = 448u32 << 21;
        assert_eq!(
            decode_amd_smn_tctl_temp_c(reg_56, "AMD Ryzen 9 7950X3D"),
            Some(56)
        );
        // Con bit 19 (-49 °C): 105.0 - 49.0 = 56 °C -> 840 << 21 | (1 << 19)
        let reg_range = (840u32 << 21) | (1u32 << 19);
        assert_eq!(
            decode_amd_smn_tctl_temp_c(reg_range, "AMD Ryzen 7 5800X3D"),
            Some(56)
        );
        // Zen 1 1800X (-20 °C offset): 76 - 20 = 56 °C
        assert_eq!(
            decode_amd_smn_tctl_temp_c(608u32 << 21, "AMD Ryzen 7 1800X"),
            Some(56)
        );
    }

    #[test]
    fn ram_multi_sensor_decoding_and_arithmetic_average_filter_outliers() {
        // DDR4 JC-42.4: 38.25 °C = 612 * 0.0625 = 0x0264 big-endian -> 0x6402 SMBus word LE
        let ddr4_38_25 = 0x0264u16.swap_bytes();
        let d0 = decode_jc42_temp_c(ddr4_38_25).expect("DDR4 38.25°C must decode");
        assert!((d0 - 38.25).abs() < 0.01);

        // DDR5 SPD5118: 42.50 °C = 680 * 0.0625 = 0x02A8 -> lsb=0xA8, msb=0x02
        let d1 = decode_spd5118_temp_c(0xA8, 0x02).expect("DDR5 42.5°C must decode");
        assert!((d1 - 42.5).abs() < 0.01);

        // 0 sensores válidos -> None
        assert_eq!(compute_ram_temp_average(&[]), (None, Vec::new()));
        assert_eq!(compute_ram_temp_average(&[-5.0, 0.0, 140.0, f32::NAN]), (None, Vec::new()));

        // 1 sensor válido -> su temperatura
        assert_eq!(compute_ram_temp_average(&[36.4]), (Some(36), vec![36]));

        // N sensores válidos (filtrando outliers) -> media aritmética exacta
        let (avg, dimms) = compute_ram_temp_average(&[34.0, 38.0, 42.0, 200.0, 1.0]);
        assert_eq!(avg, Some(38));
        assert_eq!(dimms, vec![34, 38, 42]);
    }

    #[test]
    fn i2c_block_word_unpack_decodes_intel_i801_ddr4_jc42_readings() {
        // Lecturas reales capturadas vía I2C_SMBUS_I2C_BLOCK_DATA (2 bytes) en Intel I801 + 4x DDR4:
        // byte 0 (MSB) en bits 0..8, byte 1 (LSB) en bits 8..16 de out[1]
        let cases = [
            ([2u64, 0x9CC2, 0, 0, 0], 0xC29Cu16, 41.75f32),
            ([2u64, 0xACC2, 0, 0, 0], 0xC2ACu16, 42.75f32),
            ([2u64, 0x90C2, 0, 0, 0], 0xC290u16, 41.00f32),
        ];
        for (out, expected_be, expected_c) in cases {
            let be = unpack_i2c_block_word_be(&out, 2).expect("valid 2-byte I2C block must unpack");
            assert_eq!(be, expected_be);
            let temp = decode_jc42_temp_be_c(be).expect("valid JC-42.4 temp must decode");
            assert!((temp - expected_c).abs() < 0.01);
        }

        // Identificación de fabricante/dispositivo STTS2004 (0x104A / 0x2201) y GT34TS04 (0x1C85 / 0x2221)
        let st_mfg = unpack_i2c_block_word_be(&[2, 0x4A10], 2).unwrap();
        let st_dev = unpack_i2c_block_word_be(&[2, 0x0122], 2).unwrap();
        assert_eq!((st_mfg, st_dev), (0x104A, 0x2201));
        assert!(looks_like_jc42_sensor(0x006F, st_mfg, st_dev));

        let gt_mfg = unpack_i2c_block_word_be(&[2, 0x851C], 2).unwrap();
        let gt_dev = unpack_i2c_block_word_be(&[2, 0x2122], 2).unwrap();
        assert_eq!((gt_mfg, gt_dev), (0x1C85, 0x2221));
        assert!(looks_like_jc42_sensor(0x00EF, gt_mfg, gt_dev));

        // Buffers incompletos o con longitud < 2 deben devolverse como None (activando fallback)
        assert_eq!(unpack_i2c_block_word_be(&[1, 0x9CC2], 2), None);
        assert_eq!(unpack_i2c_block_word_be(&[2, 0x9CC2], 1), None);
        assert_eq!(unpack_i2c_block_word_be(&[2], 2), None);
    }

    #[test]
    fn ram_max_temp_picks_hottest_stick_with_one_based_dimm_index() {
        // 4 módulos (DIMM 1..4): DIMM 3 es el más caliente (45.25 -> 45 °C)
        let (max_c, dimm, per) =
            compute_ram_temp_max(&[Some(41.75), Some(42.75), Some(45.25), Some(41.00)]);
        assert_eq!(max_c, Some(45));
        assert_eq!(dimm, Some(3));
        assert_eq!(per, vec![42, 43, 45, 41]);

        // Empate exacto entre DIMM 2 y DIMM 3 -> gana el menor índice en base 1 (DIMM 2, nunca 0)
        let (max_tie, dimm_tie, _) =
            compute_ram_temp_max(&[Some(41.0), Some(44.5), Some(44.5), Some(40.0)]);
        assert_eq!(max_tie, Some(45));
        assert_eq!(dimm_tie, Some(2));

        // Si un módulo falla o da outlier, preserva el índice real base 1 de los demás sticks
        let (max_gap, dimm_gap, per_gap) =
            compute_ram_temp_max(&[None, Some(200.0), Some(39.2), Some(46.1)]);
        assert_eq!(max_gap, Some(46));
        assert_eq!(dimm_gap, Some(4));
        assert_eq!(per_gap, vec![39, 46]);

        // Un solo stick -> DIMM 1 (nunca DIMM 0)
        assert_eq!(compute_ram_temp_max(&[Some(38.4)]), (Some(38), Some(1), vec![38]));

        // Sin lecturas válidas -> None
        assert_eq!(compute_ram_temp_max(&[None, Some(f32::NAN), Some(1.0)]), (None, None, Vec::new()));
    }

    #[test]
    fn pawnio_prompt_policy_is_deterministic() {
        // Sin PawnIO y no descartado -> mostrar diálogo
        assert!(should_show_pawnio_prompt(false, false));
        // Ya instalado -> no mostrar
        assert!(!should_show_pawnio_prompt(true, false));
        assert!(!should_show_pawnio_prompt(true, true));
        // Usuario marcó "No volver a mostrar" -> no mostrar
        assert!(!should_show_pawnio_prompt(false, true));
    }

    #[test]
    fn module_resolution_prioritizes_exe_modules_and_falls_back_in_target_dir() {
        let base = std::env::temp_dir().join("limpia_win_test_pawnio_mod_res_v110");
        let _ = fs::remove_dir_all(&base);
        let target_debug = base.join("target\\debug");
        let assets_mods = base.join("assets\\pawnio_modules");
        fs::create_dir_all(&target_debug).unwrap();
        fs::create_dir_all(&assets_mods).unwrap();
        fs::write(base.join("Cargo.toml"), "[package]\nname=\"t\"\n").unwrap();
        fs::write(assets_mods.join("IntelMSR.bin"), b"DEV_BLOB").unwrap();

        // Desde target\debug sin modules\ local -> fallback a assets\pawnio_modules\
        let fb = resolve_pawnio_module_path(&target_debug, "IntelMSR.bin").unwrap();
        assert_eq!(fb, assets_mods.join("IntelMSR.bin"));

        // Si existe <exe_dir>\modules\, tiene prioridad absoluta
        let local_mods = target_debug.join("modules");
        fs::create_dir_all(&local_mods).unwrap();
        fs::write(local_mods.join("IntelMSR.bin"), b"LOCAL_BLOB").unwrap();
        let pri = resolve_pawnio_module_path(&target_debug, "IntelMSR.bin").unwrap();
        assert_eq!(pri, local_mods.join("IntelMSR.bin"));

        // En una carpeta portable fuera de target\, jamás sube al directorio padre
        let portable = base.join("dist_portable");
        fs::create_dir_all(&portable).unwrap();
        assert!(resolve_pawnio_module_path(&portable, "IntelMSR.bin").is_none());

        let _ = fs::remove_dir_all(&base);
    }
}
