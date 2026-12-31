//! Live NC/ASM payload encoding and decoding.

use std::fmt::Write as _;

use crate::error::SonyError;
use crate::models::ModeCommand;

use super::{
    AutoAmbientMode, LiveMode, LiveSonyConfig, NCASM_GET_PARAM, NCASM_GET_STATUS,
    NCASM_INQUIRED_TYPE_NA, NCASM_NTFY_PARAM, NCASM_NTFY_STATUS, NCASM_RET_PARAM, NCASM_RET_STATUS,
    NCASM_SET_PARAM, ParsedNcAsm, Sensitivity, SonyAncMode, VALUE_CHANGED,
};

/// Build a live `NCASM_SET_PARAM` (`0x68 0x19 ...`) 9-byte inner payload.
///
/// # Errors
///
/// Returns [`SonyError::Unavailable`] if the mode is ambiguous or [`SonyError::InvalidArgs`] if
/// ambient level is outside `1..=20`.
pub fn ncasm_set_param_payload(config: &LiveSonyConfig) -> Result<Vec<u8>, SonyError> {
    let mode = config
        .mode
        .ok_or_else(|| SonyError::Unavailable("current nc/asm mode is ambiguous".into()))?;
    if matches!(mode, SonyAncMode::Ambient) && !(1..=20).contains(&config.ambient_level) {
        return Err(SonyError::InvalidArgs(
            "ambient level must be between 1 and 20".into(),
        ));
    }
    let (on_off, nc_asm_mode, ambient_mode) = match mode {
        SonyAncMode::Anc => (0x01_u8, 0x00_u8, 0x00_u8),
        SonyAncMode::Ambient => (0x01, 0x01, u8::from(config.voice_focus)),
        SonyAncMode::Off => (0x00, 0x00, 0x00),
    };
    Ok(vec![
        NCASM_SET_PARAM,
        NCASM_INQUIRED_TYPE_NA,
        VALUE_CHANGED,
        on_off,
        nc_asm_mode,
        ambient_mode,
        config.ambient_level,
        config.auto_ambient.byte(),
        config.sensitivity.byte(),
    ])
}

/// Build the live `NCASM_GET_STATUS` (`0x62 0x19`) inner payload.
#[must_use]
pub fn ncasm_get_status_live_inner_payload() -> Vec<u8> {
    vec![NCASM_GET_STATUS, NCASM_INQUIRED_TYPE_NA]
}

/// Build the live `NCASM_GET_PARAM` (`0x66 0x19`) inner payload.
#[must_use]
pub fn ncasm_get_param_live_inner_payload() -> Vec<u8> {
    vec![NCASM_GET_PARAM, NCASM_INQUIRED_TYPE_NA]
}

/// Convert a [`ModeCommand`] into a validated [`LiveMode`].
///
/// # Errors
///
/// Returns [`SonyError::InvalidArgs`] if ambient level is outside `1..=20`.
pub fn mode_command_to_live_mode(command: ModeCommand) -> Result<LiveMode, SonyError> {
    match command {
        ModeCommand::Anc => Ok(LiveMode::Anc),
        ModeCommand::Ambient { level } if (1..=20).contains(&level) => {
            Ok(LiveMode::Ambient { level })
        }
        ModeCommand::Ambient { .. } => Err(SonyError::InvalidArgs(
            "ambient level must be between 1 and 20 for live sony writes".into(),
        )),
        ModeCommand::Off => Ok(LiveMode::Off),
    }
}

/// Parse a 9-byte `NCASM_{RET,SET,NTFY}_PARAM` (`0x67/0x68/0x69`) payload for inquired type `0x19`.
///
/// For standalone `RET_PARAM` (`0x67 0x19 0x01 0x00 0x00 0x00 <lvl> 0x00 0x00`), ANC and Off are
/// indistinguishable on observed WH-1000XM6 firmware, so `mode` is returned as `None`.
#[must_use]
pub fn parse_ncasm_payload_full(payload: &[u8]) -> Option<ParsedNcAsm> {
    if payload.len() != 9
        || !matches!(
            payload[0],
            NCASM_RET_PARAM | NCASM_SET_PARAM | NCASM_NTFY_PARAM
        )
        || payload[1] != NCASM_INQUIRED_TYPE_NA
    {
        return None;
    }
    let stage = payload[2];
    if !matches!(stage, 0x00 | 0x01) {
        return None;
    }
    let on_off = payload[3];
    let nc_asm_mode = payload[4];
    let ambient_mode = payload[5];
    let ambient_level = payload[6];
    let auto_ambient_byte = payload[7];
    let sensitivity_byte = payload[8];

    if !matches!(on_off, 0x00 | 0x01)
        || !matches!(nc_asm_mode, 0x00 | 0x01)
        || !matches!(ambient_mode, 0x00 | 0x01)
    {
        return None;
    }
    let auto_ambient = AutoAmbientMode::from_byte(auto_ambient_byte)?;
    let sensitivity = Sensitivity::from_byte(sensitivity_byte)?;

    let mode = if payload[0] == NCASM_RET_PARAM {
        match (on_off, nc_asm_mode) {
            (0x00 | 0x01, 0x01) => Some(SonyAncMode::Ambient),
            (0x01, 0x00) => Some(SonyAncMode::Anc),
            _ => None,
        }
    } else {
        match (on_off, nc_asm_mode) {
            (0x00, _) => Some(SonyAncMode::Off),
            (0x01, 0x00) => Some(SonyAncMode::Anc),
            (0x01, 0x01) => Some(SonyAncMode::Ambient),
            _ => None,
        }
    };

    Some(ParsedNcAsm {
        cmd: payload[0],
        stage,
        on_off,
        mode,
        voice_focus: ambient_mode == 0x01,
        ambient_level,
        auto_ambient,
        sensitivity,
        raw_payload_hex: hex(payload),
    })
}

/// Parse `NCASM_{RET,NTFY}_STATUS` (`0x63`/`0x65 0x19 <enable>`) availability byte.
#[must_use]
pub fn parse_ncasm_status_enable(payload: &[u8]) -> Option<bool> {
    if payload.len() != 3 || !matches!(payload[0], NCASM_RET_STATUS | NCASM_NTFY_STATUS) {
        return None;
    }
    if payload[1] != NCASM_INQUIRED_TYPE_NA {
        return None;
    }
    match payload[2] {
        0x00 => Some(true),
        0x01 => Some(false),
        _ => None,
    }
}

/// Format bytes as space-separated lowercase two-digit hex.
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().saturating_mul(3));
    for (idx, byte) in bytes.iter().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        let _ = write!(out, "{byte:02x}");
    }
    out
}
