//! Sony MDR v2 Speak-to-Chat (`0x0C`) and pause-when-removed wearing detection (`0x01`).

use open_audioctl_transport::ByteStream;

use crate::error::SonyError;
use crate::protocol::session::{Request, Session, SupportTables};

/// Table 1 support function ID for playback pause/resume by wearing detection.
pub const FN_PLAYBACK_BY_WEARING: u8 = 0xf1;
/// Table 1 support function ID for Speak-to-Chat Type 2.
pub const FN_SMART_TALKING_MODE_TYPE2: u8 = 0xfc;

const SYS_GET_STATUS: u8 = 0xf2;
const SYS_RET_STATUS: u8 = 0xf3;
const SYS_SET_STATUS: u8 = 0xf4;
const SYS_NTFY_STATUS: u8 = 0xf5;
const SYS_GET_PARAM: u8 = 0xf6;
const SYS_RET_PARAM: u8 = 0xf7;
const SYS_SET_PARAM: u8 = 0xf8;
const SYS_NTFY_PARAM: u8 = 0xf9;

const INQ_WEAR: u8 = 0x01;
const INQ_STC_T2: u8 = 0x0c;

/// Voice detection sensitivity for Speak-to-Chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeakToChatSensitivity {
    /// Automatic sensitivity (`0x00`).
    Auto,
    /// High sensitivity (`0x01`).
    High,
    /// Low sensitivity (`0x02`).
    Low,
}

impl SpeakToChatSensitivity {
    /// Wire option string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::High => "high",
            Self::Low => "low",
        }
    }

    /// Encode to Sony wire byte.
    #[must_use]
    pub const fn byte(self) -> u8 {
        match self {
            Self::Auto => 0x00,
            Self::High => 0x01,
            Self::Low => 0x02,
        }
    }

    /// Decode from Sony wire byte.
    #[must_use]
    pub const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0x00 => Some(Self::Auto),
            0x01 => Some(Self::High),
            0x02 => Some(Self::Low),
            _ => None,
        }
    }

    /// Parse from wire string name.
    #[must_use]
    pub fn from_str_name(s: &str) -> Option<Self> {
        match s {
            "auto" => Some(Self::Auto),
            "high" => Some(Self::High),
            "low" => Some(Self::Low),
            _ => None,
        }
    }
}

/// Duration before Speak-to-Chat automatically closes after speech stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeakToChatOutTime {
    /// Fast — 5 seconds (`0x00`).
    Fast,
    /// Standard — 15 seconds (`0x01`).
    Mid,
    /// Slow — 30 seconds (`0x02`).
    Slow,
    /// Do not close automatically (`0x03`).
    None,
}

impl SpeakToChatOutTime {
    /// Wire option string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Mid => "mid",
            Self::Slow => "slow",
            Self::None => "none",
        }
    }

    /// Encode to Sony wire byte.
    #[must_use]
    pub const fn byte(self) -> u8 {
        match self {
            Self::Fast => 0x00,
            Self::Mid => 0x01,
            Self::Slow => 0x02,
            Self::None => 0x03,
        }
    }

    /// Decode from Sony wire byte.
    #[must_use]
    pub const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0x00 => Some(Self::Fast),
            0x01 => Some(Self::Mid),
            0x02 => Some(Self::Slow),
            0x03 => Some(Self::None),
            _ => None,
        }
    }

    /// Parse from wire string name.
    #[must_use]
    pub fn from_str_name(s: &str) -> Option<Self> {
        match s {
            "fast" => Some(Self::Fast),
            "mid" => Some(Self::Mid),
            "slow" => Some(Self::Slow),
            "none" => Some(Self::None),
            _ => None,
        }
    }
}

/// Speak-to-Chat settings snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpeakToChatState {
    /// Whether Speak-to-Chat is enabled.
    pub enabled: bool,
    /// Voice detection sensitivity.
    pub sensitivity: SpeakToChatSensitivity,
    /// Auto-close duration.
    pub out_time: SpeakToChatOutTime,
}

/// Pause-when-removed wearing detection state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WearingPlaybackState {
    /// Whether the setting is currently writable.
    pub available: bool,
    /// Whether pause-when-removed is enabled.
    pub enabled: bool,
}

/// Combined Speak-to-Chat and wearing-detection snapshot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SystemSpeechState {
    /// Speak-to-Chat state when supported.
    pub speak_to_chat: Option<SpeakToChatState>,
    /// Wearing playback state when supported.
    pub playback_by_wearing: Option<WearingPlaybackState>,
}

/// Parse `SYSTEM_{RET,NTFY}_PARAM(PLAYBACK_CONTROL_BY_WEARING)` (`0xF7`/`0xF9 0x01 <val>`).
#[must_use]
pub fn parse_wear(payload: &[u8]) -> Option<bool> {
    (payload.len() == 3
        && matches!(payload[0], SYS_RET_PARAM | SYS_NTFY_PARAM)
        && payload[1] == INQ_WEAR)
        .then_some(payload[2])
        .and_then(|v| match v {
            0x00 => Some(true),
            0x01 => Some(false),
            _ => None,
        })
}

/// Parse `SYSTEM_{RET,NTFY}_STATUS(SMART_TALKING_MODE_TYPE2)` (`0xF3`/`0xF5 0x0C <on> <second>`).
#[must_use]
pub fn parse_stc_status(payload: &[u8]) -> Option<(bool, bool)> {
    if payload.len() != 4
        || !matches!(payload[0], SYS_RET_STATUS | SYS_NTFY_STATUS)
        || payload[1] != INQ_STC_T2
    {
        return None;
    }
    let on = match payload[2] {
        0x00 => true,
        0x01 => false,
        _ => return None,
    };
    let second_on = match payload[3] {
        0x00 => true,
        0x01 => false,
        _ => return None,
    };
    Some((on, second_on))
}

/// Parse `SYSTEM_{RET,NTFY}_PARAM(SMART_TALKING_MODE_TYPE2)` (`0xF7`/`0xF9 0x0C <sens> <out>`).
#[must_use]
pub fn parse_stc_param(payload: &[u8]) -> Option<(SpeakToChatSensitivity, SpeakToChatOutTime)> {
    if payload.len() != 4
        || !matches!(payload[0], SYS_RET_PARAM | SYS_NTFY_PARAM)
        || payload[1] != INQ_STC_T2
    {
        return None;
    }
    let sens = SpeakToChatSensitivity::from_byte(payload[2])?;
    let out_time = SpeakToChatOutTime::from_byte(payload[3])?;
    Some((sens, out_time))
}

/// Read Speak-to-Chat and pause-when-removed wearing settings.
///
/// # Errors
///
/// Returns [`SonyError`] on session transport failure.
pub async fn read_speech<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
) -> Result<SystemSpeechState, SonyError> {
    let mut out = SystemSpeechState::default();

    if support.has_t1(FN_SMART_TALKING_MODE_TYPE2) {
        let st = session
            .exchange(&Request::table1(
                vec![SYS_GET_STATUS, INQ_STC_T2],
                SYS_RET_STATUS,
                Some(INQ_STC_T2),
            ))
            .await?;
        let par = session
            .exchange(&Request::table1(
                vec![SYS_GET_PARAM, INQ_STC_T2],
                SYS_RET_PARAM,
                Some(INQ_STC_T2),
            ))
            .await?;
        if let (Some((enabled, _active)), Some((sensitivity, out_time))) =
            (parse_stc_status(&st), parse_stc_param(&par))
        {
            out.speak_to_chat = Some(SpeakToChatState {
                enabled,
                sensitivity,
                out_time,
            });
        }
    }

    if support.has_t1(FN_PLAYBACK_BY_WEARING) {
        let st = session
            .exchange(&Request::table1(
                vec![SYS_GET_STATUS, INQ_WEAR],
                SYS_RET_STATUS,
                Some(INQ_WEAR),
            ))
            .await?;
        let par = session
            .exchange(&Request::table1(
                vec![SYS_GET_PARAM, INQ_WEAR],
                SYS_RET_PARAM,
                Some(INQ_WEAR),
            ))
            .await?;
        let available = st.get(2).copied() == Some(0x00);
        if let Some(enabled) = parse_wear(&par) {
            out.playback_by_wearing = Some(WearingPlaybackState { available, enabled });
        }
    }

    Ok(out)
}

/// Enable or disable Speak-to-Chat.
///
/// # Errors
///
/// Returns [`SonyError`] on unsupported feature, protocol error, or mismatch.
pub async fn set_smart_talking_enabled<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
    target: bool,
) -> Result<(), SonyError> {
    if !support.has_t1(FN_SMART_TALKING_MODE_TYPE2) {
        return Err(SonyError::Unavailable(
            "speak-to-chat is not supported".into(),
        ));
    }
    let cur_st = session
        .exchange(&Request::table1(
            vec![SYS_GET_STATUS, INQ_STC_T2],
            SYS_RET_STATUS,
            Some(INQ_STC_T2),
        ))
        .await?;
    let (cur_on, cur_second) = parse_stc_status(&cur_st)
        .ok_or_else(|| SonyError::Protocol("invalid speak-to-chat status".into()))?;
    if cur_on == target {
        return Ok(());
    }
    let ntfy = session
        .exchange(&Request::table1(
            vec![
                SYS_SET_STATUS,
                INQ_STC_T2,
                u8::from(!target),
                u8::from(!cur_second),
            ],
            SYS_NTFY_STATUS,
            Some(INQ_STC_T2),
        ))
        .await?;
    if parse_stc_status(&ntfy) != Some((target, cur_second)) {
        return Err(SonyError::Mismatch {
            expected: format!("{target}/{cur_second}"),
            observed: format!("{:?}", parse_stc_status(&ntfy)),
        });
    }
    Ok(())
}

/// Set Speak-to-Chat voice sensitivity while preserving auto-close timeout.
///
/// # Errors
///
/// Returns [`SonyError`] on unsupported feature, protocol error, or mismatch.
pub async fn set_smart_talking_sensitivity<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
    sensitivity: SpeakToChatSensitivity,
) -> Result<(), SonyError> {
    set_stc_param_inner(session, support, Some(sensitivity), None).await
}

/// Set Speak-to-Chat auto-close timeout while preserving voice sensitivity.
///
/// # Errors
///
/// Returns [`SonyError`] on unsupported feature, protocol error, or mismatch.
pub async fn set_smart_talking_out_time<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
    out_time: SpeakToChatOutTime,
) -> Result<(), SonyError> {
    set_stc_param_inner(session, support, None, Some(out_time)).await
}

async fn set_stc_param_inner<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
    new_sens: Option<SpeakToChatSensitivity>,
    new_out: Option<SpeakToChatOutTime>,
) -> Result<(), SonyError> {
    if !support.has_t1(FN_SMART_TALKING_MODE_TYPE2) {
        return Err(SonyError::Unavailable(
            "speak-to-chat is not supported".into(),
        ));
    }
    let par = session
        .exchange(&Request::table1(
            vec![SYS_GET_PARAM, INQ_STC_T2],
            SYS_RET_PARAM,
            Some(INQ_STC_T2),
        ))
        .await?;
    let (cur_sens, cur_out) = parse_stc_param(&par)
        .ok_or_else(|| SonyError::Protocol("invalid speak-to-chat param".into()))?;
    let sens = new_sens.unwrap_or(cur_sens);
    let out_time = new_out.unwrap_or(cur_out);
    if (sens, out_time) == (cur_sens, cur_out) {
        return Ok(());
    }
    let ntfy = session
        .exchange(&Request::table1(
            vec![SYS_SET_PARAM, INQ_STC_T2, sens.byte(), out_time.byte()],
            SYS_NTFY_PARAM,
            Some(INQ_STC_T2),
        ))
        .await?;
    if parse_stc_param(&ntfy) != Some((sens, out_time)) {
        return Err(SonyError::Mismatch {
            expected: format!("{}/{}", sens.as_str(), out_time.as_str()),
            observed: format!("{:?}", parse_stc_param(&ntfy)),
        });
    }
    Ok(())
}

/// Enable or disable pause-when-removed wearing detection.
///
/// # Errors
///
/// Returns [`SonyError`] on unsupported feature, transport failure, or mismatch.
pub async fn set_playback_by_wearing<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
    target: bool,
) -> Result<(), SonyError> {
    if !support.has_t1(FN_PLAYBACK_BY_WEARING) {
        return Err(SonyError::Unavailable(
            "wearing playback is not supported".into(),
        ));
    }
    let par = session
        .exchange(&Request::table1(
            vec![SYS_GET_PARAM, INQ_WEAR],
            SYS_RET_PARAM,
            Some(INQ_WEAR),
        ))
        .await?;
    if parse_wear(&par) == Some(target) {
        return Ok(());
    }
    let ntfy = session
        .exchange(&Request::table1(
            vec![SYS_SET_PARAM, INQ_WEAR, u8::from(!target)],
            SYS_NTFY_PARAM,
            Some(INQ_WEAR),
        ))
        .await?;
    if parse_wear(&ntfy) != Some(target) {
        return Err(SonyError::Mismatch {
            expected: target.to_string(),
            observed: format!("{:?}", parse_wear(&ntfy)),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_live_xm6_wear_and_stc_samples() {
        assert_eq!(parse_wear(&[0xf7, 0x01, 0x00]), Some(true));
        assert_eq!(parse_wear(&[0xf7, 0x01, 0x01]), Some(false));
        assert_eq!(
            parse_stc_param(&[0xf7, 0x0c, 0x01, 0x01]),
            Some((SpeakToChatSensitivity::High, SpeakToChatOutTime::Mid))
        );
        assert_eq!(
            parse_stc_status(&[0xf3, 0x0c, 0x00, 0x00]),
            Some((true, true))
        );
        assert_eq!(parse_stc_status(&[0xf3, 0x03, 0x02, 0x01, 0x01]), None);
    }
}
