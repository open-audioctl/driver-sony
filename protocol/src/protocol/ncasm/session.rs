//! Live NC/ASM and NC/AMB session operations.

use open_audioctl_transport::ByteStream;

use crate::error::SonyError;
use crate::protocol::session::{DATA_TYPE_MDR, Request, Session, SupportTables};

use super::{
    ConfigApplyResult, FN_NC_AMB_TOGGLE, LiveFullStatus, LiveMode, NCASM_GET_PARAM,
    NCASM_GET_STATUS, NCASM_INQUIRED_TYPE_BUTTON, NCASM_INQUIRED_TYPE_NA, NCASM_NTFY_PARAM,
    NCASM_RET_PARAM, NCASM_RET_STATUS, NCASM_SET_PARAM, NcAmbToggleMode, NcAmbToggleState,
    NcAsmEdit, SonyAncMode, configs_match, hex, ncasm_get_param_live_inner_payload,
    ncasm_get_status_live_inner_payload, ncasm_set_param_payload, parse_ncasm_payload_full,
    parse_ncasm_status_enable,
};

/// Read NC/ASM availability and parameters on an active session.
///
/// # Errors
///
/// Returns [`SonyError`] on transport, timeout, or malformed payload errors.
pub async fn read_ncasm_session<S: ByteStream>(
    session: &mut Session<S>,
) -> Result<LiveFullStatus, SonyError> {
    let status_req = Request::table1(
        ncasm_get_status_live_inner_payload(),
        NCASM_RET_STATUS,
        Some(NCASM_INQUIRED_TYPE_NA),
    );
    let available = match session.exchange(&status_req).await {
        Ok(payload) => parse_ncasm_status_enable(&payload).unwrap_or(false),
        Err(error) if session.is_closed() => return Err(error),
        Err(_) => true,
    };

    let param_req = Request {
        kind: DATA_TYPE_MDR,
        payload: ncasm_get_param_live_inner_payload(),
        expected_cmds: vec![NCASM_RET_PARAM],
        expected_sub: Some(NCASM_INQUIRED_TYPE_NA),
        extra_key: None,
        require_final_stage: Some(2),
    };
    let payload = session.exchange(&param_req).await?;
    let mut parsed = parse_ncasm_payload_full(&payload).ok_or_else(|| SonyError::NoLiveStatus {
        attempted: "NCASM_GET_PARAM",
        detail: hex(&payload),
    })?;

    let mut source = if parsed.mode.is_some() {
        "live-vendor-read"
    } else {
        "live-vendor-read-ambiguous"
    };

    if parsed.mode.is_none()
        && let Some(confirmed) = session.last_confirmed_ncasm().cloned()
    {
        if confirmed.ambient_level == parsed.ambient_level
            && confirmed.voice_focus == parsed.voice_focus
            && confirmed.auto_ambient == parsed.auto_ambient
            && confirmed.sensitivity == parsed.sensitivity
            && matches!(confirmed.mode, Some(SonyAncMode::Anc | SonyAncMode::Off))
        {
            parsed.mode = confirmed.mode;
            source = "live-vendor-read-session-confirmed";
        } else {
            session.set_last_confirmed_ncasm(None);
        }
    }

    Ok(LiveFullStatus {
        config: parsed.to_config(),
        available,
        source,
        raw_payload_hex: parsed.raw_payload_hex,
    })
}

/// Apply one targeted NC/ASM edit on an active session and verify via final `NTFY_PARAM`.
///
/// # Errors
///
/// Returns [`SonyError`] if the edit is invalid, requires an ambiguous current mode, fails
/// transport I/O, or fails notification verification.
pub async fn apply_ncasm_edit_session<S: ByteStream>(
    session: &mut Session<S>,
    edit: NcAsmEdit,
) -> Result<ConfigApplyResult, SonyError> {
    let before = read_ncasm_session(session).await?;
    apply_ncasm_edit_with_before(session, before, edit).await
}

/// Apply one targeted NC/ASM edit using an already-read [`LiveFullStatus`] `before` state,
/// avoiding a redundant `NCASM_GET_STATUS` + `NCASM_GET_PARAM` round-trip.
///
/// # Errors
///
/// Returns [`SonyError`] if the edit is invalid, requires an ambiguous current mode, fails
/// transport I/O, or fails notification verification.
pub async fn apply_ncasm_edit_with_before<S: ByteStream>(
    session: &mut Session<S>,
    before: LiveFullStatus,
    edit: NcAsmEdit,
) -> Result<ConfigApplyResult, SonyError> {
    if !before.available {
        return Err(SonyError::Unavailable(
            "nc/asm control is temporarily unavailable".into(),
        ));
    }

    let mut requested = before.config;
    match edit {
        NcAsmEdit::Mode(mode) => {
            if let LiveMode::Ambient { level } = mode {
                if !(1..=20).contains(&level) {
                    return Err(SonyError::InvalidArgs(
                        "ambient level must be between 1 and 20".into(),
                    ));
                }
                requested.ambient_level = level;
            }
            requested.mode = Some(mode.mode_kind());
        }
        NcAsmEdit::AmbientLevel(level) => {
            if !(1..=20).contains(&level) {
                return Err(SonyError::InvalidArgs(
                    "ambient level must be between 1 and 20".into(),
                ));
            }
            if requested.mode.is_none() {
                return Err(SonyError::Unavailable(
                    "cannot change ambient level while mode is ambiguous".into(),
                ));
            }
            requested.ambient_level = level;
        }
        NcAsmEdit::VoiceFocus(voice) => {
            if requested.mode.is_none() {
                return Err(SonyError::Unavailable(
                    "cannot change voice focus while mode is ambiguous".into(),
                ));
            }
            requested.voice_focus = voice;
        }
        NcAsmEdit::AutoAmbient(auto_ambient) => {
            if requested.mode.is_none() {
                return Err(SonyError::Unavailable(
                    "cannot change auto ambient while mode is ambiguous".into(),
                ));
            }
            requested.auto_ambient = auto_ambient;
        }
        NcAsmEdit::Sensitivity(sensitivity) => {
            if requested.mode.is_none() {
                return Err(SonyError::Unavailable(
                    "cannot change sensitivity while mode is ambiguous".into(),
                ));
            }
            requested.sensitivity = sensitivity;
        }
    }

    if configs_match(requested, before.config) {
        return Ok(ConfigApplyResult {
            before: Some(before.clone()),
            requested,
            after: before,
            verified: true,
        });
    }

    let set_payload = ncasm_set_param_payload(&requested)?;
    let set_req = Request {
        kind: DATA_TYPE_MDR,
        payload: set_payload,
        expected_cmds: vec![NCASM_NTFY_PARAM],
        expected_sub: Some(NCASM_INQUIRED_TYPE_NA),
        extra_key: None,
        require_final_stage: Some(2),
    };
    let payload = session.exchange(&set_req).await?;
    let parsed = parse_ncasm_payload_full(&payload).ok_or_else(|| SonyError::NoLiveStatus {
        attempted: "NCASM_SET_PARAM",
        detail: hex(&payload),
    })?;
    let after = LiveFullStatus {
        config: parsed.to_config(),
        available: true,
        source: "live-vendor-notification",
        raw_payload_hex: parsed.raw_payload_hex,
    };

    if !configs_match(requested, after.config) {
        return Err(SonyError::Mismatch {
            expected: format!("{requested:?}"),
            observed: format!("{:?}", after.config),
        });
    }

    Ok(ConfigApplyResult {
        before: Some(before),
        requested,
        after,
        verified: true,
    })
}

/// Read the physical NC/AMB button cycle setting (`0x30`) if supported.
///
/// # Errors
///
/// Returns [`SonyError`] on session transport failure.
pub async fn read_nc_amb_toggle<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
) -> Result<Option<NcAmbToggleState>, SonyError> {
    if !support.has_t1(FN_NC_AMB_TOGGLE) {
        return Ok(None);
    }
    let st = session
        .exchange(&Request::table1(
            vec![NCASM_GET_STATUS, NCASM_INQUIRED_TYPE_BUTTON],
            NCASM_RET_STATUS,
            Some(NCASM_INQUIRED_TYPE_BUTTON),
        ))
        .await?;
    let par = session
        .exchange(&Request::table1(
            vec![NCASM_GET_PARAM, NCASM_INQUIRED_TYPE_BUTTON],
            NCASM_RET_PARAM,
            Some(NCASM_INQUIRED_TYPE_BUTTON),
        ))
        .await?;
    let enabled = st.get(2).copied() == Some(0x00);
    let Some(mode) = par.get(2).copied().and_then(NcAmbToggleMode::from_byte) else {
        return Ok(None);
    };
    Ok(Some(NcAmbToggleState { enabled, mode }))
}

/// Set the physical NC/AMB button cycle mode (`0x30`) and verify the confirmation notification.
///
/// # Errors
///
/// Returns [`SonyError`] on unsupported feature, transport failure, or mismatch.
pub async fn set_nc_amb_toggle<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
    mode: NcAmbToggleMode,
) -> Result<(), SonyError> {
    if !support.has_t1(FN_NC_AMB_TOGGLE) {
        return Err(SonyError::Unavailable(
            "nc/amb toggle is not supported".into(),
        ));
    }
    let byte = mode.byte();
    let ntfy = session
        .exchange(&Request::table1(
            vec![NCASM_SET_PARAM, NCASM_INQUIRED_TYPE_BUTTON, byte],
            NCASM_NTFY_PARAM,
            Some(NCASM_INQUIRED_TYPE_BUTTON),
        ))
        .await?;
    if ntfy.get(2).copied() != Some(byte) {
        return Err(SonyError::Mismatch {
            expected: format!("0x{byte:02x}"),
            observed: format!("{:?}", ntfy.get(2)),
        });
    }
    Ok(())
}
