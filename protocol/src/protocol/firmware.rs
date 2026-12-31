//! Sony MDR v2 device info (`0x04`) and firmware update metadata/mode (`0x30..=0x37`) commands.

use open_audioctl_transport::ByteStream;

use crate::error::SonyError;
use crate::protocol::power;
use crate::protocol::session::{Request, Session, SupportTables};

/// `CONNECT_GET_DEVICE_INFO` opcode (`0x04`).
pub const CONNECT_GET_DEVICE_INFO: u8 = 0x04;
/// `CONNECT_RET_DEVICE_INFO` opcode (`0x05`).
pub const CONNECT_RET_DEVICE_INFO: u8 = 0x05;
/// Device info subtype: model name (`0x01`).
pub const DEVICE_INFO_MODEL_NAME: u8 = 0x01;
/// Device info subtype: firmware version (`0x02`).
pub const DEVICE_INFO_FW_VERSION: u8 = 0x02;

/// `UPDT_GET_CAPABILITY` opcode (`0x30`).
pub const UPDT_GET_CAPABILITY: u8 = 0x30;
/// `UPDT_RET_CAPABILITY` opcode (`0x31`).
pub const UPDT_RET_CAPABILITY: u8 = 0x31;
/// `UPDT_SET_STATUS` opcode (`0x34`).
pub const UPDT_SET_STATUS: u8 = 0x34;
/// `UPDT_NTFY_STATUS` opcode (`0x35`).
pub const UPDT_NTFY_STATUS: u8 = 0x35;
/// `UPDT_GET_PARAM` opcode (`0x36`).
pub const UPDT_GET_PARAM: u8 = 0x36;
/// `UPDT_RET_PARAM` opcode (`0x37`).
pub const UPDT_RET_PARAM: u8 = 0x37;

/// Table 1 support function: MTK FOTA without disconnection.
pub const FN_FW_UPDATE_MTK_WO_DISCONNECTION: u8 = 0x32;
/// Table 1 support function: MTK FOTA without disconnection + auto update.
pub const FN_FW_UPDATE_MTK_WO_DISCONNECTION_AUTO: u8 = 0x34;
/// Table 1 support function: MTK repair mode.
pub const FN_FW_UPDATE_MTK_REPAIR_MODE: u8 = 0x35;
/// Table 1 support function: MTK FOTA with AC check.
pub const FN_FW_UPDATE_MTK_AC_CHECK: u8 = 0x36;

/// `UpdtInquiredType`: MTK without disconnection (`0x02`).
pub const UPDT_INQ_MTK_WO_DISCONNECTION: u8 = 0x02;
/// `UpdtInquiredType`: MTK auto update (`0x04`).
pub const UPDT_INQ_MTK_AUTO_UPDATE: u8 = 0x04;
/// `UpdtInquiredType`: MTK repair mode (`0x05`).
pub const UPDT_INQ_MTK_REPAIR_MODE: u8 = 0x05;
/// `UpdtInquiredType`: MTK AC check (`0x06`).
pub const UPDT_INQ_MTK_AC_CHECK: u8 = 0x06;
/// `UpdtInquiredType`: MC app (`0x07`).
pub const UPDT_INQ_MC_APP: u8 = 0x07;

/// Basic Sony MDR device identity read via `CONNECT_GET_DEVICE_INFO` (`0x04`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SonyDeviceInfo {
    /// Advertised MDR model name (e.g. `"WH-1000XM6"`).
    pub model_name: String,
    /// Installed firmware version string (e.g. `"1.5.0"`).
    pub fw_version: String,
}

/// Firmware update capabilities returned by `UPDT_RET_CAPABILITY` (`0x31`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors Sony MDR UPDT_RET_CAPABILITY wire flags"
)]
pub struct SonyUpdtCapability {
    /// Selected `UpdtInquiredType` byte.
    pub inquired_type: u8,
    /// Whether the target supports resumable FOTA state masks.
    pub resumable: bool,
    /// Whether the target requires Dual-TWS FOTA.
    pub tws: bool,
    /// Whether background transfer is advertised.
    pub bg_transfer: bool,
    /// Whether AC power connection is required during update.
    pub needs_ac_check: bool,
}

/// Sony Automagic metadata and thresholds returned by `UPDT_RET_PARAM` (`0x37`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SonyUpdtParam {
    /// Selected `UpdtInquiredType` byte.
    pub inquired_type: u8,
    /// Automagic category identifier (e.g. `"HP002"`).
    pub category_id: String,
    /// Automagic service identifier (e.g. `"MDRID298400"`).
    pub service_id: String,
    /// Nation/region code.
    pub nation_code: String,
    /// Device language identifier.
    pub language: String,
    /// Device serial number.
    pub serial_number: String,
    /// Minimum battery percentage required to begin flashing.
    pub battery_threshold: u8,
    /// Minimum battery percentage required to keep flashing without interrupt.
    pub battery_interrupt_threshold: u8,
    /// Unique hardware identifier.
    pub unique_id: String,
    /// Optional auto-update toggle flag.
    pub auto_update: Option<bool>,
}

/// Target status for `UPDT_SET_STATUS` (`0x34`) / `UPDT_NTFY_STATUS` (`0x35`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SonyUpdtStatus {
    /// Enable FOTA update mode (`0x00`).
    Enable = 0x00,
    /// Disable FOTA update mode (`0x01`).
    Disable = 0x01,
}

impl SonyUpdtStatus {
    /// Decode from Sony wire byte.
    #[must_use]
    pub const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0x00 => Some(Self::Enable),
            0x01 => Some(Self::Disable),
            _ => None,
        }
    }
}

/// Complete Sony MDR firmware context required for Automagic checks and FOTA flashing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SonyFirmwareContext {
    /// Model name and installed firmware version.
    pub info: SonyDeviceInfo,
    /// FOTA capability flags.
    pub capability: SonyUpdtCapability,
    /// Automagic metadata and battery thresholds.
    pub param: SonyUpdtParam,
    /// Live battery percentage if available.
    pub battery_percent: Option<u8>,
}

const fn decode_enable_disable(byte: u8) -> Option<bool> {
    match byte {
        0x00 => Some(true),
        0x01 => Some(false),
        _ => None,
    }
}

fn take_len_prefixed_utf8(payload: &[u8], pos: &mut usize) -> Option<String> {
    let len = usize::from(*payload.get(*pos)?);
    *pos += 1;
    let end = pos.checked_add(len)?;
    let slice = payload.get(*pos..end)?;
    *pos = end;
    let text = std::str::from_utf8(slice).ok()?;
    Some(text.trim_end_matches('\0').to_owned())
}

/// Parse a `CONNECT_RET_DEVICE_INFO` (`0x05 <type> <len> <utf8...>`) payload.
#[must_use]
pub fn parse_device_info_string(payload: &[u8], expected_type: u8) -> Option<String> {
    if payload.len() < 3 || payload[0] != CONNECT_RET_DEVICE_INFO || payload[1] != expected_type {
        return None;
    }
    let len = usize::from(payload[2]);
    if payload.len() != 3 + len {
        return None;
    }
    let text = std::str::from_utf8(&payload[3..])
        .ok()?
        .trim_end_matches('\0')
        .trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// Parse an `UPDT_RET_CAPABILITY` (`0x31 <inq> <extraLen> ...`) payload.
#[must_use]
pub fn parse_updt_capability(payload: &[u8]) -> Option<SonyUpdtCapability> {
    if payload.len() < 3 || payload[0] != UPDT_RET_CAPABILITY {
        return None;
    }
    let inquired_type = payload[1];
    let extra_len = usize::from(payload[2]);
    if extra_len < 3 || payload.len() != 3 + extra_len {
        return None;
    }
    let resumable = decode_enable_disable(payload[3])?;
    let tws = decode_enable_disable(payload[4])?;
    let bg_transfer = decode_enable_disable(payload[5])?;
    let needs_ac_check = if extra_len >= 4 {
        decode_enable_disable(payload[6])?
    } else {
        false
    };
    Some(SonyUpdtCapability {
        inquired_type,
        resumable,
        tws,
        bg_transfer,
        needs_ac_check,
    })
}

/// Parse an `UPDT_RET_PARAM` (`0x37 <inq> ...`) payload.
#[must_use]
pub fn parse_updt_param(payload: &[u8]) -> Option<SonyUpdtParam> {
    if payload.len() < 2 || payload[0] != UPDT_RET_PARAM {
        return None;
    }
    let inquired_type = payload[1];
    let mut pos = 2usize;

    let category_id = take_len_prefixed_utf8(payload, &mut pos)?;
    let service_id = take_len_prefixed_utf8(payload, &mut pos)?;
    if category_id.is_empty() || service_id.is_empty() {
        return None;
    }
    let nation_code = take_len_prefixed_utf8(payload, &mut pos)?;
    let language = take_len_prefixed_utf8(payload, &mut pos)?;
    let serial_number = take_len_prefixed_utf8(payload, &mut pos)?;

    let battery_threshold = *payload.get(pos)?;
    pos += 1;
    let battery_interrupt_threshold = *payload.get(pos)?;
    pos += 1;

    let unique_id = take_len_prefixed_utf8(payload, &mut pos)?;

    let auto_update = match payload.len().checked_sub(pos)? {
        0 => None,
        1 => Some(decode_enable_disable(payload[pos])?),
        _ => return None,
    };

    Some(SonyUpdtParam {
        inquired_type,
        category_id,
        service_id,
        nation_code,
        language,
        serial_number,
        battery_threshold,
        battery_interrupt_threshold,
        unique_id,
        auto_update,
    })
}

/// Parse an `UPDT_NTFY_STATUS` (`0x35 <inq> <status>`) payload.
#[must_use]
pub fn parse_updt_status_notify(payload: &[u8], expected_inq: u8) -> Option<SonyUpdtStatus> {
    if payload.len() != 3 || payload[0] != UPDT_NTFY_STATUS || payload[1] != expected_inq {
        return None;
    }
    SonyUpdtStatus::from_byte(payload[2])
}

/// Resolve ordered `UpdtInquiredType` candidates from Table 1 support functions.
#[must_use]
pub fn updt_inquired_type_candidates(support: &SupportTables) -> Vec<u8> {
    let mut candidates = Vec::with_capacity(5);
    if support.has_t1(FN_FW_UPDATE_MTK_WO_DISCONNECTION_AUTO) {
        candidates.push(UPDT_INQ_MTK_AUTO_UPDATE);
    }
    if support.has_t1(FN_FW_UPDATE_MTK_REPAIR_MODE) {
        candidates.push(UPDT_INQ_MTK_REPAIR_MODE);
    }
    if support.has_t1(FN_FW_UPDATE_MTK_AC_CHECK) {
        candidates.push(UPDT_INQ_MTK_AC_CHECK);
        candidates.push(UPDT_INQ_MC_APP);
    }
    if support.has_t1(FN_FW_UPDATE_MTK_WO_DISCONNECTION) {
        candidates.push(UPDT_INQ_MTK_WO_DISCONNECTION);
    }
    if candidates.is_empty() {
        candidates.extend_from_slice(&[
            UPDT_INQ_MTK_AUTO_UPDATE,
            UPDT_INQ_MTK_WO_DISCONNECTION,
            UPDT_INQ_MTK_REPAIR_MODE,
            UPDT_INQ_MTK_AC_CHECK,
            UPDT_INQ_MC_APP,
        ]);
    }
    candidates
}

/// Read the device firmware version string via `CONNECT_GET_DEVICE_INFO(FW_VERSION)`.
///
/// # Errors
///
/// Returns [`SonyError`] if the transport fails or the response payload is malformed.
pub async fn read_fw_version<S: ByteStream>(session: &mut Session<S>) -> Result<String, SonyError> {
    let payload = session
        .exchange(&Request::table1(
            vec![CONNECT_GET_DEVICE_INFO, DEVICE_INFO_FW_VERSION],
            CONNECT_RET_DEVICE_INFO,
            Some(DEVICE_INFO_FW_VERSION),
        ))
        .await?;
    parse_device_info_string(&payload, DEVICE_INFO_FW_VERSION).ok_or_else(|| {
        SonyError::Protocol("invalid CONNECT_RET_DEVICE_INFO(FW_VERSION) payload".into())
    })
}

/// Read Sony model name and firmware version via `CONNECT_GET_DEVICE_INFO` (`0x04`).
///
/// # Errors
///
/// Returns [`SonyError`] if either exchange fails or returns a malformed payload.
pub async fn read_device_info<S: ByteStream>(
    session: &mut Session<S>,
) -> Result<SonyDeviceInfo, SonyError> {
    let model_payload = session
        .exchange(&Request::table1(
            vec![CONNECT_GET_DEVICE_INFO, DEVICE_INFO_MODEL_NAME],
            CONNECT_RET_DEVICE_INFO,
            Some(DEVICE_INFO_MODEL_NAME),
        ))
        .await?;
    let model_name =
        parse_device_info_string(&model_payload, DEVICE_INFO_MODEL_NAME).ok_or_else(|| {
            SonyError::Protocol("invalid CONNECT_RET_DEVICE_INFO(MODEL_NAME) payload".into())
        })?;
    let fw_version = read_fw_version(session).await?;
    Ok(SonyDeviceInfo {
        model_name,
        fw_version,
    })
}

/// Query `UPDT_GET_CAPABILITY` (`0x30`) selecting `inquired_type` from support functions.
///
/// # Errors
///
/// Returns [`SonyError`] if no candidate yields a valid `UPDT_RET_CAPABILITY` response.
pub async fn read_updt_capability<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
) -> Result<SonyUpdtCapability, SonyError> {
    let mut last_err = SonyError::Unavailable("firmware update capability unavailable".into());
    for inq in updt_inquired_type_candidates(support) {
        match session
            .exchange(&Request::table1(
                vec![UPDT_GET_CAPABILITY, inq],
                UPDT_RET_CAPABILITY,
                Some(inq),
            ))
            .await
        {
            Ok(payload) => {
                if let Some(cap) = parse_updt_capability(&payload) {
                    return Ok(cap);
                }
                last_err = SonyError::Protocol(format!(
                    "invalid UPDT_RET_CAPABILITY payload for inquired_type 0x{inq:02x}"
                ));
            }
            Err(err) => {
                if session.is_closed() {
                    return Err(err);
                }
                last_err = err;
            }
        }
    }
    Err(last_err)
}

/// Query `UPDT_GET_PARAM` (`0x36 <inq>`) and parse `UPDT_RET_PARAM` (`0x37`).
///
/// # Errors
///
/// Returns [`SonyError`] if the transport fails or the response is malformed.
pub async fn read_updt_param<S: ByteStream>(
    session: &mut Session<S>,
    inquired_type: u8,
) -> Result<SonyUpdtParam, SonyError> {
    let payload = session
        .exchange(&Request::table1(
            vec![UPDT_GET_PARAM, inquired_type],
            UPDT_RET_PARAM,
            Some(inquired_type),
        ))
        .await?;
    parse_updt_param(&payload)
        .ok_or_else(|| SonyError::Protocol("invalid UPDT_RET_PARAM payload".into()))
}

/// Enable or disable firmware update mode via `UPDT_SET_STATUS` (`0x34`) and await `0x35`.
///
/// # Errors
///
/// Returns [`SonyError`] on transport error, malformed notification, or status mismatch.
pub async fn set_updt_status<S: ByteStream>(
    session: &mut Session<S>,
    inquired_type: u8,
    status: SonyUpdtStatus,
) -> Result<(), SonyError> {
    let payload = session
        .exchange(&Request::table1(
            vec![UPDT_SET_STATUS, inquired_type, status as u8],
            UPDT_NTFY_STATUS,
            Some(inquired_type),
        ))
        .await?;
    let observed = parse_updt_status_notify(&payload, inquired_type)
        .ok_or_else(|| SonyError::Protocol("invalid UPDT_NTFY_STATUS payload".into()))?;
    if observed != status {
        return Err(SonyError::Mismatch {
            expected: format!("{status:?}"),
            observed: format!("{observed:?}"),
        });
    }
    Ok(())
}

/// Read complete Sony firmware context (device info, update capability, Automagic params, battery).
///
/// # Errors
///
/// Returns [`SonyError`] if any required MDR query fails.
pub async fn read_sony_firmware_context<S: ByteStream>(
    session: &mut Session<S>,
) -> Result<SonyFirmwareContext, SonyError> {
    let support = session.fetch_support_tables().await?;
    let info = read_device_info(session).await?;
    let capability = read_updt_capability(session, &support).await?;
    let param = read_updt_param(session, capability.inquired_type).await?;
    let battery_percent = power::read_battery(session, &support)
        .await?
        .map(|reading| reading.percent);
    Ok(SonyFirmwareContext {
        info,
        capability,
        param,
        battery_percent,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_len_str(buf: &mut Vec<u8>, text: &str) {
        buf.push(u8::try_from(text.len()).expect("short test string"));
        buf.extend_from_slice(text.as_bytes());
    }

    #[test]
    fn parses_device_info_model_name_and_fw_version() {
        let mut model = vec![0x05, 0x01];
        push_len_str(&mut model, "WH-1000XM6");
        assert_eq!(
            parse_device_info_string(&model, DEVICE_INFO_MODEL_NAME).as_deref(),
            Some("WH-1000XM6")
        );

        let mut fw = vec![0x05, 0x02];
        push_len_str(&mut fw, "1.2.3\0");
        assert_eq!(
            parse_device_info_string(&fw, DEVICE_INFO_FW_VERSION).as_deref(),
            Some("1.2.3")
        );

        assert_eq!(parse_device_info_string(&fw, DEVICE_INFO_MODEL_NAME), None);
        assert_eq!(
            parse_device_info_string(&[0x05, 0x01, 0x05, b'A', b'B'], DEVICE_INFO_MODEL_NAME),
            None
        );
    }

    #[test]
    fn parses_updt_capability_standard_and_ac_check_variants() {
        let cap = parse_updt_capability(&[0x31, 0x04, 0x03, 0x00, 0x01, 0x00]).expect("cap");
        assert_eq!(
            cap,
            SonyUpdtCapability {
                inquired_type: 0x04,
                resumable: true,
                tws: false,
                bg_transfer: true,
                needs_ac_check: false,
            }
        );

        let cap_ac =
            parse_updt_capability(&[0x31, 0x06, 0x04, 0x00, 0x00, 0x01, 0x00]).expect("cap ac");
        assert_eq!(
            cap_ac,
            SonyUpdtCapability {
                inquired_type: 0x06,
                resumable: true,
                tws: true,
                bg_transfer: false,
                needs_ac_check: true,
            }
        );

        assert_eq!(parse_updt_capability(&[0x31, 0x04, 0x02, 0x00, 0x00]), None);
        assert_eq!(
            parse_updt_capability(&[0x31, 0x04, 0x03, 0x02, 0x00, 0x00]),
            None
        );
    }

    #[test]
    fn parses_updt_param_with_and_without_auto_update() {
        let mut payload = vec![0x37, 0x04];
        push_len_str(&mut payload, "HP002");
        push_len_str(&mut payload, "MDRID298400");
        push_len_str(&mut payload, "00");
        push_len_str(&mut payload, "English");
        push_len_str(&mut payload, "0123456");
        payload.push(20);
        payload.push(10);
        push_len_str(&mut payload, "UNIQ-XM6-01");
        payload.push(0x00);

        let parsed = parse_updt_param(&payload).expect("param with auto_update");
        assert_eq!(
            parsed,
            SonyUpdtParam {
                inquired_type: 0x04,
                category_id: "HP002".to_owned(),
                service_id: "MDRID298400".to_owned(),
                nation_code: "00".to_owned(),
                language: "English".to_owned(),
                serial_number: "0123456".to_owned(),
                battery_threshold: 20,
                battery_interrupt_threshold: 10,
                unique_id: "UNIQ-XM6-01".to_owned(),
                auto_update: Some(true),
            }
        );

        payload.pop();
        payload[1] = 0x02;
        let parsed_no_auto = parse_updt_param(&payload).expect("param without auto_update");
        assert_eq!(parsed_no_auto.inquired_type, 0x02);
        assert_eq!(parsed_no_auto.auto_update, None);

        payload.push(0x01);
        payload.push(0x00);
        assert_eq!(parse_updt_param(&payload), None);
    }

    #[test]
    fn selects_updt_inquired_type_from_support_tables() {
        let xm6 = SupportTables {
            table1: vec![(0x34, 0x01)],
            table2: Vec::new(),
        };
        assert_eq!(updt_inquired_type_candidates(&xm6), vec![0x04]);

        let ac = SupportTables {
            table1: vec![(0x36, 0x01), (0x32, 0x01)],
            table2: Vec::new(),
        };
        assert_eq!(updt_inquired_type_candidates(&ac), vec![0x06, 0x07, 0x02]);

        let empty = SupportTables::default();
        assert_eq!(
            updt_inquired_type_candidates(&empty),
            vec![0x04, 0x02, 0x05, 0x06, 0x07]
        );
    }
}
