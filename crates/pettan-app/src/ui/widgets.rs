//! Buttons, sliders, numeric fields, check boxes and list rows (spec 05 §7.4). The state
//! and geometry are pure; drawing goes through [`Painter`].

use super::{text_style, theme, Color, Painter, Scale, TextAlign};
use pettan_core::geom::{Point, Rect};
use pettan_core::params::{ParamKind, ParamSpec};

// ---- text editing -------------------------------------------------------------------

/// A one-line text field being edited (spec 05 §7.4 numeric field, layer rename). Starts
/// with everything selected, so the first typed character replaces the old value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    pub text: String,
    /// Cursor position in characters.
    pub cursor: usize,
    pub all_selected: bool,
    /// Accept only digits, `-` and `.`.
    pub numeric: bool,
}

/// What a key did to a text field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKey {
    Backspace,
    Delete,
    Left,
    Right,
    Home,
    End,
}

impl TextEdit {
    pub fn new(text: &str, numeric: bool) -> TextEdit {
        TextEdit {
            text: text.to_string(),
            cursor: text.chars().count(),
            all_selected: true,
            numeric,
        }
    }

    fn byte_at(&self, chars: usize) -> usize {
        self.text
            .char_indices()
            .nth(chars)
            .map(|(i, _)| i)
            .unwrap_or(self.text.len())
    }

    fn len(&self) -> usize {
        self.text.chars().count()
    }

    pub fn accepts(&self, c: char) -> bool {
        if self.numeric {
            c.is_ascii_digit() || c == '-' || c == '.'
        } else {
            !c.is_control()
        }
    }

    /// Types `c`; returns whether it was accepted.
    pub fn insert(&mut self, c: char) -> bool {
        if !self.accepts(c) {
            return false;
        }
        if self.all_selected {
            self.text.clear();
            self.cursor = 0;
            self.all_selected = false;
        }
        let at = self.byte_at(self.cursor);
        self.text.insert(at, c);
        self.cursor += 1;
        true
    }

    pub fn key(&mut self, k: EditKey) {
        if self.all_selected {
            self.all_selected = false;
            match k {
                EditKey::Backspace | EditKey::Delete => {
                    self.text.clear();
                    self.cursor = 0;
                    return;
                }
                EditKey::Left | EditKey::Home => self.cursor = 0,
                EditKey::Right | EditKey::End => self.cursor = self.len(),
            }
            return;
        }
        match k {
            EditKey::Backspace if self.cursor > 0 => {
                let a = self.byte_at(self.cursor - 1);
                let b = self.byte_at(self.cursor);
                self.text.replace_range(a..b, "");
                self.cursor -= 1;
            }
            EditKey::Delete if self.cursor < self.len() => {
                let a = self.byte_at(self.cursor);
                let b = self.byte_at(self.cursor + 1);
                self.text.replace_range(a..b, "");
            }
            EditKey::Left => self.cursor = self.cursor.saturating_sub(1),
            EditKey::Right => self.cursor = (self.cursor + 1).min(self.len()),
            EditKey::Home => self.cursor = 0,
            EditKey::End => self.cursor = self.len(),
            _ => {}
        }
    }

    /// The text before the cursor (to place the caret by measuring it).
    pub fn before_cursor(&self) -> &str {
        &self.text[..self.byte_at(self.cursor)]
    }

    /// The typed number, if the text is one.
    pub fn number(&self) -> Option<f64> {
        self.text.trim().parse::<f64>().ok().filter(|v| v.is_finite())
    }
}

// ---- sliders --------------------------------------------------------------------------

/// The value range of a slider in internal units. `log`: the bar is logarithmic (gamma,
/// spec 05 §7.4).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SliderScale {
    pub min: f64,
    pub max: f64,
    pub default: f64,
    pub step: f64,
    pub log: bool,
    /// Displayed value = internal value × display_scale.
    pub display_scale: f64,
    pub digits: u8,
}

impl SliderScale {
    /// From the parameter table (spec 01 §6.1). Gamma is the one logarithmic slider.
    pub fn from_param(p: &ParamSpec) -> SliderScale {
        debug_assert!(matches!(p.kind, ParamKind::Number));
        SliderScale {
            min: p.min as f64,
            max: p.max as f64,
            default: p.default as f64,
            step: p.step as f64,
            log: p.name == "gamma",
            display_scale: p.display_scale as f64,
            digits: p.digits,
        }
    }

    /// Position of `v` on the bar, 0..=1.
    pub fn fraction(&self, v: f64) -> f64 {
        let v = v.clamp(self.min, self.max);
        let f = if self.log {
            (v / self.min).ln() / (self.max / self.min).ln()
        } else {
            (v - self.min) / (self.max - self.min)
        };
        if f.is_finite() {
            f.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// The value at bar position `f`, snapped to whole steps.
    pub fn value_at(&self, f: f64) -> f64 {
        let f = f.clamp(0.0, 1.0);
        let v = if self.log {
            self.min * (self.max / self.min).powf(f)
        } else {
            self.min + f * (self.max - self.min)
        };
        self.snap(v)
    }

    pub fn snap(&self, v: f64) -> f64 {
        let s = if self.step > 0.0 {
            (v / self.step).round() * self.step
        } else {
            v
        };
        s.clamp(self.min, self.max)
    }

    pub fn display(&self, v: f64) -> String {
        let d = v * self.display_scale;
        let s = format!("{:.*}", self.digits as usize, d);
        // No "-0" or "-0.00".
        if s.trim_start_matches('-').chars().all(|c| c == '0' || c == '.') {
            s.trim_start_matches('-').to_string()
        } else {
            s
        }
    }

    /// The internal value of a typed display value, clamped.
    pub fn from_display(&self, d: f64) -> f64 {
        (d / self.display_scale).clamp(self.min, self.max)
    }

    pub fn is_default(&self, v: f64) -> bool {
        (v - self.default).abs() < self.step.min(1e-3) / 2.0
    }
}

/// A slider drag in progress: relative, so `Shift` can slow it to 1/10 (spec 05 §7.4).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SliderDrag {
    pub fraction: f64,
    pub last_x: f64,
}

pub const FINE_FACTOR: f64 = 0.1;

impl SliderDrag {
    /// Starts at the pointer: pressing on the bar jumps there.
    pub fn start(track: Rect, x: f64) -> SliderDrag {
        let f = if track.width > 0.0 {
            (x - track.x) / track.width
        } else {
            0.0
        };
        SliderDrag {
            fraction: f.clamp(0.0, 1.0),
            last_x: x,
        }
    }

    /// The pointer moved to `x`; returns the new bar position.
    pub fn moved(&mut self, track: Rect, x: f64, fine: bool) -> f64 {
        if track.width > 0.0 {
            let k = if fine { FINE_FACTOR } else { 1.0 };
            self.fraction = (self.fraction + (x - self.last_x) / track.width * k).clamp(0.0, 1.0);
        }
        self.last_x = x;
        self.fraction
    }
}

/// Parts of a slider row: label (96 DIP), bar, numeric field (48 DIP) (spec 05 §7.4).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SliderParts {
    pub label: Rect,
    pub track: Rect,
    pub field: Rect,
}

pub fn slider_parts(row: Rect, scale: Scale) -> SliderParts {
    let label_w = scale.px(theme::SLIDER_LABEL_WIDTH).min(row.width);
    let field_w = scale
        .px(theme::SLIDER_FIELD_WIDTH)
        .min((row.width - label_w).max(0.0));
    let gap = scale.px(theme::SLIDER_GAP);
    let field_h = scale.px(theme::FIELD_HEIGHT).min(row.height);
    let field = Rect::new(
        row.right() - field_w,
        (row.y + (row.height - field_h) / 2.0).round(),
        field_w,
        field_h,
    );
    let tx = row.x + label_w;
    let track = Rect::new(tx, row.y, (field.x - gap - tx).max(0.0), row.height);
    SliderParts {
        label: Rect::new(row.x, row.y, label_w, row.height),
        track,
        field,
    }
}

/// Splits `total` among items of natural widths `widths` separated by `gap`: each gets its
/// width plus an equal share of what is left (buttons sized to their labels).
pub fn split_widths(total: f64, widths: &[f64], gap: f64) -> Vec<f64> {
    if widths.is_empty() {
        return Vec::new();
    }
    let gaps = gap * (widths.len() - 1) as f64;
    let natural: f64 = widths.iter().sum();
    let room = total - gaps;
    if natural <= room {
        let extra = (room - natural) / widths.len() as f64;
        widths.iter().map(|w| (w + extra).floor()).collect()
    } else {
        // Too narrow: shrink in proportion.
        let k = (room / natural).max(0.0);
        widths.iter().map(|w| (w * k).floor()).collect()
    }
}

/// Lays out `n` buttons of the given widths from `area.x`, returning their rectangles.
pub fn row_rects(area: Rect, widths: &[f64], gap: f64) -> Vec<Rect> {
    let mut x = area.x;
    widths
        .iter()
        .map(|&w| {
            let r = Rect::new(x, area.y, w, area.height);
            x += w + gap;
            r
        })
        .collect()
}

// ---- drawing ----------------------------------------------------------------------------

fn style(scale: Scale, align: TextAlign) -> super::TextStyle {
    text_style(scale, theme::FONT_SIZE, align)
}

pub fn paint_button(p: &mut dyn Painter, r: Rect, label: &str, enabled: bool, hovered: bool, scale: Scale) {
    let bg = if hovered && enabled {
        theme::BUTTON_HOVER
    } else {
        theme::BUTTON
    };
    p.fill_rounded_rect(r, scale.px(theme::BUTTON_RADIUS), bg);
    let color = if enabled { theme::TEXT } else { theme::TEXT_WEAK };
    p.text(label, r, style(scale, TextAlign::Center), color);
}

/// A segmented choice (`[固定 | 局所]`, `[JPEG | PNG | TIFF]`).
pub fn paint_segments(
    p: &mut dyn Painter,
    rects: &[Rect],
    labels: &[&str],
    selected: usize,
    hovered: Option<usize>,
    scale: Scale,
) {
    for (i, (r, l)) in rects.iter().zip(labels).enumerate() {
        let bg = if i == selected {
            theme::ACCENT
        } else if hovered == Some(i) {
            theme::BUTTON_HOVER
        } else {
            theme::BUTTON
        };
        p.fill_rounded_rect(*r, scale.px(theme::BUTTON_RADIUS), bg);
        p.text(l, *r, style(scale, TextAlign::Center), theme::TEXT);
    }
}

/// A check box square, vertically centred at the left of `r`; returns the square.
pub fn check_box_rect(r: Rect, scale: Scale) -> Rect {
    let s = scale.px(theme::CHECK_SIZE).min(r.height);
    Rect::new(r.x, (r.y + (r.height - s) / 2.0).round(), s, s)
}

pub fn paint_check(p: &mut dyn Painter, b: Rect, on: bool, hovered: bool, scale: Scale) {
    let bw = scale.line(1.0);
    if on {
        p.fill_rounded_rect(b, scale.px(2.0), theme::ACCENT);
        let pts = [
            Point::new(b.x + b.width * 0.22, b.y + b.height * 0.52),
            Point::new(b.x + b.width * 0.42, b.y + b.height * 0.72),
            Point::new(b.x + b.width * 0.78, b.y + b.height * 0.30),
        ];
        p.line(pts[0], pts[1], theme::TEXT, scale.line(1.6));
        p.line(pts[1], pts[2], theme::TEXT, scale.line(1.6));
    } else {
        let border = if hovered {
            theme::TEXT_WEAK
        } else {
            theme::CHECK_BORDER
        };
        p.stroke_rect(b, border, bw);
    }
}

/// A slider row: label, bar with knob, numeric field (or its editor).
#[allow(clippy::too_many_arguments)]
pub fn paint_slider(
    p: &mut dyn Painter,
    parts: &SliderParts,
    label: &str,
    fraction: f64,
    value_text: &str,
    changed: bool,
    hovered: bool,
    editing: Option<&TextEdit>,
    scale: Scale,
) {
    let label_color = if changed { theme::ACCENT } else { theme::TEXT };
    p.text(label, parts.label, style(scale, TextAlign::Leading), label_color);
    let t = parts.track;
    let bar_h = scale.px(theme::SLIDER_BAR_HEIGHT).max(1.0);
    let knob = scale.px(theme::SLIDER_KNOB);
    let inset = (knob / 2.0).round();
    let bar_w = (t.width - 2.0 * inset).max(0.0);
    let cy = (t.y + t.height / 2.0).round();
    let bar = Rect::new(t.x + inset, cy - (bar_h / 2.0).round(), bar_w, bar_h);
    p.fill_rounded_rect(bar, bar_h / 2.0, theme::SLIDER_BAR);
    let kx = (bar.x + bar_w * fraction.clamp(0.0, 1.0)).round();
    p.fill_rounded_rect(
        Rect::new(bar.x, bar.y, kx - bar.x, bar.height),
        bar_h / 2.0,
        theme::ACCENT,
    );
    let knob_color = if hovered { theme::TEXT } else { theme::KNOB };
    p.fill_rounded_rect(
        Rect::new(kx - knob / 2.0, cy - knob / 2.0, knob, knob),
        knob / 2.0,
        knob_color,
    );
    paint_field(p, parts.field, value_text, editing, scale);
}

/// The track of a slider in the row as drawn: the part the knob travels.
pub fn knob_track(parts: &SliderParts, scale: Scale) -> Rect {
    let inset = (scale.px(theme::SLIDER_KNOB) / 2.0).round();
    let t = parts.track;
    Rect::new(t.x + inset, t.y, (t.width - 2.0 * inset).max(0.0), t.height)
}

/// A numeric field showing `text`, or the editor with its caret.
pub fn paint_field(p: &mut dyn Painter, r: Rect, text: &str, editing: Option<&TextEdit>, scale: Scale) {
    let pad = scale.px(theme::FIELD_PADDING);
    let inner = Rect::new(r.x + pad, r.y, (r.width - 2.0 * pad).max(0.0), r.height);
    match editing {
        None => {
            p.fill_rounded_rect(r, scale.px(theme::BUTTON_RADIUS), theme::FIELD);
            p.text(text, inner, style(scale, TextAlign::Trailing), theme::TEXT);
        }
        Some(e) => paint_editor(p, r, e, TextAlign::Trailing, scale),
    }
}

/// An editor box with the text and a caret (or the selection highlight).
pub fn paint_editor(p: &mut dyn Painter, r: Rect, e: &TextEdit, align: TextAlign, scale: Scale) {
    let pad = scale.px(theme::FIELD_PADDING);
    p.fill_rect(r, theme::BACKGROUND);
    p.stroke_rect(r, theme::ACCENT, scale.line(1.0));
    let st = style(scale, align);
    let inner = Rect::new(r.x + pad, r.y, (r.width - 2.0 * pad).max(0.0), r.height);
    let full = p.measure_text(&e.text, st).width;
    let start = match align {
        TextAlign::Trailing => inner.right() - full,
        TextAlign::Center => inner.x + (inner.width - full) / 2.0,
        TextAlign::Leading => inner.x,
    };
    if e.all_selected && !e.text.is_empty() {
        let h = (r.height - 2.0 * pad).max(0.0);
        p.fill_rect(
            Rect::new(start.max(inner.x), r.y + pad, full.min(inner.width), h),
            theme::SELECTION,
        );
    }
    p.push_clip(inner);
    p.text(&e.text, inner, st, theme::TEXT);
    p.pop_clip();
    if !e.all_selected {
        let x = (start + p.measure_text(e.before_cursor(), st).width).round();
        let x = x.clamp(inner.x, inner.right());
        let m = scale.px(4.0);
        p.line(
            Point::new(x + 0.5, r.y + m),
            Point::new(x + 0.5, r.bottom() - m),
            theme::TEXT,
            scale.line(1.0),
        );
    }
}

/// The open / closed marker of a section header.
pub fn section_marker(open: bool) -> &'static str {
    if open {
        "▾"
    } else {
        "▸"
    }
}

/// Fill colour of a list row.
pub fn row_background(selected: bool, hovered: bool) -> Option<Color> {
    if selected {
        Some(theme::ACCENT)
    } else if hovered {
        Some(theme::HOVER)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pettan_core::params;

    #[test]
    fn text_edit_replaces_then_edits() {
        let mut e = TextEdit::new("12.5", true);
        assert!(!e.insert('a'));
        assert!(e.insert('7'));
        assert_eq!(e.text, "7");
        e.insert('.');
        e.insert('2');
        assert_eq!(e.text, "7.2");
        e.key(EditKey::Left);
        e.key(EditKey::Backspace);
        assert_eq!(e.text, "72");
        assert_eq!(e.cursor, 1);
        e.key(EditKey::Delete);
        assert_eq!(e.text, "7");
        e.key(EditKey::Home);
        e.insert('-');
        assert_eq!(e.number(), Some(-7.0));
        assert_eq!(e.before_cursor(), "-");
    }

    #[test]
    fn text_edit_selection_and_unicode() {
        let mut e = TextEdit::new("背景", false);
        e.key(EditKey::Backspace);
        assert_eq!(e.text, "");
        let mut e = TextEdit::new("背景", false);
        e.key(EditKey::End);
        e.key(EditKey::Backspace);
        assert_eq!(e.text, "背");
        e.insert('色');
        assert_eq!(e.text, "背色");
        assert!(!e.insert('\u{8}'));
        assert_eq!(TextEdit::new("abc", true).number(), None);
    }

    #[test]
    fn linear_and_log_sliders() {
        let c = SliderScale::from_param(params::spec("contrast").unwrap());
        assert_eq!(c.fraction(0.0), 0.5);
        assert_eq!(c.value_at(0.75), 50.0);
        assert_eq!(c.value_at(0.7512), 50.0);
        assert_eq!(c.display(-0.2), "0");
        let g = SliderScale::from_param(params::spec("gamma").unwrap());
        assert!(g.log);
        assert!((g.fraction(1.0) - 0.5).abs() < 1e-6);
        assert!((g.value_at(0.5) - 1.0).abs() < 1e-6);
        assert_eq!(g.display(1.0), "1.00");
        let b = SliderScale::from_param(params::spec("black_point").unwrap());
        assert_eq!(b.display(10.0 / 255.0), "10");
        assert!((b.from_display(51.0) - 0.2).abs() < 1e-9);
        assert_eq!(b.from_display(999.0), 1.0);
        let e = SliderScale::from_param(params::spec("exposure").unwrap());
        assert_eq!(e.display(-0.0001), "0.00");
        assert_eq!(e.display(1.25), "1.25");
        assert!(e.is_default(0.0));
        assert!(!e.is_default(0.05));
    }

    #[test]
    fn slider_drag_is_relative_and_fine_with_shift() {
        let track = Rect::new(100.0, 0.0, 200.0, 26.0);
        let mut d = SliderDrag::start(track, 150.0);
        assert_eq!(d.fraction, 0.25);
        assert_eq!(d.moved(track, 190.0, false), 0.45);
        let f = d.moved(track, 290.0, true);
        assert!((f - 0.5).abs() < 1e-12);
        assert_eq!(d.moved(track, 9999.0, false), 1.0);
    }

    #[test]
    fn slider_parts_and_rows() {
        let parts = slider_parts(Rect::new(10.0, 0.0, 268.0, 26.0), Scale(1.0));
        assert_eq!(parts.label, Rect::new(10.0, 0.0, 96.0, 26.0));
        assert_eq!(parts.field.width, 48.0);
        assert_eq!(parts.field.right(), 278.0);
        assert_eq!(parts.track.x, 106.0);
        assert_eq!(parts.track.right(), parts.field.x - 8.0);
        let w = split_widths(100.0, &[20.0, 40.0], 10.0);
        assert_eq!(w, vec![35.0, 55.0]);
        let w = split_widths(50.0, &[40.0, 40.0], 10.0);
        assert_eq!(w, vec![20.0, 20.0]);
        let r = row_rects(Rect::new(0.0, 5.0, 100.0, 20.0), &[30.0, 40.0], 6.0);
        assert_eq!(r[1], Rect::new(36.0, 5.0, 40.0, 20.0));
    }
}
