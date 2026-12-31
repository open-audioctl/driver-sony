//! Noise control (`NC/ASM` and `NC/AMB` button cycle) snapshot builders.

use open_audioctl_contract::{
    ChoiceOption, ChoicePresentation, ContractError, Control, ControlGroup, ControlPayload,
    ResolvedCatalog, SectionSnapshot,
};
use open_audioctl_sony::protocol::ncasm::{
    LiveFullStatus, NcAmbToggleMode, NcAmbToggleState, Sensitivity, SonyAncMode,
};

use crate::i18n;

/// Build the segmented `mode` control shared by `quickControls` and section `"noise"`.
///
/// # Errors
///
/// Returns [`ContractError`] if a translation key is missing.
pub fn build_mode_control(
    nc: &LiveFullStatus,
    view: &ResolvedCatalog<'_>,
) -> Result<Control, ContractError> {
    let mut options = vec![
        ChoiceOption {
            value: SonyAncMode::Anc.as_str().to_owned(),
            label: i18n::tr(view, "option.mode.anc")?.to_owned(),
            hint: None,
            icon: Some("audio-volume-muted".to_owned()),
            confirm: None,
        },
        ChoiceOption {
            value: SonyAncMode::Ambient.as_str().to_owned(),
            label: i18n::tr(view, "option.mode.ambient")?.to_owned(),
            hint: None,
            icon: Some("audio-headphones".to_owned()),
            confirm: None,
        },
        ChoiceOption {
            value: SonyAncMode::Off.as_str().to_owned(),
            label: i18n::tr(view, "option.mode.off")?.to_owned(),
            hint: None,
            icon: Some("audio-volume-high".to_owned()),
            confirm: None,
        },
    ];
    let value = if let Some(m) = nc.config.mode {
        m.as_str().to_owned()
    } else {
        options.push(ChoiceOption {
            value: "unknown".to_owned(),
            label: i18n::tr(view, "option.mode.unknown")?.to_owned(),
            hint: None,
            icon: None,
            confirm: None,
        });
        "unknown".to_owned()
    };
    let disabled_reason = if nc.available {
        None
    } else {
        Some(i18n::tr(view, "reason.temp_unavailable")?.to_owned())
    };
    Ok(Control {
        id: "mode".to_owned(),
        label: i18n::tr(view, "control.mode.label")?.to_owned(),
        hint: Some(i18n::tr(view, "control.mode.hint")?.to_owned()),
        writable: nc.available,
        disabled_reason,
        confirm: None,
        expects_reconnect: None,
        payload: ControlPayload::Choice {
            value,
            presentation: ChoicePresentation::Segmented,
            options,
        },
    })
}

fn ncasm_sub_availability(
    nc: &LiveFullStatus,
    view: &ResolvedCatalog<'_>,
) -> Result<(bool, Option<String>), ContractError> {
    if !nc.available {
        return Ok((
            false,
            Some(i18n::tr(view, "reason.temp_unavailable")?.to_owned()),
        ));
    }
    if nc.config.mode.is_none() {
        return Ok((
            false,
            Some(i18n::tr(view, "reason.mode_ambiguous")?.to_owned()),
        ));
    }
    Ok((true, None))
}

/// Build the `ambientLevel` range control (`1..=20`).
///
/// # Errors
///
/// Returns [`ContractError`] if a translation key is missing.
pub fn build_ambient_level_control(
    nc: &LiveFullStatus,
    view: &ResolvedCatalog<'_>,
) -> Result<Control, ContractError> {
    let (writable, disabled_reason) = ncasm_sub_availability(nc, view)?;
    let clamped_display = i64::from(nc.config.ambient_level.clamp(1, 20));
    Ok(Control {
        id: "ambientLevel".to_owned(),
        label: i18n::tr(view, "control.ambient_level.label")?.to_owned(),
        hint: Some(i18n::tr(view, "control.ambient_level.hint")?.to_owned()),
        writable,
        disabled_reason,
        confirm: None,
        expects_reconnect: None,
        payload: ControlPayload::Range {
            value: clamped_display,
            min: 1,
            max: 20,
            step: 1,
            unit: None,
            formatted_value: Some(format!("{clamped_display}/20")),
        },
    })
}

/// Build the `voiceFocus` toggle control.
///
/// # Errors
///
/// Returns [`ContractError`] if a translation key is missing.
pub fn build_voice_focus_control(
    nc: &LiveFullStatus,
    view: &ResolvedCatalog<'_>,
) -> Result<Control, ContractError> {
    let (writable, disabled_reason) = ncasm_sub_availability(nc, view)?;
    Ok(Control {
        id: "voiceFocus".to_owned(),
        label: i18n::tr(view, "control.voice_focus.label")?.to_owned(),
        hint: Some(i18n::tr(view, "control.voice_focus.hint")?.to_owned()),
        writable,
        disabled_reason,
        confirm: None,
        expects_reconnect: None,
        payload: ControlPayload::Toggle {
            value: nc.config.voice_focus,
        },
    })
}

/// Build the `"noise"` [`SectionSnapshot`].
///
/// # Errors
///
/// Returns [`ContractError`] if a translation key is missing.
#[expect(
    clippy::too_many_lines,
    reason = "maps all NCASM and NC/AMB button controls into v1 section groups"
)]
pub fn build_noise_section(
    device_id: &str,
    nc: &LiveFullStatus,
    nc_amb_toggle: Option<NcAmbToggleState>,
    view: &ResolvedCatalog<'_>,
) -> Result<SectionSnapshot, ContractError> {
    let mut snap = SectionSnapshot::v1(view.locale_tag(), device_id, "noise");
    let (sub_writable, sub_reason) = ncasm_sub_availability(nc, view)?;

    let ncasm_controls = vec![
        build_mode_control(nc, view)?,
        build_ambient_level_control(nc, view)?,
        build_voice_focus_control(nc, view)?,
        Control {
            id: "autoAmbient".to_owned(),
            label: i18n::tr(view, "control.auto_ambient.label")?.to_owned(),
            hint: Some(i18n::tr(view, "control.auto_ambient.hint")?.to_owned()),
            writable: sub_writable,
            disabled_reason: sub_reason.clone(),
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Toggle {
                value: nc.config.auto_ambient.is_on(),
            },
        },
        Control {
            id: "sensitivity".to_owned(),
            label: i18n::tr(view, "control.sensitivity.label")?.to_owned(),
            hint: None,
            writable: sub_writable,
            disabled_reason: sub_reason,
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Choice {
                value: nc.config.sensitivity.as_str().to_owned(),
                presentation: ChoicePresentation::Dropdown,
                options: vec![
                    ChoiceOption {
                        value: Sensitivity::Standard.as_str().to_owned(),
                        label: i18n::tr(view, "option.sensitivity.standard")?.to_owned(),
                        hint: None,
                        icon: None,
                        confirm: None,
                    },
                    ChoiceOption {
                        value: Sensitivity::High.as_str().to_owned(),
                        label: i18n::tr(view, "option.sensitivity.high")?.to_owned(),
                        hint: None,
                        icon: None,
                        confirm: None,
                    },
                    ChoiceOption {
                        value: Sensitivity::Low.as_str().to_owned(),
                        label: i18n::tr(view, "option.sensitivity.low")?.to_owned(),
                        hint: None,
                        icon: None,
                        confirm: None,
                    },
                ],
            },
        },
    ];
    snap.groups.push(ControlGroup {
        id: "ncasm".to_owned(),
        title: Some(i18n::tr(view, "group.ncasm.title")?.to_owned()),
        controls: ncasm_controls,
    });

    if let Some(toggle) = nc_amb_toggle {
        snap.groups.push(ControlGroup {
            id: "button".to_owned(),
            title: Some(i18n::tr(view, "group.button.title")?.to_owned()),
            controls: vec![Control {
                id: "ncAmbToggle".to_owned(),
                label: i18n::tr(view, "control.nc_amb_toggle.label")?.to_owned(),
                hint: None,
                writable: toggle.enabled,
                disabled_reason: (!toggle.enabled)
                    .then(|| i18n::tr(view, "reason.temp_unavailable").map(str::to_owned))
                    .transpose()?,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Choice {
                    value: toggle.mode.as_str().to_owned(),
                    presentation: ChoicePresentation::Dropdown,
                    options: vec![
                        ChoiceOption {
                            value: NcAmbToggleMode::NcAsmOff.as_str().to_owned(),
                            label: i18n::tr(view, "option.nc_amb_toggle.nc_asm_off")?.to_owned(),
                            hint: None,
                            icon: None,
                            confirm: None,
                        },
                        ChoiceOption {
                            value: NcAmbToggleMode::NcAsm.as_str().to_owned(),
                            label: i18n::tr(view, "option.nc_amb_toggle.nc_asm")?.to_owned(),
                            hint: None,
                            icon: None,
                            confirm: None,
                        },
                        ChoiceOption {
                            value: NcAmbToggleMode::NcOff.as_str().to_owned(),
                            label: i18n::tr(view, "option.nc_amb_toggle.nc_off")?.to_owned(),
                            hint: None,
                            icon: None,
                            confirm: None,
                        },
                        ChoiceOption {
                            value: NcAmbToggleMode::AsmOff.as_str().to_owned(),
                            label: i18n::tr(view, "option.nc_amb_toggle.asm_off")?.to_owned(),
                            hint: None,
                            icon: None,
                            confirm: None,
                        },
                    ],
                },
            }],
        });
    }
    Ok(snap)
}
