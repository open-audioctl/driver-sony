//! Sony MDR v2 dynamic general-setting slots (`0xD1..=0xD3`: Sidetone, Multipoint, Touch Panel).

use open_audioctl_transport::ByteStream;

use crate::error::SonyError;
use crate::protocol::session::{Request, Session, SupportTables};

/// Table 1 general setting slot IDs (identity comes from capability key, never slot number alone).
pub const GENERAL_SLOTS: [u8; 3] = [0xd1, 0xd2, 0xd3];
const ENGLISH: u8 = 1;

/// Known general-slot boolean toggle identified from capability metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeneralToggleKind {
    /// Call sidetone (`SIDETONE_SETTING`).
    Sidetone,
    /// Dual-device Bluetooth multipoint (`MULTIPOINT_SETTING`).
    Multipoint,
    /// Capacitive touch panel (`TOUCH_PANEL_SETTING`).
    TouchPanel,
}

impl GeneralToggleKind {
    /// Canonical control ID matching legacy Sony setting IDs.
    #[must_use]
    pub const fn control_id(self) -> &'static str {
        match self {
            Self::Sidetone => "sidetone",
            Self::Multipoint => "multipoint",
            Self::TouchPanel => "touchPanel",
        }
    }
}

/// Decoded state of one general-setting toggle slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GeneralToggleState {
    /// Slot function ID (`0xD1..=0xD3`).
    pub slot: u8,
    /// Identified toggle kind.
    pub kind: GeneralToggleKind,
    /// Current boolean value.
    pub value: bool,
    /// Whether the slot is currently writable.
    pub writable: bool,
}

/// Identify a general-setting toggle strictly from its capability reply key and matching slot ID.
#[must_use]
pub fn parse_toggle_info(cap: &[u8], slot: u8) -> Option<GeneralToggleKind> {
    let [0xd1, id, 0, 1, len, rest @ ..] = cap else {
        return None;
    };
    let (key, summary) = rest.split_at_checked(usize::from(*len))?;
    if *id != slot || summary.len() != 1 + usize::from(*summary.first()?) {
        return None;
    }
    match key {
        b"SIDETONE_SETTING" => Some(GeneralToggleKind::Sidetone),
        b"MULTIPOINT_SETTING" => Some(GeneralToggleKind::Multipoint),
        b"TOUCH_PANEL_SETTING" => Some(GeneralToggleKind::TouchPanel),
        _ => None,
    }
}

async fn read_slot<S: ByteStream>(
    session: &mut Session<S>,
    slot: u8,
) -> Result<Option<GeneralToggleState>, SonyError> {
    let cap = session
        .exchange(&Request::table1(
            vec![0xd0, slot, ENGLISH],
            0xd1,
            Some(slot),
        ))
        .await?;
    let Some(kind) = parse_toggle_info(&cap, slot) else {
        return Ok(None);
    };
    let status = session
        .exchange(&Request::table1(vec![0xd2, slot], 0xd3, Some(slot)))
        .await?;
    let value = session
        .exchange(&Request::table1(vec![0xd6, slot], 0xd7, Some(slot)))
        .await?;
    let [0xd7, _, 0, flag @ (0 | 1)] = value.as_slice() else {
        return Ok(None);
    };
    let writable = status == [0xd3, slot, 0];
    Ok(Some(GeneralToggleState {
        slot,
        kind,
        value: *flag == 0,
        writable,
    }))
}

/// Read all supported general-setting toggle slots (`sidetone`, `multipoint`, `touchPanel`).
///
/// # Errors
///
/// Returns [`SonyError`] on session transport failure.
pub async fn read_general_toggles<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
) -> Result<Vec<GeneralToggleState>, SonyError> {
    let mut out = Vec::new();
    for slot in GENERAL_SLOTS {
        if support.has_t1(slot)
            && let Some(toggle) = read_slot(session, slot).await?
        {
            out.push(toggle);
        }
    }
    Ok(out)
}

/// Write a general-setting toggle identified by [`GeneralToggleKind`].
///
/// # Errors
///
/// Returns [`SonyError`] if the toggle is unavailable, read-only, fails transport I/O, or
/// mismatches on confirmation.
pub async fn set_general_toggle<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
    kind: GeneralToggleKind,
    desired: bool,
) -> Result<(), SonyError> {
    for slot in GENERAL_SLOTS {
        if !support.has_t1(slot) {
            continue;
        }
        let Some(current) = read_slot(session, slot).await? else {
            continue;
        };
        if current.kind != kind {
            continue;
        }
        if !current.writable {
            break;
        }
        if current.value == desired {
            return Ok(());
        }
        let flag = u8::from(!desired);
        let observed = session
            .exchange(&Request::table1(
                vec![0xd8, slot, 0, flag],
                0xd9,
                Some(slot),
            ))
            .await?;
        if observed != [0xd9, slot, 0, flag] {
            return Err(SonyError::Mismatch {
                expected: format!("{}={desired}", kind.control_id()),
                observed: format!("{:?}", observed.get(3)),
            });
        }
        return Ok(());
    }
    Err(SonyError::Unavailable(format!(
        "{} unavailable",
        kind.control_id()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_number_alone_does_not_identify_a_switch() {
        let reply = b"\xd1\xd3\x00\x01\x13TOUCH_PANEL_SETTING\x00";
        assert_eq!(
            parse_toggle_info(reply, 0xd3),
            Some(GeneralToggleKind::TouchPanel)
        );
        assert_eq!(parse_toggle_info(reply, 0xd2), None);
        assert_eq!(parse_toggle_info(&reply[..reply.len() - 1], 0xd3), None);
        assert_eq!(parse_toggle_info(b"\xd1\xd3\x00\x01\xff", 0xd3), None);
        assert_eq!(
            parse_toggle_info(b"\xd1\xd3\x00\x01\x03NEW\x00", 0xd3),
            None
        );
    }
}
