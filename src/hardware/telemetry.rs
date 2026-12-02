use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ffi::c_void;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
    FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::EventLog::{
    EvtClose, EvtCreateRenderContext, EvtNext, EvtQuery, EvtQueryChannelPath,
    EvtQueryReverseDirection, EvtRender, EvtRenderContextSystem, EvtRenderEventValues,
    EvtSystemEventID, EvtSystemProviderName, EvtSystemTimeCreated, EvtVarTypeFileTime,
    EvtVarTypeString, EvtVarTypeUInt16, EVT_HANDLE, EVT_VARIANT, EVT_VARIANT_TYPE_MASK,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW, PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE_ITEM_W,
    PDH_FMT_DOUBLE, PDH_MORE_DATA,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
    HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD, REG_MULTI_SZ, REG_SZ, REG_VALUE_TYPE,
};
use windows::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_MANAGER_CONNECT,
    SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS,
};
use windows::Win32::System::SystemInformation::{
    GetSystemInfo, GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX, SYSTEM_INFO,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetSystemTimes, OpenProcessToken};

use crate::hardware::gpu_temp::GpuThermalReader;
use crate::hardware::pawnio::PawnIoThermalProvider;
use crate::i18n::{
    fmt_spec_cpu, fmt_spec_firmware_reboot, fmt_spec_gpu, fmt_spec_os, fmt_spec_ram_mobo,
    fmt_spec_storage_entry, pending_reboot_reason_label, tr, Language,
};

const IOCTL_DISK_PERFORMANCE: u32 = 0x0007_0020;
const IOCTL_STORAGE_GET_DEVICE_NUMBER: u32 = 0x002D_1080;
const DRIVE_FIXED: u32 = 3;
const MINIDUMP_RECENT_48H_DAYS: f64 = 2.0;
const MINIDUMP_RECENT_DAYS: f64 = 7.0;

/// Motivos reales de reinicio pendiente del sistema operativo (cero falsos positivos).
/// `PendingFileRenameOperations` genérico NO pertenece a este enum; se contabiliza aparte como
/// diagnóstico meramente informativo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PendingRebootReason {
    Cbs,
    WindowsUpdate,
    UpdateExeVolatile,
    ComputerRename,
}

impl PendingRebootReason {
    pub fn canonical_key(self) -> &'static str {
        match self {
            PendingRebootReason::Cbs => "CBS\\RebootPending",
            PendingRebootReason::WindowsUpdate => "WindowsUpdate\\RebootRequired",
            PendingRebootReason::UpdateExeVolatile => "Updates\\UpdateExeVolatile",
            PendingRebootReason::ComputerRename => "ComputerName!=ActiveComputerName",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct RebootProbeResult {
    pub real_reasons: Vec<PendingRebootReason>,
    pub informational_pending_file_renames_count: usize,
}

#[derive(Debug, Clone, Default)]
pub struct MinidumpProbeResult {
    pub total: i32,
    pub recent_48h: i32,
    pub recent_7d: i32,
    pub latest_age_days: Option<f64>,
}

#[derive(Debug, Clone, Default)]
pub struct EventLog7dSummary {
    pub critical_system_48h: Option<i32>,
    pub critical_system_7d: Option<i32>,
    pub top_critical_source: Option<String>,
    pub app_crashes_7d: Option<i32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VolumeSpaceInfo {
    pub letter: String,
    pub file_system: String,
    pub free_gb: f64,
    pub total_gb: f64,
    pub free_pct: i32,
}

#[derive(Debug, Clone, Default)]
pub struct SpecsThermalContext {
    pub cpu_temp_c: Option<i32>,
    pub cpu_temp_source: Option<String>,
    pub ram_temp_avg_c: Option<i32>,
    pub ram_temp_max_dimm: Option<u8>,
    pub ram_dimms_temp_c: Vec<i32>,
    pub ram_temp_source: Option<String>,
    pub gpu_temp_c: Option<i32>,
    pub gpu_temp_source: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct LiveTelemetry {
    pub cpu_pct: Option<f32>,
    pub cpu_sustained_pct: f32,
    pub cpu_model: String,
    pub cpu_temp_c: Option<i32>,
    pub cpu_temp_source: Option<&'static str>,
    pub ram_used_gb: f64,
    pub ram_total_gb: f64,
    pub ram_pct: Option<f32>,
    pub ram_temp_avg_c: Option<i32>,
    pub ram_temp_max_dimm: Option<u8>,
    pub ram_dimms_temp_c: Vec<i32>,
    pub ram_temp_source: Option<&'static str>,
    pub disk_active_pct: Option<f32>,
    pub disk_model_label: String,
    pub gpu_usage_pct: Option<f32>,
    pub gpu_vram_gb: f64,
    pub gpu_short_name: String,
    pub gpu_temp_c: Option<i32>,
    pub gpu_temp_source: Option<&'static str>,
    pub ssd_health_pct: Option<u8>,
    pub ssd_temp_c: Option<i32>,
    pub ssd_temp_source: Option<String>,
    pub pawnio_available: bool,
}

/// Limpia el nombre de CPU leído de `ProcessorNameString` eliminando `(R)`, `(TM)`, `(C)`,
/// `CPU`, frecuencias `@ ...GHz` y espacios duplicados.
pub fn clean_cpu_model_name(raw: &str) -> String {
    let mut s = raw
        .replace("(R)", "")
        .replace("(r)", "")
        .replace("(TM)", "")
        .replace("(tm)", "")
        .replace("(C)", "")
        .replace("(c)", "");
    if let Some(at_idx) = s.find('@') {
        s.truncate(at_idx);
    }
    let words: Vec<&str> = s
        .split_whitespace()
        .filter(|w| !w.eq_ignore_ascii_case("CPU"))
        .collect();
    let cleaned = words.join(" ");
    if cleaned.is_empty() {
        "CPU x64".to_string()
    } else {
        cleaned
    }
}

#[derive(Debug, Clone)]
pub struct SystemSpecs {
    pub os_line: String,
    pub cpu_line: String,
    pub gpu_line: String,
    pub ram_mobo_line: String,
    pub storage_line: String,
    pub firmware_reboot_line: String,
    pub smart_line: String,
    pub real_pending_reboot_enums: Vec<PendingRebootReason>,
    pub pending_reboot_reasons: Vec<String>,
    pub informational_pending_file_renames_count: usize,
    pub minidumps: MinidumpProbeResult,
    pub event_log_7d: EventLog7dSummary,
    pub firewall_service_ok: Option<bool>,
    pub volumes: Vec<VolumeSpaceInfo>,
    pub system_drive_free_pct: i32,
}

impl SystemSpecs {
    pub fn loading(lang: Language) -> Self {
        let s = tr(lang);
        Self {
            os_line: s.spec_loading_os.to_string(),
            cpu_line: s.spec_loading_cpu.to_string(),
            gpu_line: s.spec_loading_gpu.to_string(),
            ram_mobo_line: s.spec_loading_ram_mobo.to_string(),
            storage_line: s.spec_loading_storage.to_string(),
            firmware_reboot_line: s.spec_loading_reboot.to_string(),
            smart_line: s.spec_loading_smart.to_string(),
            real_pending_reboot_enums: Vec::new(),
            pending_reboot_reasons: Vec::new(),
            informational_pending_file_renames_count: 0,
            minidumps: MinidumpProbeResult::default(),
            event_log_7d: EventLog7dSummary::default(),
            firewall_service_ok: None,
            volumes: Vec::new(),
            system_drive_free_pct: -1,
        }
    }
}

/// Resuelve dinámicamente el número de disco físico de `%SystemDrive%` mediante
/// `IOCTL_STORAGE_GET_DEVICE_NUMBER` (`0x002D_1080`), con *fallback* seguro a `0`.
fn resolve_system_physical_drive_number() -> u32 {
    let sys_letter = std::env::var("SystemDrive")
        .ok()
        .and_then(|v| v.chars().next())
        .map(|c| c.to_ascii_uppercase())
        .unwrap_or('C');
    let vol_path: Vec<u16> = format!("\\\\.\\{sys_letter}:\0").encode_utf16().collect();
    let handle = match unsafe {
        CreateFileW(
            PCWSTR(vol_path.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    } {
        Ok(h) if !h.is_invalid() && h != INVALID_HANDLE_VALUE && !h.0.is_null() => h,
        _ => return 0,
    };

    let mut buf = [0u8; 12];
    let mut returned = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            handle,
            IOCTL_STORAGE_GET_DEVICE_NUMBER,
            None,
            0,
            Some(buf.as_mut_ptr() as *mut c_void),
            buf.len() as u32,
            Some(&mut returned),
            None,
        )
    };
    unsafe {
        let _ = CloseHandle(handle);
    }
    if ok.is_ok() && returned >= 8 {
        u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]])
    } else {
        0
    }
}

/// Wrapper RAII para el handle persistente del disco físico del sistema (`IOCTL_DISK_PERFORMANCE`).
#[derive(Debug)]
struct DiskPerfHandle {
    handle: HANDLE,
    drive_num: u32,
}

impl DiskPerfHandle {
    fn open() -> Option<Self> {
        let drive_num = resolve_system_physical_drive_number();
        Self::open_drive(drive_num).or_else(|| {
            if drive_num != 0 {
                Self::open_drive(0)
            } else {
                None
            }
        })
    }

    fn open_drive(drive_num: u32) -> Option<Self> {
        let wide: Vec<u16> = format!("\\\\.\\PhysicalDrive{drive_num}\0")
            .encode_utf16()
            .collect();
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        }
        .ok()?;
        if handle == INVALID_HANDLE_VALUE || handle.0.is_null() {
            return None;
        }
        Some(Self { handle, drive_num })
    }

    fn query_times(&self) -> Option<(i64, i64)> {
        let mut buf = [0u8; 128];
        let mut returned = 0u32;
        let ok = unsafe {
            DeviceIoControl(
                self.handle,
                IOCTL_DISK_PERFORMANCE,
                None,
                0,
                Some(buf.as_mut_ptr() as *mut c_void),
                buf.len() as u32,
                Some(&mut returned),
                None,
            )
        };
        if ok.is_err() || returned < 64 {
            return None;
        }
        let read_time = i64::from_le_bytes(buf[16..24].try_into().ok()?);
        let write_time = i64::from_le_bytes(buf[24..32].try_into().ok()?);
        let query_time = i64::from_le_bytes(buf[56..64].try_into().ok()?);
        Some((read_time.saturating_add(write_time), query_time))
    }
}

impl Drop for DiskPerfHandle {
    fn drop(&mut self) {
        if !self.handle.0.is_null() && self.handle != INVALID_HANDLE_VALUE {
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

/// Monitor nativo RAII de uso de GPU mediante PDH (`PdhAddEnglishCounterW`), independiente del idioma de Windows.
#[derive(Debug)]
struct GpuPdhMonitor {
    query: isize,
    counter: isize,
    primed: bool,
    luid_needle: Option<String>,
    raw_buf: Vec<u64>,
    preferred_engines: HashMap<String, f64>,
    all_engines: HashMap<String, f64>,
}

impl GpuPdhMonitor {
    fn open(preferred_luid: Option<(i32, u32)>) -> Option<Self> {
        let mut query: isize = 0;
        let open_res = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) };
        if open_res != 0 || query == 0 {
            return None;
        }
        let path_w: Vec<u16> = "\\GPU Engine(*)\\Utilization Percentage\0"
            .encode_utf16()
            .collect();
        let mut counter: isize = 0;
        let add_res =
            unsafe { PdhAddEnglishCounterW(query, PCWSTR(path_w.as_ptr()), 0, &mut counter) };
        if add_res != 0 || counter == 0 {
            unsafe {
                let _ = PdhCloseQuery(query);
            }
            return None;
        }
        let primed = unsafe { PdhCollectQueryData(query) == 0 };
        let luid_needle =
            preferred_luid.map(|(hi, lo)| format!("luid_0x{:08x}_0x{:08x}", hi as u32, lo));
        Some(Self {
            query,
            counter,
            primed,
            luid_needle,
            raw_buf: Vec::with_capacity(8192),
            preferred_engines: HashMap::with_capacity(16),
            all_engines: HashMap::with_capacity(32),
        })
    }

    fn sample_pct(&mut self) -> Option<f32> {
        if self.query == 0 || self.counter == 0 {
            return None;
        }
        let col = unsafe { PdhCollectQueryData(self.query) };
        if col != 0 {
            return None;
        }
        if !self.primed {
            self.primed = true;
            return Some(0.0);
        }

        let mut buf_bytes: u32 = 0;
        let mut item_count: u32 = 0;
        let probe = unsafe {
            PdhGetFormattedCounterArrayW(
                self.counter,
                PDH_FMT_DOUBLE,
                &mut buf_bytes,
                &mut item_count,
                None,
            )
        };
        if probe != PDH_MORE_DATA || buf_bytes == 0 || item_count == 0 {
            return Some(0.0);
        }

        let words_needed = (buf_bytes as usize).div_ceil(std::mem::size_of::<u64>());
        if self.raw_buf.len() < words_needed {
            self.raw_buf.resize(words_needed, 0);
        }
        let mut actual_bytes = (self.raw_buf.len() * std::mem::size_of::<u64>()) as u32;
        let mut actual_count = 0u32;
        let res = unsafe {
            PdhGetFormattedCounterArrayW(
                self.counter,
                PDH_FMT_DOUBLE,
                &mut actual_bytes,
                &mut actual_count,
                Some(self.raw_buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W),
            )
        };
        if res != 0 || actual_count == 0 {
            return Some(0.0);
        }

        let count_usize = actual_count as usize;
        let required_bytes =
            count_usize.saturating_mul(std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>());
        if required_bytes > self.raw_buf.len() * std::mem::size_of::<u64>() {
            return Some(0.0);
        }

        let items = unsafe {
            std::slice::from_raw_parts(
                self.raw_buf.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W,
                count_usize,
            )
        };

        self.preferred_engines.clear();
        self.all_engines.clear();

        for item in items {
            let status = item.FmtValue.CStatus;
            if status != PDH_CSTATUS_VALID_DATA && status != PDH_CSTATUS_NEW_DATA {
                continue;
            }
            if item.szName.is_null() {
                continue;
            }
            let val = unsafe { item.FmtValue.Anonymous.doubleValue };
            if !val.is_finite() || val <= 0.0 {
                continue;
            }
            let raw_name = unsafe { item.szName.to_string() }.unwrap_or_default();
            if raw_name.is_empty() {
                continue;
            }
            let lower = raw_name.to_ascii_lowercase();
            let engine_key = match lower.find("luid_") {
                Some(idx) => &lower[idx..],
                None => lower.as_str(),
            };
            if engine_key.is_empty() {
                continue;
            }
            let clipped = val.clamp(0.0, 100.0);
            if let Some(slot) = self.all_engines.get_mut(engine_key) {
                *slot += clipped;
            } else {
                self.all_engines.insert(engine_key.to_string(), clipped);
            }
            if let Some(ref needle) = self.luid_needle {
                if engine_key.starts_with(needle.as_str()) {
                    if let Some(slot) = self.preferred_engines.get_mut(engine_key) {
                        *slot += clipped;
                    } else {
                        self.preferred_engines
                            .insert(engine_key.to_string(), clipped);
                    }
                }
            }
        }

        let chosen = if !self.preferred_engines.is_empty() {
            &self.preferred_engines
        } else {
            &self.all_engines
        };
        let max_engine = chosen
            .values()
            .copied()
            .fold(0.0_f64, |acc, v| acc.max(v.clamp(0.0, 100.0)));
        let pct = max_engine.clamp(0.0, 100.0) as f32;
        Some(if pct < 0.5 { 0.0 } else { pct })
    }
}

impl Drop for GpuPdhMonitor {
    fn drop(&mut self) {
        if self.query != 0 {
            unsafe {
                let _ = PdhCloseQuery(self.query);
            }
            self.query = 0;
        }
    }
}

#[allow(dead_code)]
pub fn aggregate_gpu_engine_utilization(
    samples: &[(&str, f64)],
    preferred_luid: Option<(i32, u32)>,
) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }

    let luid_needle =
        preferred_luid.map(|(hi, lo)| format!("luid_0x{:08x}_0x{:08x}", hi as u32, lo));
    let mut preferred_engines: HashMap<String, f64> = HashMap::new();
    let mut all_engines: HashMap<String, f64> = HashMap::new();

    for &(raw_name, val) in samples {
        if !val.is_finite() || val < 0.0 {
            continue;
        }
        let lower = raw_name.to_ascii_lowercase();
        let engine_key = if let Some(idx) = lower.find("luid_") {
            &lower[idx..]
        } else {
            lower.as_str()
        };
        if engine_key.is_empty() {
            continue;
        }
        let clipped = val.clamp(0.0, 100.0);
        *all_engines.entry(engine_key.to_string()).or_insert(0.0) += clipped;
        if let Some(ref needle) = luid_needle {
            if engine_key.starts_with(needle.as_str()) {
                *preferred_engines
                    .entry(engine_key.to_string())
                    .or_insert(0.0) += clipped;
            }
        }
    }

    let chosen = if !preferred_engines.is_empty() {
        &preferred_engines
    } else {
        &all_engines
    };

    let max_engine = chosen
        .values()
        .copied()
        .fold(0.0_f64, |acc, v| acc.max(v.clamp(0.0, 100.0)));
    let pct = max_engine.clamp(0.0, 100.0) as f32;
    if pct < 0.5 {
        0.0
    } else {
        pct
    }
}

#[derive(Debug)]
pub struct TelemetrySampler {
    prev_idle: u64,
    prev_kernel: u64,
    prev_user: u64,
    has_cpu_prev: bool,
    cpu_ewma_pct: f32,
    cpu_model: String,
    disk_handle: Option<DiskPerfHandle>,
    prev_disk_rw_time: i64,
    prev_disk_query_time: i64,
    has_disk_prev: bool,
    gpu_luid: Option<(i32, u32)>,
    gpu_pdh: Option<GpuPdhMonitor>,
    pdh_fail_streak: u8,
    gpu_vram_gb: f64,
    gpu_short_name: String,
    gpu_thermal: GpuThermalReader,
    pawnio: PawnIoThermalProvider,
}

impl TelemetrySampler {
    pub fn new(simulate_no_pawnio: bool) -> Self {
        let raw_cpu = reg_read_sz(
            HKEY_LOCAL_MACHINE,
            "HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0",
            "ProcessorNameString",
        )
        .unwrap_or_default();
        let cpu_model = clean_cpu_model_name(&raw_cpu);
        let (gpu_name, gpu_vram_gb, gpu_luid) = query_dxgi_primary_gpu_with_luid();
        let gpu_short_name = shorten_gpu_name(&gpu_name);
        let gpu_pdh = GpuPdhMonitor::open(gpu_luid);
        let disk_handle = DiskPerfHandle::open();
        let gpu_thermal = GpuThermalReader::open();
        let pawnio = PawnIoThermalProvider::open(&raw_cpu, simulate_no_pawnio);

        let mut sampler = Self {
            prev_idle: 0,
            prev_kernel: 0,
            prev_user: 0,
            has_cpu_prev: false,
            cpu_ewma_pct: 0.0,
            cpu_model,
            disk_handle,
            prev_disk_rw_time: 0,
            prev_disk_query_time: 0,
            has_disk_prev: false,
            gpu_luid,
            gpu_pdh,
            pdh_fail_streak: 0,
            gpu_vram_gb,
            gpu_short_name,
            gpu_thermal,
            pawnio,
        };
        let _ = sampler.sample();
        sampler
    }

    pub fn reload_pawnio(&mut self, simulate_no_pawnio: bool) {
        self.pawnio.reload(simulate_no_pawnio);
    }

    pub fn rediscover_ram_sensors(&mut self) {
        self.pawnio.rediscover_ram_sensors();
    }

    /// Reabre los contadores PDH de GPU y el handle IOCTL de disco al refrescar hardware (`↻`).
    pub fn reinit_counters(&mut self) {
        self.gpu_pdh = GpuPdhMonitor::open(self.gpu_luid);
        self.pdh_fail_streak = 0;
        self.disk_handle = DiskPerfHandle::open();
        self.has_disk_prev = false;
        self.pawnio.rediscover_ram_sensors();
    }

    pub fn sample(&mut self) -> LiveTelemetry {
        let cpu_pct = self.sample_cpu_pct();
        if let Some(c) = cpu_pct {
            if self.cpu_ewma_pct <= 0.01 {
                self.cpu_ewma_pct = c;
            } else {
                self.cpu_ewma_pct = (0.28 * c) + (0.72 * self.cpu_ewma_pct);
            }
        }
        let (ram_used_gb, ram_total_gb, ram_pct) = sample_memory();
        let disk_active_pct = self.sample_disk_active_pct();
        let gpu_usage_pct = match self.gpu_pdh.as_mut().and_then(GpuPdhMonitor::sample_pct) {
            Some(v) => {
                self.pdh_fail_streak = 0;
                Some(v)
            }
            None => {
                self.pdh_fail_streak = self.pdh_fail_streak.saturating_add(1);
                if self.pdh_fail_streak >= 2 {
                    self.gpu_pdh = GpuPdhMonitor::open(self.gpu_luid);
                    self.pdh_fail_streak = 0;
                }
                None
            }
        };
        let gpu_th = self.gpu_thermal.sample();
        let pawn = self.pawnio.sample();

        LiveTelemetry {
            cpu_pct,
            cpu_sustained_pct: self.cpu_ewma_pct,
            cpu_model: self.cpu_model.clone(),
            cpu_temp_c: pawn.cpu_temp_c,
            cpu_temp_source: pawn.cpu_temp_source,
            ram_used_gb,
            ram_total_gb,
            ram_pct,
            ram_temp_avg_c: pawn.ram_temp_avg_c,
            ram_temp_max_dimm: pawn.ram_temp_max_dimm,
            ram_dimms_temp_c: pawn.ram_dimms_temp_c,
            ram_temp_source: pawn.ram_temp_source,
            disk_active_pct,
            disk_model_label: String::new(),
            gpu_usage_pct,
            gpu_vram_gb: self.gpu_vram_gb,
            gpu_short_name: self.gpu_short_name.clone(),
            gpu_temp_c: gpu_th.as_ref().map(|r| r.temp_c),
            gpu_temp_source: gpu_th.map(|r| r.source),
            ssd_health_pct: None,
            ssd_temp_c: None,
            ssd_temp_source: None,
            pawnio_available: pawn.pawnio_available,
        }
    }

    fn sample_cpu_pct(&mut self) -> Option<f32> {
        let mut idle = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        let ok = unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) };
        if ok.is_err() {
            return None;
        }
        let idle_u = ft_to_u64(idle);
        let kernel_u = ft_to_u64(kernel);
        let user_u = ft_to_u64(user);

        if !self.has_cpu_prev {
            self.prev_idle = idle_u;
            self.prev_kernel = kernel_u;
            self.prev_user = user_u;
            self.has_cpu_prev = true;
            return Some(0.0);
        }

        let d_idle = idle_u.saturating_sub(self.prev_idle);
        let d_kernel = kernel_u.saturating_sub(self.prev_kernel);
        let d_user = user_u.saturating_sub(self.prev_user);
        self.prev_idle = idle_u;
        self.prev_kernel = kernel_u;
        self.prev_user = user_u;

        let total = d_kernel.saturating_add(d_user);
        if total == 0 {
            return Some(0.0);
        }
        let busy = total.saturating_sub(d_idle);
        let pct = ((busy as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32;
        Some(if pct < 0.2 { 0.0 } else { pct })
    }

    fn sample_disk_active_pct(&mut self) -> Option<f32> {
        if self.disk_handle.is_none() {
            self.disk_handle = DiskPerfHandle::open();
        }
        let times = match self.disk_handle.as_ref().and_then(DiskPerfHandle::query_times) {
            Some(t) => t,
            None => {
                let prev_num = self.disk_handle.as_ref().map(|h| h.drive_num);
                self.disk_handle = DiskPerfHandle::open();
                if self.disk_handle.as_ref().map(|h| h.drive_num) != prev_num {
                    self.has_disk_prev = false;
                }
                self.disk_handle.as_ref().and_then(DiskPerfHandle::query_times)?
            }
        };
        let (rw_time, query_time) = times;
        if !self.has_disk_prev {
            self.prev_disk_rw_time = rw_time;
            self.prev_disk_query_time = query_time;
            self.has_disk_prev = true;
            return Some(0.0);
        }
        let d_rw = rw_time.saturating_sub(self.prev_disk_rw_time);
        let d_qt = query_time.saturating_sub(self.prev_disk_query_time);
        self.prev_disk_rw_time = rw_time;
        self.prev_disk_query_time = query_time;
        if d_qt <= 0 {
            return Some(0.0);
        }
        let pct = ((d_rw as f64 / d_qt as f64) * 100.0).clamp(0.0, 100.0) as f32;
        Some(if pct < 0.5 { 0.0 } else { pct })
    }
}

fn ft_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

pub fn sample_memory() -> (f64, f64, Option<f32>) {
    let mut mem = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    if unsafe { GlobalMemoryStatusEx(&mut mem) }.is_ok() && mem.ullTotalPhys > 0 {
        let total_gb = (mem.ullTotalPhys as f64) / 1_073_741_824.0;
        let used_bytes = mem.ullTotalPhys.saturating_sub(mem.ullAvailPhys);
        let used_gb = (used_bytes as f64) / 1_073_741_824.0;
        let pct = ((used_bytes as f64 / mem.ullTotalPhys as f64) * 100.0).clamp(0.0, 100.0) as f32;
        (used_gb, total_gb, Some(pct))
    } else {
        (0.0, 0.0, None)
    }
}

pub fn query_dxgi_primary_gpu() -> (String, f64) {
    let (name, vram_gb, _) = query_dxgi_primary_gpu_with_luid();
    (name, vram_gb)
}

type CachedDxgiGpu = (String, f64, Option<(i32, u32)>);

pub fn query_dxgi_primary_gpu_with_luid() -> CachedDxgiGpu {
    static CACHED_GPU: std::sync::OnceLock<CachedDxgiGpu> = std::sync::OnceLock::new();
    CACHED_GPU
        .get_or_init(|| {
            let factory: IDXGIFactory1 = match unsafe { CreateDXGIFactory1() } {
                Ok(f) => f,
                Err(_) => return ("GPU".to_string(), 0.0, None),
            };
            let mut best_name = String::new();
            let mut best_vram = 0u64;
            let mut best_luid: Option<(i32, u32)> = None;
            let mut idx = 0u32;

            while let Ok(adapter) = unsafe { factory.EnumAdapters1(idx) } {
                idx += 1;
                if let Ok(desc) = unsafe { adapter.GetDesc1() } {
                    let is_sw = (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0;
                    let end = desc
                        .Description
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(desc.Description.len());
                    let name = String::from_utf16_lossy(&desc.Description[..end])
                        .trim()
                        .to_string();
                    let vram = desc.DedicatedVideoMemory as u64;
                    if (!is_sw && (best_luid.is_none() || vram >= best_vram))
                        || best_name.is_empty()
                    {
                        best_name = name;
                        best_vram = vram;
                        if !is_sw {
                            best_luid = Some((desc.AdapterLuid.HighPart, desc.AdapterLuid.LowPart));
                        }
                    }
                }
            }

            if best_name.is_empty() {
                best_name = "GPU".to_string();
            }
            let vram_gb = (best_vram as f64) / 1_073_741_824.0;
            (best_name, vram_gb, best_luid)
        })
        .clone()
}

fn shorten_gpu_name(name: &str) -> String {
    let cleaned = name
        .replace("NVIDIA GeForce ", "")
        .replace("AMD Radeon ", "")
        .replace("Intel(R) ", "")
        .replace("(TM)", "")
        .trim()
        .to_string();
    if cleaned.len() > 16 {
        cleaned.chars().take(16).collect()
    } else if cleaned.is_empty() {
        "GPU".to_string()
    } else {
        cleaned
    }
}

pub fn is_windows_dark_theme() -> bool {
    match reg_read_dword(
        HKEY_CURRENT_USER,
        "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
        "AppsUseLightTheme",
    ) {
        Some(0) => true,
        Some(_) => false,
        None => true,
    }
}

pub fn is_process_elevated() -> bool {
    let mut token = HANDLE::default();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.is_err() {
        return false;
    }
    let mut elev = TOKEN_ELEVATION::default();
    let mut ret_len = 0u32;
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elev as *mut _ as *mut c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
    };
    unsafe {
        let _ = CloseHandle(token);
    }
    ok.is_ok() && elev.TokenIsElevated != 0
}

pub fn get_fixed_ntfs_drives() -> Vec<(char, String, u64, u64)> {
    let mut out = Vec::new();
    let mask = unsafe { GetLogicalDrives() };
    for i in 0..26u8 {
        if (mask & (1u32 << i)) == 0 {
            continue;
        }
        let letter = (b'A' + i) as char;
        let root_w: Vec<u16> = format!("{letter}:\\\0").encode_utf16().collect();
        let dtype = unsafe { GetDriveTypeW(PCWSTR(root_w.as_ptr())) };
        if dtype != DRIVE_FIXED {
            continue;
        }
        let mut fs_buf = [0u16; 32];
        let _ = unsafe {
            GetVolumeInformationW(
                PCWSTR(root_w.as_ptr()),
                None,
                None,
                None,
                None,
                Some(&mut fs_buf),
            )
        };
        let end = fs_buf.iter().position(|&c| c == 0).unwrap_or(fs_buf.len());
        let fs_name = String::from_utf16_lossy(&fs_buf[..end]);

        let mut free_avail = 0u64;
        let mut total_bytes = 0u64;
        let mut total_free = 0u64;
        let _ = unsafe {
            GetDiskFreeSpaceExW(
                PCWSTR(root_w.as_ptr()),
                Some(&mut free_avail),
                Some(&mut total_bytes),
                Some(&mut total_free),
            )
        };
        out.push((letter, fs_name, total_free, total_bytes));
    }
    out
}

/// Separa estrictamente reinicios reales del SO (`CBS`, `WindowsUpdate`, `UpdateExeVolatile`,
/// cambio real de nombre de equipo) del ruido habitual de `PendingFileRenameOperations`.
pub fn detect_pending_reboot_diagnostics() -> RebootProbeResult {
    let mut real_reasons = Vec::new();
    if reg_key_exists(
        HKEY_LOCAL_MACHINE,
        "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Component Based Servicing\\RebootPending",
    ) {
        real_reasons.push(PendingRebootReason::Cbs);
    }
    if reg_key_exists(
        HKEY_LOCAL_MACHINE,
        "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\WindowsUpdate\\Auto Update\\RebootRequired",
    ) {
        real_reasons.push(PendingRebootReason::WindowsUpdate);
    }
    if let Some(volatile) = reg_read_dword(
        HKEY_LOCAL_MACHINE,
        "SOFTWARE\\Microsoft\\Updates",
        "UpdateExeVolatile",
    ) {
        if volatile != 0 {
            real_reasons.push(PendingRebootReason::UpdateExeVolatile);
        }
    }
    let pending_name = reg_read_sz(
        HKEY_LOCAL_MACHINE,
        "SYSTEM\\CurrentControlSet\\Control\\ComputerName\\ComputerName",
        "ComputerName",
    );
    let active_name = reg_read_sz(
        HKEY_LOCAL_MACHINE,
        "SYSTEM\\CurrentControlSet\\Control\\ComputerName\\ActiveComputerName",
        "ComputerName",
    );
    if let (Some(p), Some(a)) = (pending_name, active_name) {
        let pt = p.trim();
        let at = a.trim();
        if !pt.is_empty() && !at.is_empty() && !pt.eq_ignore_ascii_case(at) {
            real_reasons.push(PendingRebootReason::ComputerRename);
        }
    }

    let informational_pending_file_renames_count = reg_read_multi_sz(
        HKEY_LOCAL_MACHINE,
        "SYSTEM\\CurrentControlSet\\Control\\Session Manager",
        "PendingFileRenameOperations",
    )
    .map(|ops| ops.len())
    .unwrap_or(0);

    RebootProbeResult {
        real_reasons,
        informational_pending_file_renames_count,
    }
}

/// Clasificación pura de antigüedades de Minidumps (unit-testable sin tocar `C:\Windows\Minidump`).
pub fn classify_minidump_ages(ages_days: &[f64]) -> MinidumpProbeResult {
    let mut total = 0i32;
    let mut recent_48h = 0i32;
    let mut recent_7d = 0i32;
    let mut latest: Option<f64> = None;

    for &age in ages_days {
        if !age.is_finite() || age < 0.0 {
            continue;
        }
        total += 1;
        if age <= MINIDUMP_RECENT_48H_DAYS {
            recent_48h += 1;
        }
        if age <= MINIDUMP_RECENT_DAYS {
            recent_7d += 1;
        }
        latest = Some(match latest {
            Some(prev) => prev.min(age),
            None => age,
        });
    }

    MinidumpProbeResult {
        total,
        recent_48h,
        recent_7d,
        latest_age_days: latest.map(|d| (d * 10.0).round() / 10.0),
    }
}

/// Inspecciona la marca temporal real (`modified()`) de cada `.dmp` en `C:\Windows\Minidump`.
/// Separa volcados muy recientes (`<= 48 h`), semanales (`<= 7 d`) y antiguos (`> 7 d`).
pub fn inspect_minidumps() -> MinidumpProbeResult {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".to_string());
    let dir = PathBuf::from(windir).join("Minidump");
    let Ok(rd) = fs::read_dir(dir) else {
        return MinidumpProbeResult::default();
    };
    let now = SystemTime::now();
    let mut ages = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        let is_dmp = path
            .extension()
            .and_then(|x| x.to_str())
            .map(|x| x.eq_ignore_ascii_case("dmp"))
            .unwrap_or(false);
        if !is_dmp {
            continue;
        }
        let age_days = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .map(|mtime| {
                now.duration_since(mtime)
                    .unwrap_or(Duration::ZERO)
                    .as_secs_f64()
                    / 86_400.0
            })
            .unwrap_or(999.0);
        ages.push(age_days);
    }
    classify_minidump_ages(&ages)
}

/// Resume de forma determinista el proveedor y `EventID` dominante (ej. `Kernel-Power (41) x11`).
pub fn format_top_event_source(counts: &HashMap<(String, u16), u32>) -> Option<String> {
    let ((provider, ev_id), count) = counts.iter().max_by(|(ka, ca), (kb, cb)| {
        ca.cmp(cb)
            .then_with(|| kb.0.cmp(&ka.0))
            .then_with(|| kb.1.cmp(&ka.1))
    })?;
    if *count == 0 {
        return None;
    }
    let short_prov = provider
        .strip_prefix("Microsoft-Windows-")
        .unwrap_or(provider.as_str())
        .trim();
    let label = if short_prov.is_empty() {
        "System"
    } else {
        short_prov
    };
    Some(format!("{label} ({ev_id}) x{count}"))
}

/// Consulta nativa Win32 (`wevtapi.dll`, cero WMI) del Visor de eventos de Windows:
/// - `System` (`Level=1`, 7 días): extrae en una sola pasada el conteo de 48 h, el de 7 d y el
///   proveedor + `EventID` dominante mediante `EvtCreateRenderContext(EvtRenderContextSystem)`.
/// - `Application` (7 días): restringido estrictamente a `Provider[@Name='Application Error']`
///   con `EventID=1000` (excluye mensajes informativos/errores genéricos de `.NET Runtime` 1000).
pub fn query_event_log_7d() -> EventLog7dSummary {
    let (critical_system_7d, critical_system_48h, top_critical_source) =
        query_system_critical_events(200);
    let app_crashes_7d = count_evt_query(
        "Application",
        "*[System[Provider[@Name='Application Error'] and (EventID=1000) and (Level=1 or Level=2) and TimeCreated[timediff(@SystemTime) <= 604800000]]]",
        200,
    );
    EventLog7dSummary {
        critical_system_48h,
        critical_system_7d,
        top_critical_source,
        app_crashes_7d,
    }
}

fn query_system_critical_events(max_cap: i32) -> (Option<i32>, Option<i32>, Option<String>) {
    let ch_w: Vec<u16> = "System\0".encode_utf16().collect();
    let q_w: Vec<u16> =
        "*[System[(Level=1) and TimeCreated[timediff(@SystemTime) <= 604800000]]]\0"
            .encode_utf16()
            .collect();
    let query_handle = match unsafe {
        EvtQuery(
            EVT_HANDLE::default(),
            PCWSTR(ch_w.as_ptr()),
            PCWSTR(q_w.as_ptr()),
            EvtQueryChannelPath.0 | EvtQueryReverseDirection.0,
        )
    } {
        Ok(h) if !h.is_invalid() && h.0 != 0 => h,
        _ => return (None, None, None),
    };

    let render_ctx = unsafe { EvtCreateRenderContext(None, EvtRenderContextSystem.0) }.ok();

    let now_unix_secs = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs();
    let now_ft = now_unix_secs
        .saturating_add(11_644_473_600)
        .saturating_mul(10_000_000);
    let cutoff_48h_ft = now_ft.saturating_sub(48 * 3600 * 10_000_000);

    let mut total_7d = 0i32;
    let mut total_48h = 0i32;
    let mut source_counts: HashMap<(String, u16), u32> = HashMap::new();
    let mut render_buf = vec![0u64; 256];
    let mut batch = [0isize; 32];

    loop {
        let mut returned = 0u32;
        let ok = unsafe { EvtNext(query_handle, &mut batch, 250, 0, &mut returned) };
        if ok.is_err() || returned == 0 {
            break;
        }
        let n = (returned as usize).min(batch.len());
        for &raw_ev in &batch[..n] {
            if raw_ev == 0 {
                continue;
            }
            let ev_h = EVT_HANDLE(raw_ev);
            if let Some(ctx) = render_ctx {
                if let Some((provider, ev_id, filetime)) =
                    render_system_event_fields(ctx, ev_h, &mut render_buf)
                {
                    if filetime >= cutoff_48h_ft {
                        total_48h = total_48h.saturating_add(1);
                    }
                    *source_counts.entry((provider, ev_id)).or_insert(0) += 1;
                }
            }
            unsafe {
                let _ = EvtClose(ev_h);
            }
        }
        total_7d = total_7d.saturating_add(n as i32);
        if total_7d >= max_cap {
            break;
        }
    }

    if let Some(ctx) = render_ctx {
        unsafe {
            let _ = EvtClose(ctx);
        }
    }
    unsafe {
        let _ = EvtClose(query_handle);
    }

    let top_source = format_top_event_source(&source_counts);
    let out_48h = if render_ctx.is_some() {
        Some(total_48h)
    } else {
        None
    };
    (Some(total_7d), out_48h, top_source)
}

fn render_system_event_fields(
    render_ctx: EVT_HANDLE,
    ev_handle: EVT_HANDLE,
    buf_u64: &mut Vec<u64>,
) -> Option<(String, u16, u64)> {
    let mut buf_used = 0u32;
    let mut prop_count = 0u32;
    let mut res = unsafe {
        EvtRender(
            render_ctx,
            ev_handle,
            EvtRenderEventValues.0,
            (buf_u64.len() * std::mem::size_of::<u64>()) as u32,
            Some(buf_u64.as_mut_ptr() as *mut c_void),
            &mut buf_used,
            &mut prop_count,
        )
    };
    if res.is_err() && buf_used > (buf_u64.len() * std::mem::size_of::<u64>()) as u32 {
        let needed_u64 = (buf_used as usize).div_ceil(std::mem::size_of::<u64>());
        if needed_u64 <= 16_384 {
            buf_u64.resize(needed_u64, 0);
            res = unsafe {
                EvtRender(
                    render_ctx,
                    ev_handle,
                    EvtRenderEventValues.0,
                    (buf_u64.len() * std::mem::size_of::<u64>()) as u32,
                    Some(buf_u64.as_mut_ptr() as *mut c_void),
                    &mut buf_used,
                    &mut prop_count,
                )
            };
        }
    }
    if res.is_err() {
        return None;
    }

    let variants_count = prop_count as usize;
    let min_bytes = variants_count.saturating_mul(std::mem::size_of::<EVT_VARIANT>());
    if variants_count <= EvtSystemTimeCreated.0 as usize
        || min_bytes > buf_u64.len() * std::mem::size_of::<u64>()
    {
        return None;
    }

    let variants =
        unsafe { std::slice::from_raw_parts(buf_u64.as_ptr() as *const EVT_VARIANT, variants_count) };

    let prov_v = &variants[EvtSystemProviderName.0 as usize];
    let provider = if (prov_v.Type & EVT_VARIANT_TYPE_MASK) == EvtVarTypeString.0 as u32 {
        let ptr = unsafe { prov_v.Anonymous.StringVal };
        if !ptr.is_null() {
            unsafe { ptr.to_string() }.unwrap_or_else(|_| "System".to_string())
        } else {
            "System".to_string()
        }
    } else {
        "System".to_string()
    };

    let id_v = &variants[EvtSystemEventID.0 as usize];
    let event_id = if (id_v.Type & EVT_VARIANT_TYPE_MASK) == EvtVarTypeUInt16.0 as u32 {
        unsafe { id_v.Anonymous.UInt16Val }
    } else {
        0
    };

    let time_v = &variants[EvtSystemTimeCreated.0 as usize];
    let filetime = if (time_v.Type & EVT_VARIANT_TYPE_MASK) == EvtVarTypeFileTime.0 as u32 {
        unsafe { time_v.Anonymous.FileTimeVal }
    } else {
        0
    };

    Some((provider, event_id, filetime))
}

/// Comprobación nativa ultraligera (SCM Win32, sin subprocesos) del estado del Firewall (`mpssvc`).
/// Degrada limpiamente a `None` si el gestor de servicios no está disponible.
pub fn query_firewall_service_running() -> Option<bool> {
    let scm = unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) }.ok()?;
    if scm.is_invalid() {
        return None;
    }
    let svc = unsafe { OpenServiceW(scm, w!("mpssvc"), SERVICE_QUERY_STATUS) };
    let running = match svc {
        Ok(h) if !h.is_invalid() => {
            let mut status = SERVICE_STATUS::default();
            let ok = unsafe { QueryServiceStatus(h, &mut status) }.is_ok();
            unsafe {
                let _ = CloseServiceHandle(h);
            }
            if ok {
                Some(status.dwCurrentState == SERVICE_RUNNING)
            } else {
                None
            }
        }
        _ => None,
    };
    unsafe {
        let _ = CloseServiceHandle(scm);
    }
    running
}

fn count_evt_query(channel: &str, xpath: &str, max_cap: i32) -> Option<i32> {
    let ch_w: Vec<u16> = format!("{channel}\0").encode_utf16().collect();
    let q_w: Vec<u16> = format!("{xpath}\0").encode_utf16().collect();
    let query_handle = unsafe {
        EvtQuery(
            EVT_HANDLE::default(),
            PCWSTR(ch_w.as_ptr()),
            PCWSTR(q_w.as_ptr()),
            EvtQueryChannelPath.0 | EvtQueryReverseDirection.0,
        )
    }
    .ok()?;
    if query_handle.is_invalid() || query_handle.0 == 0 {
        return None;
    }

    let mut total = 0i32;
    let mut batch = [0isize; 32];
    loop {
        let mut returned = 0u32;
        let ok = unsafe { EvtNext(query_handle, &mut batch, 250, 0, &mut returned) };
        if ok.is_err() || returned == 0 {
            break;
        }
        let n = (returned as usize).min(batch.len());
        for &raw_ev in &batch[..n] {
            if raw_ev != 0 {
                unsafe {
                    let _ = EvtClose(EVT_HANDLE(raw_ev));
                }
            }
        }
        total = total.saturating_add(n as i32);
        if total >= max_cap {
            break;
        }
    }

    unsafe {
        let _ = EvtClose(query_handle);
    }
    Some(total)
}

pub fn collect_system_specs_localized(
    smart_summary: Option<&str>,
    thermal: &SpecsThermalContext,
    lang: Language,
) -> SystemSpecs {
    let s = tr(lang);

    let (product, build_str, disp_ver, ubr) = if let Some(cv_key) = RegKeyGuard::open(
        HKEY_LOCAL_MACHINE,
        "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion",
    ) {
        (
            cv_key.read_sz("ProductName").unwrap_or_else(|| "Windows".to_string()),
            cv_key.read_sz("CurrentBuildNumber").unwrap_or_else(|| "0".to_string()),
            cv_key.read_sz("DisplayVersion").unwrap_or_default(),
            cv_key.read_dword("UBR").unwrap_or(0),
        )
    } else {
        ("Windows".to_string(), "0".to_string(), String::new(), 0)
    };
    let build_num: u32 = build_str.parse().unwrap_or(0);
    let os_name = if build_num >= 22000 && product.contains("Windows 10") {
        product.replace("Windows 10", "Windows 11")
    } else {
        product
    };
    let uptime_sec = unsafe { GetTickCount64() } / 1000;
    let up_days = uptime_sec / 86400;
    let up_hrs = (uptime_sec % 86400) / 3600;
    let up_mins = (uptime_sec % 3600) / 60;
    let uptime_txt = if up_days > 0 {
        format!("{up_days}d {up_hrs}h {up_mins}m")
    } else {
        format!("{up_hrs}h {up_mins}m")
    };
    let os_line = fmt_spec_os(lang, &os_name, &disp_ver, &build_str, ubr, &uptime_txt);

    let cpu_brand = reg_read_sz(
        HKEY_LOCAL_MACHINE,
        "HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0",
        "ProcessorNameString",
    )
    .unwrap_or_else(|| s.spec_cpu_fallback.to_string())
    .split_whitespace()
    .collect::<Vec<_>>()
    .join(" ");
    let mhz = reg_read_dword(
        HKEY_LOCAL_MACHINE,
        "HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0",
        "~MHz",
    )
    .unwrap_or(0);
    let mut sys_info = SYSTEM_INFO::default();
    unsafe { GetSystemInfo(&mut sys_info) };
    let logical = sys_info.dwNumberOfProcessors;
    let mut cpu_line = fmt_spec_cpu(lang, &cpu_brand, logical, mhz);
    append_thermal_suffix(
        &mut cpu_line,
        thermal.cpu_temp_c,
        None,
        thermal.cpu_temp_source.as_deref(),
        &[],
        s.nd,
    );

    let (gpu_name, gpu_vram_gb) = query_dxgi_primary_gpu();
    let gpu_driver = query_gpu_driver_version(&gpu_name).unwrap_or_else(|| s.nd.to_string());
    let mut gpu_line = fmt_spec_gpu(lang, &gpu_name, gpu_vram_gb, &gpu_driver);
    append_thermal_suffix(
        &mut gpu_line,
        thermal.gpu_temp_c,
        None,
        thermal.gpu_temp_source.as_deref(),
        &[],
        s.nd,
    );

    let (_, ram_total_gb, _) = sample_memory();
    let mb_vendor = reg_read_sz(
        HKEY_LOCAL_MACHINE,
        "HARDWARE\\DESCRIPTION\\System\\BIOS",
        "BaseBoardManufacturer",
    )
    .unwrap_or_default();
    let mb_prod = reg_read_sz(
        HKEY_LOCAL_MACHINE,
        "HARDWARE\\DESCRIPTION\\System\\BIOS",
        "BaseBoardProduct",
    )
    .unwrap_or_default();
    let bios_ver = reg_read_sz(
        HKEY_LOCAL_MACHINE,
        "HARDWARE\\DESCRIPTION\\System\\BIOS",
        "BIOSVersion",
    )
    .unwrap_or_default();
    let mobo_txt = format!("{mb_vendor} {mb_prod}").trim().to_string();
    let mut ram_mobo_line = fmt_spec_ram_mobo(lang, ram_total_gb, &mobo_txt, &bios_ver);
    append_thermal_suffix(
        &mut ram_mobo_line,
        thermal.ram_temp_avg_c,
        thermal.ram_temp_max_dimm,
        thermal.ram_temp_source.as_deref(),
        &thermal.ram_dimms_temp_c,
        s.nd,
    );

    let drives = get_fixed_ntfs_drives();
    let mut system_drive_free_pct = -1i32;
    let mut volumes = Vec::new();
    let sys_letter = std::env::var("SystemDrive")
        .ok()
        .and_then(|v| v.chars().next())
        .map(|c| c.to_ascii_uppercase())
        .unwrap_or('C');
    let storage_parts: Vec<String> = drives
        .iter()
        .filter(|(_, _, _, tot)| *tot > 0)
        .map(|(l, fs_name, free, tot)| {
            let free_pct = (((*free as f64) / (*tot as f64)) * 100.0).round() as i32;
            if l.to_ascii_uppercase() == sys_letter {
                system_drive_free_pct = free_pct;
            }
            let free_gb = (*free as f64) / 1_073_741_824.0;
            let tot_gb = (*tot as f64) / 1_073_741_824.0;
            volumes.push(VolumeSpaceInfo {
                letter: format!("{l}:"),
                file_system: fs_name.clone(),
                free_gb: (free_gb * 10.0).round() / 10.0,
                total_gb: (tot_gb * 10.0).round() / 10.0,
                free_pct,
            });
            fmt_spec_storage_entry(lang, *l, free_gb, tot_gb)
        })
        .collect();
    let storage_line = if storage_parts.is_empty() {
        s.spec_storage_na.to_string()
    } else {
        storage_parts.join(" · ")
    };

    let reboot_diag = detect_pending_reboot_diagnostics();
    let reboot_reasons: Vec<String> = reboot_diag
        .real_reasons
        .iter()
        .map(|&r| pending_reboot_reason_label(lang, r).to_string())
        .collect();
    let secure_boot = reg_read_dword(
        HKEY_LOCAL_MACHINE,
        "SYSTEM\\CurrentControlSet\\Control\\SecureBoot\\State",
        "UEFISecureBootEnabled",
    );
    let firmware_reboot_line = fmt_spec_firmware_reboot(lang, secure_boot, &reboot_reasons);
    let minidumps = inspect_minidumps();
    let event_log_7d = query_event_log_7d();
    let firewall_service_ok = query_firewall_service_running();
    let smart_line = smart_summary
        .map(str::to_string)
        .unwrap_or_else(|| s.spec_smart_unavailable.to_string());

    SystemSpecs {
        os_line,
        cpu_line,
        gpu_line,
        ram_mobo_line,
        storage_line,
        firmware_reboot_line,
        smart_line,
        real_pending_reboot_enums: reboot_diag.real_reasons,
        pending_reboot_reasons: reboot_reasons,
        informational_pending_file_renames_count: reboot_diag
            .informational_pending_file_renames_count,
        minidumps,
        event_log_7d,
        firewall_service_ok,
        volumes,
        system_drive_free_pct,
    }
}

/// Actualiza en vivo el sufijo `| Temp: ...` de `cpu_line`, `gpu_line` y `ram_mobo_line`
/// para que el panel «Especificaciones del sistema» nunca muestre temperaturas desfasadas.
pub fn refresh_specs_thermal_lines(
    specs: &mut SystemSpecs,
    thermal: &SpecsThermalContext,
    lang: Language,
) {
    let nd = tr(lang).nd;
    replace_thermal_suffix(
        &mut specs.cpu_line,
        thermal.cpu_temp_c,
        None,
        thermal.cpu_temp_source.as_deref(),
        &[],
        nd,
    );
    replace_thermal_suffix(
        &mut specs.gpu_line,
        thermal.gpu_temp_c,
        None,
        thermal.gpu_temp_source.as_deref(),
        &[],
        nd,
    );
    replace_thermal_suffix(
        &mut specs.ram_mobo_line,
        thermal.ram_temp_avg_c,
        thermal.ram_temp_max_dimm,
        thermal.ram_temp_source.as_deref(),
        &thermal.ram_dimms_temp_c,
        nd,
    );
}

fn replace_thermal_suffix(
    line: &mut String,
    temp_c: Option<i32>,
    max_dimm_1based: Option<u8>,
    source: Option<&str>,
    dimms: &[i32],
    nd_label: &str,
) {
    if let Some(idx) = line.find(" | Temp:") {
        line.truncate(idx);
        append_thermal_suffix(line, temp_c, max_dimm_1based, source, dimms, nd_label);
    }
}

fn append_thermal_suffix(
    line: &mut String,
    temp_c: Option<i32>,
    max_dimm_1based: Option<u8>,
    source: Option<&str>,
    dimms: &[i32],
    nd_label: &str,
) {
    match (temp_c, source) {
        (Some(c), Some(src)) => {
            if dimms.len() > 1 {
                let list: Vec<String> = dimms
                    .iter()
                    .enumerate()
                    .map(|(i, d)| format!("D{}:{d}°", i + 1))
                    .collect();
                if let Some(d_idx) = max_dimm_1based {
                    line.push_str(&format!(
                        " | Temp: {c} °C (DIMM {d_idx} · {}) [{src}]",
                        list.join(" ")
                    ));
                } else {
                    line.push_str(&format!(
                        " | Temp: {c} °C ({}) [{src}]",
                        list.join(" ")
                    ));
                }
            } else if let Some(d_idx) = max_dimm_1based {
                line.push_str(&format!(" | Temp: {c} °C (DIMM {d_idx}) [{src}]"));
            } else {
                line.push_str(&format!(" | Temp: {c} °C [{src}]"));
            }
        }
        (Some(c), None) => {
            if let Some(d_idx) = max_dimm_1based {
                line.push_str(&format!(" | Temp: {c} °C (DIMM {d_idx})"));
            } else {
                line.push_str(&format!(" | Temp: {c} °C"));
            }
        }
        (None, _) => {
            line.push_str(&format!(" | Temp: {nd_label}"));
        }
    }
}

fn query_gpu_driver_version(gpu_name: &str) -> Option<String> {
    let base = "SYSTEM\\CurrentControlSet\\Control\\Class\\{4d36e968-e325-11ce-bfc1-08002be10318}";
    let subkeys = reg_enum_subkeys(HKEY_LOCAL_MACHINE, base);
    let target_lower = gpu_name.to_ascii_lowercase();
    let mut fallback = None;

    for sub in subkeys {
        if sub.len() != 4 || !sub.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let full = format!("{base}\\{sub}");
        let desc = reg_read_sz(HKEY_LOCAL_MACHINE, &full, "DriverDesc").unwrap_or_default();
        let Some(ver) = reg_read_sz(HKEY_LOCAL_MACHINE, &full, "DriverVersion") else {
            continue;
        };
        let formatted = format_nvidia_or_raw_driver(&desc, &ver);
        if !target_lower.is_empty() && desc.to_ascii_lowercase().contains(&target_lower) {
            return Some(formatted);
        }
        if fallback.is_none() {
            fallback = Some(formatted);
        }
    }
    fallback
}

fn format_nvidia_or_raw_driver(desc: &str, raw_ver: &str) -> String {
    if desc.to_ascii_lowercase().contains("nvidia") {
        let digits: String = raw_ver.chars().filter(|c| c.is_ascii_digit()).collect();
        if digits.len() >= 5 {
            let tail = &digits[digits.len() - 5..];
            return format!("{}.{}", &tail[0..3], &tail[3..5]);
        }
    }
    raw_ver.to_string()
}

struct RegKeyGuard(HKEY);

impl RegKeyGuard {
    fn open(root: HKEY, subkey: &str) -> Option<Self> {
        let sub_w: Vec<u16> = format!("{subkey}\0").encode_utf16().collect();
        let mut hkey = HKEY::default();
        if unsafe { RegOpenKeyExW(root, PCWSTR(sub_w.as_ptr()), 0, KEY_READ, &mut hkey) }.is_ok() {
            Some(Self(hkey))
        } else {
            None
        }
    }

    fn read_dword(&self, name: &str) -> Option<u32> {
        let name_w: Vec<u16> = format!("{name}\0").encode_utf16().collect();
        let mut val = 0u32;
        let mut len = std::mem::size_of::<u32>() as u32;
        let mut ty = REG_VALUE_TYPE::default();
        let res = unsafe {
            RegQueryValueExW(
                self.0,
                PCWSTR(name_w.as_ptr()),
                None,
                Some(&mut ty),
                Some(&mut val as *mut u32 as *mut u8),
                Some(&mut len),
            )
        };
        if res.is_ok() && ty == REG_DWORD {
            Some(val)
        } else {
            None
        }
    }

    fn read_sz(&self, name: &str) -> Option<String> {
        let name_w: Vec<u16> = format!("{name}\0").encode_utf16().collect();
        let mut len = 0u32;
        let mut ty = REG_VALUE_TYPE::default();
        let probe = unsafe {
            RegQueryValueExW(
                self.0,
                PCWSTR(name_w.as_ptr()),
                None,
                Some(&mut ty),
                None,
                Some(&mut len),
            )
        };
        if probe.is_err() || len == 0 || ty != REG_SZ {
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        let res = unsafe {
            RegQueryValueExW(
                self.0,
                PCWSTR(name_w.as_ptr()),
                None,
                Some(&mut ty),
                Some(buf.as_mut_ptr()),
                Some(&mut len),
            )
        };
        if res.is_err() {
            return None;
        }
        let u16s: Vec<u16> = buf
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .collect();
        let end = u16s.iter().position(|&c| c == 0).unwrap_or(u16s.len());
        Some(String::from_utf16_lossy(&u16s[..end]).trim().to_string())
    }
}

impl Drop for RegKeyGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

pub fn reg_key_exists(root: HKEY, subkey: &str) -> bool {
    RegKeyGuard::open(root, subkey).is_some()
}

pub fn reg_read_dword(root: HKEY, subkey: &str, name: &str) -> Option<u32> {
    RegKeyGuard::open(root, subkey)?.read_dword(name)
}

pub fn reg_read_sz(root: HKEY, subkey: &str, name: &str) -> Option<String> {
    RegKeyGuard::open(root, subkey)?.read_sz(name)
}

pub fn reg_read_multi_sz(root: HKEY, subkey: &str, name: &str) -> Option<Vec<String>> {
    let sub_w: Vec<u16> = format!("{subkey}\0").encode_utf16().collect();
    let name_w: Vec<u16> = format!("{name}\0").encode_utf16().collect();
    let mut hkey = HKEY::default();
    if unsafe { RegOpenKeyExW(root, PCWSTR(sub_w.as_ptr()), 0, KEY_READ, &mut hkey) }.is_err() {
        return None;
    }

    let mut len = 0u32;
    let mut ty = REG_VALUE_TYPE::default();
    let probe = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut ty),
            None,
            Some(&mut len),
        )
    };
    if probe.is_err() || len < 4 || ty != REG_MULTI_SZ {
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        return None;
    }

    let mut buf = vec![0u8; len as usize];
    let res = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr()),
            Some(&mut len),
        )
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if res.is_err() {
        return None;
    }
    let u16s: Vec<u16> = buf
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_le_bytes(c))
        .collect();
    let items: Vec<String> = u16s
        .split(|&c| c == 0)
        .filter(|s| !s.is_empty())
        .map(String::from_utf16_lossy)
        .collect();
    Some(items)
}

fn reg_enum_subkeys(root: HKEY, subkey: &str) -> Vec<String> {
    let sub_w: Vec<u16> = format!("{subkey}\0").encode_utf16().collect();
    let mut hkey = HKEY::default();
    if unsafe { RegOpenKeyExW(root, PCWSTR(sub_w.as_ptr()), 0, KEY_READ, &mut hkey) }.is_err() {
        return Vec::new();
    }
    let mut result = Vec::new();
    let mut idx = 0u32;
    loop {
        let mut name_buf = [0u16; 256];
        let mut name_len = name_buf.len() as u32;
        let res = unsafe {
            RegEnumKeyExW(
                hkey,
                idx,
                windows::core::PWSTR(name_buf.as_mut_ptr()),
                &mut name_len,
                None,
                windows::core::PWSTR::null(),
                None,
                None,
            )
        };
        if res.is_err() {
            break;
        }
        result.push(String::from_utf16_lossy(&name_buf[..name_len as usize]));
        idx += 1;
    }
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_cpu_processor_name_strings() {
        assert_eq!(
            clean_cpu_model_name("Intel(R) Core(TM) i7-9700K CPU @ 3.60GHz"),
            "Intel Core i7-9700K"
        );
        assert_eq!(
            clean_cpu_model_name("AMD Ryzen(TM) 9   7950X3D   16-Core Processor  "),
            "AMD Ryzen 9 7950X3D 16-Core Processor"
        );
        assert_eq!(clean_cpu_model_name("   "), "CPU x64");
    }

    #[test]
    fn classifies_minidump_ages_strictly_at_48h_and_7d_boundaries() {
        let old_only = classify_minidump_ages(&[12.4, 45.0]);
        assert_eq!(old_only.total, 2);
        assert_eq!(old_only.recent_48h, 0);
        assert_eq!(old_only.recent_7d, 0);
        assert_eq!(old_only.latest_age_days, Some(12.4));

        // 2.15 d (> 48 h, <= 7 d): cuenta en recent_7d pero NO en recent_48h
        let isolated_over_48h = classify_minidump_ages(&[2.15]);
        assert_eq!(isolated_over_48h.total, 1);
        assert_eq!(isolated_over_48h.recent_48h, 0);
        assert_eq!(isolated_over_48h.recent_7d, 1);
        assert_eq!(isolated_over_48h.latest_age_days, Some(2.2));

        let mixed = classify_minidump_ages(&[0.5, 2.0, 2.15, 7.0, 9.5]);
        assert_eq!(mixed.total, 5);
        assert_eq!(mixed.recent_48h, 2);
        assert_eq!(mixed.recent_7d, 4);
        assert_eq!(mixed.latest_age_days, Some(0.5));

        let empty = classify_minidump_ages(&[]);
        assert_eq!(empty.total, 0);
        assert_eq!(empty.recent_48h, 0);
        assert_eq!(empty.recent_7d, 0);
        assert_eq!(empty.latest_age_days, None);
    }

    #[test]
    fn formats_top_event_source_deterministically() {
        let mut counts = HashMap::new();
        counts.insert(("Microsoft-Windows-Kernel-Power".to_string(), 41u16), 11u32);
        counts.insert(("Microsoft-Windows-Eventlog".to_string(), 6008u16), 2u32);
        assert_eq!(
            format_top_event_source(&counts).as_deref(),
            Some("Kernel-Power (41) x11")
        );
        let empty: HashMap<(String, u16), u32> = HashMap::new();
        assert_eq!(format_top_event_source(&empty), None);
    }

    #[test]
    fn gpu_engine_aggregation_sums_same_engine_filters_luid_and_clamps() {
        let samples = [
            (
                "pid_100_luid_0x00000000_0x00012a45_phys_0_eng_0_engtype_3D",
                32.5,
            ),
            (
                "pid_200_luid_0x00000000_0x00012a45_phys_0_eng_0_engtype_3D",
                14.0,
            ),
            (
                "pid_300_luid_0x00000000_0x00012a45_phys_0_eng_2_engtype_VideoDecode",
                22.0,
            ),
            (
                "pid_400_luid_0x00000000_0x00099999_phys_0_eng_0_engtype_3D",
                88.0,
            ),
            (
                "pid_500_luid_0x00000000_0x00012a45_phys_0_eng_1_engtype_Copy",
                f64::NAN,
            ),
            (
                "pid_600_luid_0x00000000_0x00012a45_phys_0_eng_1_engtype_Copy",
                -5.0,
            ),
        ];
        let pct = aggregate_gpu_engine_utilization(&samples, Some((0, 0x0001_2A45)));
        assert!((pct - 46.5).abs() < 0.01, "Expected 46.5%, got {pct}");

        let overloaded = [
            (
                "pid_1_luid_0x00000000_0x00012a45_phys_0_eng_0_engtype_3D",
                70.0,
            ),
            (
                "pid_2_luid_0x00000000_0x00012a45_phys_0_eng_0_engtype_3D",
                65.0,
            ),
        ];
        assert_eq!(
            aggregate_gpu_engine_utilization(&overloaded, Some((0, 0x0001_2A45))),
            100.0
        );

        let idle = [(
            "pid_1_luid_0x00000000_0x00012a45_phys_0_eng_0_engtype_3D",
            0.25,
        )];
        assert_eq!(
            aggregate_gpu_engine_utilization(&idle, Some((0, 0x0001_2A45))),
            0.0
        );

        let fallback = aggregate_gpu_engine_utilization(&samples, Some((0, 0x0000_0001)));
        assert!((fallback - 88.0).abs() < 0.01);
    }
}
