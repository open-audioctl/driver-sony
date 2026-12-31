//! Sony MDR v2 tandem protocol framing, escaping, checksum, ACK sequencing, and RFCOMM session.

use std::sync::Arc;
use std::time::{Duration, Instant};

use open_audioctl_airoha::BoxedByteStream;
use open_audioctl_transport::{ByteStream, Clock, RfcommConnector, TransportError};

use crate::error::SonyError;
use crate::protocol::ncasm::{ParsedNcAsm, parse_ncasm_payload_full};

/// Start-of-frame delimiter (`0x3E`).
pub const FRAME_START: u8 = 0x3e;
/// Escape byte (`0x3D`).
pub const FRAME_ESC: u8 = 0x3d;
/// End-of-frame delimiter (`0x3C`).
pub const FRAME_END: u8 = 0x3c;

/// Transport acknowledgment frame type (`0x01`).
pub const DATA_TYPE_ACK: u8 = 0x01;
/// MDR Table 1 command/response frame requiring ACK (`0x0C`).
pub const DATA_TYPE_MDR: u8 = 0x0c;
/// MDR Table 2 command/response frame requiring ACK (`0x0E`).
pub const DATA_TYPE_MDR_NO2: u8 = 0x0e;
/// MDR Table 1 one-shot frame (`0x1C`).
pub const DATA_TYPE_SHOT_MDR: u8 = 0x1c;
/// MDR Table 2 one-shot frame (`0x1E`).
pub const DATA_TYPE_SHOT_MDR_NO2: u8 = 0x1e;

/// Maximum permitted MDR payload length (64 KiB).
pub const MAX_AUDIO_PAYLOAD_LEN: usize = 65_536;
/// Default per-exchange deadline (5 seconds).
pub const OPERATION_TIMEOUT: Duration = Duration::from_secs(5);
/// Backoff before retrying a single RFCOMM `EBUSY` (`os error 16`) connection failure.
pub const EBUSY_RETRY_DELAY: Duration = Duration::from_millis(350);

/// Decoded Sony tandem transport frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedFrame {
    /// Transport frame data type (`DATA_TYPE_*`).
    pub kind: u8,
    /// Alternating sequence bit (`0` or `1`).
    pub seq: u8,
    /// Inner MDR command payload bytes.
    pub payload: Vec<u8>,
}

impl DecodedFrame {
    /// Returns `true` when this frame must be acknowledged with `DATA_TYPE_ACK`.
    #[must_use]
    pub const fn requires_ack(&self) -> bool {
        matches!(self.kind, DATA_TYPE_MDR | DATA_TYPE_MDR_NO2)
    }

    /// Returns `true` for one-shot frames without transport ACK.
    #[must_use]
    pub const fn is_shot(&self) -> bool {
        matches!(self.kind, DATA_TYPE_SHOT_MDR | DATA_TYPE_SHOT_MDR_NO2)
    }

    /// Returns `true` when this frame belongs to MDR Table 1.
    #[must_use]
    pub const fn is_table1(&self) -> bool {
        matches!(self.kind, DATA_TYPE_MDR | DATA_TYPE_SHOT_MDR)
    }

    /// Returns `true` when this frame belongs to MDR Table 2.
    #[must_use]
    pub const fn is_table2(&self) -> bool {
        matches!(self.kind, DATA_TYPE_MDR_NO2 | DATA_TYPE_SHOT_MDR_NO2)
    }
}

/// Encode a Sony tandem protocol frame with escaping and wrapping checksum.
///
/// # Errors
///
/// Returns [`SonyError::UnsupportedCommand`] if `seq > 1` or `payload.len() > MAX_AUDIO_PAYLOAD_LEN`.
pub fn encode_frame(kind: u8, seq: u8, payload: &[u8]) -> Result<Vec<u8>, SonyError> {
    if seq > 1 {
        return Err(SonyError::UnsupportedCommand(
            "sony frame sequence number must be 0 or 1",
        ));
    }
    if payload.len() > MAX_AUDIO_PAYLOAD_LEN {
        return Err(SonyError::UnsupportedCommand(
            "sony audio command payload exceeds 64 KiB limit",
        ));
    }
    let len = u32::try_from(payload.len())
        .map_err(|_| SonyError::UnsupportedCommand("sony payload length overflow"))?;
    let mut raw = Vec::with_capacity(7 + payload.len());
    raw.push(kind);
    raw.push(seq);
    raw.extend_from_slice(&len.to_be_bytes());
    raw.extend_from_slice(payload);
    let checksum = raw.iter().fold(0_u8, |sum, byte| sum.wrapping_add(*byte));
    raw.push(checksum);

    let mut frame = Vec::with_capacity(raw.len() + 2);
    frame.push(FRAME_START);
    for byte in raw {
        match byte {
            FRAME_END => frame.extend_from_slice(&[FRAME_ESC, 0x2c]),
            FRAME_ESC => frame.extend_from_slice(&[FRAME_ESC, 0x2d]),
            FRAME_START => frame.extend_from_slice(&[FRAME_ESC, 0x2e]),
            other => frame.push(other),
        }
    }
    frame.push(FRAME_END);
    Ok(frame)
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum FrameState {
    #[default]
    Idle,
    InFrame,
}

/// Incremental byte-stream decoder for Sony tandem protocol frames.
#[derive(Debug, Default)]
pub struct FrameDecoder {
    state: FrameState,
    escaped: bool,
    raw: Vec<u8>,
}

impl FrameDecoder {
    /// Create a new decoder in the idle state.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed incoming wire bytes and return every valid complete [`DecodedFrame`].
    pub fn push(&mut self, bytes: &[u8]) -> Vec<DecodedFrame> {
        let mut out = Vec::new();
        for &byte in bytes {
            if self.state == FrameState::Idle {
                if byte == FRAME_START {
                    self.reset_frame(FrameState::InFrame);
                }
                continue;
            }

            if byte == FRAME_START {
                self.reset_frame(FrameState::InFrame);
                continue;
            }

            if byte == FRAME_END {
                let maybe_frame = self.finish_frame();
                self.reset_frame(FrameState::Idle);
                if let Some(frame) = maybe_frame {
                    out.push(frame);
                }
                continue;
            }

            let decoded = if self.escaped {
                self.escaped = false;
                if matches!(byte, 0x2c..=0x2e) {
                    byte | 0x10
                } else {
                    self.reset_frame(FrameState::Idle);
                    continue;
                }
            } else if byte == FRAME_ESC {
                self.escaped = true;
                continue;
            } else {
                byte
            };

            if self.raw.len() >= MAX_AUDIO_PAYLOAD_LEN + 7 {
                self.reset_frame(FrameState::Idle);
                continue;
            }
            self.raw.push(decoded);
        }
        out
    }

    fn reset_frame(&mut self, state: FrameState) {
        self.state = state;
        self.escaped = false;
        self.raw.clear();
    }

    fn finish_frame(&self) -> Option<DecodedFrame> {
        if self.escaped || self.raw.len() < 7 {
            return None;
        }
        let body_len = self.raw.len() - 1;
        let checksum = self.raw[..body_len]
            .iter()
            .fold(0_u8, |sum, byte| sum.wrapping_add(*byte));
        if checksum != self.raw[body_len] {
            return None;
        }
        let kind = self.raw[0];
        let seq = self.raw[1];
        if seq > 1 {
            return None;
        }
        let declared_len = u32::from_be_bytes([self.raw[2], self.raw[3], self.raw[4], self.raw[5]]);
        let declared_len = usize::try_from(declared_len).ok()?;
        if declared_len > MAX_AUDIO_PAYLOAD_LEN || declared_len + 7 != self.raw.len() {
            return None;
        }
        Some(DecodedFrame {
            kind,
            seq,
            payload: self.raw[6..body_len].to_vec(),
        })
    }
}

/// Request matcher describing an outbound MDR command and its expected reply frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// Outbound transport frame type (`DATA_TYPE_MDR` or `DATA_TYPE_MDR_NO2`).
    pub kind: u8,
    /// Outbound inner MDR payload bytes.
    pub payload: Vec<u8>,
    /// Accepted response command opcodes (`payload[0]`).
    pub expected_cmds: Vec<u8>,
    /// Optional required inquired-type byte (`payload[1]`).
    pub expected_sub: Option<u8>,
    /// Optional additional `(offset, byte)` matcher.
    pub extra_key: Option<(usize, u8)>,
    /// Optional offset that must equal `0x01` (`ValueChangeStatus::CHANGED`).
    pub require_final_stage: Option<usize>,
}

impl Request {
    /// Build an MDR Table 1 request expecting a single command opcode and optional inquired subtype.
    #[must_use]
    pub fn table1(payload: Vec<u8>, expected_cmd: u8, expected_sub: Option<u8>) -> Self {
        Self {
            kind: DATA_TYPE_MDR,
            payload,
            expected_cmds: vec![expected_cmd],
            expected_sub,
            extra_key: None,
            require_final_stage: None,
        }
    }

    /// Build an MDR Table 2 request expecting a single command opcode and optional inquired subtype.
    #[must_use]
    pub fn table2(payload: Vec<u8>, expected_cmd: u8, expected_sub: Option<u8>) -> Self {
        Self {
            kind: DATA_TYPE_MDR_NO2,
            payload,
            expected_cmds: vec![expected_cmd],
            expected_sub,
            extra_key: None,
            require_final_stage: None,
        }
    }

    /// Return `true` if `frame` satisfies this request's table, command, subtype, and stage filters.
    #[must_use]
    pub fn matches_frame(&self, frame: &DecodedFrame) -> bool {
        let table_matches = match self.kind {
            DATA_TYPE_MDR | DATA_TYPE_SHOT_MDR => frame.is_table1(),
            DATA_TYPE_MDR_NO2 | DATA_TYPE_SHOT_MDR_NO2 => frame.is_table2(),
            other => frame.kind == other,
        };
        if !table_matches {
            return false;
        }
        let Some(&cmd) = frame.payload.first() else {
            return false;
        };
        if !self.expected_cmds.contains(&cmd) {
            return false;
        }
        if let Some(sub) = self.expected_sub
            && frame.payload.get(1).copied() != Some(sub)
        {
            return false;
        }
        if let Some((idx, expected_byte)) = self.extra_key
            && frame.payload.get(idx).copied() != Some(expected_byte)
        {
            return false;
        }
        if let Some(stage_idx) = self.require_final_stage
            && frame.payload.get(stage_idx).copied() != Some(0x01)
        {
            return false;
        }
        true
    }
}

/// Advertised MDR Table 1 and Table 2 support functions (`(function_id, value)` pairs).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SupportTables {
    /// Table 1 support functions.
    pub table1: Vec<(u8, u8)>,
    /// Table 2 support functions.
    pub table2: Vec<(u8, u8)>,
}

impl SupportTables {
    /// Returns `true` if Table 1 advertises `function_id`.
    #[must_use]
    pub fn has_t1(&self, function_id: u8) -> bool {
        self.table1.iter().any(|(id, _)| *id == function_id)
    }

    /// Returns `true` if Table 2 advertises `function_id`.
    #[must_use]
    pub fn has_t2(&self, function_id: u8) -> bool {
        self.table2.iter().any(|(id, _)| *id == function_id)
    }

    /// Look up Table 1 parameter byte for `function_id`.
    #[must_use]
    pub fn t1_value(&self, function_id: u8) -> Option<u8> {
        self.table1
            .iter()
            .find(|(id, _)| *id == function_id)
            .map(|(_, val)| *val)
    }

    /// Look up Table 2 parameter byte for `function_id`.
    #[must_use]
    pub fn t2_value(&self, function_id: u8) -> Option<u8> {
        self.table2
            .iter()
            .find(|(id, _)| *id == function_id)
            .map(|(_, val)| *val)
    }
}

/// Parse a `CONNECT_RET_SUPPORT_FUNCTION` (`07 00 count (fn,val)*count`) payload.
#[must_use]
pub fn parse_support_functions(payload: &[u8]) -> Option<Vec<(u8, u8)>> {
    if payload.len() < 3 || payload[0] != 0x07 || payload[1] != 0x00 {
        return None;
    }
    let count = usize::from(payload[2]);
    let expected_len = 3 + count.checked_mul(2)?;
    if payload.len() != expected_len {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        out.push((payload[3 + i * 2], payload[4 + i * 2]));
    }
    Some(out)
}

struct ExchangeState {
    ack_received: bool,
    grace_deadline: Option<Instant>,
    matched: Option<Vec<u8>>,
}

/// OS-agnostic Sony MDR v2 session layered over any [`ByteStream`] and [`Clock`].
pub struct Session<S> {
    stream: S,
    clock: Arc<dyn Clock>,
    out_seq: u8,
    last_in_seq: Option<u8>,
    decoder: FrameDecoder,
    pending_notifications: Vec<DecodedFrame>,
    support: Option<SupportTables>,
    last_confirmed_ncasm: Option<ParsedNcAsm>,
    closed: bool,
    timeout: Duration,
}

impl<S: ByteStream> Session<S> {
    /// Wrap `stream` and `clock` in a new [`Session`] with default 5-second exchange timeout.
    #[must_use]
    pub fn new(stream: S, clock: Arc<dyn Clock>) -> Self {
        Self {
            stream,
            clock,
            out_seq: 0,
            last_in_seq: None,
            decoder: FrameDecoder::new(),
            pending_notifications: Vec::new(),
            support: None,
            last_confirmed_ncasm: None,
            closed: false,
            timeout: OPERATION_TIMEOUT,
        }
    }

    /// Override the per-exchange timeout.
    #[must_use]
    pub const fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Borrow the monotonic clock backing this session.
    #[must_use]
    pub fn clock(&self) -> &dyn Clock {
        self.clock.as_ref()
    }

    /// Returns `true` after EOF, I/O error, timeout, or explicit [`Self::close`].
    #[must_use]
    pub const fn is_closed(&self) -> bool {
        self.closed
    }

    /// Current outbound sequence bit (`0` or `1`).
    #[must_use]
    pub const fn out_seq(&self) -> u8 {
        self.out_seq
    }

    /// Configured per-exchange timeout.
    #[must_use]
    pub const fn timeout(&self) -> Duration {
        self.timeout
    }

    /// Cached support function tables if already queried.
    #[must_use]
    pub fn support(&self) -> Option<&SupportTables> {
        self.support.as_ref()
    }

    /// Explicitly populate cached support tables.
    pub fn set_support(&mut self, support: SupportTables) {
        self.support = Some(support);
    }

    /// Last session-scoped confirmed NCASM `0x19` notification, if any.
    #[must_use]
    pub fn last_confirmed_ncasm(&self) -> Option<&ParsedNcAsm> {
        self.last_confirmed_ncasm.as_ref()
    }

    /// Replace or clear the session-scoped confirmed NCASM snapshot.
    pub fn set_last_confirmed_ncasm(&mut self, state: Option<ParsedNcAsm>) {
        self.last_confirmed_ncasm = state;
    }

    /// Drain unsolicited notifications buffered during previous exchanges.
    pub fn drain_notifications(&mut self) -> Vec<DecodedFrame> {
        std::mem::take(&mut self.pending_notifications)
    }

    /// Fetch Table 1 and (if advertised by `PROTO_INFO`) Table 2 support functions once per session.
    ///
    /// # Errors
    ///
    /// Returns [`SonyError`] if support tables cannot be read or decoded.
    pub async fn fetch_support_tables(&mut self) -> Result<SupportTables, SonyError> {
        if let Some(existing) = &self.support {
            return Ok(existing.clone());
        }
        let mut tables = SupportTables::default();

        let proto_req = Request::table1(vec![0x00, 0x00], 0x01, Some(0x00));
        let query_table2 = match self.exchange(&proto_req).await {
            Ok(info) => info.iter().skip(4).any(|&b| b == b'2'),
            Err(error) if self.closed => return Err(error),
            Err(_) => false,
        };

        let t1_req = Request::table1(vec![0x06, 0x00], 0x07, Some(0x00));
        let t1_payload = self.exchange(&t1_req).await?;
        tables.table1 = parse_support_functions(&t1_payload).ok_or_else(|| {
            SonyError::Protocol("invalid table1 CONNECT_RET_SUPPORT_FUNCTION payload".into())
        })?;

        if query_table2 {
            let t2_req = Request::table2(vec![0x06, 0x00], 0x07, Some(0x00));
            match self.exchange(&t2_req).await {
                Ok(t2_payload) => {
                    tables.table2 = parse_support_functions(&t2_payload).ok_or_else(|| {
                        SonyError::Protocol(
                            "invalid table2 CONNECT_RET_SUPPORT_FUNCTION payload".into(),
                        )
                    })?;
                }
                Err(error) if self.closed => return Err(error),
                Err(_) => {}
            }
        }

        self.support = Some(tables.clone());
        Ok(tables)
    }

    /// Ensure support tables are loaded, falling back to verified XM6 NCASM `0x19` only if the
    /// session remains open after a support-query error.
    ///
    /// # Errors
    ///
    /// Returns [`SonyError`] if the session closed during the query.
    pub async fn ensure_support_tables(&mut self) -> Result<SupportTables, SonyError> {
        if let Some(existing) = &self.support {
            return Ok(existing.clone());
        }
        match self.fetch_support_tables().await {
            Ok(tables) => Ok(tables),
            Err(error) if self.closed => Err(error),
            Err(_) => {
                let fallback = SupportTables {
                    table1: vec![(crate::protocol::ncasm::FN_NCASM_NA, 0x0b)],
                    table2: Vec::new(),
                };
                self.support = Some(fallback.clone());
                Ok(fallback)
            }
        }
    }

    /// Send one request and wait for its matching response under a single absolute deadline.
    ///
    /// Never retries an ambiguous write. Closes the session on EOF, I/O error, or timeout.
    ///
    /// # Errors
    ///
    /// Returns [`SonyError`] on closed session, transport error, timeout, or EOF.
    pub async fn exchange(&mut self, request: &Request) -> Result<Vec<u8>, SonyError> {
        let deadline = self.clock.now() + self.timeout;
        self.exchange_with_deadline(request, deadline).await
    }

    /// Send one request and wait for both its transport ACK (when required) and matching response
    /// before `deadline`.
    ///
    /// # Errors
    ///
    /// Returns [`SonyError`] on closed session, transport error, timeout, or EOF.
    pub async fn exchange_with_deadline(
        &mut self,
        request: &Request,
        deadline: Instant,
    ) -> Result<Vec<u8>, SonyError> {
        let Some(payload) = self.exchange_inner(request, deadline, None).await? else {
            self.invalidate_on_close();
            return Err(SonyError::Timeout("sony rfcomm exchange timed out"));
        };
        Ok(payload)
    }

    /// Send one request, require transport ACK (when required) before `deadline`, and wait up to
    /// `response_grace` after ACK (capped at `deadline`) for a matching notification/response.
    ///
    /// Returns `Ok(None)` without closing the session if ACK arrived and `response_grace` elapsed
    /// with time remaining before `deadline`, allowing a read-only verification query.
    ///
    /// # Errors
    ///
    /// Returns [`SonyError`] on closed session, transport error, timeout, or EOF.
    pub async fn send_and_await_optional(
        &mut self,
        request: &Request,
        response_grace: Duration,
        deadline: Instant,
    ) -> Result<Option<Vec<u8>>, SonyError> {
        self.exchange_inner(request, deadline, Some(response_grace))
            .await
    }

    async fn exchange_inner(
        &mut self,
        request: &Request,
        deadline: Instant,
        response_grace: Option<Duration>,
    ) -> Result<Option<Vec<u8>>, SonyError> {
        if self.closed {
            return Err(SonyError::Transport("sony session is closed".into()));
        }
        let encoded = encode_frame(request.kind, self.out_seq, &request.payload)?;
        self.write_all_deadline(&encoded, deadline).await?;

        let ack_received = !matches!(request.kind, DATA_TYPE_MDR | DATA_TYPE_MDR_NO2);
        let mut state = ExchangeState {
            ack_received,
            grace_deadline: ack_received
                .then(|| response_grace.map(|g| (self.clock.now() + g).min(deadline)))
                .flatten(),
            matched: None,
        };
        let mut buf = [0_u8; 1024];

        loop {
            let wait_until = if state.ack_received {
                state.grace_deadline.unwrap_or(deadline)
            } else {
                deadline
            };
            let now = self.clock.now();
            let remaining = wait_until.checked_duration_since(now);
            let Some(remaining) = remaining.filter(|d| !d.is_zero()) else {
                if state.ack_received && response_grace.is_some() && now < deadline {
                    return Ok(None);
                }
                self.invalidate_on_close();
                return Err(SonyError::Timeout("sony rfcomm exchange timed out"));
            };

            let n = match self.stream.read_timeout(&mut buf, remaining).await {
                Ok(0) => {
                    self.invalidate_on_close();
                    return Err(SonyError::Transport(
                        "sony rfcomm stream reached eof".into(),
                    ));
                }
                Ok(n) => n,
                Err(TransportError::Timeout(_)) => {
                    if state.ack_received && response_grace.is_some() && self.clock.now() < deadline
                    {
                        return Ok(None);
                    }
                    self.invalidate_on_close();
                    return Err(SonyError::Timeout("sony rfcomm exchange timed out"));
                }
                Err(error) => {
                    self.invalidate_on_close();
                    return Err(SonyError::Transport(error.to_string()));
                }
            };

            let frames = self.decoder.push(&buf[..n]);
            for frame in frames {
                self.handle_exchange_frame(frame, request, deadline, response_grace, &mut state)
                    .await?;
            }

            if state.ack_received && state.matched.is_some() {
                return Ok(state.matched);
            }
        }
    }

    async fn handle_exchange_frame(
        &mut self,
        frame: DecodedFrame,
        request: &Request,
        deadline: Instant,
        response_grace: Option<Duration>,
        state: &mut ExchangeState,
    ) -> Result<(), SonyError> {
        if frame.kind == DATA_TYPE_ACK {
            if !state.ack_received {
                let expected_ack = 1_u8.saturating_sub(self.out_seq);
                if frame.seq == expected_ack {
                    self.out_seq = expected_ack;
                    state.ack_received = true;
                    if let Some(grace) = response_grace {
                        state.grace_deadline = Some((self.clock.now() + grace).min(deadline));
                    }
                }
            }
            return Ok(());
        }

        let is_duplicate = if frame.requires_ack() {
            let dup = self.last_in_seq == Some(frame.seq);
            let ack_seq = 1_u8.saturating_sub(frame.seq);
            let ack = encode_frame(DATA_TYPE_ACK, ack_seq, &[])?;
            self.write_all_deadline(&ack, deadline).await?;
            self.last_in_seq = Some(frame.seq);
            dup
        } else {
            false
        };
        if is_duplicate {
            return Ok(());
        }

        if frame.is_table1()
            && frame.payload.first().copied() == Some(0x69)
            && frame.payload.get(1).copied() == Some(0x19)
            && let Some(parsed) = parse_ncasm_payload_full(&frame.payload)
            && parsed.stage == 0x01
        {
            self.last_confirmed_ncasm = parsed.mode.map(|_| parsed);
        }

        if state.matched.is_none() && request.matches_frame(&frame) {
            state.matched = Some(frame.payload);
        } else {
            self.pending_notifications.push(frame);
        }
        Ok(())
    }

    async fn write_all_deadline(
        &mut self,
        bytes: &[u8],
        deadline: Instant,
    ) -> Result<(), SonyError> {
        if self.clock.now() >= deadline {
            self.invalidate_on_close();
            return Err(SonyError::Timeout("sony rfcomm write timed out"));
        }
        if let Err(error) = self.stream.write_all(bytes).await {
            self.invalidate_on_close();
            return Err(SonyError::from(error));
        }
        if let Err(error) = self.stream.flush().await {
            self.invalidate_on_close();
            return Err(SonyError::from(error));
        }
        Ok(())
    }

    fn invalidate_on_close(&mut self) {
        self.closed = true;
        self.last_confirmed_ncasm = None;
    }

    /// Close the underlying session and clear session-scoped confirmed state.
    pub fn close(&mut self) {
        self.invalidate_on_close();
    }
}

fn is_ebusy_error(err: &TransportError) -> bool {
    let lower = err.to_string().to_ascii_lowercase();
    lower.contains("os error 16")
        || lower.contains("device or resource busy")
        || lower.contains("ebusy")
}

/// Open a Sony RFCOMM session on `channel` (normally channel `9`), retrying once after 350 ms
/// via `clock.sleep` when the headset briefly reports `EBUSY` right after closing a previous link.
///
/// # Errors
///
/// Returns [`SonyError`] if connecting fails or times out.
pub async fn connect_rfcomm_with_retry(
    connector: &dyn RfcommConnector,
    clock: Arc<dyn Clock>,
    address: &str,
    channel: u8,
) -> Result<Session<BoxedByteStream>, SonyError> {
    match connector.connect(address, channel).await {
        Ok(stream) => Ok(Session::new(BoxedByteStream::from(stream), clock)),
        Err(err) if is_ebusy_error(&err) => {
            clock.sleep(EBUSY_RETRY_DELAY).await;
            let stream = connector.connect(address, channel).await?;
            Ok(Session::new(BoxedByteStream::from(stream), clock))
        }
        Err(err) => Err(SonyError::from(err)),
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use open_audioctl_transport::{BoxFuture, ByteStream, Clock, TransportError};
    use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

    /// Test [`Clock`] backed by `tokio::time::Instant` so `#[tokio::test(start_paused = true)]`
    /// advances deadlines deterministically without touching wall-clock sleep.
    #[derive(Debug)]
    pub struct TokioTestClock {
        std_base: Instant,
        tokio_base: tokio::time::Instant,
    }

    impl TokioTestClock {
        #[must_use]
        pub fn new() -> Arc<Self> {
            Arc::new(Self {
                std_base: Instant::now(),
                tokio_base: tokio::time::Instant::now(),
            })
        }
    }

    impl Clock for TokioTestClock {
        fn now(&self) -> Instant {
            self.std_base + self.tokio_base.elapsed()
        }

        fn sleep(&self, duration: Duration) -> BoxFuture<'_, ()> {
            Box::pin(tokio::time::sleep(duration))
        }
    }

    /// Lightweight `tokio::io::DuplexStream` adapter implementing [`ByteStream`] for unit tests.
    pub struct TestDuplexStream(pub DuplexStream);

    impl TestDuplexStream {
        #[must_use]
        pub fn pair(max_buf: usize) -> (Self, DuplexStream) {
            let (client, server) = tokio::io::duplex(max_buf);
            (Self(client), server)
        }
    }

    impl ByteStream for TestDuplexStream {
        fn read<'a>(
            &'a mut self,
            buf: &'a mut [u8],
        ) -> BoxFuture<'a, Result<usize, TransportError>> {
            Box::pin(async move {
                self.0
                    .read(buf)
                    .await
                    .map_err(|e| TransportError::Io(e.to_string()))
            })
        }

        fn read_timeout<'a>(
            &'a mut self,
            buf: &'a mut [u8],
            timeout: Duration,
        ) -> BoxFuture<'a, Result<usize, TransportError>> {
            Box::pin(async move {
                match tokio::time::timeout(timeout, self.0.read(buf)).await {
                    Ok(Ok(n)) => Ok(n),
                    Ok(Err(e)) => Err(TransportError::Io(e.to_string())),
                    Err(_) => Err(TransportError::Timeout("duplex read timed out".to_owned())),
                }
            })
        }

        fn write_all<'a>(
            &'a mut self,
            data: &'a [u8],
        ) -> BoxFuture<'a, Result<(), TransportError>> {
            Box::pin(async move {
                self.0
                    .write_all(data)
                    .await
                    .map_err(|e| TransportError::Io(e.to_string()))
            })
        }

        fn flush(&mut self) -> BoxFuture<'_, Result<(), TransportError>> {
            Box::pin(async move {
                self.0
                    .flush()
                    .await
                    .map_err(|e| TransportError::Io(e.to_string()))
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use open_audioctl_transport::mock::{MockByteStream, MockClock};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::test_support::{TestDuplexStream, TokioTestClock};
    use super::*;
    use crate::protocol::ncasm::{AutoAmbientMode, Sensitivity, SonyAncMode};

    #[test]
    fn encodes_and_decodes_escaped_bytes_and_checksum() {
        let payload = vec![0x68, 0x3c, 0x3d, 0x3e, 0x00];
        let encoded = encode_frame(DATA_TYPE_MDR, 0, &payload).expect("encode");
        assert_eq!(encoded[0], FRAME_START);
        assert_eq!(*encoded.last().expect("end"), FRAME_END);
        assert!(!encoded[1..encoded.len() - 1].contains(&FRAME_START));
        assert!(!encoded[1..encoded.len() - 1].contains(&FRAME_END));

        let mut dec = FrameDecoder::new();
        let frames = dec.push(&encoded);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].kind, DATA_TYPE_MDR);
        assert_eq!(frames[0].seq, 0);
        assert_eq!(frames[0].payload, payload);

        let esc_sum = encode_frame(DATA_TYPE_MDR, 0, &[0x30]).expect("encode checksum esc");
        assert!(
            esc_sum[1..esc_sum.len() - 1]
                .windows(2)
                .any(|w| w == [0x3d, 0x2d])
        );
        let frames = dec.push(&esc_sum);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].payload, vec![0x30]);
    }

    #[test]
    fn decodes_payload_larger_than_255_and_recovers_after_corruption() {
        let big = (0..300_usize)
            .map(|i| u8::try_from(i % 256).expect("byte"))
            .collect::<Vec<_>>();
        let good = encode_frame(DATA_TYPE_MDR, 1, &big).expect("encode big");
        let mut corrupt = vec![
            0x99, 0x3e, 0x0c, 0x00, 0x00, 0x00, 0x00, 0x01, 0xaa, 0x00, 0x3c,
        ];
        corrupt.extend_from_slice(&good);
        let mut dec = FrameDecoder::new();
        let frames = dec.push(&corrupt);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].payload, big);
    }

    #[test]
    fn parses_support_functions_exact_len_and_same_id_across_tables() {
        assert_eq!(
            parse_support_functions(&[0x07, 0x00, 0x02, 0x42, 0x3c, 0x57, 0x13]),
            Some(vec![(0x42, 0x3c), (0x57, 0x13)])
        );
        assert_eq!(
            parse_support_functions(&[0x07, 0x00, 0x02, 0x42, 0x3c]),
            None
        );
        let tables = SupportTables {
            table1: vec![(0x42, 0x3c)],
            table2: vec![(0x42, 0x3f)],
        };
        assert_eq!(tables.t1_value(0x42), Some(0x3c));
        assert_eq!(tables.t2_value(0x42), Some(0x3f));
    }

    #[tokio::test(start_paused = true)]
    async fn handles_ack_and_ntfy_split_combined_and_byte_by_byte() {
        let ack = encode_frame(DATA_TYPE_ACK, 1, &[]).expect("ack");
        let ntfy = encode_frame(
            DATA_TYPE_MDR,
            0,
            &[0x69, 0x19, 0x01, 0x01, 0x01, 0x01, 0x0f, 0x01, 0x02],
        )
        .expect("ntfy");

        for mode in 0..3 {
            let (client, mut server) = TestDuplexStream::pair(1024);
            let mut session = Session::new(client, TokioTestClock::new());
            let ack_c = ack.clone();
            let ntfy_c = ntfy.clone();
            let task = tokio::spawn(async move {
                let mut req_buf = [0_u8; 64];
                let _ = server.read(&mut req_buf).await.expect("read req");
                match mode {
                    0 => {
                        server.write_all(&ack_c).await.expect("ack");
                        server.write_all(&ntfy_c).await.expect("ntfy");
                    }
                    1 => {
                        let mut both = ack_c;
                        both.extend_from_slice(&ntfy_c);
                        server.write_all(&both).await.expect("both");
                    }
                    _ => {
                        let mut both = ack_c;
                        both.extend_from_slice(&ntfy_c);
                        for b in both {
                            server.write_all(&[b]).await.expect("byte");
                        }
                    }
                }
                let mut ack_back = [0_u8; 64];
                let n = server.read(&mut ack_back).await.expect("read ack back");
                assert!(n > 0);
            });

            let req = Request {
                kind: DATA_TYPE_MDR,
                payload: vec![0x68, 0x19, 0x01, 0x01, 0x01, 0x01, 0x0f, 0x01, 0x02],
                expected_cmds: vec![0x69],
                expected_sub: Some(0x19),
                extra_key: None,
                require_final_stage: Some(2),
            };
            let payload = session.exchange(&req).await.expect("exchange");
            let parsed = parse_ncasm_payload_full(&payload).expect("parsed");
            assert_eq!(parsed.mode, Some(SonyAncMode::Ambient));
            assert_eq!(parsed.ambient_level, 15);
            assert!(parsed.voice_focus);
            assert_eq!(parsed.auto_ambient, AutoAmbientMode::On);
            assert_eq!(parsed.sensitivity, Sensitivity::Low);
            assert_eq!(session.out_seq(), 1);
            task.await.expect("server task");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn ignores_duplicate_wrong_subtype_and_times_out_on_ack_only() {
        let (client, mut server) = TestDuplexStream::pair(1024);
        let mut session = Session::new(client, TokioTestClock::new());
        let ack = encode_frame(DATA_TYPE_ACK, 1, &[]).expect("ack");
        let wrong_sub = encode_frame(
            DATA_TYPE_MDR,
            0,
            &[0x69, 0x17, 0x01, 0x01, 0x00, 0x00, 0x00],
        )
        .expect("wrong sub");
        tokio::spawn(async move {
            let mut buf = [0_u8; 64];
            let _ = server.read(&mut buf).await;
            let _ = server.write_all(&ack).await;
            let _ = server.write_all(&wrong_sub).await;
            tokio::time::sleep(Duration::from_secs(10)).await;
        });
        let req = Request {
            kind: DATA_TYPE_MDR,
            payload: vec![0x66, 0x19],
            expected_cmds: vec![0x67],
            expected_sub: Some(0x19),
            extra_key: None,
            require_final_stage: Some(2),
        };
        let err = session.exchange(&req).await.expect_err("must timeout");
        assert!(matches!(err, SonyError::Timeout(_)));
        assert!(session.is_closed());

        let (client2, server2) = TestDuplexStream::pair(128);
        drop(server2);
        let mut session2 = Session::new(client2, TokioTestClock::new());
        let err2 = session2.exchange(&req).await.expect_err("eof");
        assert!(matches!(err2, SonyError::Transport(_)));
        assert!(session2.is_closed());
    }

    #[tokio::test(start_paused = true)]
    async fn waits_for_ack_when_response_arrives_before_ack_preserving_out_seq() {
        let (client, mut server) = TestDuplexStream::pair(1024);
        let mut session = Session::new(client, TokioTestClock::new());

        let task = tokio::spawn(async move {
            let mut dec = FrameDecoder::new();
            let mut buf = [0_u8; 256];
            let mut req_seqs = Vec::new();
            let mut srv_seq = 0_u8;
            while req_seqs.len() < 2 {
                let n = server.read(&mut buf).await.expect("read");
                if n == 0 {
                    break;
                }
                for frame in dec.push(&buf[..n]) {
                    if frame.kind == DATA_TYPE_ACK {
                        continue;
                    }
                    req_seqs.push(frame.seq);
                    let resp = encode_frame(DATA_TYPE_MDR, srv_seq, &[0x57, 0x04, 0x31, 0x00])
                        .expect("resp");
                    srv_seq = 1 - srv_seq;
                    server.write_all(&resp).await.expect("write resp");
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    let ack = encode_frame(DATA_TYPE_ACK, 1 - frame.seq, &[]).expect("ack");
                    server.write_all(&ack).await.expect("write ack");
                }
            }
            req_seqs
        });

        let req = Request::table1(vec![0x56, 0x04], 0x57, Some(0x04));
        let first = session.exchange(&req).await.expect("first exchange");
        assert_eq!(first, vec![0x57, 0x04, 0x31, 0x00]);
        assert_eq!(session.out_seq(), 1);

        let second = session.exchange(&req).await.expect("second exchange");
        assert_eq!(second, vec![0x57, 0x04, 0x31, 0x00]);
        assert_eq!(session.out_seq(), 0);

        let seen_seqs = task.await.expect("server task");
        assert_eq!(seen_seqs, vec![0, 1]);
    }

    struct EbusyOnceConnector {
        attempts: AtomicUsize,
    }

    impl RfcommConnector for EbusyOnceConnector {
        fn resolve_channel<'a>(
            &'a self,
            _address: &'a str,
            _service_uuid: &'a str,
        ) -> open_audioctl_transport::BoxFuture<'a, Result<u8, TransportError>> {
            Box::pin(async { Ok(9) })
        }

        fn connect<'a>(
            &'a self,
            _address: &'a str,
            channel: u8,
        ) -> open_audioctl_transport::BoxFuture<'a, Result<Box<dyn ByteStream>, TransportError>>
        {
            Box::pin(async move {
                assert_eq!(channel, 9);
                if self.attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                    return Err(TransportError::Io(
                        "rfcomm connect: Device or resource busy (os error 16)".to_owned(),
                    ));
                }
                Ok(Box::new(MockByteStream::default()) as Box<dyn ByteStream>)
            })
        }
    }

    #[tokio::test]
    async fn rfcomm_connect_retries_once_after_350ms_on_ebusy() {
        let connector = EbusyOnceConnector {
            attempts: AtomicUsize::new(0),
        };
        let clock = Arc::new(MockClock::new());
        let session = connect_rfcomm_with_retry(
            &connector,
            Arc::clone(&clock) as Arc<dyn Clock>,
            "AA:BB:CC:DD:EE:FF",
            9,
        )
        .await
        .expect("retry after EBUSY must succeed");
        assert!(!session.is_closed());
        assert_eq!(connector.attempts.load(Ordering::SeqCst), 2);
        assert_eq!(clock.elapsed(), EBUSY_RETRY_DELAY);
    }
}
