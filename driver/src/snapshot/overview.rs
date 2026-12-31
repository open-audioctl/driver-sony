//! Overview, battery metric strip, and firmware-active fallback snapshot builders.

use open_audioctl_contract::{
    ContractError, DeviceDescriptor, DeviceSnapshot, Metric, MetricKind, MetricState, Notice,
    NoticeAction, NoticeCategory, ResolvedCatalog, SectionDescriptor, SectionSnapshot, Severity,
};
use open_audioctl_driver_runtime::{FirmwareJobState, FirmwareProgressSnapshot};
use open_audioctl_sony::SonyUpdateCheck;
use open_audioctl_sony::protocol::ncasm::{LiveFullStatus, SonyAncMode};
use open_audioctl_sony::protocol::power::{BatteryReading, ChargingState};

use super::noise::{build_ambient_level_control, build_mode_control, build_voice_focus_control};
use crate::i18n;

/// Freshness classification for battery metrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetricFreshness {
    /// Reading was just observed over RFCOMM.
    Live,
    /// Reading is cached from before a background FOTA transfer took over RFCOMM.
    Cached,
}

/// Build the lightweight live read-only battery metric strip for `read_metrics` and `read_overview`.
///
/// # Errors
///
/// Returns [`ContractError`] if a translation key is missing.
pub fn build_battery_metrics(
    battery: Option<BatteryReading>,
    view: &ResolvedCatalog<'_>,
) -> Result<Vec<Metric>, ContractError> {
    build_battery_metrics_with_freshness(battery, MetricFreshness::Live, view)
}

/// Build the read-only battery metric strip with explicit [`MetricFreshness`].
///
/// # Errors
///
/// Returns [`ContractError`] if a translation key is missing.
pub fn build_battery_metrics_with_freshness(
    battery: Option<BatteryReading>,
    freshness: MetricFreshness,
    view: &ResolvedCatalog<'_>,
) -> Result<Vec<Metric>, ContractError> {
    let metric = match battery {
        Some(reading) => {
            let pct = reading.percent.min(100);
            let is_charging = reading.is_charging();
            let state = if freshness == MetricFreshness::Cached {
                MetricState::Cached
            } else if is_charging {
                MetricState::Charging
            } else if pct <= 20 {
                MetricState::Low
            } else {
                MetricState::Normal
            };
            let tooltip_key = match reading.charging_state() {
                ChargingState::Charging => "metric.battery.tooltip.charging",
                ChargingState::Charged => "metric.battery.tooltip.charged",
                ChargingState::NotCharging | ChargingState::Unknown => {
                    "metric.battery.tooltip.normal"
                }
            };
            let tooltip = i18n::tr(view, tooltip_key)?.replace("{percent}", &pct.to_string());
            Metric {
                id: "battery".to_owned(),
                kind: MetricKind::Battery,
                short_label: i18n::tr(view, "metric.battery.short")?.to_owned(),
                label: i18n::tr(view, "metric.battery.label")?.to_owned(),
                value_text: format!("{pct}%"),
                percent: Some(pct),
                state,
                charging: Some(is_charging),
                tooltip,
            }
        }
        None => Metric {
            id: "battery".to_owned(),
            kind: MetricKind::Battery,
            short_label: i18n::tr(view, "metric.battery.short")?.to_owned(),
            label: i18n::tr(view, "metric.battery.label")?.to_owned(),
            value_text: i18n::tr(view, "metric.battery.unavailable")?.to_owned(),
            percent: None,
            state: MetricState::Unavailable,
            charging: None,
            tooltip: i18n::tr(view, "metric.battery.tooltip.unavailable")?.to_owned(),
        },
    };
    Ok(vec![metric])
}

fn build_section_descriptors(
    update_available: bool,
    view: &ResolvedCatalog<'_>,
) -> Result<Vec<SectionDescriptor>, ContractError> {
    Ok(vec![
        SectionDescriptor {
            id: "noise".to_owned(),
            title: i18n::tr(view, "section.noise.title")?.to_owned(),
            subtitle: i18n::tr(view, "section.noise.subtitle")?.to_owned(),
            icon: "audio-headphones".to_owned(),
            badge: false,
            refresh_action_id: None,
        },
        SectionDescriptor {
            id: "eq".to_owned(),
            title: i18n::tr(view, "section.eq.title")?.to_owned(),
            subtitle: i18n::tr(view, "section.eq.subtitle")?.to_owned(),
            icon: "view-media-equalizer".to_owned(),
            badge: false,
            refresh_action_id: None,
        },
        SectionDescriptor {
            id: "sound".to_owned(),
            title: i18n::tr(view, "section.sound.title")?.to_owned(),
            subtitle: i18n::tr(view, "section.sound.subtitle")?.to_owned(),
            icon: "audio-card".to_owned(),
            badge: false,
            refresh_action_id: None,
        },
        SectionDescriptor {
            id: "controls".to_owned(),
            title: i18n::tr(view, "section.controls.title")?.to_owned(),
            subtitle: i18n::tr(view, "section.controls.subtitle")?.to_owned(),
            icon: "input-touchpad".to_owned(),
            badge: false,
            refresh_action_id: None,
        },
        SectionDescriptor {
            id: "power".to_owned(),
            title: i18n::tr(view, "section.power.title")?.to_owned(),
            subtitle: i18n::tr(view, "section.power.subtitle")?.to_owned(),
            icon: "battery".to_owned(),
            badge: false,
            refresh_action_id: None,
        },
        SectionDescriptor {
            id: "voice".to_owned(),
            title: i18n::tr(view, "section.voice.title")?.to_owned(),
            subtitle: i18n::tr(view, "section.voice.subtitle")?.to_owned(),
            icon: "audio-input-microphone".to_owned(),
            badge: false,
            refresh_action_id: None,
        },
        SectionDescriptor {
            id: "firmware".to_owned(),
            title: i18n::tr(view, "section.firmware.title")?.to_owned(),
            subtitle: i18n::tr(view, "section.firmware.subtitle")?.to_owned(),
            icon: "system-software-update".to_owned(),
            badge: update_available,
            refresh_action_id: Some("check_firmware".to_owned()),
        },
    ])
}

/// Build the top-level [`DeviceSnapshot`] overview from live RFCOMM readings.
///
/// # Errors
///
/// Returns [`ContractError`] if a translation key is missing.
pub fn build_overview(
    descriptor: &DeviceDescriptor,
    battery: Option<BatteryReading>,
    nc: &LiveFullStatus,
    cached_fw: Option<&SonyUpdateCheck>,
    progress: &FirmwareProgressSnapshot,
    view: &ResolvedCatalog<'_>,
) -> Result<DeviceSnapshot, ContractError> {
    let mut snap = DeviceSnapshot::v1(view.locale_tag(), descriptor.clone());
    snap.connected = true;
    snap.writable = true;
    snap.subtitle = Some(i18n::tr(view, "subtitle")?.to_owned());
    snap.subtitle_section_id = Some("noise".to_owned());
    snap.primary_choice_id = Some("mode".to_owned());
    snap.metrics = build_battery_metrics(battery, view)?;

    snap.quick_controls.push(build_mode_control(nc, view)?);
    if nc.config.mode == Some(SonyAncMode::Ambient) {
        snap.quick_controls
            .push(build_ambient_level_control(nc, view)?);
        snap.quick_controls
            .push(build_voice_focus_control(nc, view)?);
    }

    let update_available = cached_fw.is_some_and(|fw| fw.update_available);
    snap.notices = build_overview_notices(cached_fw, progress, view)?;
    snap.sections = build_section_descriptors(update_available, view)?;
    Ok(snap)
}

/// Build a read-only [`DeviceSnapshot`] while a background FOTA update owns RFCOMM channel 9.
///
/// Never performs transport I/O; uses cached metrics/mode state and live firmware progress.
///
/// # Errors
///
/// Returns [`ContractError`] if a translation key is missing.
pub fn build_firmware_active_overview(
    descriptor: &DeviceDescriptor,
    cached_battery: Option<BatteryReading>,
    cached_nc: Option<&LiveFullStatus>,
    cached_fw: Option<&SonyUpdateCheck>,
    progress: &FirmwareProgressSnapshot,
    view: &ResolvedCatalog<'_>,
) -> Result<DeviceSnapshot, ContractError> {
    let mut snap = DeviceSnapshot::v1(view.locale_tag(), descriptor.clone());
    snap.connected = true;
    snap.writable = false;
    snap.subtitle = Some(i18n::tr(view, "subtitle")?.to_owned());
    snap.subtitle_section_id = Some("firmware".to_owned());
    snap.metrics =
        build_battery_metrics_with_freshness(cached_battery, MetricFreshness::Cached, view)?;

    if let Some(nc) = cached_nc {
        let busy = i18n::tr(view, "reason.job_running")?.to_owned();
        let mut mode_ctrl = build_mode_control(nc, view)?;
        mode_ctrl.writable = false;
        mode_ctrl.disabled_reason = Some(busy.clone());
        snap.quick_controls.push(mode_ctrl);
        if nc.config.mode == Some(SonyAncMode::Ambient) {
            let mut lvl_ctrl = build_ambient_level_control(nc, view)?;
            lvl_ctrl.writable = false;
            lvl_ctrl.disabled_reason = Some(busy.clone());
            snap.quick_controls.push(lvl_ctrl);
            let mut vf_ctrl = build_voice_focus_control(nc, view)?;
            vf_ctrl.writable = false;
            vf_ctrl.disabled_reason = Some(busy);
            snap.quick_controls.push(vf_ctrl);
        }
        snap.primary_choice_id = Some("mode".to_owned());
    }

    let update_available = cached_fw.is_some_and(|fw| fw.update_available);
    snap.notices = build_overview_notices(cached_fw, progress, view)?;
    snap.sections = build_section_descriptors(update_available, view)?;
    Ok(snap)
}

/// Build a firmware-busy [`SectionSnapshot`] for non-firmware sections while FOTA owns RFCOMM.
///
/// # Errors
///
/// Returns [`ContractError`] if a translation key is missing.
pub fn build_firmware_busy_section(
    device_id: &str,
    section_id: &str,
    progress: &FirmwareProgressSnapshot,
    view: &ResolvedCatalog<'_>,
) -> Result<SectionSnapshot, ContractError> {
    let mut snap = SectionSnapshot::v1(view.locale_tag(), device_id, section_id);
    snap.notices = build_overview_notices(None, progress, view)?;
    Ok(snap)
}

/// Build overview/section notices reflecting cached update availability and firmware job state.
///
/// # Errors
///
/// Returns [`ContractError`] if a translation key is missing.
pub fn build_overview_notices(
    cached_fw: Option<&SonyUpdateCheck>,
    progress: &FirmwareProgressSnapshot,
    view: &ResolvedCatalog<'_>,
) -> Result<Vec<Notice>, ContractError> {
    let mut notices = Vec::new();
    if let Some(fw) = cached_fw
        && fw.update_available
        && !progress.state.is_active()
    {
        let text = i18n::tr(view, "notice.update_available")?
            .replace("{current}", &fw.current_version)
            .replace("{latest}", &fw.latest_version);
        notices.push(Notice {
            id: "firmware_update_available".to_owned(),
            severity: Severity::Positive,
            category: Some(NoticeCategory::UpdateAvailable),
            text,
            actions: vec![NoticeAction::open_section(
                "firmware",
                i18n::tr(view, "notice.open_firmware")?,
            )],
        });
    }
    if progress.state != FirmwareJobState::Idle {
        let (severity, text) = match progress.state {
            FirmwareJobState::Completed => (
                Severity::Positive,
                i18n::tr(view, "notice.operation.completed")?.to_owned(),
            ),
            FirmwareJobState::Failed => (
                Severity::Error,
                i18n::firmware_error_message(view, progress.error.as_deref())?,
            ),
            FirmwareJobState::Cancelled => (
                Severity::Warning,
                i18n::tr(view, "notice.operation.cancelled")?.to_owned(),
            ),
            _ => (
                Severity::Info,
                i18n::tr(view, "notice.operation.running")?
                    .replace("{percent}", &progress.percent.to_string()),
            ),
        };
        notices.push(Notice {
            id: "firmware_operation".to_owned(),
            severity,
            category: Some(NoticeCategory::Operation),
            text,
            actions: vec![NoticeAction::open_section(
                "firmware",
                i18n::tr(view, "notice.open_firmware")?,
            )],
        });
    }
    Ok(notices)
}
