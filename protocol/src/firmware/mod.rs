//! OS-agnostic Sony Automagic update check, download verification, Airoha RACE Single FOTA,
//! and post-reboot version verification.

pub mod automagic;

use std::cmp::Ordering;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use open_audioctl_airoha::{
    AirohaImageInfo, FotaMode, FotaProgressCallback, RACE_READ_NVKEY, RACE_START_BYTE,
    RACE_TYPE_CMD_EXPECT_RESP, RACE_TYPE_RESP, RaceLink, SingleFotaConfig, SppRaceLink,
    run_single_fota, verify_airoha_fota_image, wait_frame,
};
use open_audioctl_transport::{
    Clock, HttpClient, HttpProgressCallback, HttpRequest, RfcommConnector,
};

use crate::error::SonyError;
use crate::models::wh1000xm6::{SONY_AIROHA_FOTA_UUID, SONY_MDR_V2_UUID, SONY_RFCOMM_CHANNEL};
use crate::protocol::firmware::{SonyFirmwareContext, read_fw_version};
use crate::protocol::session::Session;

use self::automagic::{
    AutomagicDescriptions, AutomagicDigest, fetch_automagic_update, verify_downloaded_binary,
};

const NVKEY_CHIP_NAME_PAYLOAD: [u8; 4] = [0x02, 0x10, 0xE8, 0x03];
const CHIP_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const RECONNECT_SETTLE_DELAY: Duration = Duration::from_millis(400);
const REBOOT_INITIAL_DELAY: Duration = Duration::from_secs(10);
const REBOOT_POLL_INTERVAL: Duration = Duration::from_secs(5);
const REBOOT_WAIT_TIMEOUT: Duration = Duration::from_mins(4);
/// Maximum accepted Sony Airoha FOTA firmware image size (64 MiB).
pub const MAX_FIRMWARE_IMAGE_BYTES: usize = 64 * 1024 * 1024;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_mins(5);

/// Neutral, non-localized result of checking Sony Automagic for a headset firmware update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SonyUpdateCheck {
    /// Headset model name reported by MDR.
    pub model_name: String,
    /// Installed firmware version.
    pub current_version: String,
    /// Latest available firmware version (`== current_version` when up to date).
    pub latest_version: String,
    /// Whether `latest_version` is strictly newer than `current_version`.
    pub update_available: bool,
    /// Firmware image download URL when an update is available.
    pub download_url: Option<String>,
    /// Expected firmware image size in bytes.
    pub download_size: Option<u64>,
    /// Expected MD5 or SHA-1 MAC checksum.
    pub download_mac: Option<String>,
    /// Automagic digest algorithm for MAC verification.
    pub digest_alg: AutomagicDigest,
    /// Localized release notes from Automagic XML.
    pub descriptions: AutomagicDescriptions,
    /// Live battery percentage observed during check.
    pub battery_percent: Option<u8>,
    /// Required minimum battery percentage before starting flash.
    pub battery_threshold: u8,
    /// Whether AC power check is required.
    pub needs_ac_check: bool,
    /// Whether the headset reported TWS FOTA mode (unsupported by single-FOTA flow).
    pub is_tws: bool,
}

impl SonyUpdateCheck {
    /// Select release-note text matching a language tag (`"ru"` -> `"Russian"`, else `"English"`).
    #[must_use]
    pub fn release_notes_for_locale(&self, locale_tag: &str) -> Option<&str> {
        let preferred = if locale_tag.starts_with("ru") {
            "Russian"
        } else {
            "English"
        };
        self.descriptions.select(preferred)
    }

    /// Check preconditions before starting a flash (`is_tws`, battery threshold).
    ///
    /// # Errors
    ///
    /// Returns [`SonyError::UnsupportedCommand`] or [`SonyError::Unavailable`] when blocked.
    pub fn check_flash_preconditions(&self) -> Result<(), SonyError> {
        if self.is_tws {
            return Err(SonyError::UnsupportedCommand(
                "sony tws firmware updates are not supported",
            ));
        }
        if let Some(pct) = self.battery_percent
            && pct <= self.battery_threshold
        {
            return Err(SonyError::Unavailable(format!(
                "headset battery {pct}% is at or below threshold {}%",
                self.battery_threshold
            )));
        }
        Ok(())
    }
}

/// Parse a dotted numeric version string (stripping leading prefixes like `"v"` or `"SW"`).
#[must_use]
pub fn parse_version_tuple(raw: &str) -> Option<[u32; 4]> {
    let trimmed = raw.trim().trim_start_matches(|c: char| !c.is_ascii_digit());
    if trimmed.is_empty() {
        return None;
    }
    let core = trimmed
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .next()?;
    let mut parts = [0u32; 4];
    let mut count = 0usize;
    for seg in core.split('.').take(4) {
        if seg.is_empty() {
            return None;
        }
        parts[count] = seg.parse::<u32>().ok()?;
        count += 1;
    }
    if count == 0 { None } else { Some(parts) }
}

/// Compare two version strings numerically (up to 4 dotted components), falling back to lexical order.
#[must_use]
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    match (parse_version_tuple(a), parse_version_tuple(b)) {
        (Some(va), Some(vb)) => va.cmp(&vb),
        _ => a.trim().cmp(b.trim()),
    }
}

/// Returns `true` when `latest` is strictly newer than `current`.
#[must_use]
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    compare_versions(latest, current) == Ordering::Greater
}

/// Query Sony Automagic over `http` using a previously read [`SonyFirmwareContext`].
///
/// # Errors
///
/// Returns [`SonyError`] on network, decryption, digest, or XML parsing errors.
pub async fn check_sony_update(
    http: &dyn HttpClient,
    ctx: &SonyFirmwareContext,
    cancel: Option<&AtomicBool>,
) -> Result<SonyUpdateCheck, SonyError> {
    let resolved = fetch_automagic_update(http, ctx, cancel).await?;
    let (latest_version, download_url, download_size, download_mac, digest_alg, descriptions) =
        match resolved {
            Some(r) => (
                r.dist.version,
                Some(r.dist.uri),
                r.dist.size,
                r.dist.mac,
                r.digest_alg,
                r.descriptions,
            ),
            None => (
                ctx.info.fw_version.clone(),
                None,
                None,
                None,
                AutomagicDigest::None,
                AutomagicDescriptions::default(),
            ),
        };
    let update_available = is_newer_version(&ctx.info.fw_version, &latest_version);
    Ok(SonyUpdateCheck {
        model_name: ctx.info.model_name.clone(),
        current_version: ctx.info.fw_version.clone(),
        latest_version,
        update_available,
        download_url,
        download_size,
        download_mac,
        digest_alg,
        descriptions,
        battery_percent: ctx.battery_percent,
        battery_threshold: ctx.param.battery_threshold,
        needs_ac_check: ctx.capability.needs_ac_check,
        is_tws: ctx.capability.tws,
    })
}

/// Download a Sony firmware image via `http`, verify size/MAC, and validate its Airoha FOTA header.
///
/// # Errors
///
/// Returns [`SonyError`] on cancellation, HTTP error, checksum mismatch, or invalid Airoha header.
pub async fn download_and_verify_sony_image(
    http: &dyn HttpClient,
    check: &SonyUpdateCheck,
    cancel: &AtomicBool,
    on_progress: Option<HttpProgressCallback>,
) -> Result<Vec<u8>, SonyError> {
    let url = check
        .download_url
        .as_deref()
        .ok_or_else(|| SonyError::Unavailable("no sony firmware download url available".into()))?;
    if !check.update_available {
        return Err(SonyError::Unavailable(format!(
            "firmware {} is already up to date",
            check.current_version
        )));
    }
    let mut req = HttpRequest::get(url);
    req.timeout = Some(DOWNLOAD_TIMEOUT);
    req.max_bytes = Some(u64::try_from(MAX_FIRMWARE_IMAGE_BYTES).unwrap_or(u64::MAX));

    let resp = http.send(&req, Some(cancel), on_progress).await?;
    if !(200..=299).contains(&resp.status) {
        return Err(SonyError::Transport(format!(
            "firmware download returned http {}",
            resp.status
        )));
    }
    verify_downloaded_binary(
        &resp.body,
        check.download_size,
        check.download_mac.as_deref(),
        check.digest_alg,
    )?;
    verify_airoha_fota_image(&resp.body)?;
    Ok(resp.body)
}

/// Validate a locally supplied Sony Airoha FOTA firmware binary.
///
/// # Errors
///
/// Returns [`SonyError::Verification`] if the binary header or CRC fails validation.
pub fn verify_local_sony_image(bytes: &[u8]) -> Result<AirohaImageInfo, SonyError> {
    verify_airoha_fota_image(bytes).map_err(SonyError::from)
}

/// Parse an Airoha NVKEY chip-name response payload (`len_le16 + ascii`).
#[must_use]
pub fn parse_nvkey_chip_name(payload: &[u8]) -> Option<String> {
    let len = usize::from(u16::from_le_bytes([*payload.first()?, *payload.get(1)?]));
    let ascii: Vec<u8> = payload
        .get(2..2 + len)?
        .iter()
        .copied()
        .take_while(|&b| b != 0)
        .filter(|&b| (0x20..0x7F).contains(&b))
        .collect();
    let name = String::from_utf8(ascii).ok()?;
    let trimmed = name.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Determine optimal `pages_per_packet` count for the probed Airoha `SoC` (`MT2855` -> `2`, else `1`).
#[must_use]
pub fn pages_per_packet_for_chip(chip_name: Option<&str>) -> usize {
    if chip_name.is_some_and(|n| {
        n.as_bytes()
            .windows(6)
            .any(|w| w.eq_ignore_ascii_case(b"MT2855"))
    }) {
        2
    } else {
        1
    }
}

/// Probe the Airoha chip name over a RACE link to pick `pages_per_packet`.
///
/// # Errors
///
/// Returns [`SonyError`] on hard transport failure (timeouts/protocol replies fall back to `1`).
pub async fn probe_sony_chip_pages_per_packet(
    link: &mut dyn RaceLink,
    clock: &dyn Clock,
) -> Result<usize, SonyError> {
    link.send_raw(
        RACE_START_BYTE,
        RACE_TYPE_CMD_EXPECT_RESP,
        RACE_READ_NVKEY,
        &NVKEY_CHIP_NAME_PAYLOAD,
    )
    .await?;
    let chip_name = match wait_frame(
        link,
        clock,
        RACE_TYPE_RESP,
        RACE_READ_NVKEY,
        CHIP_PROBE_TIMEOUT,
    )
    .await
    {
        Ok(resp) => parse_nvkey_chip_name(&resp),
        Err(
            open_audioctl_airoha::AirohaError::Timeout(_)
            | open_audioctl_airoha::AirohaError::Protocol(_),
        ) => None,
        Err(err) => return Err(SonyError::from(err)),
    };
    Ok(pages_per_packet_for_chip(chip_name.as_deref()))
}

/// Execute Sony Single-device Airoha RACE FOTA over an RFCOMM SPP link.
///
/// # Errors
///
/// Returns [`SonyError`] if connecting, chip probing, cancellation, transfer, verification,
/// or commit fails.
pub async fn run_sony_spp_fota(
    connector: &dyn RfcommConnector,
    clock: &dyn Clock,
    address: &str,
    ctx: &SonyFirmwareContext,
    image: &[u8],
    cancel: &AtomicBool,
    on_progress: &mut FotaProgressCallback<'_>,
) -> Result<(), SonyError> {
    let fota_channel = connector
        .resolve_channel(address, SONY_AIROHA_FOTA_UUID)
        .await?;

    let probe_stream = connector.connect(address, fota_channel).await?;
    let mut probe_link = SppRaceLink::from_boxed(probe_stream);
    let pages_per_packet = probe_sony_chip_pages_per_packet(&mut probe_link, clock).await?;
    drop(probe_link);

    clock.sleep(RECONNECT_SETTLE_DELAY).await;
    if cancel.load(std::sync::atomic::Ordering::Acquire) {
        return Err(SonyError::Cancelled("operation cancelled".into()));
    }

    let fota_stream = connector.connect(address, fota_channel).await?;
    let mut fota_link = SppRaceLink::from_boxed(fota_stream);
    let cfg = SingleFotaConfig {
        fota_mode: FotaMode::Active,
        pages_per_packet,
        window_size: 4,
        pacing_ms: 0,
        resumable: true,
        run_sdk_probe: false,
        commit_expects_cmd_type: true,
        commit_payload: vec![0x00],
        cancel_payload: vec![0x07, 0x01, 0x00],
        min_battery_pct: Some(ctx.param.battery_interrupt_threshold),
    };
    run_single_fota(&mut fota_link, clock, image, &cfg, cancel, on_progress)
        .await
        .map_err(SonyError::from)
}

/// Poll Sony MDR after FOTA commit until the headset reboots and reports its new firmware version.
///
/// # Errors
///
/// Returns [`SonyError::Timeout`] if the headset does not report the updated version within 240 s.
pub async fn wait_for_reboot(
    connector: &dyn RfcommConnector,
    clock: Arc<dyn Clock>,
    address: &str,
    previous_version: &str,
    expected_version: Option<&str>,
) -> Result<String, SonyError> {
    let deadline = clock.now() + REBOOT_WAIT_TIMEOUT;
    clock.sleep(REBOOT_INITIAL_DELAY).await;
    while clock.now() < deadline {
        let channel = connector
            .resolve_channel(address, SONY_MDR_V2_UUID)
            .await
            .unwrap_or(SONY_RFCOMM_CHANNEL);
        if let Ok(stream) = connector.connect(address, channel).await {
            let mut new_session = Session::new(
                open_audioctl_airoha::BoxedByteStream::from(stream),
                Arc::clone(&clock),
            );
            if let Ok(new_ver) = read_fw_version(&mut new_session).await
                && expected_version.is_none_or(|exp| {
                    new_ver != previous_version || compare_versions(&new_ver, exp) != Ordering::Less
                })
            {
                return Ok(new_ver);
            }
        }
        let rem = deadline.saturating_duration_since(clock.now());
        if rem.is_zero() {
            break;
        }
        clock.sleep(REBOOT_POLL_INTERVAL.min(rem)).await;
    }
    Err(SonyError::Timeout(
        "timed out waiting for sony headset reboot after firmware update",
    ))
}

#[cfg(test)]
mod tests {
    use open_audioctl_transport::mock::{MockByteStream, MockClock, MockRfcommConnector};

    use super::*;
    use crate::protocol::session::{DATA_TYPE_ACK, DATA_TYPE_MDR, encode_frame};

    #[test]
    fn parses_nvkey_chip_probe_and_pages_per_packet() {
        let mut mt2855 = vec![0x07, 0x00];
        mt2855.extend_from_slice(b"MT2855\0");
        assert_eq!(parse_nvkey_chip_name(&mt2855).as_deref(), Some("MT2855"));
        assert_eq!(pages_per_packet_for_chip(Some("MT2855")), 2);
        assert_eq!(pages_per_packet_for_chip(Some("MT2833")), 1);
        assert_eq!(pages_per_packet_for_chip(None), 1);
    }

    #[test]
    fn compares_sony_version_strings_accurately() {
        assert_eq!(parse_version_tuple("v1.6.0_r1"), Some([1, 6, 0, 0]));
        assert!(is_newer_version("1.5.0", "1.6.0"));
        assert!(!is_newer_version("1.6.0", "1.6.0"));
        assert!(!is_newer_version("2.0.0", "1.9.9"));
    }

    #[tokio::test]
    async fn wait_for_reboot_confirms_new_version_and_fails_on_timeout() {
        let clock = Arc::new(MockClock::new());
        let mut connector = MockRfcommConnector::default();
        connector.register_channel(SONY_MDR_V2_UUID, SONY_RFCOMM_CHANNEL);

        // Stream returning firmware version "2.0.0".
        let ack = encode_frame(DATA_TYPE_ACK, 1, &[]).expect("ack");
        let mut fw_payload = vec![0x05, 0x02, 5];
        fw_payload.extend_from_slice(b"2.0.0");
        let fw_frame = encode_frame(DATA_TYPE_MDR, 0, &fw_payload).expect("fw frame");
        let mut combined = ack;
        combined.extend_from_slice(&fw_frame);
        connector.push_stream(MockByteStream::with_inbound(vec![combined]));

        let ver = wait_for_reboot(
            &connector,
            Arc::clone(&clock) as Arc<dyn Clock>,
            "AA:BB:CC:DD:EE:FF",
            "1.5.0",
            Some("2.0.0"),
        )
        .await
        .expect("reboot confirmed");
        assert_eq!(ver, "2.0.0");

        // No streams queued -> times out deterministically via MockClock.
        let err = wait_for_reboot(
            &connector,
            clock as Arc<dyn Clock>,
            "AA:BB:CC:DD:EE:FF",
            "1.5.0",
            Some("2.0.0"),
        )
        .await
        .expect_err("must timeout");
        assert!(matches!(err, SonyError::Timeout(_)));
    }
}
