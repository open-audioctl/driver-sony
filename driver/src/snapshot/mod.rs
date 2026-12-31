//! Pure builders converting `open-audioctl-sony` protocol readings directly into `v1.0`
//! contract snapshots (`DeviceSnapshot`, `SectionSnapshot`, `Metric`, `Control`, `Notice`).

mod device;
mod eq;
mod firmware;
mod noise;
mod overview;
mod speech;

pub use device::{build_power_section, build_sound_section};
pub use eq::build_eq_section;
pub use firmware::{SONY_RELEASE_NOTES_URL, build_firmware_section};
pub use noise::{
    build_ambient_level_control, build_mode_control, build_noise_section, build_voice_focus_control,
};
pub use overview::{
    MetricFreshness, build_battery_metrics, build_battery_metrics_with_freshness,
    build_firmware_active_overview, build_firmware_busy_section, build_overview,
    build_overview_notices,
};
pub use speech::{build_controls_section, build_voice_section};
