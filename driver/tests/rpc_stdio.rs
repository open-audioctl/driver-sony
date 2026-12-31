//! End-to-end `DriverRpc v1` stdio integration, `models --json`, and `mode-dry-run` tests
//! for `open-audioctl-driver-sony`.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use open_audioctl_conformance::{
    validate_device_snapshot_json, validate_metrics_json, validate_rpc_event_json,
    validate_rpc_response_json, verify_stdio_driver_conformance,
};
use open_audioctl_contract::{
    ContractErrorCode, ControlPayload, DiscoveredDevice, DiscoveredTransport, DriverModelSummary,
    RpcEvent, RpcMethod, RpcResponse, RpcResult,
};
use open_audioctl_sony::SONY_MDR_V2_UUID;
use serde_json::{Value, json};

const MANIFEST_TOML: &str = include_str!("../../manifest.toml");

fn xm6_candidate(address: &str) -> DiscoveredDevice {
    DiscoveredDevice {
        endpoint_id: format!("bt:{address}"),
        transport: DiscoveredTransport::Bluetooth {
            address: address.to_owned(),
            name: "WH-1000XM6".to_owned(),
            alias: Some("WH-1000XM6".to_owned()),
            modalias: Some("usb:v054Cp0F8Ad0100".to_owned()),
            uuids: vec![
                "0000110b-0000-1000-8000-00805f9b34fb".to_owned(),
                SONY_MDR_V2_UUID.to_owned(),
            ],
            company_ids: Vec::new(),
            connected: true,
            paired: true,
            blocked: false,
            battery_percent: Some(75),
        },
    }
}

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_open-audioctl-driver-sony")
}

fn spawn_sony_fixture_bin() -> std::process::Child {
    let dir = std::env::temp_dir();
    Command::new(bin_path())
        .args(["--fixture-dir", dir.to_str().expect("utf8 temp dir")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn open-audioctl-driver-sony")
}

fn call_rpc(
    stdin: &mut impl Write,
    reader: &mut impl BufRead,
    req: &Value,
) -> (RpcResponse, Vec<RpcEvent>) {
    writeln!(stdin, "{req}").expect("write rpc request");
    stdin.flush().expect("flush rpc stdin");

    let mut events = Vec::new();
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).expect("read rpc stdout");
        assert!(n > 0, "driver closed stdout before replying to {req}");
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let val: Value = serde_json::from_str(trimmed).expect("valid json line");
        if val.get("event").is_some() {
            let ev = validate_rpc_event_json(&val).expect("valid RpcEvent");
            events.push(ev);
            continue;
        }
        let resp = validate_rpc_response_json(&val).expect("valid RpcResponse");
        return (resp, events);
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "sequential end-to-end DriverRpc v1 fixture scenario matching sony_dbus"
)]
fn driver_binary_speaks_driver_rpc_v1_fixture_sony_dbus_scenario() {
    let mut child = spawn_sony_fixture_bin();
    let mut stdin = child.stdin.take().expect("stdin");
    let mut reader = BufReader::new(child.stdout.take().expect("stdout"));

    // 1. hello
    let (hello_resp, _) = call_rpc(
        &mut stdin,
        &mut reader,
        &json!({"rpcVersion": "1.0", "id": 1, "method": "hello", "params": {}}),
    );
    let RpcResult::Hello(hello) = hello_resp
        .into_result_for(RpcMethod::Hello)
        .expect("hello ok")
    else {
        panic!("expected HelloResult");
    };
    assert_eq!(hello.driver_id, "sony");
    assert_eq!(hello.contract_version, "1.0");
    assert_eq!(hello.rpc_version, "1.0");

    // 2. probe WH-1000XM6
    let cand = xm6_candidate("AA:BB:CC:DD:EE:01");
    let (probe_resp, _) = call_rpc(
        &mut stdin,
        &mut reader,
        &json!({
            "rpcVersion": "1.0",
            "id": 2,
            "method": "probe",
            "params": {"candidates": [cand]}
        }),
    );
    let RpcResult::Probe(probed) = probe_resp
        .into_result_for(RpcMethod::Probe)
        .expect("probe ok")
    else {
        panic!("expected ProbeResult");
    };
    assert_eq!(probed.devices.len(), 1);
    let dev_id = probed.devices[0].descriptor.id.clone();

    // 3. get_overview -> battery 75%, mode "anc", locale ru_RU.UTF-8 -> "ru"
    let (ov_ru_resp, _) = call_rpc(
        &mut stdin,
        &mut reader,
        &json!({
            "rpcVersion": "1.0",
            "id": 3,
            "method": "get_overview",
            "params": {"deviceId": dev_id, "locale": "ru_RU.UTF-8"}
        }),
    );
    let ov_ru = validate_device_snapshot_json(ov_ru_resp.result.as_ref().expect("ru overview"))
        .expect("valid ru overview");
    assert_eq!(ov_ru.locale, "ru");
    assert_eq!(ov_ru.metrics[0].percent, Some(75));
    assert_eq!(ov_ru.primary_choice_id.as_deref(), Some("mode"));
    let mode_ctrl = ov_ru
        .quick_controls
        .iter()
        .find(|c| c.id == "mode")
        .expect("mode quick control");
    let ControlPayload::Choice { value, .. } = &mode_ctrl.payload else {
        panic!("mode must be Choice");
    };
    assert_eq!(value, "anc");

    // 4. read_metrics -> battery 75% only
    let (metrics_resp, _) = call_rpc(
        &mut stdin,
        &mut reader,
        &json!({
            "rpcVersion": "1.0",
            "id": 4,
            "method": "read_metrics",
            "params": {"deviceId": dev_id, "locale": "en"}
        }),
    );
    let metrics_arr = metrics_resp
        .result
        .as_ref()
        .expect("metrics result")
        .get("metrics")
        .expect("metrics array");
    let metrics = validate_metrics_json(metrics_arr).expect("valid metrics");
    assert_eq!(metrics.len(), 1);
    assert_eq!(metrics[0].percent, Some(75));

    // 5. Reject confirm-gated connectionMode when confirmed=false
    let (denied_resp, _) = call_rpc(
        &mut stdin,
        &mut reader,
        &json!({
            "rpcVersion": "1.0",
            "id": 5,
            "method": "set_control",
            "params": {
                "deviceId": dev_id,
                "locale": "en",
                "confirmed": false,
                "controlId": "connectionMode",
                "value": "lowLatency"
            }
        }),
    );
    assert_eq!(
        denied_resp.error.expect("must require confirm").code,
        ContractErrorCode::ConfirmationRequired
    );

    // 6. Switch to ambient -> returns DeviceSnapshot overview and preserves ambientLevel=15
    let (amb_resp, _) = call_rpc(
        &mut stdin,
        &mut reader,
        &json!({
            "rpcVersion": "1.0",
            "id": 6,
            "method": "set_control",
            "params": {
                "deviceId": dev_id,
                "locale": "en",
                "confirmed": true,
                "controlId": "mode",
                "value": "ambient"
            }
        }),
    );
    let ov_after =
        validate_device_snapshot_json(amb_resp.result.as_ref().expect("ambient overview"))
            .expect("valid overview after quick-control write");
    let mode_after = ov_after
        .quick_controls
        .iter()
        .find(|c| c.id == "mode")
        .expect("mode quick control");
    assert!(matches!(
        &mode_after.payload,
        ControlPayload::Choice { value, .. } if value == "ambient"
    ));
    let lvl_after = ov_after
        .quick_controls
        .iter()
        .find(|c| c.id == "ambientLevel")
        .expect("ambientLevel quick control");
    assert!(matches!(
        &lvl_after.payload,
        ControlPayload::Range { value: 15, .. }
    ));

    // 7. close_session & shutdown
    let (close_resp, _) = call_rpc(
        &mut stdin,
        &mut reader,
        &json!({
            "rpcVersion": "1.0",
            "id": 7,
            "method": "close_session",
            "params": {"deviceId": dev_id}
        }),
    );
    assert!(close_resp.into_result_for(RpcMethod::CloseSession).is_ok());

    let (shut_resp, _) = call_rpc(
        &mut stdin,
        &mut reader,
        &json!({"rpcVersion": "1.0", "id": 8, "method": "shutdown", "params": {}}),
    );
    assert!(shut_resp.into_result_for(RpcMethod::Shutdown).is_ok());
    drop(stdin);
    let status = child.wait().expect("wait child");
    assert!(status.success());
}

#[test]
fn stdio_conformance_harness_passes_on_sony_binary() {
    let dir = std::env::temp_dir();
    let dir_str = dir.to_str().expect("utf8 temp dir");
    let candidates = vec![xm6_candidate("AA:BB:CC:DD:EE:01")];
    verify_stdio_driver_conformance(
        MANIFEST_TOML,
        Some(Path::new(bin_path())),
        &["--fixture-dir".to_owned(), dir_str.to_owned()],
        &candidates,
    )
    .expect("stdio conformance must pass on open-audioctl-driver-sony");
}

#[test]
fn models_json_and_all_mode_dry_run_vectors_match_contract() {
    // models --json matches uniform DriverModelSummary schema
    let models_out = Command::new(bin_path())
        .args(["models", "--json"])
        .output()
        .expect("run models --json");
    assert!(models_out.status.success());
    let models: Vec<DriverModelSummary> =
        serde_json::from_slice(&models_out.stdout).expect("valid DriverModelSummary array");
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].driver_id, "sony");
    assert_eq!(models[0].vendor, "sony");
    assert_eq!(models[0].slug, "wh-1000xm6");
    assert!(models[0].supports_mode_dry_run);
    assert_eq!(models[0].modes, vec!["anc", "ambient", "off"]);

    // 4 required mode-dry-run vectors
    for (args, expected_hex) in [
        (
            &["mode-dry-run", "sony", "anc", "--json"][..],
            "68 17 01 01 00 00 00",
        ),
        (
            &["mode-dry-run", "ambient", "20", "--json"][..],
            "68 17 01 01 01 00 14",
        ),
        (
            &["mode-dry-run", "off", "--json"][..],
            "68 17 01 00 00 00 00",
        ),
        (
            &[
                "mode-dry-run",
                "sony",
                "wh-1000xm6",
                "ambient",
                "20",
                "--json",
            ][..],
            "68 17 01 01 01 00 14",
        ),
        (
            &["mode-dry-run", "wh-1000xm6", "ambient", "20", "--json"][..],
            "68 17 01 01 01 00 14",
        ),
    ] {
        let out = Command::new(bin_path())
            .args(args)
            .output()
            .expect("run mode-dry-run");
        assert!(
            out.status.success(),
            "mode-dry-run {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        let v: Value = serde_json::from_slice(&out.stdout).expect("dry-run json");
        assert_eq!(v["vendor"], "sony");
        assert_eq!(v["model"], "wh-1000xm6");
        assert_eq!(v["payload_hex"], expected_hex);
        assert_eq!(v["safe_to_write"], false);
    }

    // Invalid levels 0 and 21, wrong model, and unknown flags must fail cleanly with exit code 2.
    for bad_args in [
        &["mode-dry-run", "ambient", "0", "--json"][..],
        &["mode-dry-run", "ambient", "21", "--json"][..],
        &["mode-dry-run", "wh-1000xm5", "anc", "--json"][..],
        &["mode-dry-run", "sony", "wh-1000xm5", "anc", "--json"][..],
        &["mode-dry-run", "--bogus", "anc"][..],
    ] {
        let out = Command::new(bin_path())
            .args(bad_args)
            .output()
            .expect("run bad mode-dry-run");
        assert_eq!(
            out.status.code(),
            Some(2),
            "bad args {bad_args:?} should exit with code 2"
        );
    }
}
