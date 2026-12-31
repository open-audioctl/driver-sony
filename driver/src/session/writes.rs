//! Sony control writes and actions.

use std::collections::HashMap;
use std::path::PathBuf;

use open_audioctl_contract::{
    ActionInput, Confirmation, ContractError, ContractErrorCode, ControlValue, ResolvedCatalog,
    RpcEvent, Snapshot, validate,
};
use open_audioctl_sony::MAX_FIRMWARE_IMAGE_BYTES;
use open_audioctl_sony::protocol::audio::{
    BgmRoomSize, ConnectionMode, set_bgm_enabled, set_bgm_room_size, set_connection_mode,
    set_upmix_cinema, set_upscaling,
};
use open_audioctl_sony::protocol::controls::{
    set_head_gesture, set_mic_mute_reminder, set_mic_operation,
};
use open_audioctl_sony::protocol::eqebb::{
    parse_preset_key, read_eq_state, set_eq_curve, set_eq_preset,
};
use open_audioctl_sony::protocol::firmware::read_sony_firmware_context;
use open_audioctl_sony::protocol::general::{GeneralToggleKind, set_general_toggle};
use open_audioctl_sony::protocol::ncasm::{
    AutoAmbientMode, LiveFullStatus, LiveMode, NcAmbToggleMode, NcAsmEdit, Sensitivity,
    apply_ncasm_edit_with_before, read_nc_amb_toggle, read_ncasm_session, set_nc_amb_toggle,
};
use open_audioctl_sony::protocol::power::{
    parse_auto_power_off_key, read_battery, set_auto_power_off,
};
use open_audioctl_sony::protocol::system::{
    SpeakToChatOutTime, SpeakToChatSensitivity, set_playback_by_wearing, set_smart_talking_enabled,
    set_smart_talking_out_time, set_smart_talking_sensitivity,
};
use open_audioctl_sony::protocol::voiceguidance::{
    parse_language_key, set_voice_guidance_enabled, set_voice_guidance_language,
    set_voice_guidance_volume,
};

use crate::firmware_job::FW_ERR_LOCAL_FILE;
use crate::i18n;
use crate::snapshot;

use super::{SonySession, map_sony_error};

impl SonySession {
    async fn set_ncasm_control(
        &mut self,
        control_id: &str,
        value: ControlValue,
        confirmation: Confirmation,
        view: &ResolvedCatalog<'_>,
    ) -> Result<Snapshot, ContractError> {
        let is_quick = is_quick_control(control_id);
        let (before_nc, toggle) = {
            let mdr = self.ensure_mdr(view).await?;
            let support = mdr
                .ensure_support_tables()
                .await
                .map_err(|e| map_sony_error(&e, view))?;
            let nc = read_ncasm_session(mdr)
                .await
                .map_err(|e| map_sony_error(&e, view))?;
            let toggle = if is_quick {
                None
            } else {
                read_nc_amb_toggle(mdr, &support).await.unwrap_or(None)
            };
            (nc, toggle)
        };
        self.last_nc = Some(before_nc.clone());

        let current_section =
            snapshot::build_noise_section(&self.descriptor.id, &before_nc, toggle, view)?;
        let control = current_section
            .groups
            .iter()
            .flat_map(|g| g.controls.iter())
            .find(|c| c.id == control_id)
            .ok_or_else(|| {
                ContractError::new(
                    ContractErrorCode::UnknownControl,
                    format!(
                        "{}: {control_id}",
                        view.get("error.unknown_control")
                            .unwrap_or("unknown control")
                    ),
                )
            })?;

        validate::validate_control_write(control, &value)?;
        if control.confirm.is_some() && !confirmation.is_confirmed() {
            return Err(ContractError::confirmation_required(control_id));
        }

        let edit = parse_ncasm_edit(control_id, value, &before_nc)?;

        let applied = {
            let mdr = self.ensure_mdr(view).await?;
            apply_ncasm_edit_with_before(mdr, before_nc, edit)
                .await
                .map_err(|e| map_sony_error(&e, view))?
        };
        self.last_nc = Some(applied.after.clone());

        if is_quick {
            self.events
                .emit(RpcEvent::overview_changed(&self.descriptor.id));
            self.events
                .emit(RpcEvent::section_changed(&self.descriptor.id, "noise"));
            let battery = if let Some(cached) = self.last_battery {
                Some(cached)
            } else {
                let mdr = self.ensure_mdr(view).await?;
                let support = mdr
                    .ensure_support_tables()
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
                let read = read_battery(mdr, &support).await.ok().flatten();
                self.last_battery = read;
                read
            };
            let cached_fw = self.cached_fw_check();
            let progress = self.firmware.progress_snapshot();
            let overview = snapshot::build_overview(
                &self.descriptor,
                battery,
                &applied.after,
                cached_fw.as_ref(),
                &progress,
                view,
            )?;
            return Ok(Snapshot::overview(overview));
        }

        let updated =
            snapshot::build_noise_section(&self.descriptor.id, &applied.after, toggle, view)?;
        Ok(Snapshot::section(updated))
    }

    #[expect(
        clippy::too_many_lines,
        reason = "dispatches all Sony WH-1000XM6 controls with pre-I/O schema and confirmation validation"
    )]
    pub(super) async fn set_control_inner(
        &mut self,
        control_id: &str,
        value: ControlValue,
        confirmation: Confirmation,
        view: &ResolvedCatalog<'_>,
    ) -> Result<Snapshot, ContractError> {
        // Read-only Text/Progress controls always reject before any hardware I/O.
        if is_static_readonly_control(control_id) {
            return Err(ContractError::read_only(control_id));
        }

        // Enforce confirmation gate BEFORE touching the wire for reconnect-prone settings.
        if matches!(control_id, "connectionMode" | "multipoint") && !confirmation.is_confirmed() {
            return Err(ContractError::confirmation_required(control_id));
        }

        let section_id = section_for_control(control_id).ok_or_else(|| {
            ContractError::new(
                ContractErrorCode::UnknownControl,
                format!(
                    "{}: {control_id}",
                    view.get("error.unknown_control")
                        .unwrap_or("unknown control")
                ),
            )
        })?;

        if self.firmware.is_active() {
            return Err(ContractError::new(
                ContractErrorCode::Busy,
                i18n::tr(view, "error.busy")?,
            ));
        }

        if is_ncasm_control(control_id) {
            return self
                .set_ncasm_control(control_id, value, confirmation, view)
                .await;
        }

        // Read owning section and validate against the exact declared Control schema without clamping.
        let current_section = self.read_section_inner(section_id, view).await?;
        let control = current_section
            .groups
            .iter()
            .flat_map(|g| g.controls.iter())
            .find(|c| c.id == control_id)
            .ok_or_else(|| {
                ContractError::new(
                    ContractErrorCode::UnknownControl,
                    format!(
                        "{}: {control_id}",
                        view.get("error.unknown_control")
                            .unwrap_or("unknown control")
                    ),
                )
            })?;

        validate::validate_control_write(control, &value)?;
        if control.confirm.is_some() && !confirmation.is_confirmed() {
            return Err(ContractError::confirmation_required(control_id));
        }

        let mdr = self.ensure_mdr(view).await?;
        let support = mdr
            .ensure_support_tables()
            .await
            .map_err(|e| map_sony_error(&e, view))?;

        match (control_id, value) {
            ("ncAmbToggle", ControlValue::String(s)) => {
                let mode = NcAmbToggleMode::from_str_name(&s)
                    .ok_or_else(|| ContractError::invalid_args("invalid ncAmbToggle"))?;
                set_nc_amb_toggle(mdr, &support, mode)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
            }
            ("eqPreset", ControlValue::String(s)) => {
                let preset_id = parse_preset_key(&s)
                    .ok_or_else(|| ContractError::invalid_args("invalid eqPreset"))?;
                let _ = set_eq_preset(mdr, &support, preset_id)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
            }
            ("eqCurve", ControlValue::Curve(edit)) => {
                let eq = read_eq_state(mdr, &support)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?
                    .ok_or_else(|| {
                        ContractError::new(ContractErrorCode::UnknownControl, "eq unavailable")
                    })?;
                let by_id: HashMap<&str, i64> = edit
                    .bands
                    .iter()
                    .map(|b| (b.id.as_str(), b.value))
                    .collect();
                let mut ordered_gains = Vec::with_capacity(eq.band_info.hz.len());
                for (idx, &hz) in eq.band_info.hz.iter().enumerate() {
                    let key = hz.to_string();
                    let gain = by_id.get(key.as_str()).copied().ok_or_else(|| {
                        ContractError::invalid_args(format!("missing band {idx} ({key})"))
                    })?;
                    ordered_gains.push(gain);
                }
                let clear_bass = edit
                    .extra_sliders
                    .iter()
                    .find(|s| s.id == "clear_bass")
                    .map(|s| s.value);
                let _ = set_eq_curve(mdr, &support, &edit.revision, &ordered_gains, clear_bass)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
            }
            ("upscaling", ControlValue::Bool(v)) => {
                set_upscaling(mdr, &support, v)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
            }
            ("bgmMode", ControlValue::Bool(v)) => {
                set_bgm_enabled(mdr, &support, v)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
            }
            ("bgmMode.roomSize", ControlValue::String(s)) => {
                let room = BgmRoomSize::from_str_name(&s)
                    .ok_or_else(|| ContractError::invalid_args("invalid bgmMode.roomSize"))?;
                set_bgm_room_size(mdr, &support, room)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
            }
            ("upmixCinema", ControlValue::Bool(v)) => {
                set_upmix_cinema(mdr, &support, v)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
            }
            ("smartTalkingMode", ControlValue::Bool(v)) => {
                set_smart_talking_enabled(mdr, &support, v)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
            }
            ("smartTalkingMode.sensitivity", ControlValue::String(s)) => {
                let sens = SpeakToChatSensitivity::from_str_name(&s)
                    .ok_or_else(|| ContractError::invalid_args("invalid sensitivity"))?;
                set_smart_talking_sensitivity(mdr, &support, sens)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
            }
            ("smartTalkingMode.outTime", ControlValue::String(s)) => {
                let out_time = SpeakToChatOutTime::from_str_name(&s)
                    .ok_or_else(|| ContractError::invalid_args("invalid outTime"))?;
                set_smart_talking_out_time(mdr, &support, out_time)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
            }
            ("playbackByWearing", ControlValue::Bool(v)) => {
                set_playback_by_wearing(mdr, &support, v)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
            }
            ("headGesture", ControlValue::Bool(v)) => {
                set_head_gesture(mdr, &support, v)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
            }
            ("micOperation", ControlValue::Bool(v)) => {
                set_mic_operation(mdr, &support, v)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
            }
            ("micMuteReminder", ControlValue::Bool(v)) => {
                set_mic_mute_reminder(mdr, &support, v)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
            }
            ("sidetone", ControlValue::Bool(v)) => {
                set_general_toggle(mdr, &support, GeneralToggleKind::Sidetone, v)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
            }
            ("multipoint", ControlValue::Bool(v)) => {
                set_general_toggle(mdr, &support, GeneralToggleKind::Multipoint, v)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
            }
            ("touchPanel", ControlValue::Bool(v)) => {
                set_general_toggle(mdr, &support, GeneralToggleKind::TouchPanel, v)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
            }
            ("autoPowerOff", ControlValue::String(s)) => {
                let code = parse_auto_power_off_key(&s)
                    .ok_or_else(|| ContractError::invalid_args("invalid autoPowerOff"))?;
                set_auto_power_off(mdr, &support, code)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
            }
            ("connectionMode", ControlValue::String(s)) => {
                let mode = ConnectionMode::from_str_name(&s)
                    .ok_or_else(|| ContractError::invalid_args("invalid connectionMode"))?;
                set_connection_mode(mdr, &support, mode)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
            }
            ("voiceGuidance", ControlValue::Bool(v)) => {
                set_voice_guidance_enabled(mdr, &support, v)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
            }
            ("voiceGuidance.language", ControlValue::String(s)) => {
                let code = parse_language_key(&s)
                    .ok_or_else(|| ContractError::invalid_args("invalid voice language"))?;
                set_voice_guidance_language(mdr, &support, code)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
            }
            ("voiceGuidance.volume", ControlValue::Integer(v)) => {
                let vol = i8::try_from(v)
                    .map_err(|_| ContractError::invalid_args("voice volume out of range"))?;
                set_voice_guidance_volume(mdr, &support, vol)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
            }
            _ => {
                return Err(ContractError::invalid_args(format!(
                    "incompatible value for control {control_id}"
                )));
            }
        }

        let updated = self.read_section_inner(section_id, view).await?;
        Ok(Snapshot::section(updated))
    }

    pub(super) async fn invoke_action_inner(
        &mut self,
        action_id: &str,
        args: ActionInput,
        confirmation: Confirmation,
        view: &ResolvedCatalog<'_>,
    ) -> Result<Snapshot, ContractError> {
        match action_id {
            "check_firmware" => {
                if self.firmware.is_active() {
                    return Err(ContractError::new(
                        ContractErrorCode::Busy,
                        i18n::tr(view, "error.busy")?,
                    ));
                }
                let fw_section = self.build_cached_firmware_section(view)?;
                let ctrl = fw_section
                    .groups
                    .iter()
                    .flat_map(|g| g.controls.iter())
                    .find(|c| c.id == "check_firmware")
                    .ok_or_else(|| {
                        ContractError::new(ContractErrorCode::UnknownControl, "check_firmware")
                    })?;
                validate::validate_action_input(ctrl, &args)?;

                let ctx = {
                    let mdr = self.ensure_mdr(view).await?;
                    read_sony_firmware_context(mdr)
                        .await
                        .map_err(|e| map_sony_error(&e, view))?
                };
                self.last_fw_context = Some(ctx.clone());
                self.fw_context_dirty = false;
                let _ = self
                    .firmware
                    .run_check(&ctx, true)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
                let updated = self.build_cached_firmware_section(view)?;
                Ok(Snapshot::section(updated))
            }
            "install_firmware" => {
                if self.firmware.is_active() {
                    return Err(ContractError::new(
                        ContractErrorCode::Busy,
                        i18n::tr(view, "error.busy")?,
                    ));
                }
                let fw_section = self.build_cached_firmware_section(view)?;
                let ctrl = fw_section
                    .groups
                    .iter()
                    .flat_map(|g| g.controls.iter())
                    .find(|c| c.id == "install_firmware")
                    .ok_or_else(|| {
                        ContractError::new(ContractErrorCode::UnknownControl, "install_firmware")
                    })?;
                validate::validate_action_input(ctrl, &args)?;
                if !confirmation.is_confirmed() {
                    return Err(ContractError::confirmation_required("install_firmware"));
                }

                let local_file = args.local_file.map(PathBuf::from);
                if let Some(path) = &local_file {
                    let max_u64 = u64::try_from(MAX_FIRMWARE_IMAGE_BYTES).unwrap_or(u64::MAX);
                    let valid = path.is_absolute()
                        && tokio::fs::metadata(path)
                            .await
                            .is_ok_and(|meta| meta.is_file() && meta.len() <= max_u64);
                    if !valid {
                        return Err(ContractError::invalid_args(i18n::tr(
                            view,
                            FW_ERR_LOCAL_FILE,
                        )?));
                    }
                }

                let ctx = {
                    let mdr = self.ensure_mdr(view).await?;
                    read_sony_firmware_context(mdr)
                        .await
                        .map_err(|e| map_sony_error(&e, view))?
                };
                self.last_fw_context = Some(ctx.clone());
                self.fw_context_dirty = true;
                self.firmware.validate_install_preconditions(&ctx)?;

                // Release RFCOMM channel 9 only after all preconditions pass, BEFORE spawning
                // the background FOTA job so it can open channel 9 without colliding with MDR.
                self.release_mdr();

                self.firmware.start_install(ctx, local_file)?;
                let updated = self.build_cached_firmware_section(view)?;
                Ok(Snapshot::section(updated))
            }
            "cancel_firmware" => {
                self.firmware.cancel_active()?;
                let updated = self.build_cached_firmware_section(view)?;
                Ok(Snapshot::section(updated))
            }
            _ => Err(ContractError::new(
                ContractErrorCode::UnknownControl,
                format!("{}: {action_id}", i18n::tr(view, "error.unknown_action")?),
            )),
        }
    }
}

fn is_quick_control(control_id: &str) -> bool {
    matches!(control_id, "mode" | "ambientLevel" | "voiceFocus")
}

fn is_ncasm_control(control_id: &str) -> bool {
    matches!(
        control_id,
        "mode" | "ambientLevel" | "voiceFocus" | "autoAmbient" | "sensitivity"
    )
}

fn parse_ncasm_edit(
    control_id: &str,
    value: ControlValue,
    before_nc: &LiveFullStatus,
) -> Result<NcAsmEdit, ContractError> {
    match (control_id, value) {
        ("mode", ControlValue::String(mode_str)) => {
            let live_mode = match mode_str.as_str() {
                "anc" => LiveMode::Anc,
                "off" => LiveMode::Off,
                "ambient" => LiveMode::Ambient {
                    level: before_nc.config.ambient_level.clamp(1, 20),
                },
                _ => return Err(ContractError::invalid_args("invalid noise control mode")),
            };
            Ok(NcAsmEdit::Mode(live_mode))
        }
        ("ambientLevel", ControlValue::Integer(v)) => {
            let lvl = u8::try_from(v)
                .map_err(|_| ContractError::invalid_args("ambientLevel out of range"))?;
            Ok(NcAsmEdit::AmbientLevel(lvl))
        }
        ("voiceFocus", ControlValue::Bool(v)) => Ok(NcAsmEdit::VoiceFocus(v)),
        ("autoAmbient", ControlValue::Bool(v)) => Ok(NcAsmEdit::AutoAmbient(if v {
            AutoAmbientMode::On
        } else {
            AutoAmbientMode::Off
        })),
        ("sensitivity", ControlValue::String(s)) => {
            let sens = Sensitivity::from_str_name(&s)
                .ok_or_else(|| ContractError::invalid_args("invalid sensitivity"))?;
            Ok(NcAsmEdit::Sensitivity(sens))
        }
        _ => Err(ContractError::invalid_args(format!(
            "incompatible value for control {control_id}"
        ))),
    }
}

fn is_static_readonly_control(control_id: &str) -> bool {
    matches!(
        control_id,
        "musicVolume"
            | "callVolume"
            | "safeVolumeControl"
            | "batteryStatus"
            | "firmware_current"
            | "firmware_latest"
            | "firmware_notes"
            | "firmware_progress"
    )
}

fn section_for_control(control_id: &str) -> Option<&'static str> {
    match control_id {
        "mode" | "ambientLevel" | "voiceFocus" | "autoAmbient" | "sensitivity" | "ncAmbToggle" => {
            Some("noise")
        }
        "eqPreset" | "eqCurve" => Some("eq"),
        "upscaling" | "bgmMode" | "bgmMode.roomSize" | "upmixCinema" => Some("sound"),
        "smartTalkingMode"
        | "smartTalkingMode.sensitivity"
        | "smartTalkingMode.outTime"
        | "playbackByWearing"
        | "headGesture"
        | "touchPanel"
        | "micOperation"
        | "micMuteReminder"
        | "sidetone" => Some("controls"),
        "autoPowerOff" | "connectionMode" | "multipoint" => Some("power"),
        "voiceGuidance" | "voiceGuidance.language" | "voiceGuidance.volume" => Some("voice"),
        _ => None,
    }
}
