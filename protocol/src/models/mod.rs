//! Supported Sony headphone models and offline dry-run helpers.

pub mod wh1000xm6;

use open_audioctl_contract::{DeviceKind, DiscoveredDevice};
use serde::Serialize;

use crate::error::SonyError;
use crate::protocol::ncasm::hex;

/// Static metadata describing one supported Sony model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelSpec {
    /// Canonical lowercase vendor slug (`"sony"`).
    pub vendor: &'static str,
    /// Canonical lowercase model slug (`"wh-1000xm6"`).
    pub slug: &'static str,
    /// Human-readable model display name.
    pub display_name: &'static str,
    /// Device form-factor category.
    pub kind: DeviceKind,
    /// Freedesktop theme icon name.
    pub theme_icon: &'static str,
    /// Allowlisted local asset identifier (`"sony/wh-1000xm6"`).
    pub asset_id: &'static str,
    /// Accepted CLI model aliases.
    pub aliases: &'static [&'static str],
    /// Declared transport protocol tags.
    pub transports: &'static [&'static str],
    /// Supported noise-control mode names for offline dry-run.
    pub dry_run_modes: &'static [&'static str],
    /// RFCOMM channel used for live Sony MDR sessions.
    pub rfcomm_channel: u8,
}

/// Requested noise-control mode for offline dry-run or live commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModeCommand {
    /// Active noise cancellation.
    Anc,
    /// Ambient sound passthrough at level `1..=20`.
    Ambient {
        /// Requested ambient sound level (`1..=20`).
        level: u8,
    },
    /// Noise control disabled.
    Off,
}

/// Offline dry-run payload output (`safe_to_write` is always `false`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModeDryRun {
    /// Vendor slug (`"sony"`).
    pub vendor: &'static str,
    /// Model slug (`"wh-1000xm6"`).
    pub model: &'static str,
    /// Inner payload protocol identifier.
    pub protocol: &'static str,
    /// Mode name (`"anc"`, `"ambient"`, `"off"`).
    pub mode: &'static str,
    /// Space-separated lowercase hex payload string.
    pub payload_hex: String,
    /// Raw payload bytes.
    pub payload_bytes: Vec<u8>,
    /// Always `false` for static legacy `0x17` dry-run payloads.
    pub safe_to_write: bool,
    /// Safety note explaining legacy `0x17` vs live `0x19` separation.
    pub note: &'static str,
}

impl ModeDryRun {
    pub(crate) fn new(
        spec: &'static ModelSpec,
        protocol: &'static str,
        mode: &'static str,
        payload: Vec<u8>,
        note: &'static str,
    ) -> Self {
        Self {
            vendor: spec.vendor,
            model: spec.slug,
            protocol,
            mode,
            payload_hex: hex(&payload),
            payload_bytes: payload,
            safe_to_write: false,
            note,
        }
    }
}

/// All Sony models supported by `open-audioctl-sony`.
pub const MODELS: &[ModelSpec] = &[wh1000xm6::MODEL];

/// Look up a supported Sony model by slug or alias (case-insensitive).
#[must_use]
pub fn find_model(query: &str) -> Option<&'static ModelSpec> {
    let trimmed = query.trim();
    MODELS.iter().find(|spec| {
        spec.slug.eq_ignore_ascii_case(trimmed)
            || spec
                .aliases
                .iter()
                .any(|alias| alias.eq_ignore_ascii_case(trimmed))
    })
}

/// Match a host-discovered device against all supported Sony models without performing I/O.
#[must_use]
pub fn match_discovered(candidate: &DiscoveredDevice) -> Option<&'static ModelSpec> {
    if wh1000xm6::matches_device(candidate) {
        return Some(&wh1000xm6::MODEL);
    }
    None
}

/// Build an offline dry-run payload for `model` (defaults to `"wh-1000xm6"` when `None`).
///
/// Always validates model and ambient level (`1..=20`) before returning, and always sets
/// `safe_to_write = false`.
///
/// # Errors
///
/// Returns [`SonyError::InvalidArgs`] if the model is unknown or the ambient level is out of range.
pub fn dry_run_mode(model: Option<&str>, command: ModeCommand) -> Result<ModeDryRun, SonyError> {
    let spec = match model {
        Some(name) => find_model(name)
            .ok_or_else(|| SonyError::InvalidArgs(format!("unsupported sony model: {name}")))?,
        None => &wh1000xm6::MODEL,
    };
    match spec.slug {
        "wh-1000xm6" => wh1000xm6::dry_run(command),
        other => Err(SonyError::InvalidArgs(format!(
            "unsupported sony model: {other}"
        ))),
    }
}
