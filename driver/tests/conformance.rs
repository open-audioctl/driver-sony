//! Strict Draft 2020-12 `v1` conformance, pre-I/O safety gate, and asset provider tests
//! for `open-audioctl-driver-sony`.

use std::sync::Arc;

use open_audioctl_conformance::verify_driver_conformance;
use open_audioctl_contract::{
    ActionInput, AudioDeviceDriver, Confirmation, ContractErrorCode, ControlPayload, ControlValue,
    CurveEdit, CurveValueItem, DiscoveredDevice, DiscoveredTransport, EventSink, Locale,
    MatchedDevice,
};
use open_audioctl_driver_runtime::ActiveJobTracker;
use open_audioctl_driver_sony::SonyDriver;
use open_audioctl_sony::{SONY_MDR_V1_UUID, SONY_MDR_V2_UUID};

const MANIFEST_TOML: &str = include_str!("../../manifest.toml");

fn xm6_candidate(address: &str, modalias: &str, uuid: &str) -> DiscoveredDevice {
    DiscoveredDevice {
        endpoint_id: format!("bt:{address}"),
        transport: DiscoveredTransport::Bluetooth {
            address: address.to_owned(),
            name: "WH-1000XM6".to_owned(),
            alias: Some("WH-1000XM6".to_owned()),
            modalias: Some(modalias.to_owned()),
            uuids: vec![
                "0000110b-0000-1000-8000-00805f9b34fb".to_owned(),
                uuid.to_owned(),
            ],
            company_ids: Vec::new(),
            connected: true,
            paired: true,
            blocked: false,
            battery_percent: Some(75),
        },
    }
}

#[tokio::test]
async fn sony_driver_passes_strict_v1_conformance_with_real_manifest() {
    let driver = SonyDriver::fixture(None, ActiveJobTracker::new())
        .expect("fixture driver")
        .with_assets_root(None);
    let candidates = vec![
        xm6_candidate("AA:BB:CC:DD:EE:01", "usb:v054Cp0F8Ad0100", SONY_MDR_V2_UUID),
        xm6_candidate(
            "AA:BB:CC:DD:EE:02",
            "bluetooth:v054Cp0F8Ad0100",
            SONY_MDR_V1_UUID,
        ),
    ];

    verify_driver_conformance(&driver, MANIFEST_TOML, &candidates)
        .await
        .expect("sony driver must pass strict Draft 2020-12 v1 conformance");
}

#[tokio::test]
async fn sony_rejects_renamed_non_sony_headset_at_manifest_and_probe() {
    let driver = SonyDriver::fixture(None, ActiveJobTracker::new())
        .expect("fixture driver")
        .with_assets_root(None);
    let manifest =
        open_audioctl_conformance::validate_manifest_toml(MANIFEST_TOML).expect("valid manifest");

    let renamed = xm6_candidate(
        "11:22:33:44:55:66",
        "bluetooth:v004Cp0001d0100",
        SONY_MDR_V2_UUID,
    );
    assert!(!manifest.matches(&renamed));
    assert!(driver.probe(&renamed).is_none());

    let no_modalias = DiscoveredDevice {
        endpoint_id: "bt:11:22:33:44:55:77".to_owned(),
        transport: DiscoveredTransport::Bluetooth {
            address: "11:22:33:44:55:77".to_owned(),
            name: "WH-1000XM6".to_owned(),
            alias: None,
            modalias: None,
            uuids: vec![SONY_MDR_V2_UUID.to_owned()],
            company_ids: Vec::new(),
            connected: true,
            paired: true,
            blocked: false,
            battery_percent: Some(80),
        },
    };
    assert!(!manifest.matches(&no_modalias));
    assert!(driver.probe(&no_modalias).is_none());
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "sequential integration test verifies metrics, gates, EQ curve, voice CJK, and firmware check"
)]
async fn confirm_gated_writes_stale_curve_revision_and_metrics_behave_strictly() {
    let driver = SonyDriver::fixture(None, ActiveJobTracker::new())
        .expect("fixture driver")
        .with_assets_root(None);
    let candidate = xm6_candidate("AA:BB:CC:DD:EE:01", "usb:v054Cp0F8Ad0100", SONY_MDR_V2_UUID);
    let bindings = driver.probe_devices(std::slice::from_ref(&candidate));
    assert_eq!(bindings.len(), 1);
    assert!(
        bindings[0].descriptor.visual.asset_id.is_none(),
        "asset_id must be None when local PNG does not exist"
    );

    let matched = MatchedDevice {
        binding: bindings[0].clone(),
        candidates: vec![candidate],
    };
    let mut session = driver
        .open_session(&matched, EventSink::noop())
        .await
        .expect("open session");
    let en = Locale::english();

    // read_metrics returns battery 75% without triggering firmware checks.
    let metrics = session.read_metrics(&en).await.expect("read_metrics");
    assert_eq!(metrics.len(), 1);
    assert_eq!(metrics[0].id, "battery");
    assert_eq!(metrics[0].percent, Some(75));

    // Confirm-gated writes reject unconfirmed calls immediately.
    for (id, val) in [
        (
            "connectionMode",
            ControlValue::String("lowLatency".to_owned()),
        ),
        ("multipoint", ControlValue::Bool(true)),
    ] {
        let err = session
            .set_control(id, val, Confirmation::Unconfirmed, &en)
            .await
            .expect_err("unconfirmed write must fail");
        assert_eq!(err.code, ContractErrorCode::ConfirmationRequired);
    }

    let fw_err = session
        .invoke_action(
            "install_firmware",
            ActionInput::default(),
            Confirmation::Unconfirmed,
            &en,
        )
        .await
        .expect_err("unconfirmed firmware install must fail");
    assert_eq!(fw_err.code, ContractErrorCode::ConfirmationRequired);

    // EQ section exposes 10 bands + Clear Bass extraSlider with opaque revision; stale revision fails.
    let eq_sec = session.read_section("eq", &en).await.expect("eq section");
    let eq_ctrl = eq_sec
        .groups
        .iter()
        .flat_map(|g| g.controls.iter())
        .find(|c| c.id == "eqCurve")
        .expect("eqCurve control");
    let ControlPayload::Curve {
        revision,
        bands,
        extra_sliders,
        ..
    } = &eq_ctrl.payload
    else {
        panic!("expected Curve payload");
    };
    assert_eq!(bands.len(), 10);
    let extras = extra_sliders.as_ref().expect("Clear Bass extraSlider");
    assert_eq!(extras.len(), 1);
    assert_eq!(extras[0].id, "clear_bass");

    let stale_edit = CurveEdit {
        revision: "0xa0:stale".to_owned(),
        bands: bands
            .iter()
            .map(|b| CurveValueItem {
                id: b.id.clone(),
                value: b.value,
            })
            .collect(),
        extra_sliders: vec![CurveValueItem {
            id: "clear_bass".to_owned(),
            value: 2,
        }],
    };
    let stale_err = session
        .set_control(
            "eqCurve",
            ControlValue::Curve(stale_edit),
            Confirmation::Unconfirmed,
            &en,
        )
        .await
        .expect_err("stale revision must fail");
    assert_eq!(stale_err.code, ContractErrorCode::PreconditionFailed);

    // Valid revision updates bands + Clear Bass and changes revision token.
    let valid_edit = CurveEdit {
        revision: revision.clone(),
        bands: bands
            .iter()
            .enumerate()
            .map(|(i, b)| CurveValueItem {
                id: b.id.clone(),
                value: if i == 0 { 3 } else { b.value },
            })
            .collect(),
        extra_sliders: vec![CurveValueItem {
            id: "clear_bass".to_owned(),
            value: 2,
        }],
    };
    session
        .set_control(
            "eqCurve",
            ControlValue::Curve(valid_edit),
            Confirmation::Unconfirmed,
            &en,
        )
        .await
        .expect("valid curve edit must succeed");

    let updated_eq = session.read_section("eq", &en).await.expect("updated eq");
    let updated_ctrl = updated_eq
        .groups
        .iter()
        .flat_map(|g| g.controls.iter())
        .find(|c| c.id == "eqCurve")
        .expect("eqCurve");
    let ControlPayload::Curve {
        revision: new_rev,
        bands: new_bands,
        extra_sliders: new_extras,
        ..
    } = &updated_ctrl.payload
    else {
        panic!("expected Curve");
    };
    assert_ne!(new_rev, revision);
    assert_eq!(new_bands[0].value, 3);
    assert_eq!(new_extras.as_ref().expect("extras")[0].value, 2);

    // Voice guidance section includes CJK options with English labels.
    let voice_sec = session.read_section("voice", &en).await.expect("voice");
    let lang_ctrl = voice_sec
        .groups
        .iter()
        .flat_map(|g| g.controls.iter())
        .find(|c| c.id == "voiceGuidance.language")
        .expect("language choice");
    let ControlPayload::Choice { options, .. } = &lang_ctrl.payload else {
        panic!("expected Choice");
    };
    let labels: Vec<&str> = options.iter().map(|o| o.label.as_str()).collect();
    assert!(labels.contains(&"日本語 · Japanese"));
    assert!(labels.contains(&"한국어 · Korean"));
    assert!(labels.contains(&"中文 · Chinese"));

    // Firmware section includes HTTPS release notes URL and check_firmware updates latest version.
    let fw_sec = session
        .read_section("firmware", &en)
        .await
        .expect("firmware");
    let notes_ctrl = fw_sec
        .groups
        .iter()
        .flat_map(|g| g.controls.iter())
        .find(|c| c.id == "firmware_notes")
        .expect("firmware_notes");
    let ControlPayload::Text { url, .. } = &notes_ctrl.payload else {
        panic!("expected Text");
    };
    assert!(url.as_deref().is_some_and(|u| u.starts_with("https://")));

    let _ = session
        .invoke_action(
            "check_firmware",
            ActionInput::default(),
            Confirmation::Unconfirmed,
            &en,
        )
        .await
        .expect("check_firmware succeeds offline in fixture mode");

    let ov = session
        .read_overview(&en)
        .await
        .expect("overview after check");
    assert!(
        ov.notices
            .iter()
            .any(|n| n.id == "firmware_update_available"),
        "update_available notice must appear after firmware check finds 2.0.0"
    );

    session.close().await;
    let _ = Arc::new(driver);
}
