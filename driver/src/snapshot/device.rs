//! Sound effects, listening volumes, power management, and Bluetooth connectivity snapshot builders.

use open_audioctl_contract::{
    ChoiceOption, ChoicePresentation, ConfirmPrompt, ContractError, Control, ControlGroup,
    ControlPayload, ResolvedCatalog, SectionSnapshot, Severity,
};
use open_audioctl_sony::protocol::audio::{
    AudioEffectsState, BgmRoomSize, ConnectionMode, ConnectionModeState,
};
use open_audioctl_sony::protocol::general::{GeneralToggleKind, GeneralToggleState};
use open_audioctl_sony::protocol::playback::PlaybackVolumes;
use open_audioctl_sony::protocol::power::{PowerState, auto_power_off_key};

use crate::i18n;

/// Build the `"sound"` [`SectionSnapshot`].
///
/// # Errors
///
/// Returns [`ContractError`] if a translation key is missing.
#[expect(
    clippy::too_many_lines,
    reason = "maps DSEE, BGM, 360 Upmix, read-only volumes, and Safe Listening controls"
)]
pub fn build_sound_section(
    device_id: &str,
    effects: AudioEffectsState,
    volumes: PlaybackVolumes,
    safe_volume: bool,
    view: &ResolvedCatalog<'_>,
) -> Result<SectionSnapshot, ContractError> {
    let mut snap = SectionSnapshot::v1(view.locale_tag(), device_id, "sound");
    let mut effect_controls = Vec::new();

    if let Some(upscaling) = effects.upscaling {
        effect_controls.push(Control {
            id: "upscaling".to_owned(),
            label: i18n::tr(view, "control.upscaling.label")?.to_owned(),
            hint: Some(i18n::tr(view, "control.upscaling.hint")?.to_owned()),
            writable: upscaling.status.enabled,
            disabled_reason: (!upscaling.status.enabled)
                .then(|| i18n::audio_reason(view, upscaling.status.reason_code).map(str::to_owned))
                .transpose()?,
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Toggle {
                value: upscaling.enabled,
            },
        });
    }

    if let Some(bgm) = effects.bgm {
        let reason = (!bgm.status.enabled)
            .then(|| i18n::audio_reason(view, bgm.status.reason_code).map(str::to_owned))
            .transpose()?;
        effect_controls.push(Control {
            id: "bgmMode".to_owned(),
            label: i18n::tr(view, "control.bgm_mode.label")?.to_owned(),
            hint: Some(i18n::tr(view, "control.bgm_mode.hint")?.to_owned()),
            writable: bgm.status.enabled,
            disabled_reason: reason.clone(),
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Toggle { value: bgm.enabled },
        });
        effect_controls.push(Control {
            id: "bgmMode.roomSize".to_owned(),
            label: i18n::tr(view, "control.bgm_room.label")?.to_owned(),
            hint: None,
            writable: bgm.status.enabled,
            disabled_reason: reason,
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Choice {
                value: bgm.room_size.as_str().to_owned(),
                presentation: ChoicePresentation::Dropdown,
                options: vec![
                    ChoiceOption {
                        value: BgmRoomSize::Small.as_str().to_owned(),
                        label: i18n::tr(view, "option.bgm_room.small")?.to_owned(),
                        hint: None,
                        icon: None,
                        confirm: None,
                    },
                    ChoiceOption {
                        value: BgmRoomSize::Middle.as_str().to_owned(),
                        label: i18n::tr(view, "option.bgm_room.middle")?.to_owned(),
                        hint: None,
                        icon: None,
                        confirm: None,
                    },
                    ChoiceOption {
                        value: BgmRoomSize::Large.as_str().to_owned(),
                        label: i18n::tr(view, "option.bgm_room.large")?.to_owned(),
                        hint: None,
                        icon: None,
                        confirm: None,
                    },
                ],
            },
        });
    }

    if let Some(upmix) = effects.upmix_cinema {
        effect_controls.push(Control {
            id: "upmixCinema".to_owned(),
            label: i18n::tr(view, "control.upmix_cinema.label")?.to_owned(),
            hint: None,
            writable: upmix.status.enabled,
            disabled_reason: (!upmix.status.enabled)
                .then(|| i18n::audio_reason(view, upmix.status.reason_code).map(str::to_owned))
                .transpose()?,
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Toggle {
                value: upmix.enabled,
            },
        });
    }

    if !effect_controls.is_empty() {
        snap.groups.push(ControlGroup {
            id: "effects".to_owned(),
            title: Some(i18n::tr(view, "group.effects.title")?.to_owned()),
            controls: effect_controls,
        });
    }

    let mut listening_controls = Vec::new();
    if let Some(v) = volumes.music_volume {
        listening_controls.push(Control {
            id: "musicVolume".to_owned(),
            label: i18n::tr(view, "control.music_volume.label")?.to_owned(),
            hint: None,
            writable: false,
            disabled_reason: Some(i18n::tr(view, "control.music_volume.readonly")?.to_owned()),
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Text {
                value: v.to_string(),
                monospace: Some(true),
                url: None,
            },
        });
    }
    if let Some(v) = volumes.call_volume {
        listening_controls.push(Control {
            id: "callVolume".to_owned(),
            label: i18n::tr(view, "control.call_volume.label")?.to_owned(),
            hint: None,
            writable: false,
            disabled_reason: Some(i18n::tr(view, "control.call_volume.readonly")?.to_owned()),
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Text {
                value: v.to_string(),
                monospace: Some(true),
                url: None,
            },
        });
    }
    if safe_volume {
        listening_controls.push(Control {
            id: "safeVolumeControl".to_owned(),
            label: i18n::tr(view, "control.safe_volume.label")?.to_owned(),
            hint: None,
            writable: false,
            disabled_reason: Some(i18n::tr(view, "control.safe_volume.readonly")?.to_owned()),
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Text {
                value: i18n::tr(view, "control.safe_volume.value")?.to_owned(),
                monospace: None,
                url: None,
            },
        });
    }
    if !listening_controls.is_empty() {
        snap.groups.push(ControlGroup {
            id: "listening".to_owned(),
            title: Some(i18n::tr(view, "group.listening.title")?.to_owned()),
            controls: listening_controls,
        });
    }
    Ok(snap)
}

/// Build the `"power"` [`SectionSnapshot`] (battery text, auto power off, confirm-gated connection
/// mode and multipoint).
///
/// # Errors
///
/// Returns [`ContractError`] if a translation key is missing.
#[expect(
    clippy::too_many_lines,
    reason = "maps battery readout, auto power off, connection priority, and multipoint controls"
)]
pub fn build_power_section(
    device_id: &str,
    power: &PowerState,
    conn_mode: Option<ConnectionModeState>,
    general: &[GeneralToggleState],
    view: &ResolvedCatalog<'_>,
) -> Result<SectionSnapshot, ContractError> {
    let mut snap = SectionSnapshot::v1(view.locale_tag(), device_id, "power");

    let mut power_controls = Vec::new();
    if let Some(batt) = power.battery {
        let state_label = i18n::charging_label(view, batt.charging_state())?;
        power_controls.push(Control {
            id: "batteryStatus".to_owned(),
            label: i18n::tr(view, "control.battery_status.label")?.to_owned(),
            hint: None,
            writable: false,
            disabled_reason: Some(i18n::tr(view, "control.battery_status.readonly")?.to_owned()),
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Text {
                value: format!("{}% ({state_label})", batt.percent),
                monospace: None,
                url: None,
            },
        });
    }
    if let Some(apo) = &power.auto_power_off {
        let mut options = Vec::with_capacity(apo.supported_codes.len());
        for &code in &apo.supported_codes {
            options.push(ChoiceOption {
                value: auto_power_off_key(code),
                label: i18n::auto_power_off_label(view, code)?.to_owned(),
                hint: None,
                icon: None,
                confirm: None,
            });
        }
        power_controls.push(Control {
            id: "autoPowerOff".to_owned(),
            label: i18n::tr(view, "control.auto_power_off.label")?.to_owned(),
            hint: Some(i18n::tr(view, "control.auto_power_off.hint")?.to_owned()),
            writable: apo.enabled,
            disabled_reason: (!apo.enabled)
                .then(|| i18n::tr(view, "reason.temp_unavailable").map(str::to_owned))
                .transpose()?,
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Choice {
                value: auto_power_off_key(apo.active_code),
                presentation: ChoicePresentation::Dropdown,
                options,
            },
        });
    }
    if !power_controls.is_empty() {
        snap.groups.push(ControlGroup {
            id: "power_management".to_owned(),
            title: Some(i18n::tr(view, "group.power_management.title")?.to_owned()),
            controls: power_controls,
        });
    }

    let mut conn_controls = Vec::new();
    if let Some(cm) = conn_mode {
        conn_controls.push(Control {
            id: "connectionMode".to_owned(),
            label: i18n::tr(view, "control.connection_mode.label")?.to_owned(),
            hint: Some(i18n::tr(view, "control.connection_mode.hint")?.to_owned()),
            writable: cm.status.enabled,
            disabled_reason: (!cm.status.enabled)
                .then(|| i18n::audio_reason(view, cm.status.reason_code).map(str::to_owned))
                .transpose()?,
            confirm: Some(ConfirmPrompt {
                severity: Severity::Warning,
                text: i18n::tr(view, "confirm.connection_mode.text")?.to_owned(),
                confirm_label: i18n::tr(view, "confirm.connection_mode.ok")?.to_owned(),
                cancel_label: i18n::tr(view, "confirm.cancel")?.to_owned(),
            }),
            expects_reconnect: Some(true),
            payload: ControlPayload::Choice {
                value: cm.mode.as_str().to_owned(),
                presentation: ChoicePresentation::Dropdown,
                options: vec![
                    ChoiceOption {
                        value: ConnectionMode::SoundQuality.as_str().to_owned(),
                        label: i18n::tr(view, "option.connection_mode.sound")?.to_owned(),
                        hint: None,
                        icon: None,
                        confirm: None,
                    },
                    ChoiceOption {
                        value: ConnectionMode::ConnectionQuality.as_str().to_owned(),
                        label: i18n::tr(view, "option.connection_mode.connection")?.to_owned(),
                        hint: None,
                        icon: None,
                        confirm: None,
                    },
                    ChoiceOption {
                        value: ConnectionMode::LowLatency.as_str().to_owned(),
                        label: i18n::tr(view, "option.connection_mode.latency")?.to_owned(),
                        hint: None,
                        icon: None,
                        confirm: None,
                    },
                ],
            },
        });
    }
    if let Some(mp) = general
        .iter()
        .find(|g| g.kind == GeneralToggleKind::Multipoint)
    {
        conn_controls.push(Control {
            id: "multipoint".to_owned(),
            label: i18n::tr(view, "control.multipoint.label")?.to_owned(),
            hint: Some(i18n::tr(view, "control.multipoint.hint")?.to_owned()),
            writable: mp.writable,
            disabled_reason: (!mp.writable)
                .then(|| i18n::tr(view, "reason.temp_unavailable").map(str::to_owned))
                .transpose()?,
            confirm: Some(ConfirmPrompt {
                severity: Severity::Warning,
                text: i18n::tr(view, "confirm.multipoint.text")?.to_owned(),
                confirm_label: i18n::tr(view, "confirm.multipoint.ok")?.to_owned(),
                cancel_label: i18n::tr(view, "confirm.cancel")?.to_owned(),
            }),
            expects_reconnect: Some(true),
            payload: ControlPayload::Toggle { value: mp.value },
        });
    }
    if !conn_controls.is_empty() {
        snap.groups.push(ControlGroup {
            id: "connectivity".to_owned(),
            title: Some(i18n::tr(view, "group.connectivity.title")?.to_owned()),
            controls: conn_controls,
        });
    }

    Ok(snap)
}
