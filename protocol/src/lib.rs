//! OS-agnostic Sony MDR v2 and Airoha FOTA protocol library (`open-audioctl-sony`).
//!
//! This crate contains pure framing, model matching, offline dry-run payload builders,
//! MDR v2 feature modules, Sony Automagic metadata decryption/evaluation, and Single-device
//! Airoha FOTA orchestration layered exclusively over [`open_audioctl_transport`] traits.
//! It has zero Linux, `tokio` runtime, `bluer`, `hidapi`, `zbus`, or `reqwest` dependencies.

pub mod error;
pub mod firmware;
pub mod models;
pub mod protocol;

pub use error::SonyError;
pub use firmware::{
    MAX_FIRMWARE_IMAGE_BYTES, SonyUpdateCheck, check_sony_update, compare_versions,
    download_and_verify_sony_image, is_newer_version, parse_version_tuple, run_sony_spp_fota,
    verify_local_sony_image, wait_for_reboot,
};
pub use models::wh1000xm6::{
    LegacyAncMode, SONY_AIROHA_FOTA_UUID, SONY_MDR_V1_UUID, SONY_MDR_V2_UUID, SONY_RFCOMM_CHANNEL,
    ncasm_legacy_get_status_payload, ncasm_legacy_set_param_payload,
};
pub use models::{
    MODELS, ModeCommand, ModeDryRun, ModelSpec, dry_run_mode, find_model, match_discovered,
};
pub use protocol::session::{
    DATA_TYPE_ACK, DATA_TYPE_MDR, DATA_TYPE_MDR_NO2, DATA_TYPE_SHOT_MDR, DATA_TYPE_SHOT_MDR_NO2,
    DecodedFrame, EBUSY_RETRY_DELAY, FRAME_END, FRAME_ESC, FRAME_START, FrameDecoder,
    OPERATION_TIMEOUT, Request, Session, SupportTables, connect_rfcomm_with_retry, encode_frame,
    parse_support_functions,
};
