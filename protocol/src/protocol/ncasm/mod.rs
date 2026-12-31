//! Live Sony MDR v2 NC/ASM `0x19` and NC/AMB hardware button cycle (`0x30`) operations.

mod codec;
mod session;

pub use codec::{
    hex, mode_command_to_live_mode, ncasm_get_param_live_inner_payload,
    ncasm_get_status_live_inner_payload, ncasm_set_param_payload, parse_ncasm_payload_full,
    parse_ncasm_status_enable,
};
pub use session::{
    apply_ncasm_edit_session, apply_ncasm_edit_with_before, read_nc_amb_toggle, read_ncasm_session,
    set_nc_amb_toggle,
};

/// Table 1 support function ID for NC/AMB toggle cycle configuration.
pub const FN_NC_AMB_TOGGLE: u8 = 0x69;
/// Table 1 support function ID for WH-1000XM6 NC/ASM inquired type `0x19`.
pub const FN_NCASM_NA: u8 = 0x6d;

/// `NCASM_GET_STATUS` opcode.
pub const NCASM_GET_STATUS: u8 = 0x62;
/// `NCASM_RET_STATUS` opcode.
pub const NCASM_RET_STATUS: u8 = 0x63;
/// `NCASM_NTFY_STATUS` opcode.
pub const NCASM_NTFY_STATUS: u8 = 0x65;
/// `NCASM_GET_PARAM` opcode.
pub const NCASM_GET_PARAM: u8 = 0x66;
/// `NCASM_RET_PARAM` opcode.
pub const NCASM_RET_PARAM: u8 = 0x67;
/// `NCASM_SET_PARAM` opcode.
pub const NCASM_SET_PARAM: u8 = 0x68;
/// `NCASM_NTFY_PARAM` opcode.
pub const NCASM_NTFY_PARAM: u8 = 0x69;
/// Live WH-1000XM6 NC/ASM inquired type (`0x19`, distinct from legacy `0x17`).
pub const NCASM_INQUIRED_TYPE_NA: u8 = 0x19;
const NCASM_INQUIRED_TYPE_BUTTON: u8 = 0x30;
const VALUE_CHANGED: u8 = 0x01;

/// Default ambient sound level (`20`).
pub const DEFAULT_AMBIENT_LEVEL: u8 = 0x14;
/// Default auto-ambient sensitivity (`Standard`).
pub const DEFAULT_SENSITIVITY: Sensitivity = Sensitivity::Standard;

/// Active noise-control mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SonyAncMode {
    /// Active noise cancellation.
    Anc,
    /// Ambient sound passthrough.
    Ambient,
    /// Noise control disabled.
    Off,
}

impl SonyAncMode {
    /// Wire identifier string (`"anc"`, `"ambient"`, `"off"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Anc => "anc",
            Self::Ambient => "ambient",
            Self::Off => "off",
        }
    }
}

/// Auto ambient sound mode state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoAmbientMode {
    /// Disabled (`0x00`).
    Off,
    /// Enabled (`0x01`).
    On,
    /// Temporarily paused (`0x02`).
    Paused,
}

impl AutoAmbientMode {
    /// Wire string representation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::On => "on",
            Self::Paused => "paused",
        }
    }

    /// Encode to Sony wire byte.
    #[must_use]
    pub const fn byte(self) -> u8 {
        match self {
            Self::Off => 0x00,
            Self::On => 0x01,
            Self::Paused => 0x02,
        }
    }

    /// Decode from Sony wire byte.
    #[must_use]
    pub const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0x00 => Some(Self::Off),
            0x01 => Some(Self::On),
            0x02 => Some(Self::Paused),
            _ => None,
        }
    }

    /// Returns `true` when actively enabled.
    #[must_use]
    pub const fn is_on(self) -> bool {
        matches!(self, Self::On)
    }
}

/// Auto-ambient adaptive sensitivity level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sensitivity {
    /// Standard sensitivity (`0x00`).
    Standard,
    /// High sensitivity (`0x01`).
    High,
    /// Low sensitivity (`0x02`).
    Low,
}

impl Sensitivity {
    /// Wire string representation (`"standard"`, `"high"`, `"low"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::High => "high",
            Self::Low => "low",
        }
    }

    /// Encode to Sony wire byte.
    #[must_use]
    pub const fn byte(self) -> u8 {
        match self {
            Self::Standard => 0x00,
            Self::High => 0x01,
            Self::Low => 0x02,
        }
    }

    /// Decode from Sony wire byte.
    #[must_use]
    pub const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0x00 => Some(Self::Standard),
            0x01 => Some(Self::High),
            0x02 => Some(Self::Low),
            _ => None,
        }
    }

    /// Parse from wire string name.
    #[must_use]
    pub fn from_str_name(s: &str) -> Option<Self> {
        match s {
            "standard" => Some(Self::Standard),
            "high" => Some(Self::High),
            "low" => Some(Self::Low),
            _ => None,
        }
    }
}

/// Complete NC/ASM `0x19` configuration fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveSonyConfig {
    /// Active mode (`None` when a standalone `RET_PARAM` is ambiguous between ANC and Off).
    pub mode: Option<SonyAncMode>,
    /// Ambient sound level (`0..=20`; live writes require `1..=20` in Ambient mode).
    pub ambient_level: u8,
    /// Voice passthrough focus flag.
    pub voice_focus: bool,
    /// Auto ambient sound mode.
    pub auto_ambient: AutoAmbientMode,
    /// Auto ambient adaptive sensitivity.
    pub sensitivity: Sensitivity,
}

impl LiveSonyConfig {
    /// Default ANC configuration.
    #[must_use]
    pub const fn anc() -> Self {
        Self {
            mode: Some(SonyAncMode::Anc),
            ambient_level: DEFAULT_AMBIENT_LEVEL,
            voice_focus: false,
            auto_ambient: AutoAmbientMode::Off,
            sensitivity: DEFAULT_SENSITIVITY,
        }
    }

    /// Default Off configuration.
    #[must_use]
    pub const fn off() -> Self {
        Self {
            mode: Some(SonyAncMode::Off),
            ambient_level: DEFAULT_AMBIENT_LEVEL,
            voice_focus: false,
            auto_ambient: AutoAmbientMode::Off,
            sensitivity: DEFAULT_SENSITIVITY,
        }
    }

    /// Default Ambient configuration at `level`.
    #[must_use]
    pub const fn ambient(level: u8) -> Self {
        Self {
            mode: Some(SonyAncMode::Ambient),
            ambient_level: level,
            voice_focus: false,
            auto_ambient: AutoAmbientMode::Off,
            sensitivity: DEFAULT_SENSITIVITY,
        }
    }
}

/// Decoded 9-byte `NCASM_{RET,SET,NTFY}_PARAM` (`0x19`) payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedNcAsm {
    /// Command opcode (`0x67`, `0x68`, or `0x69`).
    pub cmd: u8,
    /// `ValueChangeStatus` (`0x00` changing, `0x01` changed).
    pub stage: u8,
    /// Raw `NcAsmOnOffValue` byte.
    pub on_off: u8,
    /// Decoded mode (`None` on ambiguous standalone `RET_PARAM`).
    pub mode: Option<SonyAncMode>,
    /// Voice focus enabled flag.
    pub voice_focus: bool,
    /// Ambient sound level (`0..=20`).
    pub ambient_level: u8,
    /// Auto ambient mode.
    pub auto_ambient: AutoAmbientMode,
    /// Adaptive sensitivity.
    pub sensitivity: Sensitivity,
    /// Space-separated lowercase hex dump of the payload.
    pub raw_payload_hex: String,
}

impl ParsedNcAsm {
    /// Convert into [`LiveSonyConfig`].
    #[must_use]
    pub const fn to_config(&self) -> LiveSonyConfig {
        LiveSonyConfig {
            mode: self.mode,
            ambient_level: self.ambient_level,
            voice_focus: self.voice_focus,
            auto_ambient: self.auto_ambient,
            sensitivity: self.sensitivity,
        }
    }

    /// Convert into [`LiveMode`] when unambiguous.
    #[must_use]
    pub const fn to_live_mode(&self) -> Option<LiveMode> {
        match self.mode {
            Some(SonyAncMode::Anc) => Some(LiveMode::Anc),
            Some(SonyAncMode::Off) => Some(LiveMode::Off),
            Some(SonyAncMode::Ambient) => Some(LiveMode::Ambient {
                level: self.ambient_level,
            }),
            None => None,
        }
    }
}

/// Live noise-control mode with optional ambient level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveMode {
    /// Active noise canceling.
    Anc,
    /// Ambient sound at `level` (`1..=20`).
    Ambient {
        /// Ambient level (`1..=20`).
        level: u8,
    },
    /// Disabled.
    Off,
}

impl LiveMode {
    /// Wire mode string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Anc => "anc",
            Self::Ambient { .. } => "ambient",
            Self::Off => "off",
        }
    }

    /// Ambient level when in [`Self::Ambient`].
    #[must_use]
    pub const fn ambient_level(self) -> Option<u8> {
        match self {
            Self::Ambient { level } => Some(level),
            Self::Anc | Self::Off => None,
        }
    }

    /// Mode discriminant without level.
    #[must_use]
    pub const fn mode_kind(self) -> SonyAncMode {
        match self {
            Self::Anc => SonyAncMode::Anc,
            Self::Ambient { .. } => SonyAncMode::Ambient,
            Self::Off => SonyAncMode::Off,
        }
    }
}

/// Full live NC/ASM reading returned by [`read_ncasm_session`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveFullStatus {
    /// Decoded NC/ASM fields.
    pub config: LiveSonyConfig,
    /// Whether NC/ASM control is currently enabled by the headset.
    pub available: bool,
    /// Diagnostic origin tag.
    pub source: &'static str,
    /// Space-separated lowercase hex dump of the wire payload.
    pub raw_payload_hex: String,
}

/// Verified result of applying an [`NcAsmEdit`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigApplyResult {
    /// State observed before writing.
    pub before: Option<LiveFullStatus>,
    /// Requested target configuration.
    pub requested: LiveSonyConfig,
    /// Confirmed state observed after writing.
    pub after: LiveFullStatus,
    /// Always `true` when returned as `Ok`.
    pub verified: bool,
}

/// Single-field mutation applied atomically on top of the headset's current NC/ASM state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NcAsmEdit {
    /// Switch active mode (preserving unrelated fields).
    Mode(LiveMode),
    /// Change ambient passthrough level (`1..=20`).
    AmbientLevel(u8),
    /// Toggle voice focus.
    VoiceFocus(bool),
    /// Toggle auto ambient mode.
    AutoAmbient(AutoAmbientMode),
    /// Change auto-ambient sensitivity.
    Sensitivity(Sensitivity),
}

/// Physical NC/AMB button cycle selection (`0x30`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NcAmbToggleMode {
    /// Cycle ANC -> Ambient -> Off (`0x01`).
    NcAsmOff,
    /// Cycle ANC -> Ambient (`0x02`).
    NcAsm,
    /// Cycle ANC -> Off (`0x03`).
    NcOff,
    /// Cycle Ambient -> Off (`0x04`).
    AsmOff,
}

impl NcAmbToggleMode {
    /// Wire option string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NcAsmOff => "ncAsmOff",
            Self::NcAsm => "ncAsm",
            Self::NcOff => "ncOff",
            Self::AsmOff => "asmOff",
        }
    }

    /// Encode to Sony wire byte.
    #[must_use]
    pub const fn byte(self) -> u8 {
        match self {
            Self::NcAsmOff => 0x01,
            Self::NcAsm => 0x02,
            Self::NcOff => 0x03,
            Self::AsmOff => 0x04,
        }
    }

    /// Decode from Sony wire byte.
    #[must_use]
    pub const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0x01 => Some(Self::NcAsmOff),
            0x02 => Some(Self::NcAsm),
            0x03 => Some(Self::NcOff),
            0x04 => Some(Self::AsmOff),
            _ => None,
        }
    }

    /// Parse from wire string name.
    #[must_use]
    pub fn from_str_name(s: &str) -> Option<Self> {
        match s {
            "ncAsmOff" => Some(Self::NcAsmOff),
            "ncAsm" => Some(Self::NcAsm),
            "ncOff" => Some(Self::NcOff),
            "asmOff" => Some(Self::AsmOff),
            _ => None,
        }
    }
}

/// Hardware NC/AMB button cycle reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NcAmbToggleState {
    /// Whether the setting is currently writable.
    pub enabled: bool,
    /// Currently configured cycle mode.
    pub mode: NcAmbToggleMode,
}

/// Compare two [`LiveSonyConfig`] values across all meaningful fields.
#[must_use]
pub fn configs_match(requested: LiveSonyConfig, actual: LiveSonyConfig) -> bool {
    requested.mode == actual.mode
        && requested.ambient_level == actual.ambient_level
        && requested.voice_focus == actual.voice_focus
        && requested.auto_ambient == actual.auto_ambient
        && requested.sensitivity == actual.sensitivity
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;
    use crate::error::SonyError;
    use crate::models::ModeCommand;
    use crate::protocol::session::test_support::{TestDuplexStream, TokioTestClock};
    use crate::protocol::session::{
        DATA_TYPE_ACK, DATA_TYPE_MDR, FrameDecoder, Session, encode_frame,
    };

    #[test]
    fn parses_ambiguous_ret_param_as_none_mode_preserving_level() {
        let payload = [0x67, 0x19, 0x01, 0x00, 0x00, 0x00, 0x0f, 0x00, 0x00];
        let parsed = parse_ncasm_payload_full(&payload).expect("parsed");
        assert_eq!(parsed.mode, None);
        assert_eq!(parsed.ambient_level, 15);
        assert!(!parsed.voice_focus);
        assert_eq!(parsed.auto_ambient, AutoAmbientMode::Off);
        assert_eq!(parsed.sensitivity, Sensitivity::Standard);
    }

    #[test]
    fn parses_explicit_on_nc_ret_param_as_anc() {
        let payload = [0x67, 0x19, 0x01, 0x01, 0x00, 0x00, 0x0f, 0x00, 0x00];
        let parsed = parse_ncasm_payload_full(&payload).expect("parsed");
        assert_eq!(parsed.mode, Some(SonyAncMode::Anc));
        assert_eq!(parsed.ambient_level, 15);
    }

    #[test]
    fn parses_xm6_ambient_ret_param_with_zero_on_off_byte_as_ambient() {
        let payload = [0x67, 0x19, 0x01, 0x00, 0x01, 0x00, 0x14, 0x00, 0x00];
        let parsed = parse_ncasm_payload_full(&payload).expect("parsed");
        assert_eq!(parsed.mode, Some(SonyAncMode::Ambient));
        assert_eq!(parsed.ambient_level, 20);
        assert!(!parsed.voice_focus);
    }

    #[test]
    fn parses_full_ntfy_ambient_voice_auto_ambient_low() {
        let payload = [0x69, 0x19, 0x01, 0x01, 0x01, 0x01, 0x0f, 0x01, 0x02];
        let parsed = parse_ncasm_payload_full(&payload).expect("parsed");
        assert_eq!(parsed.mode, Some(SonyAncMode::Ambient));
        assert_eq!(parsed.ambient_level, 15);
        assert!(parsed.voice_focus);
        assert_eq!(parsed.auto_ambient, AutoAmbientMode::On);
        assert_eq!(parsed.sensitivity, Sensitivity::Low);
    }

    #[test]
    fn preserves_auto_ambient_byte_when_building_set_payload() {
        let cfg = LiveSonyConfig {
            mode: Some(SonyAncMode::Ambient),
            ambient_level: 12,
            voice_focus: true,
            auto_ambient: AutoAmbientMode::On,
            sensitivity: Sensitivity::High,
        };
        let payload = ncasm_set_param_payload(&cfg).expect("payload");
        assert_eq!(
            payload,
            vec![0x68, 0x19, 0x01, 0x01, 0x01, 0x01, 12, 0x01, 0x01]
        );
    }

    #[test]
    fn configs_match_rejects_different_sensitivity_and_auto_ambient() {
        let a = LiveSonyConfig::anc();
        let mut b = LiveSonyConfig::anc();
        assert!(configs_match(a, b));
        b.sensitivity = Sensitivity::High;
        assert!(!configs_match(a, b));
        b = LiveSonyConfig::anc();
        b.auto_ambient = AutoAmbientMode::On;
        assert!(!configs_match(a, b));
    }

    #[test]
    fn mode_command_checks_ambient_bounds() {
        assert!(mode_command_to_live_mode(ModeCommand::Ambient { level: 0 }).is_err());
        assert!(mode_command_to_live_mode(ModeCommand::Ambient { level: 1 }).is_ok());
        assert!(mode_command_to_live_mode(ModeCommand::Ambient { level: 20 }).is_ok());
        assert!(mode_command_to_live_mode(ModeCommand::Ambient { level: 21 }).is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn ambiguous_edit_fails_without_sending_set() {
        let (client, mut server) = TestDuplexStream::pair(1024);
        let mut session = Session::new(client, TokioTestClock::new());
        let task = tokio::spawn(async move {
            let mut dec = FrameDecoder::new();
            let mut buf = [0_u8; 256];
            let mut out_seq = 0_u8;
            while let Ok(n) = server.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                for frame in dec.push(&buf[..n]) {
                    if frame.kind == DATA_TYPE_ACK {
                        continue;
                    }
                    let ack = encode_frame(DATA_TYPE_ACK, 1 - frame.seq, &[]).expect("ack");
                    server.write_all(&ack).await.expect("write ack");
                    let resp = match frame.payload.as_slice() {
                        [0x62, 0x19] => vec![0x63, 0x19, 0x00],
                        [0x66, 0x19] => {
                            vec![0x67, 0x19, 0x01, 0x00, 0x00, 0x00, 0x0f, 0x00, 0x00]
                        }
                        other => panic!("unexpected request sent: {other:?}"),
                    };
                    let encoded = encode_frame(DATA_TYPE_MDR, out_seq, &resp).expect("resp");
                    out_seq = 1 - out_seq;
                    server.write_all(&encoded).await.expect("write resp");
                }
            }
        });

        let err = apply_ncasm_edit_session(&mut session, NcAsmEdit::VoiceFocus(true))
            .await
            .expect_err("must reject ambiguous voice focus edit");
        assert!(matches!(err, SonyError::Unavailable(_)));
        drop(session);
        task.await.expect("server");
    }
}
