//! Background Sony firmware check caching (6 h TTL) and Airoha RACE Single FOTA job orchestration.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use open_audioctl_airoha::FotaPhase;
use open_audioctl_contract::{ContractError, ContractErrorCode, EventSink, RpcEvent};
use open_audioctl_driver_runtime::{
    ActiveJobTracker, CancelFlag, FirmwareCheckCache, FirmwareJobState, ProgressSink,
    read_bounded_regular_file,
};
use open_audioctl_sony::protocol::firmware::{
    SonyFirmwareContext, SonyUpdtStatus, set_updt_status,
};
use open_audioctl_sony::{
    MAX_FIRMWARE_IMAGE_BYTES, SONY_RFCOMM_CHANNEL, SonyError, SonyUpdateCheck, check_sony_update,
    connect_rfcomm_with_retry, download_and_verify_sony_image, run_sony_spp_fota,
    verify_local_sony_image, wait_for_reboot,
};
use open_audioctl_transport::{Clock, HttpClient, RfcommConnector};

/// Stable i18n error key for local firmware file read/validation failure.
pub const FW_ERR_LOCAL_FILE: &str = "fw.error.local_file";
/// Stable i18n error key for remote Automagic check/download failure.
pub const FW_ERR_DOWNLOAD: &str = "fw.error.download";
/// Stable i18n error key for Bluetooth RFCOMM/FOTA transport or reboot timeout failure.
pub const FW_ERR_TRANSPORT: &str = "fw.error.transport";
/// Stable i18n error key for insufficient headset battery.
pub const FW_ERR_BATTERY_LOW: &str = "fw.error.battery_low";
/// Stable i18n error key for image checksum/header verification failure.
pub const FW_ERR_VERIFY: &str = "fw.error.verify";
/// Stable i18n error key when headset is already running the latest version.
pub const FW_ERR_UP_TO_DATE: &str = "fw.error.up_to_date";
/// Stable fallback i18n error key for unexpected firmware failures.
pub const FW_ERR_GENERIC: &str = "fw.error.generic";

#[derive(Debug)]
enum FlashJobError {
    Cancelled,
    Failed { key: &'static str, detail: String },
}

impl FlashJobError {
    fn failed(key: &'static str, detail: impl Into<String>) -> Self {
        Self::Failed {
            key,
            detail: detail.into(),
        }
    }

    fn from_download_sony_error(err: SonyError) -> Self {
        match err {
            SonyError::Cancelled(_) => Self::Cancelled,
            SonyError::Verification(detail) => Self::failed(FW_ERR_VERIFY, detail),
            SonyError::Unavailable(detail) => {
                let lower = detail.to_ascii_lowercase();
                if lower.contains("battery") {
                    Self::failed(FW_ERR_BATTERY_LOW, detail)
                } else if lower.contains("up to date") {
                    Self::failed(FW_ERR_UP_TO_DATE, detail)
                } else {
                    Self::failed(FW_ERR_GENERIC, detail)
                }
            }
            SonyError::Transport(_) | SonyError::Timeout(_) => {
                Self::failed(FW_ERR_DOWNLOAD, err.to_string())
            }
            other => Self::failed(FW_ERR_GENERIC, other.to_string()),
        }
    }

    fn from_flash_sony_error(err: SonyError) -> Self {
        match err {
            SonyError::Cancelled(_) => Self::Cancelled,
            SonyError::Verification(detail) => Self::failed(FW_ERR_VERIFY, detail),
            SonyError::Unavailable(detail) if detail.to_ascii_lowercase().contains("battery") => {
                Self::failed(FW_ERR_BATTERY_LOW, detail)
            }
            SonyError::Transport(_) | SonyError::Timeout(_) => {
                Self::failed(FW_ERR_TRANSPORT, err.to_string())
            }
            other => Self::failed(FW_ERR_GENERIC, other.to_string()),
        }
    }
}

/// Shared per-device firmware coordinator owned by [`crate::session::SonySession`].
pub struct SonyFirmwareController {
    device_id: String,
    address: String,
    connector: Arc<dyn RfcommConnector>,
    http: Arc<dyn HttpClient>,
    clock: Arc<dyn Clock>,
    events: EventSink,
    cache: FirmwareCheckCache<SonyUpdateCheck>,
    progress: ProgressSink,
    active_jobs: ActiveJobTracker,
    active_cancel: Arc<Mutex<Option<CancelFlag>>>,
}

impl SonyFirmwareController {
    /// Create a new firmware controller sharing `cache` and `active_jobs` across sessions.
    #[expect(
        clippy::too_many_arguments,
        reason = "injects device identity, transports, clock, event sink, cache, and job tracker"
    )]
    #[must_use]
    pub fn new(
        device_id: String,
        address: String,
        connector: Arc<dyn RfcommConnector>,
        http: Arc<dyn HttpClient>,
        clock: Arc<dyn Clock>,
        events: EventSink,
        cache: FirmwareCheckCache<SonyUpdateCheck>,
        active_jobs: ActiveJobTracker,
    ) -> Self {
        let progress = ProgressSink::with_clock(
            device_id.clone(),
            "firmware",
            events.clone(),
            Arc::clone(&clock),
        );
        Self {
            device_id,
            address,
            connector,
            http,
            clock,
            events,
            cache,
            progress,
            active_jobs,
            active_cancel: Arc::new(Mutex::new(None)),
        }
    }

    /// Inspect current firmware progress snapshot.
    #[must_use]
    pub fn progress_snapshot(&self) -> open_audioctl_driver_runtime::FirmwareProgressSnapshot {
        self.progress.snapshot()
    }

    /// Return `true` while a background firmware operation is actively running.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.progress.snapshot().state.is_active()
    }

    /// Look up a fresh cached firmware check result matching `hardware_fingerprint`.
    #[must_use]
    pub fn cached_check(&self, hardware_fingerprint: &str) -> Option<SonyUpdateCheck> {
        self.cache
            .get(&self.device_id, hardware_fingerprint, self.clock.now())
    }

    /// Run a Sony Automagic check (bypassing cache when `force == true`).
    ///
    /// # Errors
    ///
    /// Returns [`SonyError`] on HTTP, decryption, digest, or XML failure.
    pub async fn run_check(
        &self,
        ctx: &SonyFirmwareContext,
        force: bool,
    ) -> Result<SonyUpdateCheck, SonyError> {
        let fingerprint = hardware_fingerprint(ctx);
        if !force && let Some(cached) = self.cached_check(&fingerprint) {
            return Ok(cached);
        }
        let result = check_sony_update(self.http.as_ref(), ctx, None).await?;
        self.cache.insert(
            &self.device_id,
            fingerprint,
            result.clone(),
            self.clock.now(),
        );
        self.events
            .emit(RpcEvent::overview_changed(&self.device_id));
        self.events
            .emit(RpcEvent::section_changed(&self.device_id, "firmware"));
        Ok(result)
    }

    /// Request cancellation of an active firmware update if currently in a cancellable phase.
    ///
    /// # Errors
    ///
    /// Returns [`ContractErrorCode::PreconditionFailed`] if no cancellable job is active.
    pub fn cancel_active(&self) -> Result<(), ContractError> {
        let snap = self.progress.snapshot();
        if !snap.state.is_active() || !snap.state.is_cancellable() {
            return Err(ContractError::new(
                ContractErrorCode::PreconditionFailed,
                "firmware update cannot be cancelled at this stage",
            ));
        }
        let flag = self
            .active_cancel
            .lock()
            .ok()
            .and_then(|guard| guard.clone());
        if let Some(cancel) = flag {
            cancel.cancel();
            Ok(())
        } else {
            Err(ContractError::new(
                ContractErrorCode::PreconditionFailed,
                "no active firmware update to cancel",
            ))
        }
    }

    /// Validate synchronous install preconditions (no active job, non-TWS, sufficient battery).
    ///
    /// # Errors
    ///
    /// Returns [`ContractErrorCode::Busy`] if another firmware job is already running, or
    /// [`ContractErrorCode::PreconditionFailed`] if headset TWS or battery preconditions fail.
    pub fn validate_install_preconditions(
        &self,
        ctx: &SonyFirmwareContext,
    ) -> Result<(), ContractError> {
        if self.progress.snapshot().state.is_active() {
            return Err(ContractError::new(
                ContractErrorCode::Busy,
                "another firmware operation is already running",
            ));
        }
        if ctx.capability.tws {
            return Err(ContractError::new(
                ContractErrorCode::PreconditionFailed,
                "sony tws firmware updates are not supported",
            ));
        }
        if let Some(pct) = ctx.battery_percent
            && pct <= ctx.param.battery_threshold
        {
            return Err(ContractError::new(
                ContractErrorCode::PreconditionFailed,
                format!(
                    "headset battery {pct}% is at or below required {}%",
                    ctx.param.battery_threshold
                ),
            ));
        }
        Ok(())
    }

    /// Spawn a background Single-device Airoha FOTA flash job after checking immediate preconditions.
    ///
    /// Returns immediately once the job enters [`FirmwareJobState::Checking`] /
    /// [`FirmwareJobState::Verifying`]; progress updates stream via [`RpcEvent::SectionChanged`].
    ///
    /// # Errors
    ///
    /// Returns [`ContractErrorCode::Busy`] if another firmware job is already running, or
    /// [`ContractErrorCode::PreconditionFailed`] if headset battery/TWS/up-to-date preconditions fail.
    pub fn start_install(
        &self,
        ctx: SonyFirmwareContext,
        local_file: Option<PathBuf>,
    ) -> Result<(), ContractError> {
        self.validate_install_preconditions(&ctx)?;

        let cancel = CancelFlag::new();
        if let Ok(mut guard) = self.active_cancel.lock() {
            *guard = Some(cancel.clone());
        }

        let guard = self.active_jobs.begin_for_device(&self.device_id);
        let progress = self.progress.clone();
        let events = self.events.clone();
        let cache = self.cache.clone();
        let device_id = self.device_id.clone();
        let address = self.address.clone();
        let connector = Arc::clone(&self.connector);
        let http = Arc::clone(&self.http);
        let clock = Arc::clone(&self.clock);
        let active_cancel = Arc::clone(&self.active_cancel);

        progress.update(
            FirmwareJobState::Checking,
            2,
            FirmwareJobState::Checking.as_str(),
            None,
        );
        events.emit(RpcEvent::overview_changed(&device_id));

        tokio::spawn(async move {
            let _job_guard = guard;
            let outcome = execute_flash_job(
                &device_id, &address, connector, http, clock, &ctx, local_file, &cancel, &progress,
                &cache,
            )
            .await;

            match outcome {
                Ok(new_ver) => {
                    cache.invalidate(&device_id);
                    progress.complete(Some(new_ver));
                }
                Err(FlashJobError::Cancelled) => {
                    progress.cancel();
                }
                Err(FlashJobError::Failed { key, detail }) => {
                    eprintln!(
                        "open-audioctl-driver-sony: firmware update failed ({key}): {detail}"
                    );
                    progress.fail(key);
                }
            }
            if let Ok(mut slot) = active_cancel.lock() {
                *slot = None;
            }
            events.emit(RpcEvent::overview_changed(&device_id));
            events.emit(RpcEvent::section_changed(&device_id, "firmware"));
        });

        Ok(())
    }
}

async fn read_local_firmware_bounded(
    path: &Path,
    max_bytes: usize,
) -> Result<Vec<u8>, FlashJobError> {
    read_bounded_regular_file(path, max_bytes)
        .await
        .map_err(|err| FlashJobError::failed(FW_ERR_LOCAL_FILE, err.to_string()))
}

#[expect(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "background flash job runs sequential download, verify, enable, FOTA, and reboot steps"
)]
async fn execute_flash_job(
    device_id: &str,
    address: &str,
    connector: Arc<dyn RfcommConnector>,
    http: Arc<dyn HttpClient>,
    clock: Arc<dyn Clock>,
    ctx: &SonyFirmwareContext,
    local_file: Option<PathBuf>,
    cancel: &CancelFlag,
    progress: &ProgressSink,
    cache: &FirmwareCheckCache<SonyUpdateCheck>,
) -> Result<String, FlashJobError> {
    if cancel.is_cancelled() {
        return Err(FlashJobError::Cancelled);
    }

    let (image, expected_ver) = if let Some(path) = local_file {
        progress.update(
            FirmwareJobState::Verifying,
            10,
            FirmwareJobState::Verifying.as_str(),
            None,
        );
        let bytes = read_local_firmware_bounded(&path, MAX_FIRMWARE_IMAGE_BYTES).await?;
        let _ = verify_local_sony_image(&bytes)
            .map_err(|err| FlashJobError::failed(FW_ERR_VERIFY, err.to_string()))?;
        (bytes, None)
    } else {
        let check = check_sony_update(http.as_ref(), ctx, Some(cancel.as_atomic()))
            .await
            .map_err(FlashJobError::from_download_sony_error)?;
        check
            .check_flash_preconditions()
            .map_err(FlashJobError::from_download_sony_error)?;
        if !check.update_available {
            return Err(FlashJobError::failed(
                FW_ERR_UP_TO_DATE,
                format!("firmware {} is already up to date", check.current_version),
            ));
        }
        progress.update(
            FirmwareJobState::Downloading,
            5,
            FirmwareJobState::Downloading.as_str(),
            Some(check.latest_version.clone()),
        );
        let dl_progress = progress.clone();
        let bytes = download_and_verify_sony_image(
            http.as_ref(),
            &check,
            cancel.as_atomic(),
            Some(Arc::new(move |done, total| {
                let pct = total.map_or(12, |tot| {
                    5 + u8::try_from(done.saturating_mul(15) / tot.max(1)).unwrap_or(15)
                });
                dl_progress.update(
                    FirmwareJobState::Downloading,
                    pct,
                    FirmwareJobState::Downloading.as_str(),
                    Some(format!("{done} B")),
                );
            })),
        )
        .await
        .map_err(FlashJobError::from_download_sony_error)?;
        progress.update(
            FirmwareJobState::Verifying,
            22,
            FirmwareJobState::Verifying.as_str(),
            None,
        );
        (bytes, Some(check.latest_version))
    };

    if cancel.is_cancelled() {
        return Err(FlashJobError::Cancelled);
    }

    progress.update(
        FirmwareJobState::Preparing,
        24,
        FirmwareJobState::Preparing.as_str(),
        None,
    );

    let mut mdr = connect_rfcomm_with_retry(
        connector.as_ref(),
        Arc::clone(&clock),
        address,
        SONY_RFCOMM_CHANNEL,
    )
    .await
    .map_err(FlashJobError::from_flash_sony_error)?;
    set_updt_status(
        &mut mdr,
        ctx.capability.inquired_type,
        SonyUpdtStatus::Enable,
    )
    .await
    .map_err(FlashJobError::from_flash_sony_error)?;

    let mut fota_cb = |upd: open_audioctl_airoha::FotaProgressUpdate| {
        let state = map_fota_phase(upd.phase);
        let scaled = 25 + u8::try_from((u16::from(upd.percent.min(100)) * 70) / 100).unwrap_or(70);
        let detail = upd
            .done
            .zip(upd.total)
            .map(|(done, total)| format!("{done}/{total}"));
        progress.update(state, scaled.min(95), state.as_str(), detail);
    };

    let fota_res = run_sony_spp_fota(
        connector.as_ref(),
        clock.as_ref(),
        address,
        ctx,
        &image,
        cancel.as_atomic(),
        &mut fota_cb,
    )
    .await;

    if let Err(err) = fota_res {
        if !mdr.is_closed() {
            let _ = set_updt_status(
                &mut mdr,
                ctx.capability.inquired_type,
                SonyUpdtStatus::Disable,
            )
            .await;
        }
        return Err(FlashJobError::from_flash_sony_error(err));
    }

    mdr.close();
    progress.update(
        FirmwareJobState::Rebooting,
        98,
        FirmwareJobState::Rebooting.as_str(),
        None,
    );

    let new_ver = wait_for_reboot(
        connector.as_ref(),
        clock,
        address,
        &ctx.info.fw_version,
        expected_ver.as_deref(),
    )
    .await
    .map_err(FlashJobError::from_flash_sony_error)?;
    cache.invalidate(device_id);
    Ok(new_ver)
}

const fn map_fota_phase(phase: FotaPhase) -> FirmwareJobState {
    match phase {
        FotaPhase::Preparing => FirmwareJobState::Preparing,
        FotaPhase::Erasing => FirmwareJobState::Erasing,
        FotaPhase::VerifyingDevice => FirmwareJobState::VerifyingDevice,
        FotaPhase::RoleSwitching => FirmwareJobState::RoleSwitching,
        FotaPhase::Committing => FirmwareJobState::Committing,
        FotaPhase::Rebooting => FirmwareJobState::Rebooting,
        FotaPhase::Transferring | _ => FirmwareJobState::Transferring,
    }
}

/// Stable hardware/firmware fingerprint used as cache invalidation key.
#[must_use]
pub fn hardware_fingerprint(ctx: &SonyFirmwareContext) -> String {
    format!(
        "{}:{}:{}:{}",
        ctx.info.model_name, ctx.info.fw_version, ctx.param.category_id, ctx.param.service_id
    )
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    use open_audioctl_contract::{ControlPayload, Locale};

    use super::*;
    use crate::{i18n, snapshot};

    fn unique_temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "open-audioctl-sony-fw-test-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[tokio::test]
    async fn local_firmware_read_rejects_directory_and_oversized_file() {
        let dir = unique_temp_dir("bounded");

        // Directory is non-regular and must be rejected cleanly with FW_ERR_LOCAL_FILE.
        let dir_err = read_local_firmware_bounded(&dir, MAX_FIRMWARE_IMAGE_BYTES)
            .await
            .expect_err("directory must be rejected");
        assert!(matches!(
            dir_err,
            FlashJobError::Failed {
                key: FW_ERR_LOCAL_FILE,
                ..
            }
        ));

        // Oversized regular file must be rejected cleanly with FW_ERR_LOCAL_FILE.
        let file_path = dir.join("oversized.bin");
        fs::write(&file_path, vec![0xAAu8; 65]).expect("write test file");
        let over_err = read_local_firmware_bounded(&file_path, 64)
            .await
            .expect_err("oversized file must be rejected");
        assert!(matches!(
            over_err,
            FlashJobError::Failed {
                key: FW_ERR_LOCAL_FILE,
                ..
            }
        ));

        // File within limit succeeds.
        let ok = read_local_firmware_bounded(&file_path, 65)
            .await
            .expect("file within limit");
        assert_eq!(ok.len(), 65);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn firmware_progress_error_is_localized_per_client_locale_without_leaking_raw_errors() {
        let catalog = i18n::load_catalog().expect("load catalog");
        let sink = ProgressSink::new("sony-wh-1000xm6-test", "firmware", EventSink::noop());
        sink.fail(FW_ERR_LOCAL_FILE);
        let snap = sink.snapshot();

        let en_view = catalog.for_locale(&Locale::english());
        let en_sec = snapshot::build_firmware_section(
            "sony-wh-1000xm6-test",
            "1.5.0",
            None,
            &snap,
            &en_view,
        )
        .expect("en firmware section");
        let en_progress = en_sec
            .groups
            .iter()
            .flat_map(|g| g.controls.iter())
            .find(|c| c.id == "firmware_progress")
            .expect("en progress control");
        assert!(matches!(
            &en_progress.payload,
            ControlPayload::Progress {
                error: Some(msg),
                ..
            } if msg == "Failed to read local firmware file"
        ));

        let ru_view = catalog.for_locale(&Locale::parse("ru_RU.UTF-8"));
        let ru_sec = snapshot::build_firmware_section(
            "sony-wh-1000xm6-test",
            "1.5.0",
            None,
            &snap,
            &ru_view,
        )
        .expect("ru firmware section");
        let ru_progress = ru_sec
            .groups
            .iter()
            .flat_map(|g| g.controls.iter())
            .find(|c| c.id == "firmware_progress")
            .expect("ru progress control");
        assert!(matches!(
            &ru_progress.payload,
            ControlPayload::Progress {
                error: Some(msg),
                ..
            } if msg == "Не удалось прочитать локальный файл прошивки"
        ));

        // Even an unrecognized raw error string falls back to localized generic error.
        sink.fail("secret raw os error /home/user/private.bin");
        let raw_snap = sink.snapshot();
        let safe_sec = snapshot::build_firmware_section(
            "sony-wh-1000xm6-test",
            "1.5.0",
            None,
            &raw_snap,
            &en_view,
        )
        .expect("sanitized firmware section");
        let safe_progress = safe_sec
            .groups
            .iter()
            .flat_map(|g| g.controls.iter())
            .find(|c| c.id == "firmware_progress")
            .expect("safe progress");
        assert!(matches!(
            &safe_progress.payload,
            ControlPayload::Progress {
                error: Some(msg),
                ..
            } if msg == "Firmware update failed" && !msg.contains("private.bin")
        ));
    }
}
