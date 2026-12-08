//! Rows of the export section (spec 05 §7.4 書き出し). Pure.

use super::actions::ExportFormat;
use super::panel::{ButtonId, ButtonSpec, ChoiceId, PanelModel, Row, SliderId};
use super::widgets::SliderScale;

/// JPEG quality 1–100, default 92 (spec 01 §9.1 `export.quality`).
pub const QUALITY: SliderScale = SliderScale {
    min: 1.0,
    max: 100.0,
    default: 92.0,
    step: 1.0,
    log: false,
    display_scale: 1.0,
    digits: 0,
};

pub fn rows(m: &PanelModel, out: &mut Vec<Row>) {
    out.push(Row::Choice {
        id: ChoiceId::ExportFormat,
        label: "形式",
        options: ExportFormat::LABELS,
        selected: m.export.format.index(),
    });
    if m.export.format == ExportFormat::Jpeg {
        out.push(Row::Slider {
            id: SliderId::Quality,
            label: "品質",
            scale: QUALITY,
            value: m.export.quality as f64,
            extra: None,
        });
    }
    out.push(Row::Buttons(vec![
        ButtonSpec {
            id: ButtonId::Export,
            label: "書き出し…",
            enabled: m.has_doc,
        },
        ButtonSpec {
            id: ButtonId::QuickExport,
            label: "クイック書き出し",
            enabled: m.has_doc,
        },
    ]));
}
