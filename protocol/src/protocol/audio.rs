//! Sony MDR v2 audio effects (DSEE Extreme, BGM Mode, 360 Upmix) and connection priority (`0xE2..=0xE9`).

use open_audioctl_transport::ByteStream;

use crate::error::SonyError;
use crate::protocol::session::{Request, Session, SupportTables};

/// Table 1 support function ID for DSEE Extreme upscaling.
pub const FN_UPSCALING_AUTO_OFF: u8 = 0xe2;
/// Table 1 support function ID for 360 Upmix for Cinema.
pub const FN_UPMIX_CINEMA: u8 = 0xe5;
/// Table 1 support function ID for Bluetooth Classic/LE connection mode priority.
pub const FN_CONNECTION_MODE_CLASSIC_LE: u8 = 0xe7;
/// Table 1 support function ID for Background Music Mode (BGM) with error code.
pub const FN_BGM_MODE_ERRORCODE: u8 = 0xeb;

const AUDIO_GET_STATUS: u8 = 0xe2;
const AUDIO_RET_STATUS: u8 = 0xe3;
const AUDIO_GET_PARAM: u8 = 0xe6;
const AUDIO_RET_PARAM: u8 = 0xe7;
const AUDIO_SET_PARAM: u8 = 0xe8;
const AUDIO_NTFY_PARAM: u8 = 0xe9;

const INQ_UPSCALING: u8 = 0x01;
const INQ_UPMIX_CINEMA: u8 = 0x04;
const INQ_CONN_MODE_CLASSIC_LE: u8 = 0x05;
const INQ_BGM_ERRORCODE: u8 = 0x09;

/// Feature enablement and optional Sony restriction code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioFeatureStatus {
    /// Whether the feature is currently writable.
    pub enabled: bool,
    /// Optional raw Sony restriction byte when disabled.
    pub reason_code: Option<u8>,
}

/// Room acoustic size for Background Music Mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BgmRoomSize {
    /// Small room ("My Room", `0x00`).
    Small,
    /// Medium room ("Living Room", `0x01`).
    Middle,
    /// Large space ("Cafe", `0x02`).
    Large,
}

impl BgmRoomSize {
    /// Wire option string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Middle => "middle",
            Self::Large => "large",
        }
    }

    /// Encode to Sony wire byte.
    #[must_use]
    pub const fn byte(self) -> u8 {
        match self {
            Self::Small => 0x00,
            Self::Middle => 0x01,
            Self::Large => 0x02,
        }
    }

    /// Decode from Sony wire byte.
    #[must_use]
    pub const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0x00 => Some(Self::Small),
            0x01 => Some(Self::Middle),
            0x02 => Some(Self::Large),
            _ => None,
        }
    }

    /// Parse from wire option string.
    #[must_use]
    pub fn from_str_name(s: &str) -> Option<Self> {
        match s {
            "small" => Some(Self::Small),
            "middle" => Some(Self::Middle),
            "large" => Some(Self::Large),
            _ => None,
        }
    }
}

/// Bluetooth Classic/LE connection priority mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionMode {
    /// Prioritize sound quality (`0x00`).
    SoundQuality,
    /// Prioritize stable connection (`0x01`).
    ConnectionQuality,
    /// Prioritize low latency (`0x02`).
    LowLatency,
}

impl ConnectionMode {
    /// Wire option string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SoundQuality => "soundQuality",
            Self::ConnectionQuality => "connectionQuality",
            Self::LowLatency => "lowLatency",
        }
    }

    /// Encode to Sony wire byte.
    #[must_use]
    pub const fn byte(self) -> u8 {
        match self {
            Self::SoundQuality => 0x00,
            Self::ConnectionQuality => 0x01,
            Self::LowLatency => 0x02,
        }
    }

    /// Decode from Sony wire byte.
    #[must_use]
    pub const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0x00 => Some(Self::SoundQuality),
            0x01 => Some(Self::ConnectionQuality),
            0x02 => Some(Self::LowLatency),
            _ => None,
        }
    }

    /// Parse from wire option string.
    #[must_use]
    pub fn from_str_name(s: &str) -> Option<Self> {
        match s {
            "soundQuality" => Some(Self::SoundQuality),
            "connectionQuality" => Some(Self::ConnectionQuality),
            "lowLatency" => Some(Self::LowLatency),
            _ => None,
        }
    }
}

/// State of DSEE Extreme upscaling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpscalingState {
    /// Feature availability.
    pub status: AudioFeatureStatus,
    /// Whether upscaling is enabled.
    pub enabled: bool,
}

/// State of Background Music Mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BgmState {
    /// Feature availability.
    pub status: AudioFeatureStatus,
    /// Whether BGM mode is active.
    pub enabled: bool,
    /// Selected virtual room size.
    pub room_size: BgmRoomSize,
}

/// State of 360 Upmix for Cinema.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpmixCinemaState {
    /// Feature availability.
    pub status: AudioFeatureStatus,
    /// Whether 360 Upmix is enabled.
    pub enabled: bool,
}

/// Combined audio effects reading (`sound` section).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AudioEffectsState {
    /// DSEE Extreme state when supported.
    pub upscaling: Option<UpscalingState>,
    /// BGM Mode state when supported.
    pub bgm: Option<BgmState>,
    /// 360 Upmix state when supported.
    pub upmix_cinema: Option<UpmixCinemaState>,
}

/// Bluetooth connection priority reading (`power` section).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConnectionModeState {
    /// Feature availability.
    pub status: AudioFeatureStatus,
    /// Current connection priority mode.
    pub mode: ConnectionMode,
}

/// Parse `AUDIO_RET_STATUS` (`0xE3 <inq> <enable> [reason]`).
#[must_use]
pub fn parse_enable_status(payload: &[u8], inq: u8) -> Option<AudioFeatureStatus> {
    if payload.len() < 3 || payload[0] != AUDIO_RET_STATUS || payload[1] != inq {
        return None;
    }
    let enabled = match payload[2] {
        0x00 => true,
        0x01 => false,
        _ => return None,
    };
    let reason_code = if enabled {
        None
    } else {
        payload.get(3).copied()
    };
    Some(AudioFeatureStatus {
        enabled,
        reason_code,
    })
}

/// Parse DSEE Extreme parameter (`0xE7`/`0xE9 0x01 <val>`).
#[must_use]
pub fn parse_upscaling(payload: &[u8]) -> Option<bool> {
    (payload.len() == 3
        && matches!(payload[0], AUDIO_RET_PARAM | AUDIO_NTFY_PARAM)
        && payload[1] == INQ_UPSCALING)
        .then_some(payload[2])
        .and_then(|v| match v {
            0x00 => Some(false),
            0x01 => Some(true),
            _ => None,
        })
}

/// Parse BGM Mode parameter (`0xE7`/`0xE9 0x09 <on_off> <room>`).
#[must_use]
pub fn parse_bgm(payload: &[u8]) -> Option<(bool, BgmRoomSize)> {
    if payload.len() != 4
        || !matches!(payload[0], AUDIO_RET_PARAM | AUDIO_NTFY_PARAM)
        || payload[1] != INQ_BGM_ERRORCODE
    {
        return None;
    }
    let on = match payload[2] {
        0x00 => true,
        0x01 => false,
        _ => return None,
    };
    let room = BgmRoomSize::from_byte(payload[3])?;
    Some((on, room))
}

/// Parse 360 Upmix parameter (`0xE7`/`0xE9 0x04 <on_off>`).
#[must_use]
pub fn parse_upmix_cinema(payload: &[u8]) -> Option<bool> {
    (payload.len() == 3
        && matches!(payload[0], AUDIO_RET_PARAM | AUDIO_NTFY_PARAM)
        && payload[1] == INQ_UPMIX_CINEMA)
        .then_some(payload[2])
        .and_then(|v| match v {
            0x00 => Some(true),
            0x01 => Some(false),
            _ => None,
        })
}

/// Parse Bluetooth connection priority mode (`0xE7`/`0xE9 0x05 <mode>`).
#[must_use]
pub fn parse_connection_mode(payload: &[u8]) -> Option<ConnectionMode> {
    if payload.len() != 3
        || !matches!(payload[0], AUDIO_RET_PARAM | AUDIO_NTFY_PARAM)
        || payload[1] != INQ_CONN_MODE_CLASSIC_LE
    {
        return None;
    }
    ConnectionMode::from_byte(payload[2])
}

/// Read all supported Sony audio effect settings (DSEE, BGM, 360 Upmix).
///
/// # Errors
///
/// Returns [`SonyError`] on transport or session error.
pub async fn read_effects<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
) -> Result<AudioEffectsState, SonyError> {
    let mut out = AudioEffectsState::default();

    if support.has_t1(FN_UPSCALING_AUTO_OFF) {
        let st = session
            .exchange(&Request::table1(
                vec![AUDIO_GET_STATUS, INQ_UPSCALING],
                AUDIO_RET_STATUS,
                Some(INQ_UPSCALING),
            ))
            .await?;
        let par = session
            .exchange(&Request::table1(
                vec![AUDIO_GET_PARAM, INQ_UPSCALING],
                AUDIO_RET_PARAM,
                Some(INQ_UPSCALING),
            ))
            .await?;
        let status = parse_enable_status(&st, INQ_UPSCALING).unwrap_or(AudioFeatureStatus {
            enabled: false,
            reason_code: None,
        });
        if let Some(enabled) = parse_upscaling(&par) {
            out.upscaling = Some(UpscalingState { status, enabled });
        }
    }

    if support.has_t1(FN_BGM_MODE_ERRORCODE) {
        let st = session
            .exchange(&Request::table1(
                vec![AUDIO_GET_STATUS, INQ_BGM_ERRORCODE],
                AUDIO_RET_STATUS,
                Some(INQ_BGM_ERRORCODE),
            ))
            .await?;
        let par = session
            .exchange(&Request::table1(
                vec![AUDIO_GET_PARAM, INQ_BGM_ERRORCODE],
                AUDIO_RET_PARAM,
                Some(INQ_BGM_ERRORCODE),
            ))
            .await?;
        let status = parse_enable_status(&st, INQ_BGM_ERRORCODE).unwrap_or(AudioFeatureStatus {
            enabled: false,
            reason_code: None,
        });
        if let Some((enabled, room_size)) = parse_bgm(&par) {
            out.bgm = Some(BgmState {
                status,
                enabled,
                room_size,
            });
        }
    }

    if support.has_t1(FN_UPMIX_CINEMA) {
        let st = session
            .exchange(&Request::table1(
                vec![AUDIO_GET_STATUS, INQ_UPMIX_CINEMA],
                AUDIO_RET_STATUS,
                Some(INQ_UPMIX_CINEMA),
            ))
            .await?;
        let par = session
            .exchange(&Request::table1(
                vec![AUDIO_GET_PARAM, INQ_UPMIX_CINEMA],
                AUDIO_RET_PARAM,
                Some(INQ_UPMIX_CINEMA),
            ))
            .await?;
        let status = parse_enable_status(&st, INQ_UPMIX_CINEMA).unwrap_or(AudioFeatureStatus {
            enabled: false,
            reason_code: None,
        });
        if let Some(enabled) = parse_upmix_cinema(&par) {
            out.upmix_cinema = Some(UpmixCinemaState { status, enabled });
        }
    }

    Ok(out)
}

/// Read Sony Bluetooth connection priority mode when supported.
///
/// # Errors
///
/// Returns [`SonyError`] on transport or session error.
pub async fn read_connection_mode<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
) -> Result<Option<ConnectionModeState>, SonyError> {
    if !support.has_t1(FN_CONNECTION_MODE_CLASSIC_LE) {
        return Ok(None);
    }
    let st = session
        .exchange(&Request::table1(
            vec![AUDIO_GET_STATUS, INQ_CONN_MODE_CLASSIC_LE],
            AUDIO_RET_STATUS,
            Some(INQ_CONN_MODE_CLASSIC_LE),
        ))
        .await?;
    let par = session
        .exchange(&Request::table1(
            vec![AUDIO_GET_PARAM, INQ_CONN_MODE_CLASSIC_LE],
            AUDIO_RET_PARAM,
            Some(INQ_CONN_MODE_CLASSIC_LE),
        ))
        .await?;
    let status = parse_enable_status(&st, INQ_CONN_MODE_CLASSIC_LE).unwrap_or(AudioFeatureStatus {
        enabled: false,
        reason_code: None,
    });
    let Some(mode) = parse_connection_mode(&par) else {
        return Ok(None);
    };
    Ok(Some(ConnectionModeState { status, mode }))
}

/// Set DSEE Extreme upscaling enabled/disabled.
///
/// # Errors
///
/// Returns [`SonyError`] on unsupported feature, transport failure, or confirmation mismatch.
pub async fn set_upscaling<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
    target: bool,
) -> Result<(), SonyError> {
    if !support.has_t1(FN_UPSCALING_AUTO_OFF) {
        return Err(SonyError::Unavailable(
            "dsee upscaling not supported".into(),
        ));
    }
    let par = session
        .exchange(&Request::table1(
            vec![AUDIO_GET_PARAM, INQ_UPSCALING],
            AUDIO_RET_PARAM,
            Some(INQ_UPSCALING),
        ))
        .await?;
    if parse_upscaling(&par) == Some(target) {
        return Ok(());
    }
    let ntfy = session
        .exchange(&Request::table1(
            vec![AUDIO_SET_PARAM, INQ_UPSCALING, u8::from(target)],
            AUDIO_NTFY_PARAM,
            Some(INQ_UPSCALING),
        ))
        .await?;
    if parse_upscaling(&ntfy) != Some(target) {
        return Err(SonyError::Mismatch {
            expected: target.to_string(),
            observed: format!("{:?}", parse_upscaling(&ntfy)),
        });
    }
    Ok(())
}

/// Set Background Music Mode enabled state while preserving room size.
///
/// # Errors
///
/// Returns [`SonyError`] on unsupported feature, transport failure, or mismatch.
pub async fn set_bgm_enabled<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
    target_on: bool,
) -> Result<(), SonyError> {
    set_bgm_inner(session, support, Some(target_on), None).await
}

/// Set Background Music Mode virtual room size while preserving enabled state.
///
/// # Errors
///
/// Returns [`SonyError`] on unsupported feature, transport failure, or mismatch.
pub async fn set_bgm_room_size<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
    target_room: BgmRoomSize,
) -> Result<(), SonyError> {
    set_bgm_inner(session, support, None, Some(target_room)).await
}

async fn set_bgm_inner<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
    new_on: Option<bool>,
    new_room: Option<BgmRoomSize>,
) -> Result<(), SonyError> {
    if !support.has_t1(FN_BGM_MODE_ERRORCODE) {
        return Err(SonyError::Unavailable("bgm mode not supported".into()));
    }
    let par = session
        .exchange(&Request::table1(
            vec![AUDIO_GET_PARAM, INQ_BGM_ERRORCODE],
            AUDIO_RET_PARAM,
            Some(INQ_BGM_ERRORCODE),
        ))
        .await?;
    let (cur_on, cur_room) =
        parse_bgm(&par).ok_or_else(|| SonyError::Protocol("invalid bgm param".into()))?;
    let target_on = new_on.unwrap_or(cur_on);
    let target_room = new_room.unwrap_or(cur_room);
    if (target_on, target_room) == (cur_on, cur_room) {
        return Ok(());
    }
    let ntfy = session
        .exchange(&Request::table1(
            vec![
                AUDIO_SET_PARAM,
                INQ_BGM_ERRORCODE,
                u8::from(!target_on),
                target_room.byte(),
            ],
            AUDIO_NTFY_PARAM,
            Some(INQ_BGM_ERRORCODE),
        ))
        .await?;
    if parse_bgm(&ntfy) != Some((target_on, target_room)) {
        return Err(SonyError::Mismatch {
            expected: format!("{target_on}/{}", target_room.as_str()),
            observed: format!("{:?}", parse_bgm(&ntfy)),
        });
    }
    Ok(())
}

/// Set 360 Upmix for Cinema enabled/disabled.
///
/// # Errors
///
/// Returns [`SonyError`] on unsupported feature, transport failure, or mismatch.
pub async fn set_upmix_cinema<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
    target: bool,
) -> Result<(), SonyError> {
    if !support.has_t1(FN_UPMIX_CINEMA) {
        return Err(SonyError::Unavailable("360 upmix not supported".into()));
    }
    let par = session
        .exchange(&Request::table1(
            vec![AUDIO_GET_PARAM, INQ_UPMIX_CINEMA],
            AUDIO_RET_PARAM,
            Some(INQ_UPMIX_CINEMA),
        ))
        .await?;
    if parse_upmix_cinema(&par) == Some(target) {
        return Ok(());
    }
    let ntfy = session
        .exchange(&Request::table1(
            vec![AUDIO_SET_PARAM, INQ_UPMIX_CINEMA, u8::from(!target)],
            AUDIO_NTFY_PARAM,
            Some(INQ_UPMIX_CINEMA),
        ))
        .await?;
    if parse_upmix_cinema(&ntfy) != Some(target) {
        return Err(SonyError::Mismatch {
            expected: target.to_string(),
            observed: format!("{:?}", parse_upmix_cinema(&ntfy)),
        });
    }
    Ok(())
}

/// Set Bluetooth Classic/LE connection mode priority (may drop the headset link briefly).
///
/// Caller MUST enforce confirmation BEFORE calling this function.
///
/// # Errors
///
/// Returns [`SonyError`] on unsupported feature or transport failure.
pub async fn set_connection_mode<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
    target: ConnectionMode,
) -> Result<(), SonyError> {
    if !support.has_t1(FN_CONNECTION_MODE_CLASSIC_LE) {
        return Err(SonyError::Unavailable(
            "connection mode not supported".into(),
        ));
    }
    let _ = session
        .exchange(&Request::table1(
            vec![AUDIO_SET_PARAM, INQ_CONN_MODE_CLASSIC_LE, target.byte()],
            AUDIO_NTFY_PARAM,
            Some(INQ_CONN_MODE_CLASSIC_LE),
        ))
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_live_xm6_audio_samples() {
        assert_eq!(parse_upscaling(&[0xe7, 0x01, 0x01]), Some(true));
        assert_eq!(parse_upscaling(&[0xe7, 0x01, 0x00]), Some(false));
        assert_eq!(
            parse_bgm(&[0xe7, 0x09, 0x01, 0x01]),
            Some((false, BgmRoomSize::Middle))
        );
        assert_eq!(
            parse_bgm(&[0xe7, 0x09, 0x00, 0x02]),
            Some((true, BgmRoomSize::Large))
        );
        assert_eq!(parse_upmix_cinema(&[0xe7, 0x04, 0x01]), Some(false));
        assert_eq!(parse_upmix_cinema(&[0xe7, 0x04, 0x00]), Some(true));
        assert_eq!(
            parse_connection_mode(&[0xe7, 0x05, 0x00]),
            Some(ConnectionMode::SoundQuality)
        );
    }
}
