//! Controls, Speak-to-Chat, gestures, microphone, and Voice Guidance snapshot builders.

use open_audioctl_contract::{
    ChoiceOption, ChoicePresentation, ContractError, Control, ControlGroup, ControlPayload,
    ResolvedCatalog, SectionSnapshot,
};
use open_audioctl_sony::protocol::controls::ControlsState;
use open_audioctl_sony::protocol::general::{GeneralToggleKind, GeneralToggleState};
use open_audioctl_sony::protocol::system::{
    SpeakToChatOutTime, SpeakToChatSensitivity, SystemSpeechState,
};
use open_audioctl_sony::protocol::voiceguidance::{
    VoiceGuidanceState, language_key, language_label,
};

use crate::i18n;

/// Build the `"controls"` [`SectionSnapshot`].
///
/// # Errors
///
/// Returns [`ContractError`] if a translation key is missing.
#[expect(
    clippy::too_many_lines,
    reason = "maps Speak-to-Chat, wearing, head gesture, touch panel, mic, and sidetone controls"
)]
pub fn build_controls_section(
    device_id: &str,
    speech: SystemSpeechState,
    hw_controls: ControlsState,
    general: &[GeneralToggleState],
    view: &ResolvedCatalog<'_>,
) -> Result<SectionSnapshot, ContractError> {
    let mut snap = SectionSnapshot::v1(view.locale_tag(), device_id, "controls");

    if let Some(stc) = speech.speak_to_chat {
        snap.groups.push(ControlGroup {
            id: "speech".to_owned(),
            title: Some(i18n::tr(view, "group.speech.title")?.to_owned()),
            controls: vec![
                Control {
                    id: "smartTalkingMode".to_owned(),
                    label: i18n::tr(view, "control.smart_talking.label")?.to_owned(),
                    hint: Some(i18n::tr(view, "control.smart_talking.hint")?.to_owned()),
                    writable: true,
                    disabled_reason: None,
                    confirm: None,
                    expects_reconnect: None,
                    payload: ControlPayload::Toggle { value: stc.enabled },
                },
                Control {
                    id: "smartTalkingMode.sensitivity".to_owned(),
                    label: i18n::tr(view, "control.smart_talking_sens.label")?.to_owned(),
                    hint: None,
                    writable: true,
                    disabled_reason: None,
                    confirm: None,
                    expects_reconnect: None,
                    payload: ControlPayload::Choice {
                        value: stc.sensitivity.as_str().to_owned(),
                        presentation: ChoicePresentation::Dropdown,
                        options: vec![
                            ChoiceOption {
                                value: SpeakToChatSensitivity::Auto.as_str().to_owned(),
                                label: i18n::tr(view, "option.stc_sens.auto")?.to_owned(),
                                hint: None,
                                icon: None,
                                confirm: None,
                            },
                            ChoiceOption {
                                value: SpeakToChatSensitivity::High.as_str().to_owned(),
                                label: i18n::tr(view, "option.stc_sens.high")?.to_owned(),
                                hint: None,
                                icon: None,
                                confirm: None,
                            },
                            ChoiceOption {
                                value: SpeakToChatSensitivity::Low.as_str().to_owned(),
                                label: i18n::tr(view, "option.stc_sens.low")?.to_owned(),
                                hint: None,
                                icon: None,
                                confirm: None,
                            },
                        ],
                    },
                },
                Control {
                    id: "smartTalkingMode.outTime".to_owned(),
                    label: i18n::tr(view, "control.smart_talking_out.label")?.to_owned(),
                    hint: None,
                    writable: true,
                    disabled_reason: None,
                    confirm: None,
                    expects_reconnect: None,
                    payload: ControlPayload::Choice {
                        value: stc.out_time.as_str().to_owned(),
                        presentation: ChoicePresentation::Dropdown,
                        options: vec![
                            ChoiceOption {
                                value: SpeakToChatOutTime::Fast.as_str().to_owned(),
                                label: i18n::tr(view, "option.stc_out.fast")?.to_owned(),
                                hint: None,
                                icon: None,
                                confirm: None,
                            },
                            ChoiceOption {
                                value: SpeakToChatOutTime::Mid.as_str().to_owned(),
                                label: i18n::tr(view, "option.stc_out.mid")?.to_owned(),
                                hint: None,
                                icon: None,
                                confirm: None,
                            },
                            ChoiceOption {
                                value: SpeakToChatOutTime::Slow.as_str().to_owned(),
                                label: i18n::tr(view, "option.stc_out.slow")?.to_owned(),
                                hint: None,
                                icon: None,
                                confirm: None,
                            },
                            ChoiceOption {
                                value: SpeakToChatOutTime::None.as_str().to_owned(),
                                label: i18n::tr(view, "option.stc_out.none")?.to_owned(),
                                hint: None,
                                icon: None,
                                confirm: None,
                            },
                        ],
                    },
                },
            ],
        });
    }

    let mut gesture_controls = Vec::new();
    if let Some(wear) = speech.playback_by_wearing {
        gesture_controls.push(Control {
            id: "playbackByWearing".to_owned(),
            label: i18n::tr(view, "control.playback_wearing.label")?.to_owned(),
            hint: None,
            writable: wear.available,
            disabled_reason: (!wear.available)
                .then(|| i18n::tr(view, "reason.temp_unavailable").map(str::to_owned))
                .transpose()?,
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Toggle {
                value: wear.enabled,
            },
        });
    }
    if let Some(hg) = hw_controls.head_gesture {
        gesture_controls.push(Control {
            id: "headGesture".to_owned(),
            label: i18n::tr(view, "control.head_gesture.label")?.to_owned(),
            hint: None,
            writable: hg.available,
            disabled_reason: (!hg.available)
                .then(|| i18n::tr(view, "reason.temp_unavailable").map(str::to_owned))
                .transpose()?,
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Toggle { value: hg.enabled },
        });
    }
    if let Some(tp) = general
        .iter()
        .find(|g| g.kind == GeneralToggleKind::TouchPanel)
    {
        gesture_controls.push(Control {
            id: "touchPanel".to_owned(),
            label: i18n::tr(view, "control.touch_panel.label")?.to_owned(),
            hint: None,
            writable: tp.writable,
            disabled_reason: (!tp.writable)
                .then(|| i18n::tr(view, "reason.temp_unavailable").map(str::to_owned))
                .transpose()?,
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Toggle { value: tp.value },
        });
    }
    if !gesture_controls.is_empty() {
        snap.groups.push(ControlGroup {
            id: "gestures".to_owned(),
            title: Some(i18n::tr(view, "group.gestures.title")?.to_owned()),
            controls: gesture_controls,
        });
    }

    let mut mic_controls = Vec::new();
    if let Some(mic) = hw_controls.mic {
        let reason = (!mic.available)
            .then(|| i18n::tr(view, "reason.temp_unavailable").map(str::to_owned))
            .transpose()?;
        mic_controls.push(Control {
            id: "micOperation".to_owned(),
            label: i18n::mic_operation_label(view, mic.key_type)?.to_owned(),
            hint: None,
            writable: mic.available,
            disabled_reason: reason.clone(),
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Toggle {
                value: mic.operation_enabled,
            },
        });
        mic_controls.push(Control {
            id: "micMuteReminder".to_owned(),
            label: i18n::tr(view, "control.mic_reminder.label")?.to_owned(),
            hint: None,
            writable: mic.available,
            disabled_reason: reason,
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Toggle {
                value: mic.mute_reminder_enabled,
            },
        });
    }
    if let Some(st) = general
        .iter()
        .find(|g| g.kind == GeneralToggleKind::Sidetone)
    {
        mic_controls.push(Control {
            id: "sidetone".to_owned(),
            label: i18n::tr(view, "control.sidetone.label")?.to_owned(),
            hint: None,
            writable: st.writable,
            disabled_reason: (!st.writable)
                .then(|| i18n::tr(view, "reason.temp_unavailable").map(str::to_owned))
                .transpose()?,
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Toggle { value: st.value },
        });
    }
    if !mic_controls.is_empty() {
        snap.groups.push(ControlGroup {
            id: "microphone".to_owned(),
            title: Some(i18n::tr(view, "group.microphone.title")?.to_owned()),
            controls: mic_controls,
        });
    }
    Ok(snap)
}

/// Build the `"voice"` [`SectionSnapshot`].
///
/// # Errors
///
/// Returns [`ContractError`] if a translation key is missing.
pub fn build_voice_section(
    device_id: &str,
    vg: Option<&VoiceGuidanceState>,
    view: &ResolvedCatalog<'_>,
) -> Result<SectionSnapshot, ContractError> {
    let mut snap = SectionSnapshot::v1(view.locale_tag(), device_id, "voice");
    let Some(state) = vg else {
        return Ok(snap);
    };

    let mut controls = vec![Control {
        id: "voiceGuidance".to_owned(),
        label: i18n::tr(view, "control.voice_guidance.label")?.to_owned(),
        hint: None,
        writable: true,
        disabled_reason: None,
        confirm: None,
        expects_reconnect: None,
        payload: ControlPayload::Toggle {
            value: state.enabled,
        },
    }];

    if !state.available_languages.is_empty() {
        let unknown_label = i18n::tr(view, "control.voice_language.unknown")?;
        let mut options: Vec<ChoiceOption> = state
            .available_languages
            .iter()
            .map(|&code| ChoiceOption {
                value: language_key(code),
                label: language_label(code).unwrap_or(unknown_label).to_owned(),
                hint: None,
                icon: None,
                confirm: None,
            })
            .collect();
        let active_key = language_key(state.language_code);
        if !options.iter().any(|o| o.value == active_key) {
            options.push(ChoiceOption {
                value: active_key.clone(),
                label: language_label(state.language_code)
                    .unwrap_or(unknown_label)
                    .to_owned(),
                hint: None,
                icon: None,
                confirm: None,
            });
        }
        controls.push(Control {
            id: "voiceGuidance.language".to_owned(),
            label: i18n::tr(view, "control.voice_language.label")?.to_owned(),
            hint: None,
            writable: true,
            disabled_reason: None,
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Choice {
                value: active_key,
                presentation: ChoicePresentation::Dropdown,
                options,
            },
        });
    }

    if let Some(vol) = state.volume {
        controls.push(Control {
            id: "voiceGuidance.volume".to_owned(),
            label: i18n::tr(view, "control.voice_volume.label")?.to_owned(),
            hint: None,
            writable: true,
            disabled_reason: None,
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Range {
                value: i64::from(vol),
                min: -2,
                max: 2,
                step: 1,
                unit: None,
                formatted_value: Some(if vol > 0 {
                    format!("+{vol}")
                } else {
                    vol.to_string()
                }),
            },
        });
    }

    snap.groups.push(ControlGroup {
        id: "voice_guidance".to_owned(),
        title: Some(i18n::tr(view, "group.voice_guidance.title")?.to_owned()),
        controls,
    });
    Ok(snap)
}
