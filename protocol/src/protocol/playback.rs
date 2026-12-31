//! Sony MDR v2 read-only playback and call volume queries (`0xA1`).

use open_audioctl_transport::ByteStream;

use crate::error::SonyError;
use crate::protocol::session::{Request, Session, SupportTables};

/// Table 1 support function ID for playback and call volume.
pub const FN_PLAYBACK_WITH_CALL_VOLUME: u8 = 0xa1;

const PLAY_GET_PARAM: u8 = 0xa6;
const PLAY_RET_PARAM: u8 = 0xa7;
const INQ_MUSIC_VOLUME: u8 = 0x20;
const INQ_CALL_VOLUME: u8 = 0x21;

/// Read-only headset volume steps.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlaybackVolumes {
    /// Headset music volume step, if reported.
    pub music_volume: Option<u8>,
    /// Headset call volume step, if reported.
    pub call_volume: Option<u8>,
}

/// Parse `PLAY_RET_PARAM` (`0xA7 <inq> <vol>`).
#[must_use]
pub fn parse_volume(payload: &[u8], inq: u8) -> Option<u8> {
    (payload.len() == 3 && payload[0] == PLAY_RET_PARAM && payload[1] == inq).then_some(payload[2])
}

/// Read music and call volume steps (read-only; host audio controls playback volume).
///
/// # Errors
///
/// Returns [`SonyError`] if the session closes during transport I/O.
pub async fn read_playback<S: ByteStream>(
    session: &mut Session<S>,
    support: &SupportTables,
) -> Result<PlaybackVolumes, SonyError> {
    if !support.has_t1(FN_PLAYBACK_WITH_CALL_VOLUME) {
        return Ok(PlaybackVolumes::default());
    }
    let mut out = PlaybackVolumes::default();
    match session
        .exchange(&Request::table1(
            vec![PLAY_GET_PARAM, INQ_MUSIC_VOLUME],
            PLAY_RET_PARAM,
            Some(INQ_MUSIC_VOLUME),
        ))
        .await
    {
        Ok(p) => out.music_volume = parse_volume(&p, INQ_MUSIC_VOLUME),
        Err(err) if session.is_closed() => return Err(err),
        Err(_) => {}
    }
    match session
        .exchange(&Request::table1(
            vec![PLAY_GET_PARAM, INQ_CALL_VOLUME],
            PLAY_RET_PARAM,
            Some(INQ_CALL_VOLUME),
        ))
        .await
    {
        Ok(p) => out.call_volume = parse_volume(&p, INQ_CALL_VOLUME),
        Err(err) if session.is_closed() => return Err(err),
        Err(_) => {}
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_live_xm6_volumes() {
        assert_eq!(
            parse_volume(&[0xa7, 0x20, 0x17], INQ_MUSIC_VOLUME),
            Some(23)
        );
        assert_eq!(parse_volume(&[0xa7, 0x21, 0x08], INQ_CALL_VOLUME), Some(8));
    }
}
