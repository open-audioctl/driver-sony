//! Equalizer (`eqPreset` + 10-band `eqCurve` + Clear Bass) snapshot builder.

use open_audioctl_contract::{
    ChoiceOption, ChoicePresentation, ContractError, Control, ControlGroup, ControlPayload,
    CurveBand, CurveExtraSlider, ResolvedCatalog, SectionSnapshot,
};
use open_audioctl_sony::protocol::eqebb::{EqState, is_editable_slot, preset_key};

use crate::i18n;

/// Build the `"eq"` [`SectionSnapshot`] (preset `Choice` + 10-band `Curve` + optional `Clear Bass`).
///
/// # Errors
///
/// Returns [`ContractError`] if a translation key is missing.
#[expect(
    clippy::too_many_lines,
    reason = "builds preset choice, 10-band frequency curve, and Clear Bass extra slider"
)]
pub fn build_eq_section(
    device_id: &str,
    eq: Option<&EqState>,
    view: &ResolvedCatalog<'_>,
) -> Result<SectionSnapshot, ContractError> {
    let mut snap = SectionSnapshot::v1(view.locale_tag(), device_id, "eq");
    let Some(state) = eq else {
        return Ok(snap);
    };

    let writable = state.status.enabled;
    let disabled_reason = (!writable)
        .then(|| i18n::eq_error_reason(view, &state.status.error_codes))
        .transpose()?;

    let mut preset_options = Vec::with_capacity(state.capability.presets.len());
    for &id in &state.capability.presets {
        preset_options.push(ChoiceOption {
            value: preset_key(id),
            label: i18n::eq_preset_label(view, id)?.to_owned(),
            hint: None,
            icon: None,
            confirm: None,
        });
    }

    let half = state.half_range();
    let unit_db = i18n::tr(view, "unit.db")?;
    let hertz_label = i18n::tr(view, "unit.hz")?;
    let kilohertz_label = i18n::tr(view, "unit.khz")?;

    let gains = state.band_gains();
    let bands: Vec<CurveBand> = gains
        .iter()
        .enumerate()
        .map(|(idx, &gain)| {
            let hz = state
                .band_info
                .hz
                .get(idx)
                .copied()
                .unwrap_or_else(|| u32::try_from(idx + 1).unwrap_or(1));
            let short_label = if hz >= 1_000 && hz % 1_000 == 0 {
                format!("{}k", hz / 1_000)
            } else {
                hz.to_string()
            };
            let full_label = if hz >= 1_000 && hz % 1_000 == 0 {
                format!("{} {kilohertz_label}", hz / 1_000)
            } else {
                format!("{hz} {hertz_label}")
            };
            CurveBand {
                id: hz.to_string(),
                short_label,
                full_label,
                value: gain.clamp(-half, half),
            }
        })
        .collect();

    let extra_sliders = state.clear_bass_gain().map(|cb| {
        vec![CurveExtraSlider {
            id: "clear_bass".to_owned(),
            label: i18n::tr(view, "control.eq_curve.clear_bass")
                .unwrap_or("Clear Bass")
                .to_owned(),
            value: cb.clamp(-half, half),
            min: -half,
            max: half,
            step: 1,
            unit: Some(unit_db.to_owned()),
        }]
    });

    let curve_writable = writable && is_editable_slot(state.param.preset_id);
    let curve_reason = if !writable {
        disabled_reason.clone()
    } else if !is_editable_slot(state.param.preset_id) {
        Some(i18n::tr(view, "control.eq_curve.select_custom")?.to_owned())
    } else {
        None
    };

    let mut controls = vec![Control {
        id: "eqPreset".to_owned(),
        label: i18n::tr(view, "control.eq_preset.label")?.to_owned(),
        hint: None,
        writable,
        disabled_reason,
        confirm: None,
        expects_reconnect: None,
        payload: ControlPayload::Choice {
            value: preset_key(state.param.preset_id),
            presentation: ChoicePresentation::Dropdown,
            options: preset_options,
        },
    }];

    if bands.len() >= 2 {
        controls.push(Control {
            id: "eqCurve".to_owned(),
            label: i18n::tr(view, "control.eq_curve.label")?.to_owned(),
            hint: None,
            writable: curve_writable,
            disabled_reason: curve_reason,
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Curve {
                revision: state.revision(),
                bands,
                min: -half,
                max: half,
                step: 1,
                unit: unit_db.to_owned(),
                extra_sliders,
                apply_label: i18n::tr(view, "control.eq_curve.apply")?.to_owned(),
                cancel_label: i18n::tr(view, "control.eq_curve.cancel")?.to_owned(),
            },
        });
    }

    snap.groups.push(ControlGroup {
        id: "equalizer".to_owned(),
        title: Some(i18n::tr(view, "group.equalizer.title")?.to_owned()),
        controls,
    });
    Ok(snap)
}
