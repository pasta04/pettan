//! Rows of the adjustment section (spec 05 §7.4 調整). Pure.

use super::panel::{ButtonId, ButtonSpec, ChoiceId, PanelModel, Row, SliderId};
use super::widgets::SliderScale;
use pettan_core::model::{Adjustments, BinarizeMethod};
use pettan_core::params::{self, ParamValue, BINARIZE_METHODS};

/// Groups and their sliders, in the order of spec 05 §7.4.
pub const GROUPS: &[(&str, &[(&str, &str)])] = &[
    (
        "光",
        &[
            ("exposure", "露出"),
            ("brightness", "明るさ"),
            ("contrast", "コントラスト"),
            ("highlights", "ハイライト"),
            ("shadows", "シャドウ"),
        ],
    ),
    (
        "レベル",
        &[
            ("black_point", "黒点"),
            ("white_point", "白点"),
            ("gamma", "ガンマ"),
        ],
    ),
    (
        "色",
        &[
            ("temperature", "色温度"),
            ("tint", "色かぶり補正"),
            ("saturation", "彩度"),
            ("vibrance", "自然な彩度"),
            ("hue", "色相"),
        ],
    ),
    (
        "ディテール",
        &[("sharpen", "シャープ"), ("denoise", "ノイズ除去")],
    ),
];

pub const METHOD_LABELS: &[&str] = &["固定", "局所"];

/// The slider scale of a numeric parameter of the table (spec 01 §6.1).
pub fn param_scale(name: &str) -> SliderScale {
    SliderScale::from_param(params::spec(name).expect("a parameter of the table"))
}

pub fn number(a: &Adjustments, name: &str) -> f64 {
    match params::get(a, name) {
        Ok(ParamValue::Number(v)) => v as f64,
        _ => 0.0,
    }
}

pub fn flag(a: &Adjustments, name: &str) -> bool {
    matches!(params::get(a, name), Ok(ParamValue::Bool(true)))
}

fn slider(a: &Adjustments, name: &'static str, label: &'static str) -> Row {
    Row::Slider {
        id: SliderId::Param(name),
        label,
        scale: param_scale(name),
        value: number(a, name),
        extra: None,
    }
}

pub fn rows(m: &PanelModel, out: &mut Vec<Row>) {
    let Some(a) = &m.adjust else {
        out.push(Row::Hint("画像を開くと調整できます"));
        return;
    };
    out.push(Row::Buttons(vec![
        ButtonSpec {
            id: ButtonId::AutoLevels,
            label: "自動レベル",
            enabled: true,
        },
        ButtonSpec {
            id: ButtonId::AutoWhiteBalance,
            label: "自動 WB",
            enabled: true,
        },
        ButtonSpec {
            id: ButtonId::ResetAll,
            label: "すべてリセット",
            enabled: !a.is_identity(),
        },
    ]));
    for (group, sliders) in GROUPS {
        out.push(Row::Group(group));
        for (name, label) in sliders.iter() {
            out.push(slider(a, name, label));
        }
    }
    out.push(Row::Group("その他"));
    for (param, label) in [("grayscale", "グレースケール"), ("invert", "階調反転")] {
        out.push(Row::Check {
            param,
            label,
            on: flag(a, param),
        });
    }
    out.push(Row::Group("2 値化"));
    out.push(Row::Check {
        param: "binarize.enabled",
        label: "有効",
        on: a.binarize.enabled,
    });
    debug_assert_eq!(BINARIZE_METHODS.len(), METHOD_LABELS.len());
    let adaptive = a.binarize.method == BinarizeMethod::Adaptive;
    out.push(Row::Choice {
        id: ChoiceId::BinarizeMethod,
        label: "方式",
        options: METHOD_LABELS,
        selected: usize::from(adaptive),
    });
    out.push(Row::Slider {
        id: SliderId::Param("binarize.threshold"),
        label: "しきい値",
        scale: param_scale("binarize.threshold"),
        value: a.binarize.threshold as f64,
        extra: Some(ButtonSpec {
            id: ButtonId::AutoThreshold,
            label: "自動",
            enabled: true,
        }),
    });
    if adaptive {
        out.push(slider(a, "binarize.radius", "半径"));
        out.push(slider(a, "binarize.offset", "オフセット"));
    }
    out.push(slider(a, "binarize.softness", "なめらかさ"));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sliders(rows: &[Row]) -> Vec<&'static str> {
        rows.iter()
            .filter_map(|r| match r {
                Row::Slider {
                    id: SliderId::Param(n),
                    ..
                } => Some(*n),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn every_numeric_parameter_has_a_slider() {
        let mut a = Adjustments::default();
        a.binarize.method = BinarizeMethod::Adaptive;
        a.contrast = 20.0;
        let m = PanelModel {
            adjust: Some(a),
            ..PanelModel::default()
        };
        let mut rows = Vec::new();
        super::rows(&m, &mut rows);
        let names = sliders(&rows);
        for p in params::PARAMS {
            if matches!(p.kind, params::ParamKind::Number) {
                assert!(names.contains(&p.name), "{} has no slider", p.name);
            }
        }
        assert!(rows.iter().any(|r| matches!(
            r,
            Row::Slider { id: SliderId::Param("contrast"), value, .. } if *value == 20.0
        )));
    }

    #[test]
    fn fixed_method_hides_radius_and_offset() {
        let m = PanelModel {
            adjust: Some(Adjustments::default()),
            ..PanelModel::default()
        };
        let mut rows = Vec::new();
        super::rows(&m, &mut rows);
        assert!(!sliders(&rows).contains(&"binarize.radius"));
        // Nothing to reset yet.
        assert!(matches!(&rows[0], Row::Buttons(b) if !b[2].enabled));
    }
}
