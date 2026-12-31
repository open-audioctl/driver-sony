//! Sony MDR v2 head gesture (`0x0F`, Table 1) and microphone operation (`0x0B`, Table 2) controls.

use open_audioctl_transport::ByteStream;

use crate::error::SonyError;
use crate::protocol::session::{Request, Session, SupportTables};

/// Table 1 support function ID for Head Gesture.
pub const FN_HEAD_GESTURE_T1: u8 = 0xff;
/// Table 2 support function ID for Microphone Operation.
pub const FN_MIC_OPERATION_T2: u8 = 0xf9;

const SYS_GET_CAPABILITY: u8 = 0xf0;
const SYS_RET_CAPABILITY: u8 = 0xf1;
const SYS_GET_STATUS: u8 = 0xf2;
const SYS_RET_STATUS: u8 = 0xf3;
const SYS_NTFY_STATUS: u8 = 0xf5;
const SYS_GET_PARAM: u8 = 0xf6;
const SYS_RET_PARAM: u8 = 0xf7;
const SYS_SET_PARAM: u8 = 0xf8;
const SYS_NTFY_PARAM: u8 = 0xf9;

const INQ_HEAD_GESTURE: u8 = 0x0f;
const INQ_MIC_OPERATION: u8 = 0x0b;

/// Hardware actuator reported for microphone mute toggling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicKeyType {
    /// Touch sensor gesture (`0x00`).
    TouchSensor,
    /// Physical NC/AMB button (`0x01`).
    Button,
    /// Face tap gesture (`0x02`).
    FaceTap,
}

/// Head gesture setting state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeadGestureState {
    /// Whether head gesture changes are currently permitted.
    pub available: bool,
    /// Whether head gesture control is enabled.
    pub enabled: bool,
}

/// Microphone mute operation and mute reminder state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MicControlsState {
    /// Physical input mechanism reported by capability query.
    pub key_type: MicKeyType,
    /// Whether mic controls are currently writable.
    pub available: bool,
    /// Whether mic mute toggle operation is enabled.
    pub operation_enabled: bool,
    /// Whether muted-microphone reminder is enabled.
    pub mute_reminder_enabled: bool,
}

/// Combined head gesture and microphone controls reading.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ControlsState {
    /// Head gesture state when supported.
    pub head_gesture: Option<HeadGestureState>,
    /// Microphone operation state when supported.
    pub mic: Option<MicControlsState>,
}

const fn parse_enable_disable(byte: u8) -> Option<bool> {
    match byte {
        0x00 => Some(true),
        0x01 => Some(false),
        _ => None,
    }
}

const fn parse_on_off(byte: u8) -> Option<bool> {
    match byte {
        0x00 => Some(true),
        0x01 => Some(false),
        _ => None,
    }
}

/// Parse head gesture availability (`0xF3`/`0xF5 0x0F <enable>`).
#[must_use]
pub fn parse_head_gesture_availability(payload: &[u8]) -> Option<bool> {
    if payload.len() != 3
        || !matches!(payload[0], SYS_RET_STATUS | SYS_NTFY_STATUS)
        || payload[1] != INQ_HEAD_GESTURE
    {
        return None;
    }
    parse_enable_disable(payload[2])
}

/// Parse head gesture on/off parameter (`0xF7`/`0xF9 0x0F <on_off>`).
#[must_use]
pub fn parse_head_gesture_param(payload: &[u8]) -> Option<bool> {
    if payload.len() != 3
        || !matches!(payload[0], SYS_RET_PARAM | SYS_NTFY_PARAM)
        || payload[1] != INQ_HEAD_GESTURE
    {
        return None;
    }
    parse_on_off(payload[2])
}

/// Parse microphone actuator capability (`0xF1 0x0B <key_type>`).
#[must_use]
pub fn parse_mic_key_type(payload: &[u8]) -> Option<MicKeyType> {
    if payload.len() != 3 || payload[0] != SYS_RET_CAPABILITY || payload[1] != INQ_MIC_OPERATION {
        return None;
    }
    match payload[2] {
        0x00 => Some(MicKeyType::TouchSensor),
        0x01 => Some(MicKeyType::Button),
        0x02 => Some(MicKeyType::FaceTap),
        _ => None,
    }
}

/// Parse microphone controls availability (`0xF3`/`0xF5 0x0B <enable>`).
#[must_use]
pub fn parse_mic_availability(payload: &[u8]) -> Option<bool> {
    if payload.len() != 3
        || !matches!(payload[0], SYS_RET_STATUS | SYS_NTFY_STATUS)
        || payload[1] != INQ_MIC_OPERATION
    {
        return None;
    }
    parse_enable_disable(payload[2])
}

/// Parse microphone operation and mute reminder flags (`0xF7`/`0xF9 0x0B <op> <reminder>`).
#[must_use]
pub fn parse_mic_param(payload: &[u8]) -> Option<(bool, bool)> {
    if payload.len() != 4
        || !matches!(payload[0], SYS_RET_PARAM | SYS_NTFY_PARAM)
        || payload[1] != INQ_MIC_OPERATION
    {
        return None;
    }
    Some((parse_on_off(payload[2])?, parse_on_off(payload[3])?))
}

/// Read head gesture and headphone microphone controls when supported.
///
/// # Errors
///
/// Returns [`SonyError`] on session transport error.
pub async fn read_controls<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
) -> Result<ControlsState, SonyError> {
    let mut out = ControlsState::default();

    if support.has_t1(FN_HEAD_GESTURE_T1) {
        let st = session
            .exchange(&Request::table1(
                vec![SYS_GET_STATUS, INQ_HEAD_GESTURE],
                SYS_RET_STATUS,
                Some(INQ_HEAD_GESTURE),
            ))
            .await?;
        let par = session
            .exchange(&Request::table1(
                vec![SYS_GET_PARAM, INQ_HEAD_GESTURE],
                SYS_RET_PARAM,
                Some(INQ_HEAD_GESTURE),
            ))
            .await?;
        if let Some(enabled) = parse_head_gesture_param(&par) {
            out.head_gesture = Some(HeadGestureState {
                available: parse_head_gesture_availability(&st).unwrap_or(false),
                enabled,
            });
        }
    }

    if support.has_t2(FN_MIC_OPERATION_T2) {
        let cap = session
            .exchange(&Request::table2(
                vec![SYS_GET_CAPABILITY, INQ_MIC_OPERATION],
                SYS_RET_CAPABILITY,
                Some(INQ_MIC_OPERATION),
            ))
            .await?;
        let st = session
            .exchange(&Request::table2(
                vec![SYS_GET_STATUS, INQ_MIC_OPERATION],
                SYS_RET_STATUS,
                Some(INQ_MIC_OPERATION),
            ))
            .await?;
        let par = session
            .exchange(&Request::table2(
                vec![SYS_GET_PARAM, INQ_MIC_OPERATION],
                SYS_RET_PARAM,
                Some(INQ_MIC_OPERATION),
            ))
            .await?;
        if let (Some(key_type), Some((operation_enabled, mute_reminder_enabled))) =
            (parse_mic_key_type(&cap), parse_mic_param(&par))
        {
            out.mic = Some(MicControlsState {
                key_type,
                available: parse_mic_availability(&st).unwrap_or(false),
                operation_enabled,
                mute_reminder_enabled,
            });
        }
    }

    Ok(out)
}

/// Enable or disable head gesture control.
///
/// # Errors
///
/// Returns [`SonyError`] on unsupported/unavailable feature, protocol error, or mismatch.
pub async fn set_head_gesture<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
    target: bool,
) -> Result<(), SonyError> {
    if !support.has_t1(FN_HEAD_GESTURE_T1) {
        return Err(SonyError::Unavailable("head gesture not supported".into()));
    }

    let st = session
        .exchange(&Request::table1(
            vec![SYS_GET_STATUS, INQ_HEAD_GESTURE],
            SYS_RET_STATUS,
            Some(INQ_HEAD_GESTURE),
        ))
        .await?;
    match parse_head_gesture_availability(&st) {
        Some(true) => {}
        Some(false) => {
            return Err(SonyError::Unavailable(
                "head gesture is temporarily unavailable".into(),
            ));
        }
        None => {
            return Err(SonyError::Protocol("invalid head gesture status".into()));
        }
    }

    let par = session
        .exchange(&Request::table1(
            vec![SYS_GET_PARAM, INQ_HEAD_GESTURE],
            SYS_RET_PARAM,
            Some(INQ_HEAD_GESTURE),
        ))
        .await?;
    let current = parse_head_gesture_param(&par)
        .ok_or_else(|| SonyError::Protocol("invalid head gesture param".into()))?;
    if current == target {
        return Ok(());
    }

    let ntfy = session
        .exchange(&Request::table1(
            vec![SYS_SET_PARAM, INQ_HEAD_GESTURE, u8::from(!target)],
            SYS_NTFY_PARAM,
            Some(INQ_HEAD_GESTURE),
        ))
        .await?;
    let observed = parse_head_gesture_param(&ntfy)
        .ok_or_else(|| SonyError::Protocol("invalid head gesture notification".into()))?;
    if observed != target {
        return Err(SonyError::Mismatch {
            expected: target.to_string(),
            observed: observed.to_string(),
        });
    }
    Ok(())
}

/// Enable or disable headphone microphone mute operation while preserving the mute reminder flag.
///
/// # Errors
///
/// Returns [`SonyError`] on unsupported/unavailable feature, protocol error, or mismatch.
pub async fn set_mic_operation<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
    target: bool,
) -> Result<(), SonyError> {
    set_mic_control_inner(session, support, Some(target), None).await
}

/// Enable or disable the muted-microphone reminder while preserving the mic operation flag.
///
/// # Errors
///
/// Returns [`SonyError`] on unsupported/unavailable feature, protocol error, or mismatch.
pub async fn set_mic_mute_reminder<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
    target: bool,
) -> Result<(), SonyError> {
    set_mic_control_inner(session, support, None, Some(target)).await
}

async fn set_mic_control_inner<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
    new_op: Option<bool>,
    new_reminder: Option<bool>,
) -> Result<(), SonyError> {
    if !support.has_t2(FN_MIC_OPERATION_T2) {
        return Err(SonyError::Unavailable("mic operation not supported".into()));
    }

    let st = session
        .exchange(&Request::table2(
            vec![SYS_GET_STATUS, INQ_MIC_OPERATION],
            SYS_RET_STATUS,
            Some(INQ_MIC_OPERATION),
        ))
        .await?;
    match parse_mic_availability(&st) {
        Some(true) => {}
        Some(false) => {
            return Err(SonyError::Unavailable(
                "mic operation is temporarily unavailable".into(),
            ));
        }
        None => {
            return Err(SonyError::Protocol("invalid mic operation status".into()));
        }
    }

    let par = session
        .exchange(&Request::table2(
            vec![SYS_GET_PARAM, INQ_MIC_OPERATION],
            SYS_RET_PARAM,
            Some(INQ_MIC_OPERATION),
        ))
        .await?;
    let (cur_op, cur_reminder) = parse_mic_param(&par)
        .ok_or_else(|| SonyError::Protocol("invalid mic operation param".into()))?;
    let target_op = new_op.unwrap_or(cur_op);
    let target_reminder = new_reminder.unwrap_or(cur_reminder);
    if (target_op, target_reminder) == (cur_op, cur_reminder) {
        return Ok(());
    }

    let ntfy = session
        .exchange(&Request::table2(
            vec![
                SYS_SET_PARAM,
                INQ_MIC_OPERATION,
                u8::from(!target_op),
                u8::from(!target_reminder),
            ],
            SYS_NTFY_PARAM,
            Some(INQ_MIC_OPERATION),
        ))
        .await?;
    let observed = parse_mic_param(&ntfy)
        .ok_or_else(|| SonyError::Protocol("invalid mic operation notification".into()))?;
    if observed != (target_op, target_reminder) {
        return Err(SonyError::Mismatch {
            expected: format!("{target_op}/{target_reminder}"),
            observed: format!("{}/{}", observed.0, observed.1),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::task::JoinHandle;

    use super::*;
    use crate::protocol::session::test_support::{TestDuplexStream, TokioTestClock};
    use crate::protocol::session::{
        DATA_TYPE_ACK, DATA_TYPE_MDR, DATA_TYPE_MDR_NO2, DecodedFrame, FrameDecoder, encode_frame,
    };

    type Step = (u8, Vec<u8>, Vec<u8>);

    fn t1(req: &[u8], rep: &[u8]) -> Step {
        (DATA_TYPE_MDR, req.to_vec(), rep.to_vec())
    }

    fn t2(req: &[u8], rep: &[u8]) -> Step {
        (DATA_TYPE_MDR_NO2, req.to_vec(), rep.to_vec())
    }

    fn full_support() -> SupportTables {
        SupportTables {
            table1: vec![(FN_HEAD_GESTURE_T1, 0x00)],
            table2: vec![(FN_MIC_OPERATION_T2, 0x00)],
        }
    }

    fn spawn_mock_device(steps: Vec<Step>) -> (Session<TestDuplexStream>, JoinHandle<usize>) {
        let (client, mut server) = TestDuplexStream::pair(4096);
        let handle = tokio::spawn(async move {
            let mut decoder = FrameDecoder::new();
            let mut queue: VecDeque<DecodedFrame> = VecDeque::new();
            let mut buf = [0_u8; 256];
            let mut count = 0;
            let mut dev_seq: u8 = 0;

            for (kind, expected_req, reply_payload) in steps {
                let req = loop {
                    if let Some(frame) = queue.pop_front() {
                        if frame.kind != DATA_TYPE_ACK {
                            break frame;
                        }
                        continue;
                    }
                    let n = server.read(&mut buf).await.expect("read request");
                    assert!(n > 0, "unexpected EOF waiting for request");
                    queue.extend(decoder.push(&buf[..n]));
                };
                assert_eq!((req.kind, req.payload), (kind, expected_req));
                count += 1;

                let ack = encode_frame(DATA_TYPE_ACK, 1 - req.seq, &[]).expect("ack");
                let reply = encode_frame(kind, dev_seq, &reply_payload).expect("reply");
                dev_seq = 1 - dev_seq;
                server.write_all(&ack).await.expect("write ack");
                server.write_all(&reply).await.expect("write reply");

                loop {
                    if let Some(frame) = queue.pop_front() {
                        if frame.kind == DATA_TYPE_ACK {
                            break;
                        }
                        queue.push_front(frame);
                    }
                    let n = server.read(&mut buf).await.expect("read client ack");
                    assert!(n > 0, "unexpected EOF waiting for client ack");
                    queue.extend(decoder.push(&buf[..n]));
                }
            }
            count
        });
        (Session::new(client, TokioTestClock::new()), handle)
    }

    #[test]
    fn parses_live_xm6_payloads_strictly_and_rejects_invalid_bytes() {
        assert_eq!(
            parse_head_gesture_availability(&[0xf3, 0x0f, 0x00]),
            Some(true)
        );
        assert_eq!(
            parse_head_gesture_availability(&[0xf5, 0x0f, 0x01]),
            Some(false)
        );
        assert_eq!(parse_head_gesture_param(&[0xf7, 0x0f, 0x01]), Some(false));
        assert_eq!(parse_head_gesture_param(&[0xf9, 0x0f, 0x00]), Some(true));

        assert_eq!(
            parse_mic_key_type(&[0xf1, 0x0b, 0x00]),
            Some(MicKeyType::TouchSensor)
        );
        assert_eq!(
            parse_mic_key_type(&[0xf1, 0x0b, 0x01]),
            Some(MicKeyType::Button)
        );
        assert_eq!(
            parse_mic_key_type(&[0xf1, 0x0b, 0x02]),
            Some(MicKeyType::FaceTap)
        );
        assert_eq!(parse_mic_availability(&[0xf3, 0x0b, 0x00]), Some(true));
        assert_eq!(parse_mic_availability(&[0xf5, 0x0b, 0x01]), Some(false));
        assert_eq!(
            parse_mic_param(&[0xf7, 0x0b, 0x00, 0x00]),
            Some((true, true))
        );
        assert_eq!(
            parse_mic_param(&[0xf9, 0x0b, 0x01, 0x00]),
            Some((false, true))
        );

        for bad in [
            &[0xf3, 0x0f, 0x02][..],
            &[0xf3, 0x10, 0x00],
            &[0xf3, 0x0f, 0x00, 0x00],
        ] {
            assert_eq!(parse_head_gesture_availability(bad), None);
        }
        for bad in [&[0xf8, 0x0f, 0x00][..], &[0xf7, 0x0f, 0x02], &[0xf7, 0x0f]] {
            assert_eq!(parse_head_gesture_param(bad), None);
        }
        for bad in [
            &[0xf1, 0x0b, 0x03][..],
            &[0xf1, 0x0c, 0x01],
            &[0xf1, 0x0b, 0x01, 0x00],
        ] {
            assert_eq!(parse_mic_key_type(bad), None);
        }
        for bad in [&[0xf3, 0x0b, 0x02][..], &[0xf3, 0x0c, 0x00], &[0xf3, 0x0b]] {
            assert_eq!(parse_mic_availability(bad), None);
        }
        for bad in [
            &[0xf7, 0x0b, 0x00][..],
            &[0xf7, 0x0b, 0x00, 0x02],
            &[0xf7, 0x0b, 0x02, 0x00],
            &[0xf7, 0x0b, 0x00, 0x00, 0x00],
            &[0xf8, 0x0b, 0x00, 0x00],
        ] {
            assert_eq!(parse_mic_param(bad), None);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn read_controls_returns_xm6_live_settings_and_handles_availability() {
        let (mut empty_s, empty_h) = spawn_mock_device(vec![]);
        assert_eq!(
            read_controls(&mut empty_s, &SupportTables::default())
                .await
                .expect("empty"),
            ControlsState::default()
        );
        assert_eq!(empty_h.await.expect("join"), 0);

        let (mut s, h) = spawn_mock_device(vec![
            t1(&[0xf2, 0x0f], &[0xf3, 0x0f, 0x00]),
            t1(&[0xf6, 0x0f], &[0xf7, 0x0f, 0x01]),
            t2(&[0xf0, 0x0b], &[0xf1, 0x0b, 0x01]),
            t2(&[0xf2, 0x0b], &[0xf3, 0x0b, 0x00]),
            t2(&[0xf6, 0x0b], &[0xf7, 0x0b, 0x00, 0x00]),
        ]);
        let state = read_controls(&mut s, &full_support()).await.expect("read");
        assert_eq!(
            state.head_gesture,
            Some(HeadGestureState {
                available: true,
                enabled: false,
            })
        );
        assert_eq!(
            state.mic,
            Some(MicControlsState {
                key_type: MicKeyType::Button,
                available: true,
                operation_enabled: true,
                mute_reminder_enabled: true,
            })
        );
        assert_eq!(h.await.expect("join"), 5);

        let (mut s2, h2) = spawn_mock_device(vec![
            t1(&[0xf2, 0x0f], &[0xf3, 0x0f, 0x01]),
            t1(&[0xf6, 0x0f], &[0xf7, 0x0f, 0x00]),
            t2(&[0xf0, 0x0b], &[0xf1, 0x0b, 0x01]),
            t2(&[0xf2, 0x0b], &[0xf3, 0x0b, 0x01]),
            t2(&[0xf6, 0x0b], &[0xf7, 0x0b, 0x00, 0x01]),
        ]);
        let disabled = read_controls(&mut s2, &full_support())
            .await
            .expect("read disabled");
        assert!(!disabled.head_gesture.expect("hg").available);
        assert!(!disabled.mic.expect("mic").available);
        assert_eq!(h2.await.expect("join"), 5);
    }

    #[tokio::test(start_paused = true)]
    async fn set_head_gesture_handles_write_noop_unavailable_and_mismatch() {
        let (mut s1, h1) = spawn_mock_device(vec![
            t1(&[0xf2, 0x0f], &[0xf3, 0x0f, 0x00]),
            t1(&[0xf6, 0x0f], &[0xf7, 0x0f, 0x01]),
            t1(&[0xf8, 0x0f, 0x00], &[0xf9, 0x0f, 0x00]),
        ]);
        set_head_gesture(&mut s1, &full_support(), true)
            .await
            .expect("on");
        assert_eq!(h1.await.expect("join"), 3);

        let (mut s2, h2) = spawn_mock_device(vec![
            t1(&[0xf2, 0x0f], &[0xf3, 0x0f, 0x00]),
            t1(&[0xf6, 0x0f], &[0xf7, 0x0f, 0x01]),
        ]);
        set_head_gesture(&mut s2, &full_support(), false)
            .await
            .expect("noop");
        assert_eq!(h2.await.expect("join"), 2);

        let (mut s3, h3) = spawn_mock_device(vec![t1(&[0xf2, 0x0f], &[0xf3, 0x0f, 0x01])]);
        let err = set_head_gesture(&mut s3, &full_support(), true)
            .await
            .expect_err("unavail");
        assert!(matches!(err, SonyError::Unavailable(_)));
        assert_eq!(h3.await.expect("join"), 1);

        let (mut s4, h4) = spawn_mock_device(vec![
            t1(&[0xf2, 0x0f], &[0xf3, 0x0f, 0x00]),
            t1(&[0xf6, 0x0f], &[0xf7, 0x0f, 0x01]),
            t1(&[0xf8, 0x0f, 0x00], &[0xf9, 0x0f, 0x01]),
        ]);
        let err = set_head_gesture(&mut s4, &full_support(), true)
            .await
            .expect_err("mismatch");
        assert!(matches!(err, SonyError::Mismatch { .. }));
        assert_eq!(h4.await.expect("join"), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn set_mic_controls_preserves_sibling_flag_and_checks_ntfy() {
        let (mut s1, h1) = spawn_mock_device(vec![
            t2(&[0xf2, 0x0b], &[0xf3, 0x0b, 0x00]),
            t2(&[0xf6, 0x0b], &[0xf7, 0x0b, 0x00, 0x00]),
            t2(&[0xf8, 0x0b, 0x01, 0x00], &[0xf9, 0x0b, 0x01, 0x00]),
        ]);
        set_mic_operation(&mut s1, &full_support(), false)
            .await
            .expect("op off");
        assert_eq!(h1.await.expect("join"), 3);

        let (mut s2, h2) = spawn_mock_device(vec![
            t2(&[0xf2, 0x0b], &[0xf3, 0x0b, 0x00]),
            t2(&[0xf6, 0x0b], &[0xf7, 0x0b, 0x01, 0x00]),
            t2(&[0xf8, 0x0b, 0x01, 0x01], &[0xf9, 0x0b, 0x01, 0x01]),
        ]);
        set_mic_mute_reminder(&mut s2, &full_support(), false)
            .await
            .expect("rem off");
        assert_eq!(h2.await.expect("join"), 3);

        let (mut s3, h3) = spawn_mock_device(vec![
            t2(&[0xf2, 0x0b], &[0xf3, 0x0b, 0x00]),
            t2(&[0xf6, 0x0b], &[0xf7, 0x0b, 0x00, 0x00]),
        ]);
        set_mic_mute_reminder(&mut s3, &full_support(), true)
            .await
            .expect("noop");
        assert_eq!(h3.await.expect("join"), 2);

        let (mut s4, h4) = spawn_mock_device(vec![
            t2(&[0xf2, 0x0b], &[0xf3, 0x0b, 0x00]),
            t2(&[0xf6, 0x0b], &[0xf7, 0x0b, 0x00, 0x00]),
            t2(&[0xf8, 0x0b, 0x01, 0x00], &[0xf9, 0x0b, 0x01, 0x01]),
        ]);
        let err = set_mic_operation(&mut s4, &full_support(), false)
            .await
            .expect_err("mismatch");
        assert!(matches!(err, SonyError::Mismatch { .. }));
        assert_eq!(h4.await.expect("join"), 3);

        let (mut s5, h5) = spawn_mock_device(vec![t2(&[0xf2, 0x0b], &[0xf3, 0x0b, 0x01])]);
        let err = set_mic_mute_reminder(&mut s5, &full_support(), false)
            .await
            .expect_err("unavail");
        assert!(matches!(err, SonyError::Unavailable(_)));
        assert_eq!(h5.await.expect("join"), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn set_controls_rejects_unsupported_before_io() {
        let (mut s, h) = spawn_mock_device(vec![]);
        assert!(matches!(
            set_head_gesture(&mut s, &SupportTables::default(), true).await,
            Err(SonyError::Unavailable(_))
        ));
        assert!(matches!(
            set_mic_operation(&mut s, &SupportTables::default(), true).await,
            Err(SonyError::Unavailable(_))
        ));
        assert_eq!(h.await.expect("join"), 0);
    }
}
