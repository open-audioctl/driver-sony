use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use open_audioctl_contract::{
    AudioDeviceDriver, ControlPayload, DiscoveredDevice, DiscoveredTransport, MetricState,
};
use open_audioctl_driver_runtime::TokioClock;
use open_audioctl_sony::{FrameDecoder, SONY_MDR_V2_UUID};
use open_audioctl_transport::{
    BoxFuture as TransportBoxFuture, ByteStream, HttpProgressCallback, HttpRequest, HttpResponse,
    TransportError,
};
use tokio::sync::Notify;

use super::*;
use crate::SonyDriver;
use crate::fixture::{FixtureHttpClient, FixtureRfcommConnector, SonyFixtureConfig};

struct TrackedByteStream {
    inner: Box<dyn ByteStream>,
    active_streams: Arc<AtomicUsize>,
    ncasm_get_param_reads: Arc<AtomicUsize>,
    tx_decoder: FrameDecoder,
}

impl Drop for TrackedByteStream {
    fn drop(&mut self) {
        self.active_streams.fetch_sub(1, Ordering::SeqCst);
    }
}

impl ByteStream for TrackedByteStream {
    fn read<'a>(
        &'a mut self,
        buf: &'a mut [u8],
    ) -> TransportBoxFuture<'a, Result<usize, TransportError>> {
        self.inner.read(buf)
    }

    fn read_timeout<'a>(
        &'a mut self,
        buf: &'a mut [u8],
        timeout: Duration,
    ) -> TransportBoxFuture<'a, Result<usize, TransportError>> {
        self.inner.read_timeout(buf, timeout)
    }

    fn write_all<'a>(
        &'a mut self,
        data: &'a [u8],
    ) -> TransportBoxFuture<'a, Result<(), TransportError>> {
        for frame in self.tx_decoder.push(data) {
            if frame.payload == [0x66, 0x19] {
                self.ncasm_get_param_reads.fetch_add(1, Ordering::SeqCst);
            }
        }
        self.inner.write_all(data)
    }

    fn flush(&mut self) -> TransportBoxFuture<'_, Result<(), TransportError>> {
        self.inner.flush()
    }
}

struct TrackingRfcommConnector {
    inner: FixtureRfcommConnector,
    active_streams: Arc<AtomicUsize>,
    connect_count: Arc<AtomicUsize>,
    ncasm_get_param_reads: Arc<AtomicUsize>,
}

impl TrackingRfcommConnector {
    fn new(cfg: &SonyFixtureConfig) -> Self {
        Self {
            inner: FixtureRfcommConnector::new(cfg),
            active_streams: Arc::new(AtomicUsize::new(0)),
            connect_count: Arc::new(AtomicUsize::new(0)),
            ncasm_get_param_reads: Arc::new(AtomicUsize::new(0)),
        }
    }
}

impl RfcommConnector for TrackingRfcommConnector {
    fn resolve_channel<'a>(
        &'a self,
        address: &'a str,
        service_uuid: &'a str,
    ) -> TransportBoxFuture<'a, Result<u8, TransportError>> {
        self.inner.resolve_channel(address, service_uuid)
    }

    fn connect<'a>(
        &'a self,
        address: &'a str,
        channel: u8,
    ) -> TransportBoxFuture<'a, Result<Box<dyn ByteStream>, TransportError>> {
        Box::pin(async move {
            let raw = self.inner.connect(address, channel).await?;
            self.connect_count.fetch_add(1, Ordering::SeqCst);
            self.active_streams.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(TrackedByteStream {
                inner: raw,
                active_streams: Arc::clone(&self.active_streams),
                ncasm_get_param_reads: Arc::clone(&self.ncasm_get_param_reads),
                tx_decoder: FrameDecoder::new(),
            }) as Box<dyn ByteStream>)
        })
    }
}

struct GatedFailHttpClient {
    entered: Arc<Notify>,
    release: Arc<Notify>,
}

impl HttpClient for GatedFailHttpClient {
    fn send<'a>(
        &'a self,
        _request: &'a HttpRequest,
        _cancel: Option<&'a AtomicBool>,
        _on_progress: Option<HttpProgressCallback>,
    ) -> TransportBoxFuture<'a, Result<HttpResponse, TransportError>> {
        let entered = Arc::clone(&self.entered);
        let release = Arc::clone(&self.release);
        Box::pin(async move {
            entered.notify_waiters();
            release.notified().await;
            Err(TransportError::Io("simulated download outage".to_owned()))
        })
    }
}

fn xm6_candidate(address: &str) -> DiscoveredDevice {
    DiscoveredDevice {
        endpoint_id: format!("bt:{address}"),
        transport: DiscoveredTransport::Bluetooth {
            address: address.to_owned(),
            name: "WH-1000XM6".to_owned(),
            alias: Some("WH-1000XM6".to_owned()),
            modalias: Some("usb:v054Cp0F8Ad0100".to_owned()),
            uuids: vec![SONY_MDR_V2_UUID.to_owned()],
            company_ids: Vec::new(),
            connected: true,
            paired: true,
            blocked: false,
            battery_percent: Some(75),
        },
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end lifecycle test verifying RFCOMM release before FOTA, active-FOTA reads, and post-FOTA reconnect"
)]
async fn active_rfcomm_is_released_before_fota_not_reopened_during_fota_and_reconnects_after() {
    let cfg = SonyFixtureConfig::default();
    let connector = Arc::new(TrackingRfcommConnector::new(&cfg));
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let http = Arc::new(GatedFailHttpClient {
        entered: Arc::clone(&entered),
        release: Arc::clone(&release),
    });
    let driver = SonyDriver::with_transports(
        connector.clone(),
        http,
        Arc::new(TokioClock::new()),
        None,
        ActiveJobTracker::new(),
    )
    .expect("driver");

    let cand = xm6_candidate("AA:BB:CC:DD:EE:01");
    let bindings = driver.probe_devices(std::slice::from_ref(&cand));
    let matched = open_audioctl_contract::MatchedDevice {
        binding: bindings[0].clone(),
        candidates: vec![cand],
    };
    let mut session = driver
        .open_session(&matched, EventSink::noop())
        .await
        .expect("open session");
    let en = Locale::english();

    assert_eq!(connector.connect_count.load(Ordering::SeqCst), 1);
    assert_eq!(connector.active_streams.load(Ordering::SeqCst), 1);

    // Prime cached battery and NC/ASM before FOTA starts.
    let _ = session.read_overview(&en).await.expect("initial overview");

    // Unconfirmed install with local_file rejects BEFORE any FS or RFCOMM release.
    let unconfirmed_err = session
        .invoke_action(
            "install_firmware",
            ActionInput {
                option: None,
                local_file: Some("/nonexistent/path/should/not/be/read.bin".to_owned()),
            },
            Confirmation::Unconfirmed,
            &en,
        )
        .await
        .expect_err("unconfirmed install must fail");
    assert_eq!(
        unconfirmed_err.code,
        ContractErrorCode::ConfirmationRequired
    );
    assert_eq!(connector.active_streams.load(Ordering::SeqCst), 1);

    // Confirmed install with missing local_file rejects BEFORE releasing RFCOMM.
    let missing_file_err = session
        .invoke_action(
            "install_firmware",
            ActionInput {
                option: None,
                local_file: Some("/nonexistent/path/should/not/be/read.bin".to_owned()),
            },
            Confirmation::Confirmed,
            &en,
        )
        .await
        .expect_err("missing local_file must fail");
    assert_eq!(missing_file_err.code, ContractErrorCode::InvalidArgs);
    assert_eq!(
        connector.active_streams.load(Ordering::SeqCst),
        1,
        "rejected local_file install must keep active RFCOMM stream open"
    );
    assert_eq!(connector.connect_count.load(Ordering::SeqCst), 1);

    // Start confirmed install: RFCOMM stream MUST be closed/dropped BEFORE FOTA runs.
    let _ = session
        .invoke_action(
            "install_firmware",
            ActionInput::default(),
            Confirmation::Confirmed,
            &en,
        )
        .await
        .expect("install_firmware started");

    // Wait until the background FOTA task enters HTTP check (active phase).
    entered.notified().await;
    assert_eq!(
        connector.active_streams.load(Ordering::SeqCst),
        0,
        "active RFCOMM stream must be released before FOTA begins"
    );
    assert_eq!(connector.connect_count.load(Ordering::SeqCst), 1);

    // While FOTA is active, overview/metrics/sections MUST NOT re-open RFCOMM.
    let active_ov = session
        .read_overview(&en)
        .await
        .expect("overview while FOTA active");
    assert!(!active_ov.writable);
    assert_eq!(active_ov.metrics[0].state, MetricState::Cached);
    assert_eq!(active_ov.metrics[0].percent, Some(75));

    let active_metrics = session
        .read_metrics(&en)
        .await
        .expect("metrics while FOTA active");
    assert_eq!(active_metrics[0].state, MetricState::Cached);
    assert_eq!(active_metrics[0].percent, Some(75));

    let _ = session
        .read_section("firmware", &en)
        .await
        .expect("firmware section while FOTA active");
    let _ = session
        .read_section("noise", &en)
        .await
        .expect("noise section while FOTA active");

    let write_err = session
        .set_control(
            "mode",
            ControlValue::String("off".to_owned()),
            Confirmation::Confirmed,
            &en,
        )
        .await
        .expect_err("control write while FOTA active must fail with Busy");
    assert_eq!(write_err.code, ContractErrorCode::Busy);

    assert_eq!(
        connector.connect_count.load(Ordering::SeqCst),
        1,
        "reads/writes during active FOTA must never re-open RFCOMM"
    );
    assert_eq!(connector.active_streams.load(Ordering::SeqCst), 0);

    // Release the gated HTTP call so FOTA transitions to Failed (terminal).
    release.notify_waiters();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let sec = session
                .read_section("firmware", &en)
                .await
                .expect("poll firmware section");
            let prog = sec
                .groups
                .iter()
                .flat_map(|g| g.controls.iter())
                .find(|c| c.id == "firmware_progress")
                .expect("progress control");
            if let ControlPayload::Progress {
                state: open_audioctl_contract::ProgressState::Failed,
                error: Some(err_msg),
                ..
            } = &prog.payload
            {
                assert_eq!(err_msg, "Failed to download firmware update");
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("FOTA reached Failed terminal state");

    // After terminal FOTA state, reads lazily reconnect RFCOMM and close() releases it.
    let post_ov = session
        .read_overview(&en)
        .await
        .expect("overview after FOTA");
    assert!(post_ov.writable);
    assert_eq!(connector.connect_count.load(Ordering::SeqCst), 2);
    assert_eq!(connector.active_streams.load(Ordering::SeqCst), 1);

    session.close().await;
    assert_eq!(
        connector.active_streams.load(Ordering::SeqCst),
        0,
        "close() must drop active RFCOMM stream"
    );
}

#[tokio::test]
async fn quick_control_write_returns_overview_and_reads_ncasm_once() {
    let cfg = SonyFixtureConfig::default();
    let connector = Arc::new(TrackingRfcommConnector::new(&cfg));
    let http = Arc::new(FixtureHttpClient::from_config(&cfg));
    let driver = SonyDriver::with_transports(
        connector.clone(),
        http,
        Arc::new(TokioClock::new()),
        None,
        ActiveJobTracker::new(),
    )
    .expect("driver");

    let cand = xm6_candidate("AA:BB:CC:DD:EE:02");
    let bindings = driver.probe_devices(std::slice::from_ref(&cand));
    let matched = open_audioctl_contract::MatchedDevice {
        binding: bindings[0].clone(),
        candidates: vec![cand],
    };
    let mut session = driver
        .open_session(&matched, EventSink::noop())
        .await
        .expect("open session");
    let en = Locale::english();

    let _ = session.read_overview(&en).await.expect("initial overview");
    connector.ncasm_get_param_reads.store(0, Ordering::SeqCst);

    let snap = session
        .set_control(
            "mode",
            ControlValue::String("ambient".to_owned()),
            Confirmation::Unconfirmed,
            &en,
        )
        .await
        .expect("switch to ambient");

    assert_eq!(
        connector.ncasm_get_param_reads.load(Ordering::SeqCst),
        1,
        "set_control(mode=ambient) must read NC/ASM state once, not twice"
    );
    let Snapshot::Overview(ov) = snap else {
        panic!("quick control write must return Snapshot::Overview");
    };
    let mode_ctrl = ov
        .quick_controls
        .iter()
        .find(|c| c.id == "mode")
        .expect("mode quick control");
    assert!(matches!(
        &mode_ctrl.payload,
        ControlPayload::Choice { value, .. } if value == "ambient"
    ));
    let lvl_ctrl = ov
        .quick_controls
        .iter()
        .find(|c| c.id == "ambientLevel")
        .expect("ambientLevel quick control");
    assert!(matches!(
        &lvl_ctrl.payload,
        ControlPayload::Range { value: 15, .. }
    ));
}
