//! Sony MDR v2 10-band equalizer and Clear Bass (`EQEBB` `0x50..=0x5B`) protocol module.

use std::fmt::Write as _;
use std::time::Duration;

use open_audioctl_transport::ByteStream;

use crate::error::SonyError;
use crate::protocol::session::{Request, Session, SupportTables};

/// Table 1 support function ID for Preset EQ with error codes.
pub const FN_PRESET_EQ_AND_ERRORCODE: u8 = 0x57;

const EQEBB_INQUIRED_PRESET_EQ_ERRORCODE: u8 = 0x04;
const CMD_GET_CAP: u8 = 0x50;
const CMD_RET_CAP: u8 = 0x51;
const CMD_GET_STATUS: u8 = 0x52;
const CMD_RET_STATUS: u8 = 0x53;
const CMD_GET_PARAM: u8 = 0x56;
const CMD_RET_PARAM: u8 = 0x57;
const CMD_SET_PARAM: u8 = 0x58;
const CMD_NTFY_PARAM: u8 = 0x59;
const CMD_GET_EXT: u8 = 0x5a;
const CMD_RET_EXT: u8 = 0x5b;
const EQ_SET_NTFY_GRACE: Duration = Duration::from_millis(250);

/// Equalizer capability reported by `EQEBB_RET_CAPABILITY` (`0x51`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EqCapability {
    /// Total number of steps sent in `EQEBB_SET_PARAM` (bands + optional Clear Bass).
    pub band_count: usize,
    /// Total discrete gain steps per band (e.g. `13` for `-6..=+6 dB`).
    pub level_steps: usize,
    /// Supported preset identifiers.
    pub presets: Vec<u8>,
}

/// Band frequency and Clear Bass descriptor returned by `EQEBB_RET_EXTENDED_INFO` (`0x5B`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EqBandInfo {
    /// Center frequencies in Hz for each graphic EQ band.
    pub hz: Vec<u32>,
    /// Whether the final step in `EqParam::steps` represents Clear Bass.
    pub has_clear_bass: bool,
}

/// Equalizer availability and restriction codes returned by `EQEBB_RET_STATUS` (`0x53`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EqStatus {
    /// Whether EQ changes are currently permitted.
    pub enabled: bool,
    /// Raw Sony error/restriction codes when `enabled == false`.
    pub error_codes: Vec<u8>,
}

/// Active EQ preset and raw step values returned by `EQEBB_{RET,NTFY}_PARAM` (`0x57`/`0x59`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EqParam {
    /// Active preset ID.
    pub preset_id: u8,
    /// Raw step values (`0..level_steps`), with Clear Bass last when `has_clear_bass == true`.
    pub steps: Vec<u8>,
}

/// Complete equalizer snapshot combining capability, band frequencies, status, and active steps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EqState {
    /// Capability limits and supported presets.
    pub capability: EqCapability,
    /// Band frequencies and Clear Bass presence.
    pub band_info: EqBandInfo,
    /// Enable/disable state and restriction codes.
    pub status: EqStatus,
    /// Active preset and step values.
    pub param: EqParam,
}

impl EqState {
    /// Half-range offset in dB (`level_steps / 2`, e.g. `6` for `-6..=+6`).
    #[must_use]
    pub fn half_range(&self) -> i64 {
        i64::try_from(self.capability.level_steps / 2).unwrap_or(6)
    }

    /// Opaque revision token changing whenever the active preset or any stored step changes.
    #[must_use]
    pub fn revision(&self) -> String {
        eq_revision(self.param.preset_id, &self.param.steps)
    }

    /// Signed band gain values in dB (excluding Clear Bass).
    #[must_use]
    pub fn band_gains(&self) -> Vec<i64> {
        let offset = self.half_range();
        let band_len = if self.band_info.has_clear_bass && !self.param.steps.is_empty() {
            self.param.steps.len().saturating_sub(1)
        } else {
            self.param.steps.len()
        };
        self.param.steps[..band_len]
            .iter()
            .map(|&step| i64::from(step) - offset)
            .collect()
    }

    /// Signed Clear Bass value in dB when supported by this headset.
    #[must_use]
    pub fn clear_bass_gain(&self) -> Option<i64> {
        if !self.band_info.has_clear_bass {
            return None;
        }
        let offset = self.half_range();
        self.param
            .steps
            .last()
            .map(|&step| i64::from(step) - offset)
    }
}

/// Format an EQ preset ID as its stable wire string key (`"0x30"`, `"0xa0"`, etc.).
#[must_use]
pub fn preset_key(id: u8) -> String {
    format!("0x{id:02x}")
}

/// Parse an EQ preset wire key (`"0x30"` or `"30"`).
#[must_use]
pub fn parse_preset_key(s: &str) -> Option<u8> {
    u8::from_str_radix(s.strip_prefix("0x").unwrap_or(s), 16).ok()
}

/// Returns `true` when `preset_id` is a user-editable custom EQ slot (`0xA0..=0xA5`).
#[must_use]
pub const fn is_editable_slot(preset_id: u8) -> bool {
    matches!(preset_id, 0xa0..=0xa5)
}

/// Compute an opaque revision token from the active preset ID and raw step values.
#[must_use]
pub fn eq_revision(preset_id: u8, steps: &[u8]) -> String {
    let mut out = String::with_capacity(5 + steps.len() * 2);
    let _ = write!(out, "0x{preset_id:02x}:");
    for &step in steps {
        let _ = write!(out, "{step:02x}");
    }
    out
}

/// Parse an `EQEBB_RET_CAPABILITY` (`0x51 0x04 ...`) payload.
#[must_use]
pub fn parse_eq_capability(payload: &[u8]) -> Option<EqCapability> {
    if payload.len() < 5
        || payload[0] != CMD_RET_CAP
        || payload[1] != EQEBB_INQUIRED_PRESET_EQ_ERRORCODE
    {
        return None;
    }
    let band_count = usize::from(payload[2]);
    let level_steps = usize::from(payload[3]);
    let preset_count = usize::from(payload[4]);
    if band_count == 0 || level_steps == 0 {
        return None;
    }
    let mut pos = 5;
    let mut presets = Vec::with_capacity(preset_count);
    for _ in 0..preset_count {
        let id = *payload.get(pos)?;
        let name_len = usize::from(*payload.get(pos + 1)?);
        pos += 2;
        if pos + name_len > payload.len() {
            return None;
        }
        pos += name_len;
        presets.push(id);
    }
    (pos == payload.len()).then_some(EqCapability {
        band_count,
        level_steps,
        presets,
    })
}

/// Parse an `EQEBB_RET_EXTENDED_INFO` (`0x5B 0x04 ...`) payload.
#[must_use]
pub fn parse_eq_ext_info(payload: &[u8]) -> Option<EqBandInfo> {
    if payload.len() < 3
        || payload[0] != CMD_RET_EXT
        || payload[1] != EQEBB_INQUIRED_PRESET_EQ_ERRORCODE
    {
        return None;
    }
    let count = usize::from(payload[2]);
    if payload.len() != 3 + count * 3 {
        return None;
    }
    let mut hz = Vec::new();
    let mut has_clear_bass = false;
    for i in 0..count {
        let base = 3 + i * 3;
        let kind = payload[base];
        let val = u32::from(u16::from_be_bytes([payload[base + 1], payload[base + 2]]));
        match kind {
            0x01 => hz.push(val),
            0x02 => hz.push(val.saturating_mul(1_000)),
            0x10 if val == 1 => has_clear_bass = true,
            _ => {}
        }
    }
    Some(EqBandInfo { hz, has_clear_bass })
}

/// Parse an `EQEBB_RET_STATUS` (`0x53 0x04 ...`) payload.
#[must_use]
pub fn parse_eq_status(payload: &[u8]) -> Option<EqStatus> {
    if payload.len() < 4
        || payload[0] != CMD_RET_STATUS
        || payload[1] != EQEBB_INQUIRED_PRESET_EQ_ERRORCODE
    {
        return None;
    }
    let enabled = match payload[2] {
        0x00 => true,
        0x01 => false,
        _ => return None,
    };
    let count = usize::from(payload[3]);
    if payload.len() < 4 + count {
        return None;
    }
    Some(EqStatus {
        enabled,
        error_codes: payload[4..4 + count].to_vec(),
    })
}

/// Parse an `EQEBB_{RET,NTFY}_PARAM` (`0x57`/`0x59 0x04 ...`) payload.
#[must_use]
pub fn parse_eq_param(payload: &[u8]) -> Option<EqParam> {
    if payload.len() < 4
        || !matches!(payload[0], CMD_RET_PARAM | CMD_NTFY_PARAM)
        || payload[1] != EQEBB_INQUIRED_PRESET_EQ_ERRORCODE
    {
        return None;
    }
    let preset_id = payload[2];
    let count = usize::from(payload[3]);
    if payload.len() != 4 + count {
        return None;
    }
    Some(EqParam {
        preset_id,
        steps: payload[4..].to_vec(),
    })
}

/// Build an `EQEBB_SET_PARAM` payload for `PRESET_EQ_AND_ERRORCODE`.
///
/// Empty `steps` selects `preset_id` without modifying stored band steps (`nbands = 0`).
/// Non-empty `steps` is permitted only for editable user slots (`0xA0..=0xA5`).
///
/// # Errors
///
/// Returns [`SonyError::InvalidArgs`] if preset, editability, band count, or steps are invalid.
pub fn build_eq_set_param(
    cap: &EqCapability,
    preset_id: u8,
    steps: &[u8],
) -> Result<Vec<u8>, SonyError> {
    if !cap.presets.contains(&preset_id) {
        return Err(SonyError::InvalidArgs(format!(
            "unsupported eq preset 0x{preset_id:02x}"
        )));
    }
    if !steps.is_empty() {
        if !is_editable_slot(preset_id) {
            return Err(SonyError::InvalidArgs(format!(
                "cannot write eq band steps to non-editable preset 0x{preset_id:02x}"
            )));
        }
        if steps.len() != cap.band_count {
            return Err(SonyError::InvalidArgs(format!(
                "expected {} eq bands, got {}",
                cap.band_count,
                steps.len()
            )));
        }
        let max_step = u8::try_from(cap.level_steps - 1).unwrap_or(u8::MAX);
        if steps.iter().any(|&s| s > max_step) {
            return Err(SonyError::InvalidArgs(format!(
                "eq band step out of range 0..={max_step}"
            )));
        }
    }
    let mut payload = Vec::with_capacity(4 + steps.len());
    payload.push(CMD_SET_PARAM);
    payload.push(EQEBB_INQUIRED_PRESET_EQ_ERRORCODE);
    payload.push(preset_id);
    payload.push(u8::try_from(steps.len()).unwrap_or(0));
    payload.extend_from_slice(steps);
    Ok(payload)
}

/// Read complete equalizer state if announced in Table 1 support functions.
///
/// # Errors
///
/// Returns [`SonyError`] on transport or protocol decode failure.
pub async fn read_eq_state<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
) -> Result<Option<EqState>, SonyError> {
    if !support.has_t1(FN_PRESET_EQ_AND_ERRORCODE) {
        return Ok(None);
    }
    fetch_state(session).await.map(Some)
}

/// Switch active EQ preset by ID (`nbands = 0`, preserving stored custom slot curves).
///
/// # Errors
///
/// Returns [`SonyError`] on unsupported feature, invalid preset, unavailable state, timeout,
/// or confirmation mismatch.
pub async fn set_eq_preset<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
    preset_id: u8,
) -> Result<EqState, SonyError> {
    if !support.has_t1(FN_PRESET_EQ_AND_ERRORCODE) {
        return Err(SonyError::Unavailable("eq is not supported".into()));
    }
    let state = fetch_state(session).await?;
    if !state.status.enabled {
        return Err(SonyError::Unavailable(
            "eq is temporarily unavailable".into(),
        ));
    }
    if !state.capability.presets.contains(&preset_id) {
        return Err(SonyError::InvalidArgs(format!(
            "eq preset 0x{preset_id:02x} not supported"
        )));
    }
    if preset_id == state.param.preset_id {
        return Ok(state);
    }

    let payload = build_eq_set_param(&state.capability, preset_id, &[])?;
    let observed = send_and_confirm_eq_set(session, payload).await?;
    if observed.preset_id != preset_id {
        return Err(SonyError::Mismatch {
            expected: format!("preset=0x{preset_id:02x}"),
            observed: format!("preset=0x{:02x}", observed.preset_id),
        });
    }
    Ok(EqState {
        param: observed,
        ..state
    })
}

/// Write signed band gains (and optional Clear Bass gain) to the active editable custom slot
/// after verifying the caller's opaque `expected_revision`.
///
/// # Errors
///
/// Returns [`SonyError::Conflict`] if `expected_revision` is stale, [`SonyError::InvalidArgs`]
/// on non-editable slot or out-of-range gain, [`SonyError::Unavailable`] if EQ is disabled, or
/// [`SonyError::Mismatch`] if device readback does not match.
pub async fn set_eq_curve<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
    expected_revision: &str,
    band_gains: &[i64],
    clear_bass_gain: Option<i64>,
) -> Result<EqState, SonyError> {
    if !support.has_t1(FN_PRESET_EQ_AND_ERRORCODE) {
        return Err(SonyError::Unavailable("eq is not supported".into()));
    }
    let state = fetch_state(session).await?;
    if !state.status.enabled {
        return Err(SonyError::Unavailable(
            "eq is temporarily unavailable".into(),
        ));
    }
    let current_rev = state.revision();
    if expected_revision != current_rev {
        return Err(SonyError::Conflict(format!(
            "stale eq curve revision: expected {current_rev}, got {expected_revision}"
        )));
    }
    let active_slot = state.param.preset_id;
    if !is_editable_slot(active_slot) {
        return Err(SonyError::InvalidArgs(
            "eq curve can only edit an active user slot".into(),
        ));
    }

    let offset = state.half_range();
    let max_step = i64::try_from(state.capability.level_steps - 1).unwrap_or(12);
    let mut steps = Vec::with_capacity(state.capability.band_count);

    for (idx, &gain) in band_gains.iter().enumerate() {
        let step = gain + offset;
        if !(0..=max_step).contains(&step) {
            return Err(SonyError::InvalidArgs(format!(
                "band {idx} gain {gain} out of range"
            )));
        }
        let step_u8 = u8::try_from(step)
            .map_err(|_| SonyError::InvalidArgs(format!("band {idx} step overflow")))?;
        steps.push(step_u8);
    }

    if state.band_info.has_clear_bass {
        let cb = clear_bass_gain
            .ok_or_else(|| SonyError::InvalidArgs("eq curve requires clear_bass value".into()))?;
        let step = cb + offset;
        if !(0..=max_step).contains(&step) {
            return Err(SonyError::InvalidArgs("clear_bass out of range".into()));
        }
        let step_u8 = u8::try_from(step)
            .map_err(|_| SonyError::InvalidArgs("clear_bass step overflow".into()))?;
        steps.push(step_u8);
    } else if clear_bass_gain.is_some() {
        return Err(SonyError::InvalidArgs(
            "clear_bass is not supported on this equalizer".into(),
        ));
    }

    if steps.len() != state.capability.band_count {
        return Err(SonyError::InvalidArgs(format!(
            "expected {} eq steps, got {}",
            state.capability.band_count,
            steps.len()
        )));
    }

    if steps == state.param.steps {
        return Ok(state);
    }

    let payload = build_eq_set_param(&state.capability, active_slot, &steps)?;
    let observed = send_and_confirm_eq_set(session, payload).await?;
    if observed.preset_id != active_slot || observed.steps != steps {
        return Err(SonyError::Mismatch {
            expected: format!("preset=0x{active_slot:02x} steps={steps:?}"),
            observed: format!(
                "preset=0x{:02x} steps={:?}",
                observed.preset_id, observed.steps
            ),
        });
    }
    Ok(EqState {
        param: observed,
        ..state
    })
}

async fn send_and_confirm_eq_set<S: ByteStream>(
    session: &mut Session<S>,
    payload: Vec<u8>,
) -> Result<EqParam, SonyError> {
    let deadline = session.clock().now() + session.timeout();
    let set_req = Request::table1(
        payload,
        CMD_NTFY_PARAM,
        Some(EQEBB_INQUIRED_PRESET_EQ_ERRORCODE),
    );
    let confirm_payload = if let Some(ntfy) = session
        .send_and_await_optional(&set_req, EQ_SET_NTFY_GRACE, deadline)
        .await?
    {
        ntfy
    } else {
        let get_req = Request::table1(
            vec![CMD_GET_PARAM, EQEBB_INQUIRED_PRESET_EQ_ERRORCODE],
            CMD_RET_PARAM,
            Some(EQEBB_INQUIRED_PRESET_EQ_ERRORCODE),
        );
        session.exchange_with_deadline(&get_req, deadline).await?
    };
    parse_eq_param(&confirm_payload).ok_or_else(|| SonyError::NoLiveStatus {
        attempted: "EQEBB_SET_PARAM",
        detail: "invalid EQEBB confirmation payload".into(),
    })
}

async fn fetch_state<S: ByteStream>(session: &mut Session<S>) -> Result<EqState, SonyError> {
    let cap_payload = session
        .exchange(&Request::table1(
            vec![CMD_GET_CAP, EQEBB_INQUIRED_PRESET_EQ_ERRORCODE, 0x00],
            CMD_RET_CAP,
            Some(EQEBB_INQUIRED_PRESET_EQ_ERRORCODE),
        ))
        .await?;
    let capability = parse_eq_capability(&cap_payload)
        .ok_or_else(|| SonyError::Protocol("invalid EQEBB_RET_CAPABILITY".into()))?;

    let ext_payload = session
        .exchange(&Request::table1(
            vec![CMD_GET_EXT, EQEBB_INQUIRED_PRESET_EQ_ERRORCODE],
            CMD_RET_EXT,
            Some(EQEBB_INQUIRED_PRESET_EQ_ERRORCODE),
        ))
        .await?;
    let band_info = parse_eq_ext_info(&ext_payload)
        .ok_or_else(|| SonyError::Protocol("invalid EQEBB_RET_EXTENDED_INFO".into()))?;

    let status_payload = session
        .exchange(&Request::table1(
            vec![CMD_GET_STATUS, EQEBB_INQUIRED_PRESET_EQ_ERRORCODE],
            CMD_RET_STATUS,
            Some(EQEBB_INQUIRED_PRESET_EQ_ERRORCODE),
        ))
        .await?;
    let status = parse_eq_status(&status_payload)
        .ok_or_else(|| SonyError::Protocol("invalid EQEBB_RET_STATUS".into()))?;

    let param_payload = session
        .exchange(&Request::table1(
            vec![CMD_GET_PARAM, EQEBB_INQUIRED_PRESET_EQ_ERRORCODE],
            CMD_RET_PARAM,
            Some(EQEBB_INQUIRED_PRESET_EQ_ERRORCODE),
        ))
        .await?;
    let param = parse_eq_param(&param_payload)
        .ok_or_else(|| SonyError::Protocol("invalid EQEBB_RET_PARAM".into()))?;

    Ok(EqState {
        capability,
        band_info,
        status,
        param,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;
    use crate::protocol::session::test_support::{TestDuplexStream, TokioTestClock};
    use crate::protocol::session::{
        DATA_TYPE_ACK, DATA_TYPE_MDR, FrameDecoder, OPERATION_TIMEOUT, encode_frame,
    };

    const XM6_CAP_RAW: [u8; 23] = [
        0x51, 0x04, 0x0a, 0x0d, 0x09, 0x00, 0x00, 0x30, 0x00, 0x31, 0x00, 0x32, 0x00, 0x33, 0x00,
        0x20, 0x00, 0xa0, 0x00, 0xa1, 0x00, 0xa2, 0x00,
    ];
    const XM6_EXT_RAW: [u8; 33] = [
        0x5b, 0x04, 0x0a, 0x01, 0x00, 0x1f, 0x01, 0x00, 0x3f, 0x01, 0x00, 0x7d, 0x01, 0x00, 0xfa,
        0x01, 0x01, 0xf4, 0x01, 0x03, 0xe8, 0x01, 0x07, 0xd0, 0x01, 0x0f, 0xa0, 0x01, 0x1f, 0x40,
        0x01, 0x3e, 0x80,
    ];

    #[test]
    fn parses_xm6_10band_eq_cap_ext_status_param() {
        let cap = parse_eq_capability(&XM6_CAP_RAW).expect("cap");
        assert_eq!(cap.band_count, 10);
        assert_eq!(cap.level_steps, 13);
        assert_eq!(cap.presets.len(), 9);
        assert!(cap.presets.contains(&0x20));

        let ext = parse_eq_ext_info(&XM6_EXT_RAW).expect("ext");
        assert_eq!(
            ext.hz,
            vec![31, 63, 125, 250, 500, 1000, 2000, 4000, 8000, 16000]
        );
        assert!(!ext.has_clear_bass);

        let st = parse_eq_status(&[0x53, 0x04, 0x00, 0x00]).expect("status");
        assert!(st.enabled);

        let param_raw = [
            0x57, 0x04, 0x30, 0x0a, 0x0a, 0x0a, 0x05, 0x05, 0x06, 0x06, 0x06, 0x06, 0x06, 0x06,
        ];
        let param = parse_eq_param(&param_raw).expect("param");
        assert_eq!(param.preset_id, 0x30);
        assert_eq!(param.steps.len(), 10);

        let built = build_eq_set_param(&cap, 0xa0, &param.steps).expect("build");
        assert_eq!(built[0], 0x58);
        assert_eq!(built[2], 0xa0);
        assert!(build_eq_set_param(&cap, 0xff, &param.steps).is_err());
        assert!(build_eq_set_param(&cap, 0xa0, &[6, 6]).is_err());
    }

    #[derive(Clone, Copy)]
    enum SetBehavior {
        AckAndNtfy,
        AckSilentApply,
        AckRejectNoApply,
        NoAckHang,
    }

    struct MockEqTrace {
        set_payloads: Vec<Vec<u8>>,
        get_param_after_set: usize,
        slot_curves: HashMap<u8, Vec<u8>>,
    }

    fn eq_support() -> SupportTables {
        SupportTables {
            table1: vec![(FN_PRESET_EQ_AND_ERRORCODE, 0x13)],
            table2: Vec::new(),
        }
    }

    fn spawn_xm6_eq_mock(
        initial_preset: u8,
        behavior: SetBehavior,
    ) -> (
        Session<TestDuplexStream>,
        Arc<Mutex<MockEqTrace>>,
        tokio::task::JoinHandle<()>,
    ) {
        let trace = Arc::new(Mutex::new(MockEqTrace {
            set_payloads: Vec::new(),
            get_param_after_set: 0,
            slot_curves: HashMap::from([
                (0x00, vec![6; 10]),
                (0x30, vec![10, 10, 5, 5, 6, 6, 6, 6, 6, 6]),
                (0x31, vec![6, 6, 6, 7, 7, 8, 8, 8, 7, 7]),
                (0xa0, vec![6; 10]),
                (0xa1, vec![7, 7, 6, 6, 6, 6, 6, 6, 8, 8]),
            ]),
        }));
        let trace_srv = Arc::clone(&trace);
        let (client, mut server) = TestDuplexStream::pair(4096);
        let handle = tokio::spawn(async move {
            let (mut dec, mut srv_seq, mut last_seq) = (FrameDecoder::new(), 0_u8, None);
            let (mut active, mut saw_set, mut buf) = (initial_preset, false, [0_u8; 512]);
            while let Ok(n) = server.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                for frame in dec.push(&buf[..n]) {
                    if frame.kind == DATA_TYPE_ACK {
                        continue;
                    }
                    let is_dup = last_seq == Some(frame.seq);
                    if frame.payload.first().copied() == Some(CMD_SET_PARAM) {
                        saw_set = true;
                        trace_srv
                            .lock()
                            .expect("lock")
                            .set_payloads
                            .push(frame.payload.clone());
                        if matches!(behavior, SetBehavior::NoAckHang) {
                            tokio::time::sleep(Duration::from_secs(10)).await;
                            return;
                        }
                    }
                    let ack = encode_frame(DATA_TYPE_ACK, 1 - frame.seq, &[]).expect("ack");
                    if server.write_all(&ack).await.is_err() {
                        return;
                    }
                    last_seq = Some(frame.seq);
                    if is_dup {
                        continue;
                    }
                    let resp: Option<Vec<u8>> = match frame.payload.as_slice() {
                        [0x50, 0x04, 0x00] => Some(XM6_CAP_RAW.to_vec()),
                        [0x5a, 0x04] => Some(XM6_EXT_RAW.to_vec()),
                        [0x52, 0x04] => Some(vec![0x53, 0x04, 0x00, 0x00]),
                        [0x56, 0x04] => {
                            let mut guard = trace_srv.lock().expect("lock");
                            if saw_set {
                                guard.get_param_after_set += 1;
                            }
                            let mut out = vec![CMD_RET_PARAM, 0x04, active, 0x0a];
                            out.extend_from_slice(&guard.slot_curves[&active]);
                            Some(out)
                        }
                        p if p.len() >= 4 && p[0] == CMD_SET_PARAM && p[1] == 0x04 => {
                            let (target, nbands) = (p[2], usize::from(p[3]));
                            let ok_wire = (nbands == 0 && p.len() == 4)
                                || (is_editable_slot(target) && nbands == 10 && p.len() == 14);
                            if !ok_wire || matches!(behavior, SetBehavior::AckRejectNoApply) {
                                None
                            } else {
                                active = target;
                                let steps = {
                                    let mut guard = trace_srv.lock().expect("lock");
                                    if nbands > 0 {
                                        guard.slot_curves.insert(target, p[4..].to_vec());
                                    }
                                    guard.slot_curves[&active].clone()
                                };
                                matches!(behavior, SetBehavior::AckAndNtfy).then(|| {
                                    let mut ntfy = vec![CMD_NTFY_PARAM, 0x04, active, 0x0a];
                                    ntfy.extend_from_slice(&steps);
                                    ntfy
                                })
                            }
                        }
                        _ => None,
                    };
                    if let Some(payload) = resp {
                        let enc = encode_frame(DATA_TYPE_MDR, srv_seq, &payload).expect("resp");
                        srv_seq = 1 - srv_seq;
                        if server.write_all(&enc).await.is_err() {
                            return;
                        }
                    }
                }
            }
        });
        (Session::new(client, TokioTestClock::new()), trace, handle)
    }

    #[tokio::test(start_paused = true)]
    async fn switching_builtin_preset_sends_zero_bands_and_confirms_by_ntfy() {
        let (mut session, trace, handle) = spawn_xm6_eq_mock(0x30, SetBehavior::AckAndNtfy);
        set_eq_preset(&mut session, &eq_support(), 0x31)
            .await
            .expect("built-in preset switch must not time out");
        drop(session);
        handle.await.expect("mock task");
        let guard = trace.lock().expect("lock");
        assert_eq!(guard.set_payloads, vec![vec![0x58, 0x04, 0x31, 0x00]]);
        assert_eq!(guard.get_param_after_set, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn switching_to_user_slot_sends_zero_bands_and_preserves_saved_curve() {
        let (mut session, trace, handle) = spawn_xm6_eq_mock(0x30, SetBehavior::AckAndNtfy);
        set_eq_preset(&mut session, &eq_support(), 0xa1)
            .await
            .expect("user slot switch must succeed");
        drop(session);
        handle.await.expect("mock task");
        let guard = trace.lock().expect("lock");
        assert_eq!(guard.set_payloads, vec![vec![0x58, 0x04, 0xa1, 0x00]]);
        assert_eq!(
            guard.slot_curves.get(&0xa1),
            Some(&vec![7, 7, 6, 6, 6, 6, 6, 6, 8, 8])
        );
    }

    #[tokio::test(start_paused = true)]
    async fn switching_preset_confirms_via_single_get_param_when_ntfy_is_absent() {
        let (mut session, trace, handle) = spawn_xm6_eq_mock(0x30, SetBehavior::AckSilentApply);
        let started = tokio::time::Instant::now();
        set_eq_preset(&mut session, &eq_support(), 0x31)
            .await
            .expect("silent-apply preset switch must confirm via GET_PARAM");
        assert!(started.elapsed() < OPERATION_TIMEOUT);
        drop(session);
        handle.await.expect("mock task");
        let guard = trace.lock().expect("lock");
        assert_eq!(guard.set_payloads, vec![vec![0x58, 0x04, 0x31, 0x00]]);
        assert_eq!(guard.get_param_after_set, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn ack_only_without_applied_state_fails_with_mismatch_without_retry() {
        let (mut session, trace, handle) = spawn_xm6_eq_mock(0x30, SetBehavior::AckRejectNoApply);
        let err = set_eq_preset(&mut session, &eq_support(), 0x31)
            .await
            .expect_err("ACK without state change must never succeed");
        assert!(matches!(err, SonyError::Mismatch { .. }));
        drop(session);
        handle.await.expect("mock task");
        let guard = trace.lock().expect("lock");
        assert_eq!(guard.set_payloads, vec![vec![0x58, 0x04, 0x31, 0x00]]);
        assert_eq!(guard.get_param_after_set, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn editing_user_slot_curve_sends_band_steps_and_rejects_stale_revision() {
        let cap = parse_eq_capability(&XM6_CAP_RAW).expect("cap");
        assert!(build_eq_set_param(&cap, 0x30, &[6; 10]).is_err());
        assert_eq!(
            build_eq_set_param(&cap, 0x30, &[]).expect("empty steps"),
            vec![0x58, 0x04, 0x30, 0x00]
        );
        let (mut session, trace, handle) = spawn_xm6_eq_mock(0xa0, SetBehavior::AckSilentApply);

        // Stale revision must be rejected with Conflict before sending SET_PARAM.
        let err = set_eq_curve(
            &mut session,
            &eq_support(),
            "0xa0:stale",
            &[2, 1, 0, 0, 0, 0, 0, 0, -1, -2],
            None,
        )
        .await
        .expect_err("stale revision must fail");
        assert!(matches!(err, SonyError::Conflict(_)));

        let initial_rev = eq_revision(0xa0, &[6; 10]);
        set_eq_curve(
            &mut session,
            &eq_support(),
            &initial_rev,
            &[2, 1, 0, 0, 0, 0, 0, 0, -1, -2],
            None,
        )
        .await
        .expect("user slot curve edit must succeed");
        drop(session);
        handle.await.expect("mock task");
        let guard = trace.lock().expect("lock");
        assert_eq!(
            guard.set_payloads,
            vec![vec![0x58, 0x04, 0xa0, 0x0a, 8, 7, 6, 6, 6, 6, 6, 6, 5, 4]]
        );
        assert_eq!(guard.get_param_after_set, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn unacked_eq_set_times_out_at_single_deadline_without_retry_or_readback() {
        let (mut session, trace, handle) = spawn_xm6_eq_mock(0x30, SetBehavior::NoAckHang);
        let started = tokio::time::Instant::now();
        let err = set_eq_preset(&mut session, &eq_support(), 0x31)
            .await
            .expect_err("unacked SET must time out");
        assert!(matches!(err, SonyError::Timeout(_)));
        assert_eq!(started.elapsed(), OPERATION_TIMEOUT);
        assert!(session.is_closed());
        drop(session);
        handle.await.expect("mock task");
        let guard = trace.lock().expect("lock");
        assert_eq!(guard.set_payloads, vec![vec![0x58, 0x04, 0x31, 0x00]]);
        assert_eq!(guard.get_param_after_set, 0);
    }
}
