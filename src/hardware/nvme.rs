use serde::Serialize;
use std::ffi::c_void;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;

use crate::i18n::{
    fmt_nvme_summary_line, fmt_nvme_unavailable_line, nvme_bus_label, nvme_no_reference, tr,
    Language,
};

const GENERIC_READ_ACCESS: u32 = 0x8000_0000;
const GENERIC_WRITE_ACCESS: u32 = 0x4000_0000;
const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
const IOCTL_DISK_GET_LENGTH_INFO: u32 = 0x0007_405C;

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct NvmeSmartData {
    pub critical_warning: u8,
    pub temperature_c: i32,
    pub available_spare: u8,
    pub available_spare_threshold: u8,
    pub percentage_used: u8,
    pub health_percent: u8,
    pub data_units_read: u64,
    pub data_units_written: u64,
    pub bytes_read: f64,
    pub bytes_written: f64,
    pub power_cycles: u64,
    pub power_on_hours: u64,
    pub unsafe_shutdowns: u64,
    pub media_errors: u64,
    pub error_info_log_entries: u64,
    pub source_method: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TbwReference {
    pub has_reference: bool,
    pub rated_tbw: Option<f64>,
    pub reference_text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiskSmartSummary {
    pub drive_number: u32,
    pub model: String,
    pub bus_type: String,
    pub capacity_bytes: u64,
    pub health_pct: Option<u8>,
    pub wear_pct: Option<u8>,
    pub temp_c: Option<i32>,
    pub available_spare: Option<u8>,
    pub critical_warning: u8,
    pub power_on_hours: Option<u64>,
    pub media_errors: u64,
    pub bytes_written: Option<f64>,
    pub source_method: Option<String>,
    pub tbw_ref: TbwReference,
    pub summary_line: String,
}

/// Parsea el bloque estándar de 512 bytes del NVMe SMART / Health Information Log Page (`0x02`).
/// Paridad exacta bit a bit con CrystalDiskInfo: `Salud = 100 - PercentageUsed`.
pub fn parse_health_log_bytes(raw: &[u8]) -> Option<NvmeSmartData> {
    if raw.len() < 192 {
        return None;
    }
    let critical_warning = raw[0];
    let temp_k = u16::from_le_bytes([raw[1], raw[2]]);
    let available_spare = raw[3];
    let available_spare_threshold = raw[4];
    let percentage_used = raw[5];

    let read_u64 = |off: usize| -> u64 {
        u64::from_le_bytes([
            raw[off],
            raw[off + 1],
            raw[off + 2],
            raw[off + 3],
            raw[off + 4],
            raw[off + 5],
            raw[off + 6],
            raw[off + 7],
        ])
    };

    let data_units_read = read_u64(32);
    let data_units_written = read_u64(48);
    let power_cycles = read_u64(112);
    let power_on_hours = read_u64(128);
    let unsafe_shutdowns = read_u64(144);
    let media_errors = read_u64(160);
    let error_info_log_entries = read_u64(176);

    let looks_valid = (200..=450).contains(&temp_k)
        || available_spare > 0
        || power_on_hours > 0
        || data_units_written > 0
        || data_units_read > 0;
    if !looks_valid {
        return None;
    }

    let temperature_c = if (200..=450).contains(&temp_k) {
        i32::from(temp_k) - 273
    } else {
        -1
    };
    let health_percent = 100u8.saturating_sub(percentage_used);

    Some(NvmeSmartData {
        critical_warning,
        temperature_c,
        available_spare,
        available_spare_threshold,
        percentage_used,
        health_percent,
        data_units_read,
        data_units_written,
        bytes_read: (data_units_read as f64) * 512_000.0,
        bytes_written: (data_units_written as f64) * 512_000.0,
        power_cycles,
        power_on_hours,
        unsafe_shutdowns,
        media_errors,
        error_info_log_entries,
        source_method: "NVMe Log Page 0x02".to_string(),
    })
}

pub fn get_ssd_tbw_reference(model: &str, size_bytes: u64, lang: Language) -> TbwReference {
    let upper = model.to_ascii_uppercase();
    if upper.contains("990 PRO") || upper.contains("990PRO") {
        let size_f = size_bytes as f64;
        if (900_000_000_000.0..=1_150_000_000_000.0).contains(&size_f) {
            return TbwReference {
                has_reference: true,
                rated_tbw: Some(600.0),
                reference_text: "Samsung 990 PRO 1 TB (600 TBW)".to_string(),
            };
        } else if (1_800_000_000_000.0..=2_300_000_000_000.0).contains(&size_f) {
            return TbwReference {
                has_reference: true,
                rated_tbw: Some(1200.0),
                reference_text: "Samsung 990 PRO 2 TB (1200 TBW)".to_string(),
            };
        } else if (3_600_000_000_000.0..=4_500_000_000_000.0).contains(&size_f) {
            return TbwReference {
                has_reference: true,
                rated_tbw: Some(2400.0),
                reference_text: "Samsung 990 PRO 4 TB (2400 TBW)".to_string(),
            };
        }
    }
    TbwReference {
        has_reference: false,
        rated_tbw: None,
        reference_text: nvme_no_reference(lang).to_string(),
    }
}

pub fn format_disk_card_label(model: &str, capacity_bytes: u64, fallback: &str) -> String {
    let clean = model.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() {
        return fallback.to_string();
    }
    if capacity_bytes == 0 {
        return clean;
    }
    let cap = format_capacity_decimal(capacity_bytes, Language::Es);
    let cap_compact = cap.replace(' ', "");
    let upper = clean.to_ascii_uppercase();
    if upper.contains(&cap.to_ascii_uppercase())
        || upper.contains(&cap_compact.to_ascii_uppercase())
    {
        clean
    } else {
        format!("{clean} {cap}")
    }
}

pub fn format_capacity_decimal(bytes: u64, lang: Language) -> String {
    if bytes == 0 {
        return tr(lang).nd.to_string();
    }
    let tb = (bytes as f64) / 1_000_000_000_000.0;
    if tb >= 0.95 {
        let rounded = tb.round();
        if (tb - rounded).abs() <= 0.08 {
            format!("{} TB", rounded as u64)
        } else {
            format!("{tb:.2} TB")
        }
    } else {
        let gb = (bytes as f64) / 1_000_000_000.0;
        format!("{} GB", gb.round() as u64)
    }
}

pub fn format_tbw_decimal(bytes: f64) -> String {
    let tb = bytes / 1_000_000_000_000.0;
    if tb >= 1.0 {
        format!("{tb:.2} TB")
    } else {
        let gb = bytes / 1_000_000_000.0;
        format!("{gb:.1} GB")
    }
}

fn open_physical_drive(drive_num: u32) -> Option<HANDLE> {
    let wide: Vec<u16> = format!("\\\\.\\PhysicalDrive{drive_num}\0")
        .encode_utf16()
        .collect();
    let access_modes = [
        GENERIC_READ_ACCESS | GENERIC_WRITE_ACCESS,
        GENERIC_READ_ACCESS,
        0,
    ];
    for access in access_modes {
        let h = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        };
        if let Ok(handle) = h {
            if handle != INVALID_HANDLE_VALUE && !handle.0.is_null() {
                return Some(handle);
            }
        }
    }
    None
}

fn query_device_descriptor(handle: HANDLE, lang: Language) -> (String, String) {
    let mut query = [0u8; 12];
    query[0..4].copy_from_slice(&0i32.to_le_bytes());
    query[4..8].copy_from_slice(&0i32.to_le_bytes());

    let mut out = vec![0u8; 1024];
    let mut returned = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            handle,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some(query.as_ptr() as *const c_void),
            query.len() as u32,
            Some(out.as_mut_ptr() as *mut c_void),
            out.len() as u32,
            Some(&mut returned),
            None,
        )
    };
    if ok.is_err() || (returned as usize) < 36 {
        return (String::new(), nvme_bus_label(lang, 255).to_string());
    }

    let read_cstr = |off: usize| -> String {
        if off == 0 || off >= out.len() {
            return String::new();
        }
        let end = out[off..]
            .iter()
            .position(|&b| b == 0)
            .map(|p| off + p)
            .unwrap_or(out.len());
        String::from_utf8_lossy(&out[off..end]).trim().to_string()
    };

    let vendor_off = u32::from_le_bytes([out[12], out[13], out[14], out[15]]) as usize;
    let product_off = u32::from_le_bytes([out[16], out[17], out[18], out[19]]) as usize;
    let bus_type_raw = out[28];

    let vendor = read_cstr(vendor_off);
    let product = read_cstr(product_off);
    let model = if !vendor.is_empty()
        && !product
            .to_ascii_lowercase()
            .starts_with(&vendor.to_ascii_lowercase())
    {
        format!("{vendor} {product}").trim().to_string()
    } else {
        product
    };

    let bus_type = nvme_bus_label(lang, bus_type_raw).to_string();
    (model, bus_type)
}

fn query_disk_length(handle: HANDLE) -> u64 {
    let mut length_bytes = [0u8; 8];
    let mut returned = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            handle,
            IOCTL_DISK_GET_LENGTH_INFO,
            None,
            0,
            Some(length_bytes.as_mut_ptr() as *mut c_void),
            length_bytes.len() as u32,
            Some(&mut returned),
            None,
        )
    };
    if ok.is_ok() && returned >= 8 {
        u64::from_le_bytes(length_bytes)
    } else {
        0
    }
}

fn query_nvme_health_with_property(
    handle: HANDLE,
    property_id: i32,
    namespace_id: u32,
) -> Option<NvmeSmartData> {
    const QUERY_HEADER_SIZE: usize = 8;
    const PROTO_DATA_SIZE: usize = 40;
    const LOG_PAGE_LEN: usize = 512;

    let mut buf = vec![0u8; QUERY_HEADER_SIZE + PROTO_DATA_SIZE + LOG_PAGE_LEN];
    buf[0..4].copy_from_slice(&property_id.to_le_bytes());
    buf[4..8].copy_from_slice(&0i32.to_le_bytes());
    buf[8..12].copy_from_slice(&3u32.to_le_bytes());
    buf[12..16].copy_from_slice(&2u32.to_le_bytes());
    buf[16..20].copy_from_slice(&2u32.to_le_bytes());
    buf[20..24].copy_from_slice(&namespace_id.to_le_bytes());
    buf[24..28].copy_from_slice(&(PROTO_DATA_SIZE as u32).to_le_bytes());
    buf[28..32].copy_from_slice(&(LOG_PAGE_LEN as u32).to_le_bytes());

    let mut returned = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            handle,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some(buf.as_ptr() as *const c_void),
            buf.len() as u32,
            Some(buf.as_mut_ptr() as *mut c_void),
            buf.len() as u32,
            Some(&mut returned),
            None,
        )
    };
    if ok.is_err() || (returned as usize) < (QUERY_HEADER_SIZE + PROTO_DATA_SIZE + 192) {
        return None;
    }

    let out_offset = u32::from_le_bytes([buf[24], buf[25], buf[26], buf[27]]) as usize;
    let out_len = u32::from_le_bytes([buf[28], buf[29], buf[30], buf[31]]) as usize;
    let payload_start = QUERY_HEADER_SIZE + out_offset;
    if out_offset < PROTO_DATA_SIZE || out_len < 192 || payload_start + 192 > buf.len() {
        return None;
    }
    let slice_len = out_len.min(buf.len() - payload_start);
    let mut parsed = parse_health_log_bytes(&buf[payload_start..payload_start + slice_len])?;
    parsed.source_method = format!("NVMe Log 0x02 (Prop {property_id})");
    Some(parsed)
}

pub fn build_summary_from_nvme(
    drive_number: u32,
    model: String,
    bus_type: String,
    capacity_bytes: u64,
    nvme: Option<NvmeSmartData>,
    lang: Language,
) -> DiskSmartSummary {
    let display_model = if model.is_empty() {
        format!("PhysicalDrive{drive_number}")
    } else {
        model
    };
    let cap_str = format_capacity_decimal(capacity_bytes, lang);
    let tbw_ref = get_ssd_tbw_reference(&display_model, capacity_bytes, lang);

    if let Some(n) = nvme {
        let tbw_disp = format_tbw_decimal(n.bytes_written);
        let gib = (n.bytes_written / 1_073_741_824.0).floor() as u64;
        let temp_str = if n.temperature_c > 0 {
            format!("{} °C", n.temperature_c)
        } else {
            tr(lang).nd.to_string()
        };
        let summary_line = fmt_nvme_summary_line(
            lang,
            &display_model,
            &cap_str,
            &bus_type,
            n.health_percent,
            &n.source_method,
            n.percentage_used,
            n.available_spare,
            &tbw_disp,
            gib,
            tbw_ref.rated_tbw,
            n.bytes_written,
            &temp_str,
            n.power_on_hours,
            n.media_errors,
            n.error_info_log_entries,
        );
        DiskSmartSummary {
            drive_number,
            model: display_model,
            bus_type,
            capacity_bytes,
            health_pct: Some(n.health_percent),
            wear_pct: Some(n.percentage_used),
            temp_c: if n.temperature_c > 0 {
                Some(n.temperature_c)
            } else {
                None
            },
            available_spare: Some(n.available_spare),
            critical_warning: n.critical_warning,
            power_on_hours: Some(n.power_on_hours),
            media_errors: n.media_errors,
            bytes_written: Some(n.bytes_written),
            source_method: Some(n.source_method),
            tbw_ref,
            summary_line,
        }
    } else {
        let summary_line = fmt_nvme_unavailable_line(
            lang,
            &display_model,
            &cap_str,
            &bus_type,
            &tbw_ref.reference_text,
        );
        DiskSmartSummary {
            drive_number,
            model: display_model,
            bus_type,
            capacity_bytes,
            health_pct: None,
            wear_pct: None,
            temp_c: None,
            available_spare: None,
            critical_warning: 0,
            power_on_hours: None,
            media_errors: 0,
            bytes_written: None,
            source_method: None,
            tbw_ref,
            summary_line,
        }
    }
}

pub fn read_physical_drive_smart_localized(
    drive_num: u32,
    lang: Language,
) -> Option<DiskSmartSummary> {
    let handle = open_physical_drive(drive_num)?;
    let (model, bus_type) = query_device_descriptor(handle, lang);
    let capacity_bytes = query_disk_length(handle);

    let mut nvme_data = None;
    for prop_id in [49i32, 50i32] {
        for nsid in [0u32, 0xFFFF_FFFFu32] {
            if let Some(res) = query_nvme_health_with_property(handle, prop_id, nsid) {
                nvme_data = Some(res);
                break;
            }
        }
        if nvme_data.is_some() {
            break;
        }
    }

    unsafe {
        let _ = CloseHandle(handle);
    }

    if model.is_empty() && capacity_bytes == 0 && nvme_data.is_none() {
        return None;
    }
    Some(build_summary_from_nvme(
        drive_num,
        model,
        bus_type,
        capacity_bytes,
        nvme_data,
        lang,
    ))
}

pub fn scan_all_disks_smart_localized(lang: Language) -> Vec<DiskSmartSummary> {
    let mut out = Vec::new();
    for drive_num in 0..8 {
        if let Some(d) = read_physical_drive_smart_localized(drive_num, lang) {
            out.push(d);
        }
    }
    out
}

pub fn select_primary_ssd(disks: &[DiskSmartSummary]) -> Option<DiskSmartSummary> {
    disks
        .iter()
        .find(|d| d.health_pct.is_some() && d.bus_type == "NVMe")
        .or_else(|| disks.iter().find(|d| d.health_pct.is_some()))
        .or_else(|| disks.first())
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crystal_disk_info_990pro_4tb_buffer() -> Vec<u8> {
        let mut buf = vec![0u8; 512];
        buf[0] = 0x00;
        buf[1..3].copy_from_slice(&0x013Bu16.to_le_bytes());
        buf[3] = 0x64;
        buf[4] = 0x0A;
        buf[5] = 0x01;
        buf[32..40].copy_from_slice(&0x1646_AE6Cu64.to_le_bytes());
        buf[48..56].copy_from_slice(&0x07E6_73BAu64.to_le_bytes());
        buf[112..120].copy_from_slice(&0x0719u64.to_le_bytes());
        buf[128..136].copy_from_slice(&0x0A7Fu64.to_le_bytes());
        buf[144..152].copy_from_slice(&0x02E0u64.to_le_bytes());
        buf[160..168].copy_from_slice(&0u64.to_le_bytes());
        buf
    }

    #[test]
    fn nvme_smart_matches_crystaldiskinfo_and_localizes_es_and_en() {
        let raw = crystal_disk_info_990pro_4tb_buffer();
        let parsed = parse_health_log_bytes(&raw).expect("Debe parsear buffer NVMe válido");

        assert_eq!(parsed.critical_warning, 0);
        assert_eq!(parsed.temperature_c, 42);
        assert_eq!(parsed.available_spare, 100);
        assert_eq!(parsed.available_spare_threshold, 10);
        assert_eq!(parsed.percentage_used, 1);
        assert_eq!(parsed.health_percent, 99);
        assert_eq!(parsed.power_cycles, 1817);
        assert_eq!(parsed.power_on_hours, 2687);
        assert_eq!(parsed.unsafe_shutdowns, 736);
        assert_eq!(parsed.media_errors, 0);

        let written_gib = (parsed.bytes_written / 1_073_741_824.0).floor() as u64;
        let read_gib = (parsed.bytes_read / 1_073_741_824.0).floor() as u64;
        assert_eq!(written_gib, 63_201);
        assert_eq!(read_gib, 178_208);

        let summary_es = build_summary_from_nvme(
            0,
            "Samsung SSD 990 PRO 4TB".to_string(),
            "NVMe".to_string(),
            4_000_787_030_016,
            Some(parsed.clone()),
            Language::Es,
        );
        assert_eq!(summary_es.health_pct, Some(99));
        assert_eq!(summary_es.tbw_ref.rated_tbw, Some(2400.0));
        assert!(summary_es.summary_line.contains("Salud: 99%"));
        assert!(summary_es.summary_line.contains("Desgaste: 1%"));
        assert!(!summary_es.summary_line.contains("Wear:"));
        assert!(summary_es.summary_line.contains("63201 GiB"));

        let summary_en = build_summary_from_nvme(
            0,
            "Samsung SSD 990 PRO 4TB".to_string(),
            "NVMe".to_string(),
            4_000_787_030_016,
            Some(parsed),
            Language::En,
        );
        assert!(summary_en.summary_line.contains("Health: 99%"));
        assert!(summary_en.summary_line.contains("Wear: 1%"));
        assert!(!summary_en.summary_line.contains("Salud:"));
    }

    #[test]
    fn tbw_reference_scales_by_capacity_and_unknown_degrades() {
        assert_eq!(
            get_ssd_tbw_reference("Samsung SSD 990 PRO 1TB", 1_000_204_886_016, Language::Es)
                .rated_tbw,
            Some(600.0)
        );
        assert_eq!(
            get_ssd_tbw_reference("Samsung SSD 990 PRO 2TB", 2_000_398_934_016, Language::En)
                .rated_tbw,
            Some(1200.0)
        );
        let unknown_es = get_ssd_tbw_reference("Generic NVMe SSD", 2_000_398_934_016, Language::Es);
        assert!(!unknown_es.has_reference);
        assert_eq!(unknown_es.reference_text, "Sin referencia");
        let unknown_en = get_ssd_tbw_reference("Generic NVMe SSD", 2_000_398_934_016, Language::En);
        assert_eq!(unknown_en.reference_text, "No reference");

        assert!(parse_health_log_bytes(&[0u8; 64]).is_none());
        let no_nvme = build_summary_from_nvme(
            1,
            "Crucial MX500".to_string(),
            "SATA".to_string(),
            1_000_204_886_016,
            None,
            Language::Es,
        );
        assert_eq!(no_nvme.health_pct, None);
        assert!(no_nvme.summary_line.contains("N/D"));

        assert_eq!(
            format_disk_card_label("Samsung SSD 990 PRO 4TB", 4_000_787_030_016, "Disco"),
            "Samsung SSD 990 PRO 4TB"
        );
        assert_eq!(
            format_disk_card_label("WD_BLACK SN850X", 2_000_398_934_016, "Disco"),
            "WD_BLACK SN850X 2 TB"
        );
        assert_eq!(
            format_disk_card_label("   ", 0, "Disco del sistema"),
            "Disco del sistema"
        );
    }
}
