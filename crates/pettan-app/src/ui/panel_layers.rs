//! Rows of the layer section (spec 05 §7.4 レイヤー). Pure.

use super::panel::{ButtonId, ButtonSpec, PanelModel, Row, SliderId};
use super::widgets::SliderScale;

/// Opacity is shown as 0–100 (internal 0..=1).
pub const OPACITY: SliderScale = SliderScale {
    min: 0.0,
    max: 1.0,
    default: 1.0,
    step: 0.01,
    log: false,
    display_scale: 100.0,
    digits: 0,
};

pub fn rows(m: &PanelModel, out: &mut Vec<Row>) {
    if !m.has_doc {
        out.push(Row::Hint("画像を開くとレイヤーを編集できます"));
        return;
    }
    out.extend(m.layers.iter().cloned().map(Row::Layer));
    if let Some(s) = &m.selected {
        out.push(Row::Slider {
            id: SliderId::Opacity,
            label: "不透明度",
            scale: OPACITY,
            value: s.opacity as f64,
            extra: None,
        });
        out.push(Row::Blend {
            layer: s.id,
            mode: s.blend,
        });
    }
    out.push(Row::Buttons(vec![
        ButtonSpec {
            id: ButtonId::AddImageLayer,
            label: "画像を追加…",
            enabled: true,
        },
        ButtonSpec {
            id: ButtonId::AddAdjustmentLayer,
            label: "調整レイヤーを追加",
            enabled: true,
        },
        ButtonSpec {
            id: ButtonId::DeleteLayer,
            label: "削除",
            enabled: m.selected.is_some_and(|s| s.can_delete),
        },
    ]));
}
