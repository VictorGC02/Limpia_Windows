pub mod gpu_temp;
pub mod nvme;
pub mod pawnio;
pub mod telemetry;

pub use nvme::{
    format_disk_card_label, scan_all_disks_smart_localized, select_primary_ssd, DiskSmartSummary,
};
pub use pawnio::{
    install_pawnio_official, is_pawnio_installed, is_pawnio_simulated_absent,
    should_show_pawnio_prompt, PawnIoInstallOutcome,
};
pub use telemetry::{
    collect_system_specs_localized, is_windows_dark_theme, LiveTelemetry, PendingRebootReason,
    SpecsThermalContext, SystemSpecs, TelemetrySampler, VolumeSpaceInfo,
};
