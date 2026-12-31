//! Sony MDR v2 voice guidance settings (`0x42`, Table 2).

use open_audioctl_transport::ByteStream;

use crate::error::SonyError;
use crate::protocol::session::{Request, Session, SupportTables};

/// Table 2 support function ID for voice guidance.
pub const FN_VOICE_GUIDANCE_T2: u8 = 0x42;

const VG_GET_CAP: u8 = 0x40;
const VG_RET_CAP: u8 = 0x41;
const VG_GET_PARAM: u8 = 0x46;
const VG_RET_PARAM: u8 = 0x47;
const VG_SET_PARAM: u8 = 0x48;
const VG_NTFY_PARAM: u8 = 0x49;

const INQ_LANG: u8 = 0x01;
const INQ_VOLUME: u8 = 0x20;

/// Voice guidance state read from the headset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceGuidanceState {
    /// Whether voice guidance announcements are enabled.
    pub enabled: bool,
    /// Active installed language code.
    pub language_code: u8,
    /// Installed language codes reported by capability query.
    pub available_languages: Vec<u8>,
    /// Optional relative announcement volume (`-2..=2`).
    pub volume: Option<i8>,
}

/// Format a voice guidance language code as its wire option string (`"0x01"`).
#[must_use]
pub fn language_key(code: u8) -> String {
    format!("0x{code:02x}")
}

/// Parse a voice guidance language wire option string (`"0x01"` or `"01"`).
#[must_use]
pub fn parse_language_key(raw: &str) -> Option<u8> {
    u8::from_str_radix(raw.strip_prefix("0x").unwrap_or(raw), 16).ok()
}

/// Endonym label for known Sony voice-guidance language codes.
///
/// CJK languages include an English label alongside native script. Returns `None` for
/// unrecognized codes so the driver falls back to its localized unknown-language string.
#[must_use]
pub const fn language_label(code: u8) -> Option<&'static str> {
    match code {
        0x01 => Some("English"),
        0x02 => Some("Français"),
        0x03 => Some("Deutsch"),
        0x04 => Some("Español"),
        0x05 => Some("Italiano"),
        0x06 => Some("Português"),
        0x07 => Some("Nederlands"),
        0x08 => Some("Svenska"),
        0x09 => Some("Suomi"),
        0x0a => Some("Русский"),
        0x0b => Some("日本語 · Japanese"),
        0x0d => Some("Português (BR)"),
        0x0f => Some("한국어 · Korean"),
        0x10 => Some("Türkçe"),
        0xf0 => Some("中文 · Chinese"),
        _ => None,
    }
}

/// Parse `VOICE_GUIDANCE_{RET,NTFY}_PARAM(LANGUAGE)` (`0x47`/`0x49 0x01 <on_off> <lang>`).
#[must_use]
pub fn parse_vg_param(payload: &[u8]) -> Option<(bool, u8)> {
    if payload.len() != 4
        || !matches!(payload[0], VG_RET_PARAM | VG_NTFY_PARAM)
        || payload[1] != INQ_LANG
    {
        return None;
    }
    let on = match payload[2] {
        0x00 => true,
        0x01 => false,
        _ => return None,
    };
    Some((on, payload[3]))
}

/// Parse `VOICE_GUIDANCE_RET_CAPABILITY(LANGUAGE)` (`0x41 0x01 ... <count> <langs...>`).
#[must_use]
pub fn parse_vg_languages(payload: &[u8]) -> Option<Vec<u8>> {
    if payload.len() < 8 || payload[0] != VG_RET_CAP || payload[1] != INQ_LANG {
        return None;
    }
    let count = usize::from(payload[7]);
    if payload.len() != 8 + count {
        return None;
    }
    Some(payload[8..].to_vec())
}

/// Parse `VOICE_GUIDANCE_{RET,NTFY}_PARAM(VOLUME)` (`0x47`/`0x49 0x20 <i8>`).
#[must_use]
pub fn parse_vg_volume(payload: &[u8]) -> Option<i8> {
    if payload.len() != 3
        || !matches!(payload[0], VG_RET_PARAM | VG_NTFY_PARAM)
        || payload[1] != INQ_VOLUME
    {
        return None;
    }
    let v = i8::from_be_bytes([payload[2]]);
    (-2..=2).contains(&v).then_some(v)
}

/// Read voice guidance settings from Table 2 when supported.
///
/// # Errors
///
/// Returns [`SonyError`] if the session fails.
pub async fn read_voice_guidance<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
) -> Result<Option<VoiceGuidanceState>, SonyError> {
    if !support.has_t2(FN_VOICE_GUIDANCE_T2) {
        return Ok(None);
    }

    let available_languages = match session
        .exchange(&Request::table2(
            vec![VG_GET_CAP, INQ_LANG],
            VG_RET_CAP,
            Some(INQ_LANG),
        ))
        .await
    {
        Ok(p) => parse_vg_languages(&p).unwrap_or_default(),
        Err(err) if session.is_closed() => return Err(err),
        Err(_) => Vec::new(),
    };

    let par = session
        .exchange(&Request::table2(
            vec![VG_GET_PARAM, INQ_LANG],
            VG_RET_PARAM,
            Some(INQ_LANG),
        ))
        .await?;
    let Some((enabled, language_code)) = parse_vg_param(&par) else {
        return Ok(None);
    };

    let volume = match session
        .exchange(&Request::table2(
            vec![VG_GET_PARAM, INQ_VOLUME],
            VG_RET_PARAM,
            Some(INQ_VOLUME),
        ))
        .await
    {
        Ok(vp) => parse_vg_volume(&vp),
        Err(err) if session.is_closed() => return Err(err),
        Err(_) => None,
    };

    Ok(Some(VoiceGuidanceState {
        enabled,
        language_code,
        available_languages,
        volume,
    }))
}

/// Enable or disable voice guidance while preserving the active language.
///
/// # Errors
///
/// Returns [`SonyError`] on unsupported feature, protocol error, or mismatch.
pub async fn set_voice_guidance_enabled<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
    target_on: bool,
) -> Result<(), SonyError> {
    set_vg_lang_inner(session, support, Some(target_on), None).await
}

/// Switch voice guidance language to an installed language code while preserving enabled state.
///
/// # Errors
///
/// Returns [`SonyError`] on unsupported feature, uninstalled language, protocol error, or mismatch.
pub async fn set_voice_guidance_language<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
    language_code: u8,
) -> Result<(), SonyError> {
    set_vg_lang_inner(session, support, None, Some(language_code)).await
}

async fn set_vg_lang_inner<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
    new_on: Option<bool>,
    new_lang: Option<u8>,
) -> Result<(), SonyError> {
    if !support.has_t2(FN_VOICE_GUIDANCE_T2) {
        return Err(SonyError::Unavailable(
            "voice guidance is not supported".into(),
        ));
    }
    let par = session
        .exchange(&Request::table2(
            vec![VG_GET_PARAM, INQ_LANG],
            VG_RET_PARAM,
            Some(INQ_LANG),
        ))
        .await?;
    let (cur_on, cur_lang) = parse_vg_param(&par)
        .ok_or_else(|| SonyError::Protocol("invalid voice guidance param".into()))?;

    let target_lang = if let Some(code) = new_lang {
        let cap_p = session
            .exchange(&Request::table2(
                vec![VG_GET_CAP, INQ_LANG],
                VG_RET_CAP,
                Some(INQ_LANG),
            ))
            .await?;
        let langs = parse_vg_languages(&cap_p).unwrap_or_default();
        if !langs.contains(&code) {
            return Err(SonyError::InvalidArgs(
                "language is not installed on headset".into(),
            ));
        }
        code
    } else {
        cur_lang
    };
    let target_on = new_on.unwrap_or(cur_on);
    if (target_on, target_lang) == (cur_on, cur_lang) {
        return Ok(());
    }
    let ntfy = session
        .exchange(&Request::table2(
            vec![VG_SET_PARAM, INQ_LANG, u8::from(!target_on), target_lang],
            VG_NTFY_PARAM,
            Some(INQ_LANG),
        ))
        .await?;
    if parse_vg_param(&ntfy) != Some((target_on, target_lang)) {
        return Err(SonyError::Mismatch {
            expected: format!("{target_on}/0x{target_lang:02x}"),
            observed: format!("{:?}", parse_vg_param(&ntfy)),
        });
    }
    Ok(())
}

/// Set voice guidance relative volume (`-2..=2`).
///
/// # Errors
///
/// Returns [`SonyError`] on unsupported feature, out-of-range volume, transport error, or mismatch.
pub async fn set_voice_guidance_volume<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
    volume: i8,
) -> Result<(), SonyError> {
    if !support.has_t2(FN_VOICE_GUIDANCE_T2) {
        return Err(SonyError::Unavailable(
            "voice guidance is not supported".into(),
        ));
    }
    if !(-2..=2).contains(&volume) {
        return Err(SonyError::InvalidArgs(
            "voice guidance volume must be -2..=2".into(),
        ));
    }
    let vp = session
        .exchange(&Request::table2(
            vec![VG_GET_PARAM, INQ_VOLUME],
            VG_RET_PARAM,
            Some(INQ_VOLUME),
        ))
        .await?;
    if parse_vg_volume(&vp) == Some(volume) {
        return Ok(());
    }
    let ntfy = session
        .exchange(&Request::table2(
            vec![VG_SET_PARAM, INQ_VOLUME, volume.to_be_bytes()[0]],
            VG_NTFY_PARAM,
            Some(INQ_VOLUME),
        ))
        .await?;
    if parse_vg_volume(&ntfy) != Some(volume) {
        return Err(SonyError::Mismatch {
            expected: volume.to_string(),
            observed: format!("{:?}", parse_vg_volume(&ntfy)),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_live_xm6_voice_guidance_and_cjk_english_labels() {
        assert_eq!(
            parse_vg_param(&[0x47, 0x01, 0x00, 0x01]),
            Some((true, 0x01))
        );
        assert_eq!(parse_vg_volume(&[0x47, 0x20, 0x00]), Some(0));
        assert_eq!(parse_vg_volume(&[0x47, 0x20, 0xfe]), Some(-2));
        let installed = parse_vg_languages(&[
            0x41, 0x01, 0x03, 0x00, 0x01, 0x00, 0x01, 0x08, 0x01, 0x02, 0x03, 0x04, 0x0a, 0x0b,
            0x0f, 0xf0,
        ])
        .expect("installed languages");
        assert_eq!(installed, [1, 2, 3, 4, 10, 11, 15, 240]);
        let labels: Vec<&str> = installed.into_iter().filter_map(language_label).collect();
        assert_eq!(
            &labels[5..],
            ["日本語 · Japanese", "한국어 · Korean", "中文 · Chinese"]
        );
    }
}
