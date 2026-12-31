//! Integration wire-vector tests for `open-audioctl-sony`.

use std::sync::atomic::AtomicBool;

use open_audioctl_sony::firmware::automagic::{AutomagicDigest, automagic_info_url, sha1_hex};
use open_audioctl_sony::protocol::eqebb::{
    EqBandInfo, EqCapability, EqParam, EqState, EqStatus, build_eq_set_param, eq_revision,
    parse_eq_capability, parse_eq_ext_info,
};
use open_audioctl_sony::protocol::firmware::{
    SonyDeviceInfo, SonyFirmwareContext, SonyUpdtCapability, SonyUpdtParam,
};
use open_audioctl_sony::{
    ModeCommand, SonyError, check_sony_update, download_and_verify_sony_image, dry_run_mode,
    verify_local_sony_image,
};
use open_audioctl_transport::HttpResponse;
use open_audioctl_transport::mock::MockHttpClient;

#[test]
fn dry_run_returns_exact_legacy_0x17_vectors_and_never_allows_writes() {
    let anc = dry_run_mode(Some("sony"), ModeCommand::Anc).expect("sony anc");
    assert_eq!(anc.model, "wh-1000xm6");
    assert_eq!(anc.payload_hex, "68 17 01 01 00 00 00");
    assert!(!anc.safe_to_write);

    let amb = dry_run_mode(None, ModeCommand::Ambient { level: 20 }).expect("ambient 20");
    assert_eq!(amb.payload_hex, "68 17 01 01 01 00 14");
    assert!(!amb.safe_to_write);

    let off = dry_run_mode(None, ModeCommand::Off).expect("off");
    assert_eq!(off.payload_hex, "68 17 01 00 00 00 00");
    assert!(!off.safe_to_write);

    let explicit =
        dry_run_mode(Some("wh-1000xm6"), ModeCommand::Ambient { level: 20 }).expect("explicit");
    assert_eq!(explicit.payload_hex, "68 17 01 01 01 00 14");
    assert!(!explicit.safe_to_write);

    // Reject out-of-range levels and unknown models before touching any transport.
    assert!(matches!(
        dry_run_mode(None, ModeCommand::Ambient { level: 0 }),
        Err(SonyError::InvalidArgs(_))
    ));
    assert!(matches!(
        dry_run_mode(None, ModeCommand::Ambient { level: 21 }),
        Err(SonyError::InvalidArgs(_))
    ));
    assert!(matches!(
        dry_run_mode(Some("wh-1000xm5"), ModeCommand::Anc),
        Err(SonyError::InvalidArgs(_))
    ));
}

#[test]
fn parses_10_band_eq_with_clear_bass_and_computes_revision() {
    // 10 bands + 1 Clear Bass = 11 total steps.
    let cap_raw = [
        0x51, 0x04, 0x0b, 0x0d, 0x03, 0x00, 0x00, 0xa0, 0x00, 0xa1, 0x00,
    ];
    let cap = parse_eq_capability(&cap_raw).expect("cap");
    assert_eq!(cap.band_count, 11);

    let mut ext_raw = vec![0x5b, 0x04, 0x0b];
    for hz in [31u16, 63, 125, 250, 500, 1000, 2000, 4000, 8000, 16000] {
        ext_raw.push(0x01);
        ext_raw.extend_from_slice(&hz.to_be_bytes());
    }
    // Clear Bass marker: kind=0x10, val=1.
    ext_raw.extend_from_slice(&[0x10, 0x00, 0x01]);
    let ext: EqBandInfo = parse_eq_ext_info(&ext_raw).expect("ext");
    assert_eq!(ext.hz.len(), 10);
    assert!(ext.has_clear_bass);

    let state = EqState {
        capability: EqCapability {
            band_count: cap.band_count,
            level_steps: cap.level_steps,
            presets: cap.presets.clone(),
        },
        band_info: ext,
        status: EqStatus {
            enabled: true,
            error_codes: Vec::new(),
        },
        param: EqParam {
            preset_id: 0xa0,
            steps: vec![6, 7, 6, 6, 6, 6, 6, 6, 6, 5, 8],
        },
    };
    assert_eq!(state.band_gains(), vec![0, 1, 0, 0, 0, 0, 0, 0, 0, -1]);
    assert_eq!(state.clear_bass_gain(), Some(2));
    assert_eq!(
        state.revision(),
        eq_revision(0xa0, &[6, 7, 6, 6, 6, 6, 6, 6, 6, 5, 8])
    );

    let built = build_eq_set_param(&cap, 0xa0, &state.param.steps).expect("build");
    assert_eq!(built.len(), 4 + 11);
}

#[tokio::test]
async fn firmware_check_download_cancel_and_bad_image_are_rejected() {
    let ctx = SonyFirmwareContext {
        info: SonyDeviceInfo {
            model_name: "WH-1000XM6".to_owned(),
            fw_version: "1.5.0".to_owned(),
        },
        capability: SonyUpdtCapability {
            inquired_type: 0x04,
            resumable: true,
            tws: false,
            bg_transfer: true,
            needs_ac_check: false,
        },
        param: SonyUpdtParam {
            inquired_type: 0x04,
            category_id: "HP002".to_owned(),
            service_id: "MDRID298400".to_owned(),
            nation_code: "00".to_owned(),
            language: "English".to_owned(),
            serial_number: "9001234".to_owned(),
            battery_threshold: 20,
            battery_interrupt_threshold: 10,
            unique_id: "XM6-TEST".to_owned(),
            auto_update: Some(true),
        },
        battery_percent: Some(15), // Below 20% threshold!
    };

    let bad_image = b"not-a-valid-airoha-fota-binary";
    let mac = sha1_hex(bad_image).expect("sha1");
    let xml = format!(
        r#"<InformationFile Version="1.0"><Information><ApplyConditions><ApplyCondition>
<Rules><Rule Type="System" Key="Model" Value="WH-1000XM6" Operator="Equal"/></Rules>
<Distributions><Distribution InstallType="binary" Version="2.0.0" URI="https://cdn.sony.net/xm6.bin" MAC="{mac}" Size="{}"/></Distributions>
<Descriptions DefaultLang="English"><Description Lang="English">Improvements</Description></Descriptions>
</ApplyCondition></ApplyConditions></Information></InformationFile>"#,
        bad_image.len()
    );
    let envelope = format!("eaid:ENC0001\ndaid:HAS0001\n\n{xml}").into_bytes();

    let mut http = MockHttpClient::default();
    http.register(
        automagic_info_url(&ctx),
        HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: envelope,
        },
    );
    http.register(
        "https://cdn.sony.net/xm6.bin",
        HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: bad_image.to_vec(),
        },
    );

    let check = check_sony_update(&http, &ctx, None)
        .await
        .expect("check ok");
    assert!(check.update_available);
    assert_eq!(check.latest_version, "2.0.0");
    assert_eq!(check.digest_alg, AutomagicDigest::None);

    // Low battery precondition fails cleanly.
    assert!(matches!(
        check.check_flash_preconditions(),
        Err(SonyError::Unavailable(_))
    ));

    // Pre-cancelled download returns Cancelled immediately.
    let cancelled = AtomicBool::new(true);
    let cancel_err = download_and_verify_sony_image(&http, &check, &cancelled, None)
        .await
        .expect_err("cancelled");
    assert!(matches!(cancel_err, SonyError::Cancelled(_)));

    // Uncancelled download passes MAC check, then fails Airoha header verification.
    let active = AtomicBool::new(false);
    let img_err = download_and_verify_sony_image(&http, &check, &active, None)
        .await
        .expect_err("invalid airoha image");
    assert!(matches!(img_err, SonyError::Verification(_)));
    assert!(matches!(
        verify_local_sony_image(bad_image),
        Err(SonyError::Verification(_))
    ));
}
