//! The right panel: collapsible sections of rows, vertical scrolling, hit-testing and
//! drawing (spec 05 §7.4). Pure. The rows of each section come from `panel_adjust`,
//! `panel_layers` and `panel_export`.

use super::actions::ExportFormat;
use super::widgets::{self, SliderScale, TextEdit};
use super::{panel_adjust, panel_export, panel_layers, text_style, theme, Painter, Scale, TextAlign};
use pettan_core::geom::{Point, Rect};
use pettan_core::model::{Adjustments, BlendMode, LayerId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Section {
    Adjust,
    Layers,
    Export,
}

impl Section {
    pub const ALL: [Section; 3] = [Section::Adjust, Section::Layers, Section::Export];

    pub fn index(self) -> usize {
        match self {
            Section::Adjust => 0,
            Section::Layers => 1,
            Section::Export => 2,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Section::Adjust => "調整",
            Section::Layers => "レイヤー",
            Section::Export => "書き出し",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SliderId {
    /// An adjustment parameter of the selected layer (spec 01 §6.1 name).
    Param(&'static str),
    /// Opacity of the selected layer, shown as 0–100.
    Opacity,
    /// JPEG quality of the export panel.
    Quality,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChoiceId {
    BinarizeMethod,
    ExportFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonId {
    AutoLevels,
    AutoWhiteBalance,
    ResetAll,
    AutoThreshold,
    AddImageLayer,
    AddAdjustmentLayer,
    DeleteLayer,
    Export,
    QuickExport,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ButtonSpec {
    pub id: ButtonId,
    pub label: &'static str,
    pub enabled: bool,
}

/// One layer in the list (top first).
#[derive(Debug, Clone, PartialEq)]
pub struct LayerItem {
    pub id: LayerId,
    pub name: String,
    pub image: bool,
    pub visible: bool,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Row {
    Header {
        section: Section,
        open: bool,
    },
    /// Sub-heading inside the adjustment section.
    Group(&'static str),
    Buttons(Vec<ButtonSpec>),
    Slider {
        id: SliderId,
        label: &'static str,
        scale: SliderScale,
        value: f64,
        /// A small button inside the label area ("しきい値 [自動]").
        extra: Option<ButtonSpec>,
    },
    /// A check box; `param` is the adjustment parameter name.
    Check {
        param: &'static str,
        label: &'static str,
        on: bool,
    },
    Choice {
        id: ChoiceId,
        label: &'static str,
        options: &'static [&'static str],
        selected: usize,
    },
    Layer(LayerItem),
    Blend {
        layer: LayerId,
        mode: BlendMode,
    },
    /// Weak explanatory text.
    Hint(&'static str),
}

impl Row {
    pub fn height_dip(&self) -> f64 {
        match self {
            Row::Header { .. } => theme::SECTION_HEADER_HEIGHT,
            Row::Group(_) => theme::GROUP_HEIGHT,
            Row::Buttons(_) => theme::BUTTON_HEIGHT + 8.0,
            Row::Slider { .. } | Row::Check { .. } | Row::Hint(_) => theme::ROW_HEIGHT,
            Row::Choice { .. } | Row::Blend { .. } => theme::ROW_HEIGHT + 4.0,
            Row::Layer(_) => theme::LAYER_ROW_HEIGHT,
        }
    }
}

/// Export settings of the panel, kept until the app exits (spec 05 §7.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExportSettings {
    pub format: ExportFormat,
    pub quality: u32,
}

impl Default for ExportSettings {
    fn default() -> Self {
        ExportSettings {
            format: ExportFormat::Jpeg,
            quality: 92,
        }
    }
}

/// The selected layer's properties shown below the list.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SelectedLayer {
    pub id: LayerId,
    pub opacity: f32,
    pub blend: BlendMode,
    pub can_delete: bool,
}

/// What is being typed into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditTarget {
    Slider(SliderId),
    LayerName(LayerId),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Editing {
    pub target: EditTarget,
    pub edit: TextEdit,
}

/// Everything the panel shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PanelModel {
    /// Indexed by [`Section::index`].
    pub open: [bool; 3],
    pub has_doc: bool,
    /// Adjustments of the selected layer.
    pub adjust: Option<Adjustments>,
    pub layers: Vec<LayerItem>,
    pub selected: Option<SelectedLayer>,
    pub export: ExportSettings,
    pub scroll: f64,
    pub hover: Option<PanelHit>,
    pub editing: Option<Editing>,
    /// While reordering layers: insertion position in list rows (0 = above the top row).
    pub layer_drop: Option<usize>,
}

impl PanelModel {
    pub fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for s in Section::ALL {
            let open = self.open[s.index()];
            rows.push(Row::Header { section: s, open });
            if !open {
                continue;
            }
            match s {
                Section::Adjust => panel_adjust::rows(self, &mut rows),
                Section::Layers => panel_layers::rows(self, &mut rows),
                Section::Export => panel_export::rows(self, &mut rows),
            }
        }
        rows
    }
}

/// What is under the pointer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PanelHit {
    Header(Section),
    Button(ButtonId),
    SliderTrack(SliderId),
    SliderField(SliderId),
    Check(&'static str),
    Choice(ChoiceId, usize),
    Blend(LayerId),
    LayerVisible(LayerId),
    LayerName(LayerId),
    Scrollbar,
}

/// A row as laid out: its rectangle and its clickable parts.
#[derive(Debug, Clone, PartialEq)]
pub struct RowGeom {
    pub rect: Rect,
    pub parts: Vec<(Rect, PanelHit)>,
}

/// The panel as last drawn. Input is hit-tested against it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PanelGeom {
    /// The visible area inside the border.
    pub area: Rect,
    pub rows: Vec<RowGeom>,
    /// Height of all rows.
    pub content: f64,
    /// Scroll after clamping.
    pub scroll: f64,
    pub thumb: Option<Rect>,
}

impl PanelGeom {
    pub fn max_scroll(&self) -> f64 {
        (self.content - self.area.height).max(0.0)
    }

    pub fn hit(&self, p: Point) -> Option<PanelHit> {
        if !self.area.contains(p) {
            return None;
        }
        if let Some(t) = self.thumb {
            let slop = Rect::new(t.x - 4.0, t.y, t.width + 8.0, t.height);
            if slop.contains(p) {
                return Some(PanelHit::Scrollbar);
            }
        }
        let row = self.rows.iter().find(|r| r.rect.contains(p))?;
        row.parts.iter().find(|(r, _)| r.contains(p)).map(|&(_, h)| h)
    }

    /// The bar of a slider (where the knob travels), for drags.
    pub fn slider_track(&self, id: SliderId, scale: Scale) -> Option<Rect> {
        self.rows.iter().find_map(|r| {
            r.parts.iter().find_map(|&(rect, h)| match h {
                PanelHit::SliderTrack(s) if s == id => {
                    let inset = (scale.px(theme::SLIDER_KNOB) / 2.0).round();
                    Some(Rect::new(
                        rect.x + inset,
                        rect.y,
                        (rect.width - 2.0 * inset).max(0.0),
                        rect.height,
                    ))
                }
                _ => None,
            })
        })
    }

    /// Rectangles of the layer rows, top first.
    pub fn layer_rows(&self) -> Vec<(LayerId, Rect)> {
        self.rows
            .iter()
            .filter_map(|r| {
                r.parts.iter().find_map(|&(_, h)| match h {
                    PanelHit::LayerName(id) => Some((id, r.rect)),
                    _ => None,
                })
            })
            .collect()
    }

    /// Where a dragged layer would be inserted for pointer height `y`: 0 = above the top
    /// row, `n` = below the bottom one.
    pub fn layer_drop(&self, y: f64) -> Option<usize> {
        let rows = self.layer_rows();
        if rows.is_empty() {
            return None;
        }
        Some(rows.iter().filter(|(_, r)| y > r.y + r.height / 2.0).count())
    }

    /// The thumb position that shows `scroll`, and the inverse, for dragging the thumb.
    pub fn scroll_for_thumb_delta(&self, start_scroll: f64, dy: f64) -> f64 {
        let Some(t) = self.thumb else { return 0.0 };
        let travel = (self.area.height - t.height).max(1.0);
        (start_scroll + dy / travel * self.max_scroll()).clamp(0.0, self.max_scroll())
    }
}

/// Lays out `rows` in the panel rectangle `panel` (including its left border), scrolled by
/// `scroll` (clamped). `measure` gives the width of a label in pixels.
pub fn layout_panel(
    panel: Rect,
    rows: &[Row],
    scroll: f64,
    scale: Scale,
    measure: &mut dyn FnMut(&str) -> f64,
) -> PanelGeom {
    let bw = scale.line(theme::BORDER_WIDTH);
    let area = Rect::new(panel.x + bw, panel.y, (panel.width - bw).max(0.0), panel.height);
    let heights: Vec<f64> = rows.iter().map(|r| scale.px(r.height_dip())).collect();
    let content: f64 = heights.iter().sum();
    let max_scroll = (content - area.height).max(0.0);
    let scroll = scroll.clamp(0.0, max_scroll);
    let pad = scale.px(theme::PANEL_PADDING);
    let cx = area.x + pad;
    let cw = (area.width - 2.0 * pad).max(0.0);
    let mut y = area.y - scroll;
    let mut out = Vec::with_capacity(rows.len());
    for (row, h) in rows.iter().zip(heights) {
        let rect = Rect::new(area.x, y, area.width, h);
        let content_r = Rect::new(cx, y, cw, h);
        let parts = row_parts(row, rect, content_r, scale, measure);
        out.push(RowGeom { rect, parts });
        y += h;
    }
    let thumb = (max_scroll > 0.0 && area.height > 0.0).then(|| {
        let w = scale.px(theme::SCROLLBAR_WIDTH);
        let th = (area.height * area.height / content)
            .max(scale.px(24.0))
            .min(area.height);
        let ty = area.y + (area.height - th) * scroll / max_scroll;
        Rect::new(area.right() - w - scale.px(2.0), ty, w, th)
    });
    PanelGeom {
        area,
        rows: out,
        content,
        scroll,
        thumb,
    }
}

fn centered(r: Rect, h: f64) -> Rect {
    let h = h.min(r.height);
    Rect::new(r.x, (r.y + (r.height - h) / 2.0).round(), r.width, h)
}

fn button_rects(c: Rect, labels: &[&str], scale: Scale, measure: &mut dyn FnMut(&str) -> f64) -> Vec<Rect> {
    let pad = scale.px(theme::BUTTON_TEXT_PADDING);
    let gap = scale.px(theme::BUTTON_GAP);
    let natural: Vec<f64> = labels.iter().map(|l| measure(l).ceil() + 2.0 * pad).collect();
    let widths = widgets::split_widths(c.width, &natural, gap);
    widgets::row_rects(centered(c, scale.px(theme::BUTTON_HEIGHT)), &widths, gap)
}

/// The label part and the rest of a labelled row.
fn label_split(c: Rect, scale: Scale) -> (Rect, Rect) {
    let lw = scale.px(theme::SLIDER_LABEL_WIDTH).min(c.width);
    (
        Rect::new(c.x, c.y, lw, c.height),
        Rect::new(c.x + lw, c.y, (c.width - lw).max(0.0), c.height),
    )
}

/// The small button inside a slider's label area.
pub fn extra_button_rect(label: Rect, text_width: f64, scale: Scale) -> Rect {
    let w = (text_width.ceil() + 2.0 * scale.px(theme::FIELD_PADDING)).min(label.width / 2.0);
    let h = scale.px(theme::FIELD_HEIGHT).min(label.height);
    let r = Rect::new(label.right() - w - scale.px(4.0), label.y, w, label.height);
    centered(r, h)
}

pub fn layer_parts(row: Rect, content: Rect, scale: Scale) -> (Rect, Rect, Rect) {
    let check = widgets::check_box_rect(content, scale);
    let icon_s = scale.px(16.0).min(row.height);
    let icon = Rect::new(
        check.right() + scale.px(8.0),
        (row.y + (row.height - icon_s) / 2.0).round(),
        icon_s,
        icon_s,
    );
    let nx = icon.right() + scale.px(8.0);
    let name = Rect::new(nx, row.y, (content.right() - nx).max(0.0), row.height);
    (check, icon, name)
}

fn row_parts(
    row: &Row,
    rect: Rect,
    c: Rect,
    scale: Scale,
    measure: &mut dyn FnMut(&str) -> f64,
) -> Vec<(Rect, PanelHit)> {
    match row {
        Row::Header { section, .. } => vec![(rect, PanelHit::Header(*section))],
        Row::Group(_) | Row::Hint(_) => Vec::new(),
        Row::Buttons(buttons) => {
            let labels: Vec<&str> = buttons.iter().map(|b| b.label).collect();
            button_rects(c, &labels, scale, measure)
                .into_iter()
                .zip(buttons)
                .map(|(r, b)| (r, PanelHit::Button(b.id)))
                .collect()
        }
        Row::Slider { id, extra, .. } => {
            let p = widgets::slider_parts(c, scale);
            let mut v = Vec::new();
            if let Some(b) = extra {
                v.push((
                    extra_button_rect(p.label, measure(b.label), scale),
                    PanelHit::Button(b.id),
                ));
            }
            v.push((p.track, PanelHit::SliderTrack(*id)));
            v.push((p.field, PanelHit::SliderField(*id)));
            v
        }
        Row::Check { param, .. } => vec![(c, PanelHit::Check(param))],
        Row::Choice { id, options, .. } => {
            let (_, rest) = label_split(c, scale);
            let gap = scale.px(2.0);
            let n = options.len().max(1) as f64;
            let w = ((rest.width - gap * (n - 1.0)) / n).floor().max(0.0);
            let widths = vec![w; options.len()];
            widgets::row_rects(centered(rest, scale.px(theme::BUTTON_HEIGHT)), &widths, gap)
                .into_iter()
                .enumerate()
                .map(|(i, r)| (r, PanelHit::Choice(*id, i)))
                .collect()
        }
        Row::Layer(item) => {
            let (check, _, _) = layer_parts(rect, c, scale);
            let slop = scale.px(4.0);
            let check_hit = Rect::new(check.x - slop, rect.y, check.width + 2.0 * slop, rect.height);
            vec![
                (check_hit, PanelHit::LayerVisible(item.id)),
                (rect, PanelHit::LayerName(item.id)),
            ]
        }
        Row::Blend { layer, .. } => {
            let (_, rest) = label_split(c, scale);
            vec![(
                centered(rest, scale.px(theme::BUTTON_HEIGHT)),
                PanelHit::Blend(*layer),
            )]
        }
    }
}

/// Draws the panel and returns its geometry.
pub fn paint_panel(p: &mut dyn Painter, panel: Rect, model: &PanelModel, scale: Scale) -> PanelGeom {
    let rows = model.rows();
    let st = text_style(scale, theme::FONT_SIZE, TextAlign::Leading);
    let geom = {
        let mut measure = |s: &str| p.measure_text(s, st).width;
        layout_panel(panel, &rows, model.scroll, scale, &mut measure)
    };
    if geom.area.is_empty() {
        return geom;
    }
    p.push_clip(geom.area);
    let hover = model.hover;
    let editing = model.editing.as_ref();
    let bw = scale.line(theme::BORDER_WIDTH);
    let pad = scale.px(theme::PANEL_PADDING);
    for (row, g) in rows.iter().zip(&geom.rows) {
        let r = g.rect;
        if r.bottom() < geom.area.y || r.y > geom.area.bottom() {
            continue;
        }
        let c = Rect::new(r.x + pad, r.y, (r.width - 2.0 * pad).max(0.0), r.height);
        let part = |h: PanelHit| g.parts.iter().find(|(_, x)| *x == h).map(|(r, _)| *r);
        match row {
            Row::Header { section, open } => {
                if hover == Some(PanelHit::Header(*section)) {
                    p.fill_rect(r, theme::HOVER);
                }
                p.fill_rect(Rect::new(r.x, r.y, r.width, bw), theme::BORDER);
                let text = format!("{} {}", widgets::section_marker(*open), section.label());
                p.text(&text, c, st, theme::TEXT);
            }
            Row::Group(label) => {
                let gr = Rect::new(
                    c.x,
                    c.y + scale.px(4.0),
                    c.width,
                    (c.height - scale.px(4.0)).max(0.0),
                );
                p.text(label, gr, st, theme::TEXT_WEAK);
            }
            Row::Hint(text) => p.text(text, c, st, theme::TEXT_WEAK),
            Row::Buttons(buttons) => {
                for (b, (rect, _)) in buttons.iter().zip(&g.parts) {
                    let hovered = hover == Some(PanelHit::Button(b.id));
                    widgets::paint_button(p, *rect, b.label, b.enabled, hovered, scale);
                }
            }
            Row::Slider {
                id,
                label,
                scale: ss,
                value,
                extra,
            } => {
                let parts = widgets::slider_parts(c, scale);
                let edit = editing
                    .filter(|e| e.target == EditTarget::Slider(*id))
                    .map(|e| &e.edit);
                let hovered = matches!(hover, Some(PanelHit::SliderTrack(s)) if s == *id);
                widgets::paint_slider(
                    p,
                    &parts,
                    label,
                    ss.fraction(*value),
                    &ss.display(*value),
                    !ss.is_default(*value),
                    hovered,
                    edit,
                    scale,
                );
                if let Some(b) = extra {
                    if let Some(br) = part(PanelHit::Button(b.id)) {
                        let hovered = hover == Some(PanelHit::Button(b.id));
                        widgets::paint_button(p, br, b.label, b.enabled, hovered, scale);
                    }
                }
            }
            Row::Check { param, label, on } => {
                let b = widgets::check_box_rect(c, scale);
                let hovered = hover == Some(PanelHit::Check(param));
                widgets::paint_check(p, b, *on, hovered, scale);
                let lr = Rect::new(
                    b.right() + scale.px(8.0),
                    c.y,
                    (c.right() - b.right()).max(0.0),
                    c.height,
                );
                p.text(label, lr, st, if *on { theme::ACCENT } else { theme::TEXT });
            }
            Row::Choice {
                id,
                label,
                options,
                selected,
            } => {
                let (lr, _) = label_split(c, scale);
                p.text(label, lr, st, theme::TEXT);
                let rects: Vec<Rect> = g.parts.iter().map(|(r, _)| *r).collect();
                let hovered = match hover {
                    Some(PanelHit::Choice(h, i)) if h == *id => Some(i),
                    _ => None,
                };
                widgets::paint_segments(p, &rects, options, *selected, hovered, scale);
            }
            Row::Layer(item) => {
                let hovered = matches!(hover, Some(PanelHit::LayerName(l)) | Some(PanelHit::LayerVisible(l)) if l == item.id);
                if let Some(bg) = widgets::row_background(item.selected, hovered) {
                    p.fill_rect(r, bg);
                }
                let (check, icon, name) = layer_parts(r, c, scale);
                let vis_hover = hover == Some(PanelHit::LayerVisible(item.id));
                widgets::paint_check(p, check, item.visible, vis_hover, scale);
                paint_layer_icon(p, icon, item.image, scale);
                match editing.filter(|e| e.target == EditTarget::LayerName(item.id)) {
                    Some(e) => {
                        let er = centered(name, scale.px(theme::FIELD_HEIGHT + 2.0));
                        widgets::paint_editor(p, er, &e.edit, TextAlign::Leading, scale);
                    }
                    None => {
                        let color = if item.visible {
                            theme::TEXT
                        } else {
                            theme::TEXT_WEAK
                        };
                        p.text(&item.name, name, st, color);
                    }
                }
            }
            Row::Blend { layer, mode } => {
                let (lr, _) = label_split(c, scale);
                p.text("合成モード", lr, st, theme::TEXT);
                if let Some(br) = part(PanelHit::Blend(*layer)) {
                    let hovered = hover == Some(PanelHit::Blend(*layer));
                    let bg = if hovered {
                        theme::BUTTON_HOVER
                    } else {
                        theme::BUTTON
                    };
                    p.fill_rounded_rect(br, scale.px(theme::BUTTON_RADIUS), bg);
                    let fp = scale.px(theme::BUTTON_TEXT_PADDING);
                    let tr = Rect::new(br.x + fp, br.y, (br.width - 2.0 * fp).max(0.0), br.height);
                    p.text(super::menu::blend_label(*mode), tr, st, theme::TEXT);
                    let ast = text_style(scale, theme::FONT_SIZE, TextAlign::Trailing);
                    p.text("▾", tr, ast, theme::TEXT_WEAK);
                }
            }
        }
    }
    if let Some(i) = model.layer_drop {
        let rows = geom.layer_rows();
        let y = match rows.get(i) {
            Some((_, r)) => Some(r.y),
            None => rows.last().map(|(_, r)| r.bottom()),
        };
        if let Some(y) = y {
            let h = scale.px(theme::DROP_MARKER);
            p.fill_rect(
                Rect::new(geom.area.x, y - (h / 2.0).round(), geom.area.width, h),
                theme::TEXT,
            );
        }
    }
    if let Some(t) = geom.thumb {
        let color = if hover == Some(PanelHit::Scrollbar) {
            theme::TEXT_WEAK
        } else {
            theme::SCROLLBAR
        };
        p.fill_rounded_rect(t, t.width / 2.0, color);
    }
    p.pop_clip();
    geom
}

/// A picture (image layer) or a half-filled circle (adjustment layer).
fn paint_layer_icon(p: &mut dyn Painter, r: Rect, image: bool, scale: Scale) {
    let color = theme::TEXT;
    if image {
        p.stroke_rect(r, color, scale.line(1.2));
        let pts = [
            Point::new(r.x + r.width * 0.15, r.bottom() - r.height * 0.2),
            Point::new(r.x + r.width * 0.45, r.y + r.height * 0.45),
            Point::new(r.x + r.width * 0.65, r.y + r.height * 0.65),
            Point::new(r.x + r.width * 0.85, r.bottom() - r.height * 0.2),
        ];
        p.polygon(&pts, Some(color), None);
    } else {
        let n = 24;
        let c = r.center();
        let rad = r.width.min(r.height) / 2.0 - scale.line(1.0);
        let circle: Vec<Point> = (0..n)
            .map(|i| {
                let a = i as f64 / n as f64 * std::f64::consts::TAU;
                Point::new(c.x + rad * a.cos(), c.y + rad * a.sin())
            })
            .collect();
        p.polygon(&circle, None, Some((color, scale.line(1.2))));
        let half: Vec<Point> = (0..=n / 2)
            .map(|i| {
                let a = -std::f64::consts::FRAC_PI_2 + i as f64 / n as f64 * std::f64::consts::TAU;
                Point::new(c.x + rad * a.cos(), c.y + rad * a.sin())
            })
            .collect();
        p.polygon(&half, Some(color), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pettan_core::model::Adjustments;

    fn measure(s: &str) -> f64 {
        s.chars().count() as f64 * 12.0
    }

    pub(crate) fn model() -> PanelModel {
        PanelModel {
            open: [true; 3],
            has_doc: true,
            adjust: Some(Adjustments::default()),
            layers: vec![
                LayerItem {
                    id: 3,
                    name: "調整 1".into(),
                    image: false,
                    visible: true,
                    selected: true,
                },
                LayerItem {
                    id: 1,
                    name: "背景".into(),
                    image: true,
                    visible: true,
                    selected: false,
                },
            ],
            selected: Some(SelectedLayer {
                id: 3,
                opacity: 1.0,
                blend: BlendMode::Normal,
                can_delete: true,
            }),
            ..PanelModel::default()
        }
    }

    #[test]
    fn rows_follow_open_sections() {
        let mut m = model();
        let all = m.rows();
        assert!(matches!(
            all[0],
            Row::Header {
                section: Section::Adjust,
                open: true
            }
        ));
        assert!(all.iter().any(|r| matches!(r, Row::Layer(l) if l.id == 1)));
        m.open = [false, true, false];
        let rows = m.rows();
        assert!(matches!(
            rows[1],
            Row::Header {
                section: Section::Layers,
                ..
            }
        ));
        assert!(matches!(
            rows.last(),
            Some(Row::Header {
                section: Section::Export,
                open: false
            })
        ));
        assert!(!rows.iter().any(|r| matches!(
            r,
            Row::Slider {
                id: SliderId::Param(_),
                ..
            }
        )));
    }

    #[test]
    fn layout_scrolls_and_hits() {
        let m = model();
        let rows = m.rows();
        let panel = Rect::new(1112.0, 34.0, 288.0, 400.0);
        let g = layout_panel(panel, &rows, 0.0, Scale(1.0), &mut measure);
        assert_eq!(g.area, Rect::new(1113.0, 34.0, 287.0, 400.0));
        assert!(g.content > 400.0);
        let t = g.thumb.unwrap();
        assert_eq!(t.y, 34.0);
        assert_eq!(
            g.hit(Point::new(1200.0, 40.0)),
            Some(PanelHit::Header(Section::Adjust))
        );
        // The first button row comes right after the header.
        let b = g.rows[1].parts[0].0;
        assert_eq!(g.hit(b.center()), Some(PanelHit::Button(ButtonId::AutoLevels)));
        assert_eq!(g.hit(Point::new(10.0, 40.0)), None);

        // Scrolled to the end: clamped, and the export buttons are on screen.
        let g = layout_panel(panel, &rows, 1e9, Scale(1.0), &mut measure);
        assert_eq!(g.scroll, g.content - 400.0);
        let last = g.rows.last().unwrap();
        assert!(last.rect.bottom() <= panel.bottom() + 0.5);
        assert!((g.thumb.unwrap().bottom() - panel.bottom()).abs() < 1e-6);
        assert!((g.scroll_for_thumb_delta(0.0, 1e6) - g.max_scroll()).abs() < 1e-9);
    }

    #[test]
    fn slider_rows_have_track_and_field() {
        let m = model();
        let rows = m.rows();
        let panel = Rect::new(0.0, 0.0, 288.0, 2000.0);
        let g = layout_panel(panel, &rows, 0.0, Scale(1.0), &mut measure);
        let track = g.slider_track(SliderId::Param("contrast"), Scale(1.0)).unwrap();
        assert!(track.width > 50.0);
        assert_eq!(
            g.hit(Point::new(track.x + 3.0, track.center().y)),
            Some(PanelHit::SliderTrack(SliderId::Param("contrast")))
        );
        // Threshold has the "自動" button inside its label area.
        assert!(g.rows.iter().any(|r| r
            .parts
            .iter()
            .any(|(_, h)| *h == PanelHit::Button(ButtonId::AutoThreshold))));
        // Layer rows: the check box, then the row.
        let layers = g.layer_rows();
        assert_eq!(layers.iter().map(|(id, _)| *id).collect::<Vec<_>>(), vec![3, 1]);
        let r1 = layers[1].1;
        assert_eq!(
            g.hit(Point::new(r1.x + 14.0, r1.center().y)),
            Some(PanelHit::LayerVisible(1))
        );
        assert_eq!(
            g.hit(Point::new(r1.x + 120.0, r1.center().y)),
            Some(PanelHit::LayerName(1))
        );
        assert_eq!(g.layer_drop(r1.y - 100.0), Some(0));
        assert_eq!(g.layer_drop(r1.y + 1.0), Some(1));
        assert_eq!(g.layer_drop(r1.bottom() + 50.0), Some(2));
    }
}
