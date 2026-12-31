//! Sony MDR v2 Safe Listening feature presence detection (`0x54`, Table 2).

use crate::protocol::session::SupportTables;

/// Table 2 support function ID for Safe Volume Control.
pub const FN_SAFE_VOLUME_CONTROL_T2: u8 = 0x54;

/// Returns `true` when the headset advertises Safe Volume Control in Table 2 support functions.
#[must_use]
pub fn has_safe_volume_control(support: &SupportTables) -> bool {
    support.has_t2(FN_SAFE_VOLUME_CONTROL_T2)
}
