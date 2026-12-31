//! Sony WH-1000XM6 model profile, strict device matching, and legacy `0x17` dry-run payloads.

use open_audioctl_contract::{DeviceKind, DiscoveredDevice, DiscoveredTransport};

use crate::error::SonyError;
use crate::models::{ModeCommand, ModeDryRun, ModelSpec};

/// Sony MDR v2 Classic RFCOMM service UUID.
pub const SONY_MDR_V2_UUID: &str = "96cc203e-5068-46ad-b32d-e316f5e069ba";
/// Sony MDR v1/alternate RFCOMM service UUID.
pub const SONY_MDR_V1_UUID: &str = "956c7b26-d49a-4ba8-b03f-b17d393cb6e2";
/// Sony Airoha FOTA SPP RFCOMM service UUID.
pub const SONY_AIROHA_FOTA_UUID: &str = "8901dfa8-5c7e-4d8f-9f0c-c2b70683f5f0";

/// Default RFCOMM channel for Sony WH-1000XM6 MDR sessions.
pub const SONY_RFCOMM_CHANNEL: u8 = 9;

/// Exact WH-1000XM6 USB-sourced `BlueZ` modalias prefix (Sony VID `0x054C`, XM6 PID `0x0F8A`).
pub const WH1000XM6_USB_MODALIAS_PREFIX: &str = "usb:v054cp0f8a";
/// Sony Bluetooth-sourced `BlueZ` modalias prefix (Sony VID `0x054C`).
pub const SONY_BT_MODALIAS_PREFIX: &str = "bluetooth:v054cp";
/// Sony USB-sourced `BlueZ` modalias prefix (Sony VID `0x054C`).
pub const SONY_USB_MODALIAS_PREFIX: &str = "usb:v054cp";

const A2DP_SINK_UUID: &str = "0000110b-0000-1000-8000-00805f9b34fb";
const HFP_UUID: &str = "0000111e-0000-1000-8000-00805f9b34fb";
const HSP_UUID: &str = "00001108-0000-1000-8000-00805f9b34fb";

const NCASM_GET_STATUS: u8 = 0x62;
const NCASM_SET_PARAM: u8 = 0x68;
const INQUIRED_MODE_NC_ASM_DUAL_NC_MODE_SWITCH_AND_ASM_SEAMLESS: u8 = 0x17;
const VALUE_CHANGED: u8 = 0x01;
const NC_ASM_OFF: u8 = 0x00;
const NC_ASM_ON: u8 = 0x01;
const MODE_NC: u8 = 0x00;
const MODE_ASM: u8 = 0x01;
const AMBIENT_NORMAL: u8 = 0x00;

/// Static [`ModelSpec`] for Sony WH-1000XM6.
pub const MODEL: ModelSpec = ModelSpec {
    vendor: "sony",
    slug: "wh-1000xm6",
    display_name: "Sony WH-1000XM6",
    kind: DeviceKind::Headphones,
    theme_icon: "audio-headphones",
    asset_id: "sony/wh-1000xm6",
    aliases: &["sony", "wh1000xm6", "wh-1000xm6", "WH-1000XM6"],
    transports: &["bluetooth-bluez", "mdr-v2"],
    dry_run_modes: &["anc", "ambient", "off"],
    rfcomm_channel: SONY_RFCOMM_CHANNEL,
};

/// Verified WH-1000XM6 live control IDs.
#[must_use]
pub const fn live_settings() -> &'static [&'static str] {
    &[
        "mode",
        "ambientLevel",
        "voiceFocus",
        "autoAmbient",
        "sensitivity",
        "ncAmbToggle",
        "eqPreset",
        "eqCurve",
        "upscaling",
        "bgmMode",
        "bgmMode.roomSize",
        "upmixCinema",
        "smartTalkingMode",
        "smartTalkingMode.sensitivity",
        "smartTalkingMode.outTime",
        "playbackByWearing",
        "headGesture",
        "micOperation",
        "micMuteReminder",
        "sidetone",
        "multipoint",
        "touchPanel",
        "autoPowerOff",
        "connectionMode",
        "voiceGuidance",
        "voiceGuidance.language",
        "voiceGuidance.volume",
    ]
}

/// Legacy `0x17` NCASM mode representation used exclusively for offline dry-run vectors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegacyAncMode {
    /// Active noise canceling.
    Anc,
    /// Ambient sound passthrough at level `1..=20`.
    Ambient {
        /// Ambient sound level (`1..=20`).
        level: u8,
    },
    /// Noise control disabled.
    Off,
}

/// Build the legacy `0x17` `NCASM_GET_STATUS` inner payload (`[0x62, 0x17]`).
#[must_use]
pub const fn ncasm_legacy_get_status_payload() -> [u8; 2] {
    [
        NCASM_GET_STATUS,
        INQUIRED_MODE_NC_ASM_DUAL_NC_MODE_SWITCH_AND_ASM_SEAMLESS,
    ]
}

/// Build the legacy MDR v2 table-1 `0x17` `NCASM_SET_PARAM` inner payload for offline dry-run.
///
/// Live WH-1000XM6 writes use inquired type `0x19` in [`crate::protocol::ncasm`] instead.
#[must_use]
pub const fn ncasm_legacy_set_param_payload(mode: LegacyAncMode) -> [u8; 7] {
    match mode {
        LegacyAncMode::Anc => [
            NCASM_SET_PARAM,
            INQUIRED_MODE_NC_ASM_DUAL_NC_MODE_SWITCH_AND_ASM_SEAMLESS,
            VALUE_CHANGED,
            NC_ASM_ON,
            MODE_NC,
            AMBIENT_NORMAL,
            0,
        ],
        LegacyAncMode::Ambient { level } => [
            NCASM_SET_PARAM,
            INQUIRED_MODE_NC_ASM_DUAL_NC_MODE_SWITCH_AND_ASM_SEAMLESS,
            VALUE_CHANGED,
            NC_ASM_ON,
            MODE_ASM,
            AMBIENT_NORMAL,
            level,
        ],
        LegacyAncMode::Off => [
            NCASM_SET_PARAM,
            INQUIRED_MODE_NC_ASM_DUAL_NC_MODE_SWITCH_AND_ASM_SEAMLESS,
            VALUE_CHANGED,
            NC_ASM_OFF,
            MODE_NC,
            AMBIENT_NORMAL,
            0,
        ],
    }
}

/// Build a safe offline dry-run payload for WH-1000XM6 (`safe_to_write = false`).
///
/// Rejects ambient levels outside `1..=20` before producing any bytes.
///
/// # Errors
///
/// Returns [`SonyError::InvalidArgs`] if `Ambient { level }` is outside `1..=20`.
pub fn dry_run(command: ModeCommand) -> Result<ModeDryRun, SonyError> {
    let (sony_mode, mode_name) = match command {
        ModeCommand::Anc => (LegacyAncMode::Anc, "anc"),
        ModeCommand::Ambient { level } if (1..=20).contains(&level) => {
            (LegacyAncMode::Ambient { level }, "ambient")
        }
        ModeCommand::Ambient { level } => {
            return Err(SonyError::InvalidArgs(format!(
                "ambient level {level} out of range 1..=20"
            )));
        }
        ModeCommand::Off => (LegacyAncMode::Off, "off"),
    };

    Ok(ModeDryRun::new(
        &MODEL,
        "mdr-v2-table1-ncasm-inner-payload",
        mode_name,
        ncasm_legacy_set_param_payload(sony_mode).to_vec(),
        "legacy 0x17 inner payload only; live writes use MDR v2 0x19 over RFCOMM channel 9",
    ))
}

fn is_xm6_name(raw: &str) -> bool {
    let trimmed = raw.trim().to_ascii_lowercase();
    let without_sony = trimmed.strip_prefix("sony ").unwrap_or(&trimmed);
    let normalized = without_sony.strip_prefix("le_").unwrap_or(without_sony);
    normalized == "wh-1000xm6"
}

fn has_audio_or_mdr_uuid(uuids: &[String]) -> bool {
    uuids.is_empty()
        || uuids.iter().any(|u| {
            u.eq_ignore_ascii_case(SONY_MDR_V2_UUID)
                || u.eq_ignore_ascii_case(SONY_MDR_V1_UUID)
                || u.eq_ignore_ascii_case(A2DP_SINK_UUID)
                || u.eq_ignore_ascii_case(HFP_UUID)
                || u.eq_ignore_ascii_case(HSP_UUID)
        })
}

fn has_mdr_uuid(uuids: &[String]) -> bool {
    uuids.iter().any(|u| {
        u.eq_ignore_ascii_case(SONY_MDR_V2_UUID) || u.eq_ignore_ascii_case(SONY_MDR_V1_UUID)
    })
}

/// Strictly match a discovered Bluetooth candidate as Sony WH-1000XM6.
///
/// Enforces:
/// - Connected, non-blocked Bluetooth audio/MDR device.
/// - Hardware Sony vendor modalias (`usb:v054Cp0F8A...` or `bluetooth:v054Cp...`); never accepts
///   a merely renamed non-Sony device or alias-only rename.
/// - Rejects conflicts between hardware PID (e.g. another Sony USB PID) and advertised model name.
#[must_use]
pub fn matches_device(candidate: &DiscoveredDevice) -> bool {
    let DiscoveredTransport::Bluetooth {
        name,
        modalias,
        uuids,
        connected,
        blocked,
        ..
    } = &candidate.transport
    else {
        return false;
    };

    if !*connected || *blocked || !has_audio_or_mdr_uuid(uuids) {
        return false;
    }

    let trimmed_name = name.trim();
    let name_matches_xm6 = if trimmed_name.is_empty() {
        None
    } else {
        Some(is_xm6_name(trimmed_name))
    };

    let Some(raw_modalias) = modalias.as_deref() else {
        return false;
    };
    let lower_modalias = raw_modalias.trim().to_ascii_lowercase();

    // Exact WH-1000XM6 hardware PID (either USB or Bluetooth PNP source).
    if lower_modalias.starts_with(WH1000XM6_USB_MODALIAS_PREFIX)
        || lower_modalias.starts_with("bluetooth:v054cp0f8a")
    {
        // Reject explicit model-name conflict (e.g. name="WH-1000XM5").
        return !matches!(name_matches_xm6, Some(false));
    }

    // Any other Sony USB PID is a different Sony model -> conflict, reject.
    if lower_modalias.starts_with(SONY_USB_MODALIAS_PREFIX) {
        return false;
    }

    // Bluetooth-sourced Sony modalias requires exact WH-1000XM6 name and a Sony MDR service UUID.
    if lower_modalias.starts_with(SONY_BT_MODALIAS_PREFIX) {
        return matches!(name_matches_xm6, Some(true)) && has_mdr_uuid(uuids);
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bt_candidate(
        name: &str,
        alias: Option<&str>,
        modalias: Option<&str>,
        uuids: &[&str],
        connected: bool,
    ) -> DiscoveredDevice {
        DiscoveredDevice {
            endpoint_id: "bt:AA:BB:CC:DD:EE:FF".to_owned(),
            transport: DiscoveredTransport::Bluetooth {
                address: "AA:BB:CC:DD:EE:FF".to_owned(),
                name: name.to_owned(),
                alias: alias.map(str::to_owned),
                modalias: modalias.map(str::to_owned),
                uuids: uuids.iter().map(|u| (*u).to_owned()).collect(),
                company_ids: Vec::new(),
                connected,
                paired: true,
                blocked: false,
                battery_percent: Some(75),
            },
        }
    }

    #[test]
    fn builds_legacy_0x17_dry_run_vectors_and_rejects_out_of_range() {
        assert_eq!(ncasm_legacy_get_status_payload(), [0x62, 0x17]);

        let anc = dry_run(ModeCommand::Anc).expect("anc");
        assert_eq!(anc.payload_hex, "68 17 01 01 00 00 00");
        assert_eq!(
            anc.payload_bytes,
            vec![0x68, 0x17, 0x01, 0x01, 0x00, 0x00, 0x00]
        );
        assert!(!anc.safe_to_write);

        let amb = dry_run(ModeCommand::Ambient { level: 20 }).expect("ambient 20");
        assert_eq!(amb.payload_hex, "68 17 01 01 01 00 14");
        assert_eq!(
            amb.payload_bytes,
            vec![0x68, 0x17, 0x01, 0x01, 0x01, 0x00, 0x14]
        );
        assert!(!amb.safe_to_write);

        let off = dry_run(ModeCommand::Off).expect("off");
        assert_eq!(off.payload_hex, "68 17 01 00 00 00 00");
        assert_eq!(
            off.payload_bytes,
            vec![0x68, 0x17, 0x01, 0x00, 0x00, 0x00, 0x00]
        );
        assert!(!off.safe_to_write);

        assert!(matches!(
            dry_run(ModeCommand::Ambient { level: 0 }),
            Err(SonyError::InvalidArgs(_))
        ));
        assert!(matches!(
            dry_run(ModeCommand::Ambient { level: 21 }),
            Err(SonyError::InvalidArgs(_))
        ));
    }

    #[test]
    fn matches_real_xm6_and_rejects_renamed_or_conflicting_devices() {
        let usb_xm6 = bt_candidate(
            "WH-1000XM6",
            None,
            Some("usb:v054Cp0F8Ad0100"),
            &[A2DP_SINK_UUID, SONY_MDR_V2_UUID],
            true,
        );
        assert!(matches_device(&usb_xm6));

        let le_xm6 = bt_candidate(
            "LE_WH-1000XM6",
            None,
            Some("bluetooth:v054Cp0F8Ad0100"),
            &[SONY_MDR_V2_UUID],
            true,
        );
        assert!(matches_device(&le_xm6));

        let bt_sony = bt_candidate(
            "WH-1000XM6",
            None,
            Some("bluetooth:v054Cp0F12d0100"),
            &[SONY_MDR_V1_UUID],
            true,
        );
        assert!(matches_device(&bt_sony));

        // Merely renamed non-Sony device (Apple VID) must be rejected.
        let renamed_apple = bt_candidate(
            "WH-1000XM6",
            None,
            Some("bluetooth:v004Cp0001d0100"),
            &[A2DP_SINK_UUID, SONY_MDR_V2_UUID],
            true,
        );
        assert!(!matches_device(&renamed_apple));

        // Renamed device without modalias must be rejected.
        let no_modalias = bt_candidate(
            "WH-1000XM6",
            None,
            None,
            &[A2DP_SINK_UUID, SONY_MDR_V2_UUID],
            true,
        );
        assert!(!matches_device(&no_modalias));

        // Alias-only rename must be rejected.
        let alias_only = bt_candidate(
            "Generic Headset",
            Some("WH-1000XM6"),
            Some("bluetooth:v054Cp0F12d0100"),
            &[SONY_MDR_V2_UUID],
            true,
        );
        assert!(!matches_device(&alias_only));

        // Conflicting Sony USB PID (e.g. XM5) must be rejected.
        let conflicting_pid = bt_candidate(
            "WH-1000XM6",
            None,
            Some("usb:v054Cp0E63d0100"),
            &[A2DP_SINK_UUID, SONY_MDR_V2_UUID],
            true,
        );
        assert!(!matches_device(&conflicting_pid));

        // Conflicting model name with XM6 USB modalias must be rejected.
        let conflicting_name = bt_candidate(
            "WH-1000XM5",
            None,
            Some("usb:v054Cp0F8Ad0100"),
            &[A2DP_SINK_UUID, SONY_MDR_V2_UUID],
            true,
        );
        assert!(!matches_device(&conflicting_name));

        // Disconnected device must be rejected.
        let disconnected = bt_candidate(
            "WH-1000XM6",
            None,
            Some("usb:v054Cp0F8Ad0100"),
            &[SONY_MDR_V2_UUID],
            false,
        );
        assert!(!matches_device(&disconnected));
    }
}
