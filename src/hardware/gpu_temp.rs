use std::ffi::c_void;
use std::path::PathBuf;
use windows::core::{PCSTR, PCWSTR};
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

/// Lectura térmica instantánea de GPU con su origen verificado (`NVML`, `ADL`).
#[derive(Debug, Clone)]
pub struct GpuThermalReading {
    pub temp_c: i32,
    pub source: &'static str,
}

type FnNvmlInitV2 = unsafe extern "system" fn() -> i32;
type FnNvmlShutdown = unsafe extern "system" fn() -> i32;
type FnNvmlDeviceGetHandleByIndexV2 = unsafe extern "system" fn(u32, *mut *mut c_void) -> i32;
type FnNvmlDeviceGetTemperature = unsafe extern "system" fn(*mut c_void, u32, *mut u32) -> i32;

const NVML_SUCCESS: i32 = 0;
const NVML_TEMPERATURE_GPU: u32 = 0;

struct NvmlSession {
    lib: HMODULE,
    device: *mut c_void,
    fn_get_temp: FnNvmlDeviceGetTemperature,
    fn_shutdown: FnNvmlShutdown,
}

// SAFETY: `NvmlSession` reside exclusivamente en el hilo de telemetría (no se comparte concurrentemente).
unsafe impl Send for NvmlSession {}

impl NvmlSession {
    fn open() -> Option<Self> {
        let mut candidates: Vec<PathBuf> = Vec::with_capacity(3);
        if let Ok(windir) = std::env::var("WINDIR") {
            candidates.push(PathBuf::from(windir).join("System32\\nvml.dll"));
        }
        candidates.push(PathBuf::from(
            "C:\\Program Files\\NVIDIA Corporation\\NVSMI\\nvml.dll",
        ));
        candidates.push(PathBuf::from("nvml.dll"));

        let mut loaded: Option<HMODULE> = None;
        for cand in &candidates {
            if cand.components().count() > 1 && !cand.is_file() {
                continue;
            }
            let wide: Vec<u16> = format!("{}\0", cand.to_string_lossy())
                .encode_utf16()
                .collect();
            if let Ok(h) = unsafe { LoadLibraryW(PCWSTR(wide.as_ptr())) } {
                if !h.is_invalid() && !h.0.is_null() {
                    loaded = Some(h);
                    break;
                }
            }
        }
        let lib = loaded?;

        let fn_init: FnNvmlInitV2 = unsafe {
            let p = GetProcAddress(lib, PCSTR(c"nvmlInit_v2".as_ptr().cast::<u8>()));
            match p {
                Some(f) => std::mem::transmute::<unsafe extern "system" fn() -> isize, FnNvmlInitV2>(f),
                None => {
                    let _ = FreeLibrary(lib);
                    return None;
                }
            }
        };
        let fn_shutdown: FnNvmlShutdown = unsafe {
            let p = GetProcAddress(lib, PCSTR(c"nvmlShutdown".as_ptr().cast::<u8>()));
            match p {
                Some(f) => {
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, FnNvmlShutdown>(f)
                }
                None => {
                    let _ = FreeLibrary(lib);
                    return None;
                }
            }
        };
        let fn_get_handle: FnNvmlDeviceGetHandleByIndexV2 = unsafe {
            let p = GetProcAddress(
                lib,
                PCSTR(c"nvmlDeviceGetHandleByIndex_v2".as_ptr().cast::<u8>()),
            );
            match p {
                Some(f) => std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    FnNvmlDeviceGetHandleByIndexV2,
                >(f),
                None => {
                    let _ = FreeLibrary(lib);
                    return None;
                }
            }
        };
        let fn_get_temp: FnNvmlDeviceGetTemperature = unsafe {
            let p = GetProcAddress(
                lib,
                PCSTR(c"nvmlDeviceGetTemperature".as_ptr().cast::<u8>()),
            );
            match p {
                Some(f) => std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    FnNvmlDeviceGetTemperature,
                >(f),
                None => {
                    let _ = FreeLibrary(lib);
                    return None;
                }
            }
        };

        if unsafe { fn_init() } != NVML_SUCCESS {
            unsafe {
                let _ = FreeLibrary(lib);
            }
            return None;
        }

        let mut device: *mut c_void = std::ptr::null_mut();
        if unsafe { fn_get_handle(0, &mut device) } != NVML_SUCCESS || device.is_null() {
            unsafe {
                let _ = fn_shutdown();
                let _ = FreeLibrary(lib);
            }
            return None;
        }

        Some(Self {
            lib,
            device,
            fn_get_temp,
            fn_shutdown,
        })
    }

    fn read_temp_c(&self) -> Option<i32> {
        let mut raw_temp = 0u32;
        let rc = unsafe { (self.fn_get_temp)(self.device, NVML_TEMPERATURE_GPU, &mut raw_temp) };
        if rc != NVML_SUCCESS {
            return None;
        }
        validate_gpu_temp_c(raw_temp as i32)
    }
}

impl Drop for NvmlSession {
    fn drop(&mut self) {
        unsafe {
            let _ = (self.fn_shutdown)();
            if !self.lib.is_invalid() && !self.lib.0.is_null() {
                let _ = FreeLibrary(self.lib);
            }
        }
    }
}

// ============================================================================
// Respaldo nativo AMD ADL (`atiadlxx.dll`) — carga dinámica RAII sin dependencias
// ============================================================================

type AdlContextHandle = *mut c_void;
type FnAdlMalloc = unsafe extern "C" fn(i32) -> *mut c_void;
type FnAdl2MainControlCreate =
    unsafe extern "C" fn(FnAdlMalloc, i32, *mut AdlContextHandle) -> i32;
type FnAdl2MainControlDestroy = unsafe extern "C" fn(AdlContextHandle) -> i32;
type FnAdl2AdapterNumberOfAdaptersGet = unsafe extern "C" fn(AdlContextHandle, *mut i32) -> i32;
type FnAdl2OverdriveNTempGet =
    unsafe extern "C" fn(AdlContextHandle, i32, i32, *mut i32) -> i32;

const ADL_OK: i32 = 0;
const ADL_ODN_TEMP_EDGE: i32 = 1;

unsafe extern "C" fn adl_malloc_callback(size: i32) -> *mut c_void {
    if size <= 0 {
        return std::ptr::null_mut();
    }
    let layout = match std::alloc::Layout::from_size_align(size as usize, 8) {
        Ok(l) => l,
        Err(_) => return std::ptr::null_mut(),
    };
    std::alloc::alloc_zeroed(layout) as *mut c_void
}

struct AdlSession {
    lib: HMODULE,
    ctx: AdlContextHandle,
    adapter_idx: i32,
    fn_odn_temp: FnAdl2OverdriveNTempGet,
    fn_destroy: FnAdl2MainControlDestroy,
}

unsafe impl Send for AdlSession {}

impl AdlSession {
    fn open() -> Option<Self> {
        let wide: Vec<u16> = "atiadlxx.dll\0".encode_utf16().collect();
        let lib = unsafe { LoadLibraryW(PCWSTR(wide.as_ptr())) }.ok()?;
        if lib.is_invalid() || lib.0.is_null() {
            return None;
        }

        let fn_create: FnAdl2MainControlCreate = unsafe {
            match GetProcAddress(
                lib,
                PCSTR(c"ADL2_Main_Control_Create".as_ptr().cast::<u8>()),
            ) {
                Some(f) => std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    FnAdl2MainControlCreate,
                >(f),
                None => {
                    let _ = FreeLibrary(lib);
                    return None;
                }
            }
        };
        let fn_destroy: FnAdl2MainControlDestroy = unsafe {
            match GetProcAddress(
                lib,
                PCSTR(c"ADL2_Main_Control_Destroy".as_ptr().cast::<u8>()),
            ) {
                Some(f) => std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    FnAdl2MainControlDestroy,
                >(f),
                None => {
                    let _ = FreeLibrary(lib);
                    return None;
                }
            }
        };
        let fn_count: FnAdl2AdapterNumberOfAdaptersGet = unsafe {
            match GetProcAddress(
                lib,
                PCSTR(c"ADL2_Adapter_NumberOfAdapters_Get".as_ptr().cast::<u8>()),
            ) {
                Some(f) => std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    FnAdl2AdapterNumberOfAdaptersGet,
                >(f),
                None => {
                    let _ = FreeLibrary(lib);
                    return None;
                }
            }
        };
        let fn_odn_temp: FnAdl2OverdriveNTempGet = unsafe {
            match GetProcAddress(
                lib,
                PCSTR(c"ADL2_OverdriveN_Temperature_Get".as_ptr().cast::<u8>()),
            ) {
                Some(f) => std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    FnAdl2OverdriveNTempGet,
                >(f),
                None => {
                    let _ = FreeLibrary(lib);
                    return None;
                }
            }
        };

        let mut ctx: AdlContextHandle = std::ptr::null_mut();
        if unsafe { fn_create(adl_malloc_callback, 1, &mut ctx) } != ADL_OK || ctx.is_null() {
            unsafe {
                let _ = FreeLibrary(lib);
            }
            return None;
        }

        let mut num_adapters = 0i32;
        if unsafe { fn_count(ctx, &mut num_adapters) } != ADL_OK || num_adapters <= 0 {
            unsafe {
                let _ = fn_destroy(ctx);
                let _ = FreeLibrary(lib);
            }
            return None;
        }

        // Localizar el primer adaptador que devuelva temperatura válida en miligrados
        let mut chosen_idx = None;
        for idx in 0..num_adapters.min(16) {
            let mut milli_c = 0i32;
            if unsafe { fn_odn_temp(ctx, idx, ADL_ODN_TEMP_EDGE, &mut milli_c) } == ADL_OK
                && validate_gpu_temp_c(milli_c / 1000).is_some()
            {
                chosen_idx = Some(idx);
                break;
            }
        }
        let Some(adapter_idx) = chosen_idx else {
            unsafe {
                let _ = fn_destroy(ctx);
                let _ = FreeLibrary(lib);
            }
            return None;
        };

        Some(Self {
            lib,
            ctx,
            adapter_idx,
            fn_odn_temp,
            fn_destroy,
        })
    }

    fn read_temp_c(&self) -> Option<i32> {
        let mut milli_c = 0i32;
        let rc = unsafe {
            (self.fn_odn_temp)(self.ctx, self.adapter_idx, ADL_ODN_TEMP_EDGE, &mut milli_c)
        };
        if rc != ADL_OK {
            return None;
        }
        validate_gpu_temp_c(milli_c / 1000)
    }
}

impl Drop for AdlSession {
    fn drop(&mut self) {
        unsafe {
            if !self.ctx.is_null() {
                let _ = (self.fn_destroy)(self.ctx);
            }
            if !self.lib.is_invalid() && !self.lib.0.is_null() {
                let _ = FreeLibrary(self.lib);
            }
        }
    }
}

enum GpuThermalBackend {
    Nvml(NvmlSession),
    Adl(AdlSession),
    Unavailable,
}

/// Lector nativo persistente y RAII de temperatura de GPU:
/// 1. `nvml.dll` (NVIDIA)
/// 2. `atiadlxx.dll` (AMD ADL)
/// 3. Degradación limpia a `None` (sin errores ni valores inventados).
pub struct GpuThermalReader {
    backend: GpuThermalBackend,
}

impl std::fmt::Debug for GpuThermalReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match &self.backend {
            GpuThermalBackend::Nvml(_) => "NVML",
            GpuThermalBackend::Adl(_) => "ADL",
            GpuThermalBackend::Unavailable => "Unavailable",
        };
        f.debug_struct("GpuThermalReader")
            .field("backend", &name)
            .finish()
    }
}

impl GpuThermalReader {
    pub fn open() -> Self {
        if let Some(nv) = NvmlSession::open() {
            return Self {
                backend: GpuThermalBackend::Nvml(nv),
            };
        }
        if let Some(adl) = AdlSession::open() {
            return Self {
                backend: GpuThermalBackend::Adl(adl),
            };
        }
        Self {
            backend: GpuThermalBackend::Unavailable,
        }
    }

    pub fn sample(&self) -> Option<GpuThermalReading> {
        match &self.backend {
            GpuThermalBackend::Nvml(nv) => nv.read_temp_c().map(|temp_c| GpuThermalReading {
                temp_c,
                source: "NVML",
            }),
            GpuThermalBackend::Adl(adl) => adl.read_temp_c().map(|temp_c| GpuThermalReading {
                temp_c,
                source: "ADL",
            }),
            GpuThermalBackend::Unavailable => None,
        }
    }
}

pub fn validate_gpu_temp_c(raw_c: i32) -> Option<i32> {
    if (5..=130).contains(&raw_c) {
        Some(raw_c)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_temp_validation_rejects_impossible_values() {
        assert_eq!(validate_gpu_temp_c(0), None);
        assert_eq!(validate_gpu_temp_c(-15), None);
        assert_eq!(validate_gpu_temp_c(180), None);
        assert_eq!(validate_gpu_temp_c(41), Some(41));
        assert_eq!(validate_gpu_temp_c(85), Some(85));
        assert_eq!(validate_gpu_temp_c(92), Some(92));
    }
}
