//! Deterministic in-memory Sony WH-1000XM6 MDR v2 simulator and offline Automagic HTTP fixture
//! used by `--fixture-dir <DIR>` mode and conformance/integration tests.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use open_audioctl_driver_runtime::DuplexByteStream;
use open_audioctl_sony::firmware::automagic::automagic_info_url;
use open_audioctl_sony::protocol::firmware::{
    SonyDeviceInfo, SonyFirmwareContext, SonyUpdtCapability, SonyUpdtParam,
};
use open_audioctl_sony::protocol::session::{
    DATA_TYPE_ACK, DATA_TYPE_MDR, DATA_TYPE_MDR_NO2, FrameDecoder, encode_frame,
};
use open_audioctl_transport::{
    BoxFuture, ByteStream, HttpClient, HttpProgressCallback, HttpRequest, HttpResponse,
    RfcommConnector, TransportError,
};
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Optional JSON override loaded from `<fixture-dir>/sony-fixture.json`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SonyFixtureConfig {
    /// Initial battery percentage (`0..=100`, default `75`).
    #[serde(default = "default_battery")]
    pub battery_percent: u8,
    /// Initial charging status byte (`0` notCharging, `1` charging, `3` charged; default `0`).
    #[serde(default)]
    pub charging_status: u8,
    /// Initial mode (`"anc"`, `"ambient"`, `"off"`; default `"anc"`).
    #[serde(default = "default_mode")]
    pub mode: String,
    /// Initial ambient level (`1..=20`, default `15`).
    #[serde(default = "default_ambient_level")]
    pub ambient_level: u8,
    /// Installed firmware version reported by MDR (`"1.5.0"`).
    #[serde(default = "default_fw_version")]
    pub fw_version: String,
    /// Latest firmware version served by the offline Automagic fixture (`"2.0.0"`).
    #[serde(default = "default_latest_version")]
    pub latest_version: String,
}

const fn default_battery() -> u8 {
    75
}

fn default_mode() -> String {
    "anc".to_owned()
}

const fn default_ambient_level() -> u8 {
    15
}

fn default_fw_version() -> String {
    "1.5.0".to_owned()
}

fn default_latest_version() -> String {
    "2.0.0".to_owned()
}

impl Default for SonyFixtureConfig {
    fn default() -> Self {
        Self {
            battery_percent: default_battery(),
            charging_status: 0,
            mode: default_mode(),
            ambient_level: default_ambient_level(),
            fw_version: default_fw_version(),
            latest_version: default_latest_version(),
        }
    }
}

impl SonyFixtureConfig {
    /// Load `<dir>/sony-fixture.json` if present, otherwise return the deterministic WH-1000XM6
    /// default (`75%` battery, `anc`, ambient level `15`, fw `1.5.0` -> `2.0.0`).
    #[must_use]
    pub fn load_from_dir(dir: Option<&Path>) -> Self {
        let Some(base) = dir else {
            return Self::default();
        };
        let path = base.join("sony-fixture.json");
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }
}

#[derive(Debug, Clone)]
struct SimState {
    battery_percent: u8,
    charging_status: u8,
    on_off: u8,
    nc_asm_mode: u8,
    voice_focus: u8,
    ambient_level: u8,
    auto_ambient: u8,
    sensitivity: u8,
    nc_amb_toggle: u8,
    eq_preset: u8,
    eq_curves: HashMap<u8, Vec<u8>>,
    upscaling: u8,
    bgm_off: u8,
    bgm_room: u8,
    upmix_off: u8,
    connection_mode: u8,
    stc_off: u8,
    stc_second_off: u8,
    stc_sens: u8,
    stc_out: u8,
    wear_off: u8,
    head_gesture_off: u8,
    mic_op_off: u8,
    mic_rem_off: u8,
    sidetone_off: u8,
    multipoint_off: u8,
    touch_panel_off: u8,
    auto_power_off: u8,
    music_volume: u8,
    call_volume: u8,
    vg_off: u8,
    vg_lang: u8,
    vg_volume: u8,
    fw_version: String,
}

impl SimState {
    fn from_config(cfg: &SonyFixtureConfig) -> Self {
        let (on_off, nc_asm_mode) = match cfg.mode.as_str() {
            "ambient" => (0x01, 0x01),
            "off" => (0x00, 0x00),
            _ => (0x01, 0x00), // anc
        };
        // 10 bands + Clear Bass = 11 steps (step 6 == 0 dB in 13-step -6..=+6 scale).
        let eq_curves = HashMap::from([
            (0x00, vec![6; 11]),
            (0x30, vec![10, 10, 5, 5, 6, 6, 6, 6, 6, 6, 8]),
            (0x31, vec![6, 6, 6, 7, 7, 8, 8, 8, 7, 7, 6]),
            (0x32, vec![8, 7, 6, 5, 6, 7, 8, 7, 6, 6, 7]),
            (0x33, vec![6, 6, 6, 6, 6, 5, 5, 5, 4, 4, 6]),
            (0x20, vec![7, 6, 6, 7, 8, 8, 7, 6, 7, 7, 6]),
            (0xa0, vec![6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6]),
            (0xa1, vec![7, 7, 6, 6, 6, 6, 6, 6, 8, 8, 7]),
            (0xa2, vec![5, 6, 6, 7, 7, 7, 6, 6, 5, 5, 6]),
        ]);
        Self {
            battery_percent: cfg.battery_percent.min(100),
            charging_status: cfg.charging_status.min(3),
            on_off,
            nc_asm_mode,
            voice_focus: 0x00,
            ambient_level: cfg.ambient_level.clamp(1, 20),
            auto_ambient: 0x00,
            sensitivity: 0x00,
            nc_amb_toggle: 0x01,
            eq_preset: 0xa0,
            eq_curves,
            upscaling: 0x01,
            bgm_off: 0x01,
            bgm_room: 0x01,
            upmix_off: 0x01,
            connection_mode: 0x00,
            stc_off: 0x01,
            stc_second_off: 0x01,
            stc_sens: 0x00,
            stc_out: 0x01,
            wear_off: 0x00,
            head_gesture_off: 0x01,
            mic_op_off: 0x00,
            mic_rem_off: 0x00,
            sidetone_off: 0x00,
            multipoint_off: 0x01,
            touch_panel_off: 0x00,
            auto_power_off: 0x10,
            music_volume: 23,
            call_volume: 8,
            vg_off: 0x00,
            vg_lang: 0x01,
            vg_volume: 0x00,
            fw_version: cfg.fw_version.clone(),
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "simulated WH-1000XM6 MDR v2 command responder covers all Table 1 and Table 2 opcodes"
    )]
    fn handle(&mut self, kind: u8, payload: &[u8]) -> Option<Vec<u8>> {
        match (kind, payload) {
            // Protocol info (supports Table 1 & Table 2).
            (DATA_TYPE_MDR, [0x00, 0x00]) => {
                Some(vec![0x01, 0x00, 0x03, 0x00, b'1', b'2', 0x00, 0x00])
            }
            // Support Table 1.
            (DATA_TYPE_MDR, [0x06, 0x00]) => Some(vec![
                0x07, 0x00, 0x11, 0x20, 0x00, 0x25, 0x00, 0x34, 0x01, 0x57, 0x13, 0x69, 0x00, 0x6d,
                0x0b, 0xa1, 0x00, 0xd1, 0x00, 0xd2, 0x00, 0xd3, 0x00, 0xe2, 0x00, 0xe5, 0x00, 0xe7,
                0x00, 0xeb, 0x00, 0xf1, 0x00, 0xfc, 0x00, 0xff, 0x00,
            ]),
            // Support Table 2.
            (DATA_TYPE_MDR_NO2, [0x06, 0x00]) => {
                Some(vec![0x07, 0x00, 0x03, 0x42, 0x3f, 0x54, 0x00, 0xf9, 0x00])
            }
            // Device info.
            (DATA_TYPE_MDR, [0x04, 0x01]) => Some(len_prefixed_reply(0x05, 0x01, "WH-1000XM6")),
            (DATA_TYPE_MDR, [0x04, 0x02]) => Some(len_prefixed_reply(0x05, 0x02, &self.fw_version)),
            // Battery & Auto Power Off.
            (DATA_TYPE_MDR, [0x22, 0x00]) => {
                Some(vec![0x23, 0x00, self.battery_percent, self.charging_status])
            }
            (DATA_TYPE_MDR, [0x20, 0x05]) => Some(vec![
                0x21, 0x05, 0x07, 0x00, 0x04, 0x01, 0x02, 0x03, 0x10, 0x11,
            ]),
            (DATA_TYPE_MDR, [0x22, 0x05]) => Some(vec![0x23, 0x05, 0x00]),
            (DATA_TYPE_MDR, [0x26, 0x05]) => {
                Some(vec![0x27, 0x05, self.auto_power_off, self.auto_power_off])
            }
            (DATA_TYPE_MDR, [0x28, 0x05, target, last]) => {
                self.auto_power_off = *target;
                Some(vec![0x29, 0x05, *target, *last])
            }
            // Firmware update capability / params / status.
            (DATA_TYPE_MDR, [0x30, 0x04]) => Some(vec![0x31, 0x04, 0x03, 0x00, 0x01, 0x00]),
            (DATA_TYPE_MDR, [0x36, 0x04]) => {
                let mut out = vec![0x37, 0x04];
                push_len_str(&mut out, "HP002");
                push_len_str(&mut out, "MDRID298400");
                push_len_str(&mut out, "00");
                push_len_str(&mut out, "English");
                push_len_str(&mut out, "0000001");
                out.push(20);
                out.push(10);
                push_len_str(&mut out, "FIXTURE-XM6-01");
                out.push(0x00);
                Some(out)
            }
            (DATA_TYPE_MDR, [0x34, inq, status]) => Some(vec![0x35, *inq, *status]),
            // EQEBB (10 bands + Clear Bass = 11 steps, 13 levels -6..=+6).
            (DATA_TYPE_MDR, [0x50, 0x04, 0x00]) => Some(vec![
                0x51, 0x04, 0x0b, 0x0d, 0x09, 0x00, 0x00, 0x30, 0x00, 0x31, 0x00, 0x32, 0x00, 0x33,
                0x00, 0x20, 0x00, 0xa0, 0x00, 0xa1, 0x00, 0xa2, 0x00,
            ]),
            (DATA_TYPE_MDR, [0x5a, 0x04]) => {
                let mut out = vec![0x5b, 0x04, 0x0b];
                for hz in [31u16, 63, 125, 250, 500, 1000, 2000, 4000, 8000, 16000] {
                    out.push(0x01);
                    out.extend_from_slice(&hz.to_be_bytes());
                }
                out.extend_from_slice(&[0x10, 0x00, 0x01]);
                Some(out)
            }
            (DATA_TYPE_MDR, [0x52, 0x04]) => Some(vec![0x53, 0x04, 0x00, 0x00]),
            (DATA_TYPE_MDR, [0x56, 0x04]) => {
                let steps = self
                    .eq_curves
                    .get(&self.eq_preset)
                    .cloned()
                    .unwrap_or_else(|| vec![6; 11]);
                let mut out = vec![0x57, 0x04, self.eq_preset, 0x0b];
                out.extend_from_slice(&steps);
                Some(out)
            }
            (DATA_TYPE_MDR, p) if p.len() >= 4 && p[0] == 0x58 && p[1] == 0x04 => {
                let target = p[2];
                let nbands = usize::from(p[3]);
                self.eq_preset = target;
                if nbands > 0 && p.len() == 4 + nbands {
                    self.eq_curves.insert(target, p[4..].to_vec());
                }
                let steps = self
                    .eq_curves
                    .get(&self.eq_preset)
                    .cloned()
                    .unwrap_or_else(|| vec![6; 11]);
                let mut out = vec![0x59, 0x04, self.eq_preset, 0x0b];
                out.extend_from_slice(&steps);
                Some(out)
            }
            // NCASM 0x19.
            (DATA_TYPE_MDR, [0x62, 0x19]) => Some(vec![0x63, 0x19, 0x00]),
            (DATA_TYPE_MDR, [0x66, 0x19]) => Some(vec![
                0x67,
                0x19,
                0x01,
                self.on_off,
                self.nc_asm_mode,
                self.voice_focus,
                self.ambient_level,
                self.auto_ambient,
                self.sensitivity,
            ]),
            (DATA_TYPE_MDR, [0x68, 0x19, 0x01, oo, md, vf, lvl, aa, sens]) => {
                self.on_off = *oo;
                self.nc_asm_mode = *md;
                self.voice_focus = *vf;
                self.ambient_level = *lvl;
                self.auto_ambient = *aa;
                self.sensitivity = *sens;
                Some(vec![0x69, 0x19, 0x01, *oo, *md, *vf, *lvl, *aa, *sens])
            }
            // NC/AMB button cycle 0x30.
            (DATA_TYPE_MDR, [0x62, 0x30]) => Some(vec![0x63, 0x30, 0x00]),
            (DATA_TYPE_MDR, [0x66, 0x30]) => Some(vec![0x67, 0x30, self.nc_amb_toggle]),
            (DATA_TYPE_MDR, [0x68, 0x30, val]) => {
                self.nc_amb_toggle = *val;
                Some(vec![0x69, 0x30, *val])
            }
            // Playback volumes.
            (DATA_TYPE_MDR, [0xa6, 0x20]) => Some(vec![0xa7, 0x20, self.music_volume]),
            (DATA_TYPE_MDR, [0xa6, 0x21]) => Some(vec![0xa7, 0x21, self.call_volume]),
            // General toggle slots 0xD1..=0xD3.
            (DATA_TYPE_MDR, [0xd0, 0xd1, _]) => Some(general_cap_reply(0xd1, b"SIDETONE_SETTING")),
            (DATA_TYPE_MDR, [0xd0, 0xd2, _]) => {
                Some(general_cap_reply(0xd2, b"MULTIPOINT_SETTING"))
            }
            (DATA_TYPE_MDR, [0xd0, 0xd3, _]) => {
                Some(general_cap_reply(0xd3, b"TOUCH_PANEL_SETTING"))
            }
            (DATA_TYPE_MDR, [0xd2, slot @ (0xd1..=0xd3)]) => Some(vec![0xd3, *slot, 0x00]),
            (DATA_TYPE_MDR, [0xd6, 0xd1]) => Some(vec![0xd7, 0xd1, 0x00, self.sidetone_off]),
            (DATA_TYPE_MDR, [0xd6, 0xd2]) => Some(vec![0xd7, 0xd2, 0x00, self.multipoint_off]),
            (DATA_TYPE_MDR, [0xd6, 0xd3]) => Some(vec![0xd7, 0xd3, 0x00, self.touch_panel_off]),
            (DATA_TYPE_MDR, [0xd8, 0xd1, 0x00, v]) => {
                self.sidetone_off = *v;
                Some(vec![0xd9, 0xd1, 0x00, *v])
            }
            (DATA_TYPE_MDR, [0xd8, 0xd2, 0x00, v]) => {
                self.multipoint_off = *v;
                Some(vec![0xd9, 0xd2, 0x00, *v])
            }
            (DATA_TYPE_MDR, [0xd8, 0xd3, 0x00, v]) => {
                self.touch_panel_off = *v;
                Some(vec![0xd9, 0xd3, 0x00, *v])
            }
            // Audio effects & connection mode.
            (DATA_TYPE_MDR, [0xe2, inq @ (0x01 | 0x04 | 0x05 | 0x09)]) => {
                Some(vec![0xe3, *inq, 0x00])
            }
            (DATA_TYPE_MDR, [0xe6, 0x01]) => Some(vec![0xe7, 0x01, self.upscaling]),
            (DATA_TYPE_MDR, [0xe8, 0x01, v]) => {
                self.upscaling = *v;
                Some(vec![0xe9, 0x01, *v])
            }
            (DATA_TYPE_MDR, [0xe6, 0x04]) => Some(vec![0xe7, 0x04, self.upmix_off]),
            (DATA_TYPE_MDR, [0xe8, 0x04, v]) => {
                self.upmix_off = *v;
                Some(vec![0xe9, 0x04, *v])
            }
            (DATA_TYPE_MDR, [0xe6, 0x05]) => Some(vec![0xe7, 0x05, self.connection_mode]),
            (DATA_TYPE_MDR, [0xe8, 0x05, v]) => {
                self.connection_mode = *v;
                Some(vec![0xe9, 0x05, *v])
            }
            (DATA_TYPE_MDR, [0xe6, 0x09]) => Some(vec![0xe7, 0x09, self.bgm_off, self.bgm_room]),
            (DATA_TYPE_MDR, [0xe8, 0x09, on, room]) => {
                self.bgm_off = *on;
                self.bgm_room = *room;
                Some(vec![0xe9, 0x09, *on, *room])
            }
            // System: wearing & Speak-to-Chat & head gesture.
            (DATA_TYPE_MDR, [0xf2, 0x01]) => Some(vec![0xf3, 0x01, 0x00]),
            (DATA_TYPE_MDR, [0xf6, 0x01]) => Some(vec![0xf7, 0x01, self.wear_off]),
            (DATA_TYPE_MDR, [0xf8, 0x01, v]) => {
                self.wear_off = *v;
                Some(vec![0xf9, 0x01, *v])
            }
            (DATA_TYPE_MDR, [0xf2, 0x0c]) => {
                Some(vec![0xf3, 0x0c, self.stc_off, self.stc_second_off])
            }
            (DATA_TYPE_MDR, [0xf4, 0x0c, a, b]) => {
                self.stc_off = *a;
                self.stc_second_off = *b;
                Some(vec![0xf5, 0x0c, *a, *b])
            }
            (DATA_TYPE_MDR, [0xf6, 0x0c]) => Some(vec![0xf7, 0x0c, self.stc_sens, self.stc_out]),
            (DATA_TYPE_MDR, [0xf8, 0x0c, s, o]) => {
                self.stc_sens = *s;
                self.stc_out = *o;
                Some(vec![0xf9, 0x0c, *s, *o])
            }
            (DATA_TYPE_MDR, [0xf2, 0x0f]) => Some(vec![0xf3, 0x0f, 0x00]),
            (DATA_TYPE_MDR, [0xf6, 0x0f]) => Some(vec![0xf7, 0x0f, self.head_gesture_off]),
            (DATA_TYPE_MDR, [0xf8, 0x0f, v]) => {
                self.head_gesture_off = *v;
                Some(vec![0xf9, 0x0f, *v])
            }
            // Table 2: Mic operation & Voice Guidance.
            (DATA_TYPE_MDR_NO2, [0xf0, 0x0b]) => Some(vec![0xf1, 0x0b, 0x01]),
            (DATA_TYPE_MDR_NO2, [0xf2, 0x0b]) => Some(vec![0xf3, 0x0b, 0x00]),
            (DATA_TYPE_MDR_NO2, [0xf6, 0x0b]) => {
                Some(vec![0xf7, 0x0b, self.mic_op_off, self.mic_rem_off])
            }
            (DATA_TYPE_MDR_NO2, [0xf8, 0x0b, op, rem]) => {
                self.mic_op_off = *op;
                self.mic_rem_off = *rem;
                Some(vec![0xf9, 0x0b, *op, *rem])
            }
            (DATA_TYPE_MDR_NO2, [0x40, 0x01]) => Some(vec![
                0x41, 0x01, 0x03, 0x00, 0x01, 0x00, 0x01, 0x08, 0x01, 0x02, 0x03, 0x04, 0x0a, 0x0b,
                0x0f, 0xf0,
            ]),
            (DATA_TYPE_MDR_NO2, [0x46, 0x01]) => Some(vec![0x47, 0x01, self.vg_off, self.vg_lang]),
            (DATA_TYPE_MDR_NO2, [0x48, 0x01, off, lang]) => {
                self.vg_off = *off;
                self.vg_lang = *lang;
                Some(vec![0x49, 0x01, *off, *lang])
            }
            (DATA_TYPE_MDR_NO2, [0x46, 0x20]) => Some(vec![0x47, 0x20, self.vg_volume]),
            (DATA_TYPE_MDR_NO2, [0x48, 0x20, vol]) => {
                self.vg_volume = *vol;
                Some(vec![0x49, 0x20, *vol])
            }
            _ => None,
        }
    }
}

fn push_len_str(buf: &mut Vec<u8>, text: &str) {
    buf.push(u8::try_from(text.len()).unwrap_or(0));
    buf.extend_from_slice(text.as_bytes());
}

fn len_prefixed_reply(cmd: u8, sub: u8, text: &str) -> Vec<u8> {
    let mut out = vec![cmd, sub];
    push_len_str(&mut out, text);
    out
}

fn general_cap_reply(slot: u8, key: &[u8]) -> Vec<u8> {
    let mut out = vec![0xd1, slot, 0x00, 0x01, u8::try_from(key.len()).unwrap_or(0)];
    out.extend_from_slice(key);
    out.push(0x00);
    out
}

/// In-memory [`RfcommConnector`] backed by the simulated WH-1000XM6 responder over `DuplexByteStream`.
#[derive(Clone)]
pub struct FixtureRfcommConnector {
    state: Arc<Mutex<SimState>>,
}

impl FixtureRfcommConnector {
    /// Construct a fixture connector initialized from `cfg`.
    #[must_use]
    pub fn new(cfg: &SonyFixtureConfig) -> Self {
        Self {
            state: Arc::new(Mutex::new(SimState::from_config(cfg))),
        }
    }
}

impl RfcommConnector for FixtureRfcommConnector {
    fn resolve_channel<'a>(
        &'a self,
        _address: &'a str,
        _service_uuid: &'a str,
    ) -> BoxFuture<'a, Result<u8, TransportError>> {
        Box::pin(async { Ok(open_audioctl_sony::SONY_RFCOMM_CHANNEL) })
    }

    fn connect<'a>(
        &'a self,
        _address: &'a str,
        _channel: u8,
    ) -> BoxFuture<'a, Result<Box<dyn ByteStream>, TransportError>> {
        let state = Arc::clone(&self.state);
        Box::pin(async move {
            let (client, server) = DuplexByteStream::pair(8192);
            let mut server_stream = server.into_inner();
            tokio::spawn(async move {
                let mut decoder = FrameDecoder::new();
                let mut server_seq = 0_u8;
                let mut buf = [0_u8; 1024];
                while let Ok(n) = server_stream.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    for frame in decoder.push(&buf[..n]) {
                        if frame.kind == DATA_TYPE_ACK {
                            continue;
                        }
                        let Ok(ack) = encode_frame(DATA_TYPE_ACK, 1 - frame.seq, &[]) else {
                            return;
                        };
                        if server_stream.write_all(&ack).await.is_err() {
                            return;
                        }
                        let resp = {
                            let Ok(mut guard) = state.lock() else {
                                return;
                            };
                            guard.handle(frame.kind, &frame.payload)
                        };
                        if let Some(payload) = resp {
                            let Ok(encoded) = encode_frame(frame.kind, server_seq, &payload) else {
                                return;
                            };
                            server_seq = 1 - server_seq;
                            if server_stream.write_all(&encoded).await.is_err() {
                                return;
                            }
                        }
                    }
                }
            });
            Ok(Box::new(client) as Box<dyn ByteStream>)
        })
    }
}

/// Offline [`HttpClient`] serving a synthetic Sony Automagic `info.xml` response without any network access.
#[derive(Debug, Clone)]
pub struct FixtureHttpClient {
    responses: Arc<HashMap<String, HttpResponse>>,
}

impl FixtureHttpClient {
    /// Construct an offline Automagic HTTP fixture matching `cfg`.
    #[must_use]
    pub fn from_config(cfg: &SonyFixtureConfig) -> Self {
        let ctx = SonyFirmwareContext {
            info: SonyDeviceInfo {
                model_name: "WH-1000XM6".to_owned(),
                fw_version: cfg.fw_version.clone(),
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
                serial_number: "0000001".to_owned(),
                battery_threshold: 20,
                battery_interrupt_threshold: 10,
                unique_id: "FIXTURE-XM6-01".to_owned(),
                auto_update: Some(true),
            },
            battery_percent: Some(cfg.battery_percent),
        };
        let xml = format!(
            r#"<InformationFile Version="1.0"><Information><ApplyConditions><ApplyCondition>
<Rules><Rule Type="System" Key="Model" Value="WH-1000XM6" Operator="Equal"/></Rules>
<Distributions><Distribution InstallType="binary" Version="{ver}" URI="https://info.update.sony.net/HP002/MDRID298400/fixture.bin" Size="4096"/></Distributions>
<Descriptions DefaultLang="English">
  <Description Lang="English">Improves Bluetooth connectivity and noise canceling stability.</Description>
  <Description Lang="Russian">Улучшена стабильность Bluetooth и шумоподавления.</Description>
</Descriptions>
</ApplyCondition></ApplyConditions></Information></InformationFile>"#,
            ver = cfg.latest_version
        );
        let body = format!("eaid:ENC0001\ndaid:HAS0001\n\n{xml}").into_bytes();
        let mut map = HashMap::new();
        map.insert(
            automagic_info_url(&ctx),
            HttpResponse {
                status: 200,
                headers: Vec::new(),
                body,
            },
        );
        Self {
            responses: Arc::new(map),
        }
    }
}

impl HttpClient for FixtureHttpClient {
    fn send<'a>(
        &'a self,
        request: &'a HttpRequest,
        cancel: Option<&'a AtomicBool>,
        on_progress: Option<HttpProgressCallback>,
    ) -> BoxFuture<'a, Result<HttpResponse, TransportError>> {
        Box::pin(async move {
            if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
                return Err(TransportError::Cancelled(
                    "fixture http request cancelled".to_owned(),
                ));
            }
            let resp = self.responses.get(&request.url).cloned().ok_or_else(|| {
                TransportError::NotFound(format!("no fixture for {}", request.url))
            })?;
            if let Some(cb) = on_progress {
                let len = resp.body.len() as u64;
                cb(len, Some(len));
            }
            Ok(resp)
        })
    }
}
