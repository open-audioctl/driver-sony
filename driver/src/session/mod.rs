//! Live `AudioDeviceSession` implementation for Sony WH-1000XM6.

use std::sync::Arc;

use open_audioctl_airoha::BoxedByteStream;
use open_audioctl_contract::{
    ActionInput, AudioDeviceSession, BoxFuture, Confirmation, ContractError, ContractErrorCode,
    ControlValue, DeviceDescriptor, DeviceSnapshot, EventSink, Locale, LocaleCatalog, Metric,
    ResolvedCatalog, SectionSnapshot, Snapshot,
};
use open_audioctl_driver_runtime::{ActiveJobTracker, FirmwareCheckCache};
use open_audioctl_sony::protocol::firmware::SonyFirmwareContext;
use open_audioctl_sony::protocol::ncasm::LiveFullStatus;
use open_audioctl_sony::protocol::power::{BatteryReading, read_battery};
use open_audioctl_sony::{Session, SonyError, SonyUpdateCheck, connect_rfcomm_with_retry};
use open_audioctl_transport::{Clock, HttpClient, RfcommConnector};

use crate::firmware_job::SonyFirmwareController;
use crate::i18n;
use crate::snapshot::{self, MetricFreshness};

mod reads;
#[cfg(test)]
mod tests;
mod writes;

/// Active per-device Sony MDR session implementing [`AudioDeviceSession`].
pub struct SonySession {
    descriptor: DeviceDescriptor,
    catalog: Arc<LocaleCatalog>,
    connector: Arc<dyn RfcommConnector>,
    clock: Arc<dyn Clock>,
    rfcomm_channel: u8,
    mdr: Option<Session<BoxedByteStream>>,
    events: EventSink,
    firmware: SonyFirmwareController,
    last_fw_context: Option<SonyFirmwareContext>,
    last_battery: Option<BatteryReading>,
    last_nc: Option<LiveFullStatus>,
    fw_context_dirty: bool,
}

impl SonySession {
    /// Construct an active Sony session from an already-opened RFCOMM MDR [`Session`].
    #[expect(
        clippy::too_many_arguments,
        reason = "injects transport, channel, clock, catalog, event sink, firmware cache, and job tracker"
    )]
    #[must_use]
    pub fn new(
        descriptor: DeviceDescriptor,
        catalog: Arc<LocaleCatalog>,
        mdr: Session<BoxedByteStream>,
        rfcomm_channel: u8,
        connector: Arc<dyn RfcommConnector>,
        http: Arc<dyn HttpClient>,
        clock: Arc<dyn Clock>,
        events: EventSink,
        cache: FirmwareCheckCache<SonyUpdateCheck>,
        active_jobs: ActiveJobTracker,
    ) -> Self {
        let firmware = SonyFirmwareController::new(
            descriptor.id.clone(),
            descriptor.address.clone(),
            Arc::clone(&connector),
            http,
            Arc::clone(&clock),
            events.clone(),
            cache,
            active_jobs,
        );
        Self {
            descriptor,
            catalog,
            connector,
            clock,
            rfcomm_channel,
            mdr: Some(mdr),
            events,
            firmware,
            last_fw_context: None,
            last_battery: None,
            last_nc: None,
            fw_context_dirty: false,
        }
    }

    fn release_mdr(&mut self) {
        if let Some(mut mdr) = self.mdr.take() {
            mdr.close();
        }
    }

    async fn ensure_mdr(
        &mut self,
        view: &ResolvedCatalog<'_>,
    ) -> Result<&mut Session<BoxedByteStream>, ContractError> {
        if self.firmware.is_active() {
            return Err(ContractError::new(
                ContractErrorCode::Busy,
                i18n::tr(view, "error.busy")?,
            ));
        }
        if self.mdr.as_ref().is_some_and(Session::is_closed) {
            self.mdr = None;
        }
        if self.mdr.is_none() {
            let session = connect_rfcomm_with_retry(
                self.connector.as_ref(),
                Arc::clone(&self.clock),
                &self.descriptor.address,
                self.rfcomm_channel,
            )
            .await
            .map_err(|e| map_sony_error(&e, view))?;
            self.mdr = Some(session);
        }
        self.mdr.as_mut().ok_or_else(|| {
            ContractError::new(
                ContractErrorCode::TransportError,
                view.get("error.transport")
                    .unwrap_or("sony bluetooth transport failure"),
            )
        })
    }
}

impl AudioDeviceSession for SonySession {
    fn descriptor(&self) -> &DeviceDescriptor {
        &self.descriptor
    }

    fn read_overview<'a>(
        &'a mut self,
        locale: &'a Locale,
    ) -> BoxFuture<'a, Result<DeviceSnapshot, ContractError>> {
        Box::pin(async move {
            let catalog = Arc::clone(&self.catalog);
            let view = catalog.for_locale(locale);
            self.read_overview_inner(&view).await
        })
    }

    fn read_metrics<'a>(
        &'a mut self,
        locale: &'a Locale,
    ) -> BoxFuture<'a, Result<Vec<Metric>, ContractError>> {
        Box::pin(async move {
            let catalog = Arc::clone(&self.catalog);
            let view = catalog.for_locale(locale);
            if self.firmware.is_active() {
                return snapshot::build_battery_metrics_with_freshness(
                    self.last_battery,
                    MetricFreshness::Cached,
                    &view,
                );
            }
            let battery = {
                let mdr = self.ensure_mdr(&view).await?;
                let support = mdr
                    .ensure_support_tables()
                    .await
                    .map_err(|e| map_sony_error(&e, &view))?;
                read_battery(mdr, &support)
                    .await
                    .map_err(|e| map_sony_error(&e, &view))?
            };
            self.last_battery = battery;
            snapshot::build_battery_metrics(battery, &view)
        })
    }

    fn read_section<'a>(
        &'a mut self,
        section_id: &'a str,
        locale: &'a Locale,
    ) -> BoxFuture<'a, Result<SectionSnapshot, ContractError>> {
        Box::pin(async move {
            let catalog = Arc::clone(&self.catalog);
            let view = catalog.for_locale(locale);
            self.read_section_inner(section_id, &view).await
        })
    }

    fn set_control<'a>(
        &'a mut self,
        control_id: &'a str,
        value: ControlValue,
        confirmation: Confirmation,
        locale: &'a Locale,
    ) -> BoxFuture<'a, Result<Snapshot, ContractError>> {
        Box::pin(async move {
            let catalog = Arc::clone(&self.catalog);
            let view = catalog.for_locale(locale);
            self.set_control_inner(control_id, value, confirmation, &view)
                .await
        })
    }

    fn invoke_action<'a>(
        &'a mut self,
        action_id: &'a str,
        args: ActionInput,
        confirmation: Confirmation,
        locale: &'a Locale,
    ) -> BoxFuture<'a, Result<Snapshot, ContractError>> {
        Box::pin(async move {
            let catalog = Arc::clone(&self.catalog);
            let view = catalog.for_locale(locale);
            self.invoke_action_inner(action_id, args, confirmation, &view)
                .await
        })
    }

    fn close(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            self.release_mdr();
        })
    }
}

/// Map a protocol-level [`SonyError`] into a safe, localized [`ContractError`].
#[must_use]
pub fn map_sony_error(err: &SonyError, view: &ResolvedCatalog<'_>) -> ContractError {
    match err {
        SonyError::InvalidArgs(msg) => ContractError::invalid_args(msg.clone()),
        SonyError::AccessDenied(msg) => {
            ContractError::new(ContractErrorCode::ConfirmationRequired, *msg)
        }
        SonyError::Conflict(msg) | SonyError::Unavailable(msg) => {
            ContractError::new(ContractErrorCode::PreconditionFailed, msg.clone())
        }
        SonyError::UnsupportedCommand(msg) => {
            ContractError::new(ContractErrorCode::PreconditionFailed, *msg)
        }
        SonyError::Verification(_) => ContractError::new(
            ContractErrorCode::PreconditionFailed,
            view.get("error.invalid_image")
                .unwrap_or("firmware image verification failed"),
        ),
        SonyError::Timeout(_) => ContractError::new(
            ContractErrorCode::Timeout,
            view.get("error.timeout")
                .unwrap_or("sony operation timed out"),
        ),
        SonyError::Cancelled(msg) => ContractError::new(ContractErrorCode::Cancelled, msg.clone()),
        SonyError::Protocol(_) | SonyError::Mismatch { .. } | SonyError::NoLiveStatus { .. } => {
            ContractError::new(
                ContractErrorCode::ProtocolError,
                view.get("error.protocol")
                    .unwrap_or("unexpected sony wire protocol response"),
            )
        }
        SonyError::Transport(_) => ContractError::new(
            ContractErrorCode::TransportError,
            view.get("error.transport")
                .unwrap_or("sony bluetooth transport failure"),
        ),
        _ => ContractError::new(
            ContractErrorCode::InternalError,
            view.get("error.protocol").unwrap_or("sony driver error"),
        ),
    }
}
