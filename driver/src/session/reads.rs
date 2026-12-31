//! Sony device snapshots and section reads.

use open_audioctl_contract::{
    ContractError, ContractErrorCode, DeviceSnapshot, ResolvedCatalog, SectionSnapshot,
};
use open_audioctl_sony::SonyUpdateCheck;
use open_audioctl_sony::protocol::audio::{read_connection_mode, read_effects};
use open_audioctl_sony::protocol::controls::read_controls;
use open_audioctl_sony::protocol::eqebb::read_eq_state;
use open_audioctl_sony::protocol::firmware::{read_fw_version, read_sony_firmware_context};
use open_audioctl_sony::protocol::general::read_general_toggles;
use open_audioctl_sony::protocol::ncasm::{read_nc_amb_toggle, read_ncasm_session};
use open_audioctl_sony::protocol::playback::read_playback;
use open_audioctl_sony::protocol::power::{read_battery, read_power_state};
use open_audioctl_sony::protocol::safelistening::has_safe_volume_control;
use open_audioctl_sony::protocol::system::read_speech;
use open_audioctl_sony::protocol::voiceguidance::read_voice_guidance;

use crate::firmware_job::hardware_fingerprint;
use crate::i18n;
use crate::snapshot;

use super::{SonySession, map_sony_error};

impl SonySession {
    pub(super) fn cached_fw_check(&self) -> Option<SonyUpdateCheck> {
        let ctx = self.last_fw_context.as_ref()?;
        self.firmware.cached_check(&hardware_fingerprint(ctx))
    }

    pub(super) fn build_cached_firmware_section(
        &self,
        view: &ResolvedCatalog<'_>,
    ) -> Result<SectionSnapshot, ContractError> {
        let installed_version = self
            .last_fw_context
            .as_ref()
            .map_or("unknown", |ctx| ctx.info.fw_version.as_str());
        let cached = self.cached_fw_check();
        let progress = self.firmware.progress_snapshot();
        snapshot::build_firmware_section(
            &self.descriptor.id,
            installed_version,
            cached.as_ref(),
            &progress,
            view,
        )
    }

    #[expect(
        clippy::too_many_lines,
        reason = "dispatches all seven WH-1000XM6 sections sequentially"
    )]
    pub(super) async fn read_section_inner(
        &mut self,
        section_id: &str,
        view: &ResolvedCatalog<'_>,
    ) -> Result<SectionSnapshot, ContractError> {
        if !is_known_section(section_id) {
            return Err(ContractError::new(
                ContractErrorCode::UnknownSection,
                format!("{}: {section_id}", i18n::tr(view, "error.unknown_section")?),
            ));
        }

        if self.firmware.is_active() {
            if section_id == "firmware" {
                return self.build_cached_firmware_section(view);
            }
            let progress = self.firmware.progress_snapshot();
            return snapshot::build_firmware_busy_section(
                &self.descriptor.id,
                section_id,
                &progress,
                view,
            );
        }

        if section_id == "firmware" {
            let installed_version = if let Some(ctx) = &self.last_fw_context
                && !self.fw_context_dirty
            {
                ctx.info.fw_version.clone()
            } else {
                let mdr = self.ensure_mdr(view).await?;
                match read_sony_firmware_context(mdr).await {
                    Ok(ctx) => {
                        let ver = ctx.info.fw_version.clone();
                        self.last_fw_context = Some(ctx);
                        self.fw_context_dirty = false;
                        ver
                    }
                    Err(_) => read_fw_version(mdr)
                        .await
                        .unwrap_or_else(|_| "unknown".to_owned()),
                }
            };
            let cached = self.cached_fw_check();
            let progress = self.firmware.progress_snapshot();
            return snapshot::build_firmware_section(
                &self.descriptor.id,
                &installed_version,
                cached.as_ref(),
                &progress,
                view,
            );
        }

        let mdr = self.ensure_mdr(view).await?;
        let support = mdr
            .ensure_support_tables()
            .await
            .map_err(|e| map_sony_error(&e, view))?;
        match section_id {
            "noise" => {
                let nc = read_ncasm_session(mdr)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
                let toggle = read_nc_amb_toggle(mdr, &support).await.unwrap_or(None);
                self.last_nc = Some(nc.clone());
                snapshot::build_noise_section(&self.descriptor.id, &nc, toggle, view)
            }
            "eq" => {
                let eq = read_eq_state(mdr, &support)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
                snapshot::build_eq_section(&self.descriptor.id, eq.as_ref(), view)
            }
            "sound" => {
                let effects = read_effects(mdr, &support)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
                let volumes = read_playback(mdr, &support)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
                let safe_vol = has_safe_volume_control(&support);
                snapshot::build_sound_section(&self.descriptor.id, effects, volumes, safe_vol, view)
            }
            "controls" => {
                let speech = read_speech(mdr, &support)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
                let hw_controls = read_controls(mdr, &support)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
                let general = read_general_toggles(mdr, &support)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
                snapshot::build_controls_section(
                    &self.descriptor.id,
                    speech,
                    hw_controls,
                    &general,
                    view,
                )
            }
            "power" => {
                let power = read_power_state(mdr, &support)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
                let conn_mode = read_connection_mode(mdr, &support)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
                let general = read_general_toggles(mdr, &support)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
                if power.battery.is_some() {
                    self.last_battery = power.battery;
                }
                snapshot::build_power_section(
                    &self.descriptor.id,
                    &power,
                    conn_mode,
                    &general,
                    view,
                )
            }
            "voice" => {
                let vg = read_voice_guidance(mdr, &support)
                    .await
                    .map_err(|e| map_sony_error(&e, view))?;
                snapshot::build_voice_section(&self.descriptor.id, vg.as_ref(), view)
            }
            _ => Err(ContractError::new(
                ContractErrorCode::UnknownSection,
                format!("{}: {section_id}", i18n::tr(view, "error.unknown_section")?),
            )),
        }
    }

    pub(super) async fn read_overview_inner(
        &mut self,
        view: &ResolvedCatalog<'_>,
    ) -> Result<DeviceSnapshot, ContractError> {
        let progress = self.firmware.progress_snapshot();
        if progress.state.is_active() {
            let cached_fw = self.cached_fw_check();
            return snapshot::build_firmware_active_overview(
                &self.descriptor,
                self.last_battery,
                self.last_nc.as_ref(),
                cached_fw.as_ref(),
                &progress,
                view,
            );
        }

        let mdr = self.ensure_mdr(view).await?;
        let support = mdr
            .ensure_support_tables()
            .await
            .map_err(|e| map_sony_error(&e, view))?;
        let battery = match read_battery(mdr, &support).await {
            Ok(b) => b,
            Err(err) if mdr.is_closed() => return Err(map_sony_error(&err, view)),
            Err(_) => None,
        };
        let nc = read_ncasm_session(mdr)
            .await
            .map_err(|e| map_sony_error(&e, view))?;
        self.last_battery = battery;
        self.last_nc = Some(nc.clone());
        let cached_fw = self.cached_fw_check();
        snapshot::build_overview(
            &self.descriptor,
            battery,
            &nc,
            cached_fw.as_ref(),
            &progress,
            view,
        )
    }
}

fn is_known_section(section_id: &str) -> bool {
    matches!(
        section_id,
        "noise" | "eq" | "sound" | "controls" | "power" | "voice" | "firmware"
    )
}
