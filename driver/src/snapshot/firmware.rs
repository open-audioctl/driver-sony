//! Firmware section snapshot builder with localized failure reporting.

use open_audioctl_contract::{
    ActionEmphasis, ConfirmPrompt, ContractError, Control, ControlGroup, ControlPayload,
    ResolvedCatalog, SectionSnapshot, Severity,
};
use open_audioctl_driver_runtime::{FirmwareJobState, FirmwareProgressSnapshot};
use open_audioctl_sony::SonyUpdateCheck;

use crate::i18n;

/// Official Sony WH-1000XM6 software release-notes page (`https://`).
pub const SONY_RELEASE_NOTES_URL: &str = "https://www.sony.com/electronics/support/wireless-headphones-bluetooth-headphones/wh-1000xm6/software";

/// Build the `"firmware"` [`SectionSnapshot`] (versions, HTTPS release notes, check/install
/// actions, and live progress indicator with conditional cancel button).
///
/// # Errors
///
/// Returns [`ContractError`] if a translation key is missing.
#[expect(
    clippy::too_many_lines,
    reason = "maps firmware info rows, check/install actions, and progress indicator"
)]
pub fn build_firmware_section(
    device_id: &str,
    installed_version: &str,
    cached_fw: Option<&SonyUpdateCheck>,
    progress: &FirmwareProgressSnapshot,
    view: &ResolvedCatalog<'_>,
) -> Result<SectionSnapshot, ContractError> {
    let mut snap = SectionSnapshot::v1(view.locale_tag(), device_id, "firmware");

    let latest_text = cached_fw.map_or_else(
        || {
            i18n::tr(view, "control.fw_latest.unchecked")
                .unwrap_or("Not checked yet")
                .to_owned()
        },
        |fw| fw.latest_version.clone(),
    );

    let notes_text = match cached_fw {
        Some(fw) => fw.release_notes_for_locale(view.locale_tag()).map_or_else(
            || {
                if fw.update_available {
                    i18n::tr(view, "control.fw_notes.default")
                        .unwrap_or("Release notes")
                        .to_owned()
                } else {
                    i18n::tr(view, "control.fw_notes.up_to_date")
                        .unwrap_or("Up to date")
                        .to_owned()
                }
            },
            str::to_owned,
        ),
        None => i18n::tr(view, "control.fw_notes.default")?.to_owned(),
    };

    snap.groups.push(ControlGroup {
        id: "firmware_info".to_owned(),
        title: Some(i18n::tr(view, "group.firmware_info.title")?.to_owned()),
        controls: vec![
            Control {
                id: "firmware_current".to_owned(),
                label: i18n::tr(view, "control.fw_current.label")?.to_owned(),
                hint: None,
                writable: false,
                disabled_reason: None,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Text {
                    value: installed_version.to_owned(),
                    monospace: Some(true),
                    url: None,
                },
            },
            Control {
                id: "firmware_latest".to_owned(),
                label: i18n::tr(view, "control.fw_latest.label")?.to_owned(),
                hint: None,
                writable: false,
                disabled_reason: None,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Text {
                    value: latest_text,
                    monospace: Some(true),
                    url: None,
                },
            },
            Control {
                id: "firmware_notes".to_owned(),
                label: i18n::tr(view, "control.fw_notes.label")?.to_owned(),
                hint: None,
                writable: false,
                disabled_reason: None,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Text {
                    value: notes_text,
                    monospace: None,
                    url: Some(SONY_RELEASE_NOTES_URL.to_owned()),
                },
            },
        ],
    });

    let job_active = progress.state.is_active();
    let busy_reason = job_active
        .then(|| i18n::tr(view, "reason.job_running").map(str::to_owned))
        .transpose()?;

    let (stage_title, step_text) = i18n::firmware_stage_labels(view, progress.state)?;
    let cancellable = progress.cancellable && progress.state.is_cancellable();
    let error = (progress.state == FirmwareJobState::Failed)
        .then(|| i18n::firmware_error_message(view, progress.error.as_deref()))
        .transpose()?;

    snap.groups.push(ControlGroup {
        id: "firmware_actions".to_owned(),
        title: Some(i18n::tr(view, "group.firmware_actions.title")?.to_owned()),
        controls: vec![
            Control {
                id: "check_firmware".to_owned(),
                label: i18n::tr(view, "control.fw_check.label")?.to_owned(),
                hint: None,
                writable: !job_active,
                disabled_reason: busy_reason.clone(),
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Action {
                    button_label: i18n::tr(view, "control.fw_check.button")?.to_owned(),
                    icon: Some("view-refresh".to_owned()),
                    emphasis: ActionEmphasis::Normal,
                    options: None,
                    accepts_local_file: None,
                },
            },
            Control {
                id: "install_firmware".to_owned(),
                label: i18n::tr(view, "control.fw_install.label")?.to_owned(),
                hint: Some(i18n::tr(view, "control.fw_install.hint")?.to_owned()),
                writable: !job_active,
                disabled_reason: busy_reason,
                confirm: Some(ConfirmPrompt {
                    severity: Severity::Warning,
                    text: i18n::tr(view, "confirm.fw_install.text")?.to_owned(),
                    confirm_label: i18n::tr(view, "confirm.fw_install.ok")?.to_owned(),
                    cancel_label: i18n::tr(view, "confirm.cancel")?.to_owned(),
                }),
                expects_reconnect: Some(true),
                payload: ControlPayload::Action {
                    button_label: i18n::tr(view, "control.fw_install.button")?.to_owned(),
                    icon: Some("system-software-update".to_owned()),
                    emphasis: ActionEmphasis::Primary,
                    options: None,
                    accepts_local_file: Some(true),
                },
            },
            Control {
                id: "firmware_progress".to_owned(),
                label: i18n::tr(view, "control.fw_progress.label")?.to_owned(),
                hint: None,
                writable: false,
                disabled_reason: None,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Progress {
                    state: progress.state.to_progress_state(),
                    stage_title: Some(stage_title.to_owned()),
                    step_text: step_text.to_owned(),
                    percent: progress.percent.min(100),
                    detail: progress.detail.clone(),
                    cancellable,
                    cancel_action_id: cancellable.then(|| "cancel_firmware".to_owned()),
                    cancel_label: cancellable
                        .then(|| i18n::tr(view, "control.fw_progress.cancel").map(str::to_owned))
                        .transpose()?,
                    error,
                },
            },
        ],
    });
    Ok(snap)
}
