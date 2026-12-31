//! Sony MDR v2 battery status (`0x20`) and auto power off (`0x25`) commands.

use open_audioctl_transport::ByteStream;

use crate::error::SonyError;
use crate::protocol::session::{Request, Session, SupportTables};

/// Table 1 support function ID for single-cell battery query.
pub const FN_BATTERY: u8 = 0x20;
/// Table 1 support function ID for auto power off with wearing detection.
pub const FN_AUTO_POWER_OFF_WEARING: u8 = 0x25;

const PWR_GET_CAP: u8 = 0x20;
const PWR_RET_CAP: u8 = 0x21;
const PWR_GET_STATUS: u8 = 0x22;
const PWR_RET_STATUS: u8 = 0x23;
const PWR_GET_PARAM: u8 = 0x26;
const PWR_RET_PARAM: u8 = 0x27;
const PWR_SET_PARAM: u8 = 0x28;
const PWR_NTFY_PARAM: u8 = 0x29;

const INQ_BATTERY: u8 = 0x00;
const INQ_AUTO_POWER_OFF_WEARING: u8 = 0x05;

/// Decoded Sony battery charging state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChargingState {
    /// Not charging (`0x00`).
    NotCharging,
    /// Actively charging (`0x01`).
    Charging,
    /// Fully charged (`0x03`).
    Charged,
    /// Unknown/unspecified state (`0x02`).
    Unknown,
}

/// Live battery reading returned by `POWER_RET_STATUS` (`0x23 0x00`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryReading {
    /// Battery percentage (`0..=100`).
    pub percent: u8,
    /// Raw charging status byte (`0x00..=0x03`).
    pub charging_status: u8,
}

impl BatteryReading {
    /// Decode the charging state enum.
    #[must_use]
    pub const fn charging_state(self) -> ChargingState {
        match self.charging_status {
            0x00 => ChargingState::NotCharging,
            0x01 => ChargingState::Charging,
            0x03 => ChargingState::Charged,
            _ => ChargingState::Unknown,
        }
    }

    /// Returns `true` when the headset reports active charging (`0x01`).
    #[must_use]
    pub const fn is_charging(self) -> bool {
        self.charging_status == 0x01
    }
}

/// Auto power off capability and active selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoPowerOffState {
    /// Whether the setting is currently writable.
    pub enabled: bool,
    /// Active raw Sony option code (e.g. `0x10` when removed, `0x11` off).
    pub active_code: u8,
    /// Supported raw Sony option codes reported by capability query.
    pub supported_codes: Vec<u8>,
}

/// Combined power reading (`battery` + optional `auto_power_off`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PowerState {
    /// Live battery reading when supported.
    pub battery: Option<BatteryReading>,
    /// Auto power off state when supported.
    pub auto_power_off: Option<AutoPowerOffState>,
}

/// Format an auto-power-off code as its wire option string (`"0x10"`).
#[must_use]
pub fn auto_power_off_key(code: u8) -> String {
    format!("0x{code:02x}")
}

/// Parse an auto-power-off wire option string (`"0x10"` or `"10"`).
#[must_use]
pub fn parse_auto_power_off_key(raw: &str) -> Option<u8> {
    u8::from_str_radix(raw.strip_prefix("0x").unwrap_or(raw), 16).ok()
}

/// Parse `POWER_RET_STATUS(BATTERY)` (`0x23 0x00 <pct> <chg>`).
#[must_use]
pub fn parse_battery(payload: &[u8]) -> Option<BatteryReading> {
    if payload.len() != 4 || payload[0] != PWR_RET_STATUS || payload[1] != INQ_BATTERY {
        return None;
    }
    let percent = payload[2];
    let chg = payload[3];
    if percent > 100 || !matches!(chg, 0x00..=0x03) {
        return None;
    }
    Some(BatteryReading {
        percent,
        charging_status: chg,
    })
}

/// Parse `POWER_RET_CAPABILITY(AUTO_POWER_OFF_WEARING)` (`0x21 0x05 <count> <codes...>`).
#[must_use]
pub fn parse_auto_power_off_cap(payload: &[u8]) -> Option<Vec<u8>> {
    if payload.len() < 3 || payload[0] != PWR_RET_CAP || payload[1] != INQ_AUTO_POWER_OFF_WEARING {
        return None;
    }
    let count = usize::from(payload[2]);
    if payload.len() != 3 + count {
        return None;
    }
    Some(payload[3..].to_vec())
}

/// Parse `POWER_{RET,NTFY}_PARAM(AUTO_POWER_OFF_WEARING)` (`0x27`/`0x29 0x05 <active> <last>`).
#[must_use]
pub fn parse_auto_power_off_param(payload: &[u8]) -> Option<(u8, u8)> {
    if payload.len() != 4
        || !matches!(payload[0], PWR_RET_PARAM | PWR_NTFY_PARAM)
        || payload[1] != INQ_AUTO_POWER_OFF_WEARING
    {
        return None;
    }
    Some((payload[2], payload[3]))
}

/// Read Sony battery status when announced by Table 1 support functions.
///
/// # Errors
///
/// Returns [`SonyError`] if the transport fails.
pub async fn read_battery<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
) -> Result<Option<BatteryReading>, SonyError> {
    if !support.has_t1(FN_BATTERY) {
        return Ok(None);
    }
    let payload = session
        .exchange(&Request::table1(
            vec![PWR_GET_STATUS, INQ_BATTERY],
            PWR_RET_STATUS,
            Some(INQ_BATTERY),
        ))
        .await?;
    Ok(parse_battery(&payload))
}

/// Read battery and auto-power-off settings.
///
/// # Errors
///
/// Returns [`SonyError`] if the transport fails.
pub async fn read_power_state<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
) -> Result<PowerState, SonyError> {
    let battery = read_battery(session, support).await?;
    let mut auto_power_off = None;

    if support.has_t1(FN_AUTO_POWER_OFF_WEARING) {
        let cap_p = session
            .exchange(&Request::table1(
                vec![PWR_GET_CAP, INQ_AUTO_POWER_OFF_WEARING],
                PWR_RET_CAP,
                Some(INQ_AUTO_POWER_OFF_WEARING),
            ))
            .await?;
        let st_p = session
            .exchange(&Request::table1(
                vec![PWR_GET_STATUS, INQ_AUTO_POWER_OFF_WEARING],
                PWR_RET_STATUS,
                Some(INQ_AUTO_POWER_OFF_WEARING),
            ))
            .await?;
        let par_p = session
            .exchange(&Request::table1(
                vec![PWR_GET_PARAM, INQ_AUTO_POWER_OFF_WEARING],
                PWR_RET_PARAM,
                Some(INQ_AUTO_POWER_OFF_WEARING),
            ))
            .await?;
        if let (Some(supported_codes), Some((active_code, _last))) = (
            parse_auto_power_off_cap(&cap_p),
            parse_auto_power_off_param(&par_p),
        ) {
            let enabled = st_p.get(2).copied() == Some(0x00);
            auto_power_off = Some(AutoPowerOffState {
                enabled,
                active_code,
                supported_codes,
            });
        }
    }

    Ok(PowerState {
        battery,
        auto_power_off,
    })
}

/// Set auto power off mode by raw Sony code (`0x00..=0x04`, `0x10`, `0x11`).
///
/// # Errors
///
/// Returns [`SonyError`] on unsupported feature, invalid option, protocol failure, or mismatch.
pub async fn set_auto_power_off<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
    target: u8,
) -> Result<(), SonyError> {
    if !support.has_t1(FN_AUTO_POWER_OFF_WEARING) {
        return Err(SonyError::Unavailable("autoPowerOff not supported".into()));
    }
    let cap_p = session
        .exchange(&Request::table1(
            vec![PWR_GET_CAP, INQ_AUTO_POWER_OFF_WEARING],
            PWR_RET_CAP,
            Some(INQ_AUTO_POWER_OFF_WEARING),
        ))
        .await?;
    let elements = parse_auto_power_off_cap(&cap_p)
        .ok_or_else(|| SonyError::Protocol("invalid POWER_RET_CAPABILITY".into()))?;
    if !elements.contains(&target) {
        return Err(SonyError::InvalidArgs(
            "unsupported autoPowerOff option".into(),
        ));
    }
    let par_p = session
        .exchange(&Request::table1(
            vec![PWR_GET_PARAM, INQ_AUTO_POWER_OFF_WEARING],
            PWR_RET_PARAM,
            Some(INQ_AUTO_POWER_OFF_WEARING),
        ))
        .await?;
    let (cur, last) = parse_auto_power_off_param(&par_p)
        .ok_or_else(|| SonyError::Protocol("invalid POWER_RET_PARAM".into()))?;
    if cur == target {
        return Ok(());
    }
    let ntfy = session
        .exchange(&Request::table1(
            vec![PWR_SET_PARAM, INQ_AUTO_POWER_OFF_WEARING, target, last],
            PWR_NTFY_PARAM,
            Some(INQ_AUTO_POWER_OFF_WEARING),
        ))
        .await?;
    if parse_auto_power_off_param(&ntfy).map(|(a, _)| a) != Some(target) {
        return Err(SonyError::Mismatch {
            expected: format!("0x{target:02x}"),
            observed: format!("{:?}", parse_auto_power_off_param(&ntfy)),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_live_xm6_battery_and_auto_power_off() {
        let batt = parse_battery(&[0x23, 0x00, 0x0d, 0x01]).expect("batt");
        assert_eq!(batt.percent, 13);
        assert!(batt.is_charging());
        for (code, state) in [
            (0, ChargingState::NotCharging),
            (1, ChargingState::Charging),
            (2, ChargingState::Unknown),
            (3, ChargingState::Charged),
        ] {
            let reading = parse_battery(&[0x23, 0x00, 50, code]).expect("valid status");
            assert_eq!(reading.charging_state(), state);
        }
        assert_eq!(parse_battery(&[0x23, 0x00, 50, 0xff]), None);
        assert_eq!(
            parse_battery(&[0x23, 0x00, 0x00, 0x00])
                .expect("zero")
                .percent,
            0
        );
        assert_eq!(
            parse_battery(&[0x23, 0x00, 0x01, 0x00])
                .expect("one")
                .percent,
            1
        );
        assert_eq!(
            parse_auto_power_off_cap(&[0x21, 0x05, 0x02, 0x10, 0x11]),
            Some(vec![0x10, 0x11])
        );
        assert_eq!(
            parse_auto_power_off_param(&[0x27, 0x05, 0x10, 0x10]),
            Some((0x10, 0x10))
        );
    }
}
