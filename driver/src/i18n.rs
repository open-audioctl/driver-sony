//! Embedded Sony translation catalogs with English fallback.

use open_audioctl_contract::{ContractError, LocaleCatalog, ResolvedCatalog};
use open_audioctl_driver_runtime::FirmwareJobState;
pub use open_audioctl_driver_runtime::i18n::tr;
use open_audioctl_sony::protocol::controls::MicKeyType;
use open_audioctl_sony::protocol::power::ChargingState;

/// Build the Sony driver's embedded [`LocaleCatalog`].
///
/// # Errors
///
/// Returns [`serde_json::Error`] if a compiled-in JSON catalog is malformed.
pub fn load_catalog() -> Result<LocaleCatalog, serde_json::Error> {
    let mut catalog = LocaleCatalog::new();
    for (tag, json) in [
        ("en", include_str!("../../i18n/en.json")),
        ("ru", include_str!("../../i18n/ru.json")),
        ("zh-CN", include_str!("../../i18n/zh-CN.json")),
        ("zh-TW", include_str!("../../i18n/zh-TW.json")),
        ("ja", include_str!("../../i18n/ja.json")),
        ("ko", include_str!("../../i18n/ko.json")),
        ("ar", include_str!("../../i18n/ar.json")),
        ("es", include_str!("../../i18n/es.json")),
        ("fr", include_str!("../../i18n/fr.json")),
        ("de", include_str!("../../i18n/de.json")),
        ("pt", include_str!("../../i18n/pt.json")),
        ("it", include_str!("../../i18n/it.json")),
        ("tr", include_str!("../../i18n/tr.json")),
        ("pl", include_str!("../../i18n/pl.json")),
        ("uk", include_str!("../../i18n/uk.json")),
    ] {
        catalog.insert_json(tag, json)?;
    }
    Ok(catalog)
}

/// Localize a Sony EQ preset ID using the resolved catalog.
///
/// # Errors
///
/// Returns [`open_audioctl_contract::ContractErrorCode::InternalError`] if a required key is missing.
pub fn eq_preset_label<'a>(
    view: &ResolvedCatalog<'a>,
    preset_id: u8,
) -> Result<&'a str, ContractError> {
    let key = match preset_id {
        0x00 => "eq.preset.off",
        0x01 => "eq.preset.rock",
        0x02 => "eq.preset.pop",
        0x03 => "eq.preset.jazz",
        0x04 => "eq.preset.dance",
        0x05 => "eq.preset.edm",
        0x06 => "eq.preset.rnb",
        0x07 => "eq.preset.acoustic",
        0x10 => "eq.preset.bright",
        0x11 => "eq.preset.excited",
        0x12 => "eq.preset.mellow",
        0x13 => "eq.preset.relaxed",
        0x14 => "eq.preset.vocal",
        0x15 => "eq.preset.treble",
        0x16 => "eq.preset.bass",
        0x17 => "eq.preset.speech",
        0x20 => "eq.preset.gaming",
        0x21 => "eq.preset.fps1",
        0x22 => "eq.preset.fps2",
        0x23 => "eq.preset.fps3",
        0x30 => "eq.preset.heavy",
        0x31 => "eq.preset.clear",
        0x32 => "eq.preset.hard",
        0x33 => "eq.preset.soft",
        0xa0 => "eq.preset.custom",
        0xa1 => "eq.preset.custom1",
        0xa2 => "eq.preset.custom2",
        0xa3 => "eq.preset.custom3",
        0xa4 => "eq.preset.custom4",
        0xa5 => "eq.preset.custom5",
        _ => "eq.preset.unknown",
    };
    tr(view, key)
}

/// Localize Sony EQ restriction codes into a concise reason string.
///
/// # Errors
///
/// Returns [`open_audioctl_contract::ContractErrorCode::InternalError`] if a required key is missing.
pub fn eq_error_reason(view: &ResolvedCatalog<'_>, codes: &[u8]) -> Result<String, ContractError> {
    if codes.is_empty() {
        return Ok(tr(view, "reason.temp_unavailable")?.to_owned());
    }
    let mut parts = Vec::with_capacity(codes.len());
    for &code in codes {
        let key = match code {
            0x00 => "reason.during_call",
            0x01 => "reason.demo_mode",
            0x02 => "reason.listening_mode",
            _ => "reason.temp_unavailable",
        };
        parts.push(tr(view, key)?);
    }
    Ok(parts.join(", "))
}

/// Localize a Sony audio effect restriction byte.
///
/// # Errors
///
/// Returns [`open_audioctl_contract::ContractErrorCode::InternalError`] if a required key is missing.
pub fn audio_reason<'a>(
    view: &ResolvedCatalog<'a>,
    code: Option<u8>,
) -> Result<&'a str, ContractError> {
    let key = match code {
        Some(0x00) => "reason.during_call",
        Some(0x01) => "reason.demo_mode",
        Some(0x02 | 0x03) => "reason.le_audio",
        Some(0x08..=0x0a) => "reason.upmix_conflict",
        Some(0x0b) => "reason.listening_mode",
        _ => "reason.temp_unavailable",
    };
    tr(view, key)
}

/// Localize a Sony auto-power-off code.
///
/// # Errors
///
/// Returns [`open_audioctl_contract::ContractErrorCode::InternalError`] if a required key is missing.
pub fn auto_power_off_label<'a>(
    view: &ResolvedCatalog<'a>,
    code: u8,
) -> Result<&'a str, ContractError> {
    let key = match code {
        0x00 => "option.auto_power_off.5m",
        0x01 => "option.auto_power_off.30m",
        0x02 => "option.auto_power_off.60m",
        0x03 => "option.auto_power_off.180m",
        0x04 => "option.auto_power_off.15m",
        0x10 => "option.auto_power_off.wear",
        0x11 => "option.auto_power_off.off",
        _ => "option.auto_power_off.unknown",
    };
    tr(view, key)
}

/// Localize a Sony [`ChargingState`].
///
/// # Errors
///
/// Returns [`open_audioctl_contract::ContractErrorCode::InternalError`] if a required key is missing.
pub fn charging_label<'a>(
    view: &ResolvedCatalog<'a>,
    state: ChargingState,
) -> Result<&'a str, ContractError> {
    let key = match state {
        ChargingState::NotCharging => "battery.state.not_charging",
        ChargingState::Charging => "battery.state.charging",
        ChargingState::Charged => "battery.state.charged",
        ChargingState::Unknown => "battery.state.unknown",
    };
    tr(view, key)
}

/// Localize a Sony [`MicKeyType`] operation label.
///
/// # Errors
///
/// Returns [`open_audioctl_contract::ContractErrorCode::InternalError`] if a required key is missing.
pub fn mic_operation_label<'a>(
    view: &ResolvedCatalog<'a>,
    key_type: MicKeyType,
) -> Result<&'a str, ContractError> {
    let key = match key_type {
        MicKeyType::TouchSensor => "control.mic_op.touch",
        MicKeyType::Button => "control.mic_op.button",
        MicKeyType::FaceTap => "control.mic_op.facetap",
    };
    tr(view, key)
}

/// Localize `(stage_title, step_text)` for a [`FirmwareJobState`].
///
/// # Errors
///
/// Returns [`open_audioctl_contract::ContractErrorCode::InternalError`] if a required key is missing.
pub fn firmware_stage_labels<'a>(
    view: &ResolvedCatalog<'a>,
    state: FirmwareJobState,
) -> Result<(&'a str, &'a str), ContractError> {
    let prefix = state.as_str();
    let title_key = format!("stage.{prefix}.title");
    let step_key = format!("stage.{prefix}.step");
    Ok((tr(view, &title_key)?, tr(view, &step_key)?))
}

/// Localize a stored firmware failure key (`"fw.error.*"`) using the resolved catalog.
///
/// Never exposes raw OS or transport error text to clients.
///
/// # Errors
///
/// Returns [`open_audioctl_contract::ContractErrorCode::InternalError`] if a required translation key is missing.
pub fn firmware_error_message(
    view: &ResolvedCatalog<'_>,
    error_key: Option<&str>,
) -> Result<String, ContractError> {
    let key = error_key
        .filter(|k| {
            matches!(
                *k,
                "fw.error.local_file"
                    | "fw.error.download"
                    | "fw.error.transport"
                    | "fw.error.battery_low"
                    | "fw.error.cancelled"
                    | "fw.error.verify"
                    | "fw.error.up_to_date"
                    | "fw.error.generic"
            )
        })
        .unwrap_or("fw.error.generic");
    Ok(tr(view, key)?.to_owned())
}

#[cfg(test)]
mod tests {
    use open_audioctl_contract::Locale;

    use super::*;

    #[test]
    fn embedded_catalogs_pass_strict_completeness_check() {
        let catalog = load_catalog().expect("embedded catalogs must parse");
        catalog
            .validate_completeness()
            .expect("all catalogs must contain exact non-empty matching keys");
        assert_eq!(
            catalog.locales(),
            [
                "ar", "de", "en", "es", "fr", "it", "ja", "ko", "pl", "pt", "ru", "tr", "uk", "zh-CN",
                "zh-TW",
            ]
        );
    }

    #[test]
    fn posix_locales_resolve_localized_noise_control_titles() {
        let catalog = load_catalog().expect("embedded catalogs must parse");
        for (locale, tag, title) in [
            ("ru_RU.UTF-8", "ru", "Шумоподавление"),
            ("zh_CN.UTF-8", "zh-CN", "噪声控制"),
            ("zh_TW.UTF-8", "zh-TW", "噪音控制"),
            ("ja_JP.UTF-8", "ja", "ノイズコントロール"),
            ("ko_KR.UTF-8", "ko", "소음 제어"),
            ("ar_SA.UTF-8", "ar", "التحكم في الضوضاء"),
            ("zz_ZZ", "en", "Noise Control"),
        ] {
            let view = catalog.for_locale(&Locale::parse(locale));
            assert_eq!(view.locale_tag(), tag, "locale {locale}");
            assert_eq!(
                tr(&view, "section.noise.title").expect("noise control title"),
                title,
                "locale {locale}"
            );
        }
    }
}
