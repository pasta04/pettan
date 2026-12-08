//! Tab bar: layout, hit-testing and drawing (spec 05 §7.2). Pure.

use super::{text_style, theme, Painter, Scale, TextAlign};
use pettan_core::geom::{Point, Rect};
use pettan_core::model::DocId;

/// What a tab stands for: a document, or an `open_image` still decoding (spec 05 §4.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TabKey {
    Doc(DocId),
    /// The job id of the running `open_image`.
    Loading(u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabItem {
    pub key: TabKey,
    pub title: String,
    pub dirty: bool,
    pub active: bool,
}

pub const DIRTY_MARK: &str = "● ";
pub const LOADING_SUFFIX: &str = " 読み込み中…";
pub const CLOSE_GLYPH: &str = "×";
pub const PLUS_GLYPH: &str = "+";

impl TabItem {
    /// The text shown in the tab: "●" first when unsaved (spec 05 §7.2).
    pub fn label(&self) -> String {
        match self.key {
            TabKey::Loading(_) => format!("{}{LOADING_SUFFIX}", self.title),
            TabKey::Doc(_) if self.dirty => format!("{DIRTY_MARK}{}", self.title),
            TabKey::Doc(_) => self.title.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TabGeom {
    pub key: TabKey,
    pub rect: Rect,
    pub close: Rect,
}

/// The tab strip as last laid out; hit-testing uses what is on screen.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TabStrip {
    /// Where tabs are visible (they are clipped to it when scrolled).
    pub strip: Rect,
    pub tabs: Vec<TabGeom>,
    pub plus: Rect,
    /// Horizontal scroll in pixels, after clamping.
    pub scroll: f64,
    /// Total width of all tabs.
    pub content: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabHit {
    Tab(TabKey),
    Close(TabKey),
    Plus,
}

/// Width of a tab whose label is `text_width` pixels wide: 80–220 DIP (spec 05 §7.2).
pub fn tab_width(text_width: f64, scale: Scale) -> f64 {
    let w = text_width.ceil()
        + scale.px(theme::TAB_PADDING) * 2.0
        + scale.px(theme::TAB_GAP)
        + scale.px(theme::TAB_CLOSE_SIZE);
    w.clamp(scale.px(theme::TAB_MIN_WIDTH), scale.px(theme::TAB_MAX_WIDTH))
}

/// Lays out tabs of the given widths in `area`. When they do not fit, the strip scrolls by
/// `scroll` (clamped); with `reveal`, the scroll is changed so the active tab is visible.
pub fn layout_tabs(
    area: Rect,
    keys: &[TabKey],
    widths: &[f64],
    active: Option<usize>,
    scroll: f64,
    reveal: bool,
    scale: Scale,
) -> TabStrip {
    let plus_w = scale.px(theme::TAB_PLUS_WIDTH).min(area.width.max(0.0));
    let content: f64 = widths.iter().sum();
    let fits = content + plus_w <= area.width;
    let strip_w = if fits {
        content
    } else {
        (area.width - plus_w).max(0.0)
    };
    let max_scroll = (content - strip_w).max(0.0);
    let mut scroll = scroll.clamp(0.0, max_scroll);
    if reveal {
        if let Some(i) = active.filter(|&i| i < widths.len()) {
            let start: f64 = widths[..i].iter().sum();
            let end = start + widths[i];
            if start < scroll {
                scroll = start;
            } else if end > scroll + strip_w {
                scroll = (end - strip_w).min(max_scroll);
            }
        }
    }
    let close = scale.px(theme::TAB_CLOSE_SIZE).min(area.height);
    let pad = scale.px(theme::TAB_PADDING);
    let mut x = area.x - scroll;
    let tabs = keys
        .iter()
        .zip(widths)
        .map(|(&key, &w)| {
            let rect = Rect::new(x, area.y, w, area.height);
            x += w;
            let cx = (rect.right() - pad - close).max(rect.x);
            let cy = (rect.y + (rect.height - close) / 2.0).round();
            TabGeom {
                key,
                rect,
                close: Rect::new(cx, cy, close, close),
            }
        })
        .collect();
    let strip = Rect::new(area.x, area.y, strip_w, area.height);
    TabStrip {
        strip,
        tabs,
        plus: Rect::new(strip.right(), area.y, plus_w, area.height),
        scroll,
        content,
    }
}

impl TabStrip {
    pub fn hit(&self, p: Point) -> Option<TabHit> {
        if !self.plus.is_empty() && self.plus.contains(p) {
            return Some(TabHit::Plus);
        }
        if !self.strip.contains(p) {
            return None;
        }
        let t = self.tabs.iter().find(|t| t.rect.contains(p))?;
        Some(if t.close.contains(p) {
            TabHit::Close(t.key)
        } else {
            TabHit::Tab(t.key)
        })
    }

    /// Where the dragged document tab goes while the pointer is at `x`: the number of the
    /// other document tabs whose centre is left of `x` (spec 05 §7.2 reordering). Using
    /// centres of the other tabs keeps tabs of different widths from swapping back and forth.
    pub fn reorder_target(&self, dragged: TabKey, x: f64) -> usize {
        self.tabs
            .iter()
            .filter(|t| matches!(t.key, TabKey::Doc(_)) && t.key != dragged)
            .filter(|t| t.rect.x + t.rect.width / 2.0 < x)
            .count()
    }

    /// Whether the strip overflows and can be scrolled with the wheel.
    pub fn scrollable(&self) -> bool {
        self.content > self.strip.width
    }
}

/// Measures, lays out and draws the tabs; returns the layout for hit-testing.
pub fn paint_tabs(
    p: &mut dyn Painter,
    area: Rect,
    items: &[TabItem],
    scroll: f64,
    reveal: bool,
    hover: Option<TabHit>,
    scale: Scale,
) -> TabStrip {
    use theme::*;
    let style = text_style(scale, FONT_SIZE, TextAlign::Leading);
    let labels: Vec<String> = items.iter().map(TabItem::label).collect();
    let widths: Vec<f64> = labels
        .iter()
        .map(|l| tab_width(p.measure_text(l, style).width, scale))
        .collect();
    let keys: Vec<TabKey> = items.iter().map(|t| t.key).collect();
    let active = items.iter().position(|t| t.active);
    let strip = layout_tabs(area, &keys, &widths, active, scroll, reveal, scale);

    let bw = scale.line(BORDER_WIDTH);
    let underline = scale.px(TAB_UNDERLINE);
    let pad = scale.px(TAB_PADDING);
    let gap = scale.px(TAB_GAP);
    let glyph = text_style(scale, TAB_GLYPH_SIZE, TextAlign::Center);
    if !strip.strip.is_empty() {
        p.push_clip(strip.strip);
        for ((g, item), label) in strip.tabs.iter().zip(items).zip(&labels) {
            let r = g.rect;
            if r.right() < strip.strip.x || r.x > strip.strip.right() {
                continue;
            }
            let hovered = matches!(hover, Some(TabHit::Tab(k)) | Some(TabHit::Close(k)) if k == g.key);
            let bg = if item.active {
                BACKGROUND
            } else if hovered {
                HOVER
            } else {
                PANEL
            };
            p.fill_rect(Rect::new(r.x, r.y, r.width, r.height - bw), bg);
            p.fill_rect(Rect::new(r.right() - bw, r.y, bw, r.height - bw), BORDER);
            if item.active {
                p.fill_rect(Rect::new(r.x, r.bottom() - underline, r.width, underline), ACCENT);
            }
            let text_r = Rect::new(r.x + pad, r.y, (g.close.x - gap - r.x - pad).max(0.0), r.height);
            let color = if matches!(item.key, TabKey::Loading(_)) {
                TEXT_WEAK
            } else {
                TEXT
            };
            p.text(label, text_r, style, color);
            if hover == Some(TabHit::Close(g.key)) {
                p.fill_rounded_rect(g.close, scale.px(3.0), BORDER);
            }
            let close_color = if item.active || hovered { TEXT } else { TEXT_WEAK };
            p.text(CLOSE_GLYPH, g.close, glyph, close_color);
        }
        p.pop_clip();
    }
    if !strip.plus.is_empty() {
        if hover == Some(TabHit::Plus) {
            p.fill_rect(
                Rect::new(
                    strip.plus.x,
                    strip.plus.y,
                    strip.plus.width,
                    strip.plus.height - bw,
                ),
                HOVER,
            );
        }
        let style = text_style(scale, MENU_GLYPH_SIZE, TextAlign::Center);
        p.text(PLUS_GLYPH, strip.plus, style, TEXT);
    }
    strip
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(n: u32) -> Vec<TabKey> {
        (1..=n).map(TabKey::Doc).collect()
    }

    #[test]
    fn widths_are_clamped() {
        let s = Scale(1.0);
        assert_eq!(tab_width(0.0, s), 80.0);
        assert_eq!(tab_width(100.0, s), 100.0 + 20.0 + 6.0 + 18.0);
        assert_eq!(tab_width(1000.0, s), 220.0);
        assert_eq!(tab_width(1000.0, Scale(1.5)), 330.0);
    }

    #[test]
    fn labels() {
        let mut t = TabItem {
            key: TabKey::Doc(1),
            title: "scan.png".into(),
            dirty: false,
            active: true,
        };
        assert_eq!(t.label(), "scan.png");
        t.dirty = true;
        assert_eq!(t.label(), "● scan.png");
        t.key = TabKey::Loading(4);
        assert_eq!(t.label(), "scan.png 読み込み中…");
    }

    #[test]
    fn tabs_fit_with_plus_after_the_last() {
        let area = Rect::new(34.0, 0.0, 1000.0, 34.0);
        let s = layout_tabs(area, &keys(2), &[100.0, 150.0], Some(1), 0.0, true, Scale(1.0));
        assert_eq!(s.scroll, 0.0);
        assert_eq!(s.tabs[0].rect, Rect::new(34.0, 0.0, 100.0, 34.0));
        assert_eq!(s.tabs[1].rect, Rect::new(134.0, 0.0, 150.0, 34.0));
        assert_eq!(s.plus, Rect::new(284.0, 0.0, 34.0, 34.0));
        assert_eq!(s.tabs[1].close, Rect::new(284.0 - 10.0 - 18.0, 8.0, 18.0, 18.0));
        assert!(!s.scrollable());

        assert_eq!(s.hit(Point::new(40.0, 10.0)), Some(TabHit::Tab(TabKey::Doc(1))));
        assert_eq!(
            s.hit(Point::new(260.0, 17.0)),
            Some(TabHit::Close(TabKey::Doc(2)))
        );
        assert_eq!(s.hit(Point::new(300.0, 17.0)), Some(TabHit::Plus));
        assert_eq!(s.hit(Point::new(500.0, 17.0)), None);
    }

    #[test]
    fn overflow_scrolls_to_reveal_the_active_tab() {
        let area = Rect::new(0.0, 0.0, 434.0, 34.0);
        let w = vec![200.0; 5];
        // Strip 400 px wide, content 1000 px.
        let s = layout_tabs(area, &keys(5), &w, Some(4), 0.0, true, Scale(1.0));
        assert_eq!(s.strip.width, 400.0);
        assert_eq!(s.plus, Rect::new(400.0, 0.0, 34.0, 34.0));
        assert_eq!(s.scroll, 600.0);
        assert_eq!(s.tabs[4].rect.right(), 400.0);
        assert!(s.scrollable());
        // Back to the first tab.
        let s = layout_tabs(area, &keys(5), &w, Some(0), 600.0, true, Scale(1.0));
        assert_eq!(s.scroll, 0.0);
        // Without reveal the user's scroll stays (clamped).
        let s = layout_tabs(area, &keys(5), &w, Some(0), 350.0, false, Scale(1.0));
        assert_eq!(s.scroll, 350.0);
        let s = layout_tabs(area, &keys(5), &w, Some(0), 9999.0, false, Scale(1.0));
        assert_eq!(s.scroll, 600.0);
        // Tabs scrolled out of the strip are not hit.
        assert_eq!(s.hit(Point::new(10.0, 10.0)), Some(TabHit::Tab(TabKey::Doc(4))));
        assert_eq!(s.hit(Point::new(410.0, 10.0)), Some(TabHit::Plus));
    }

    #[test]
    fn reorder_target_uses_the_other_tabs_centres() {
        let area = Rect::new(0.0, 0.0, 1000.0, 34.0);
        let mut k = keys(3);
        k.push(TabKey::Loading(9));
        // Tabs 1 [0,100), 2 [100,300), 3 [300,400), loading [400,500).
        let s = layout_tabs(
            area,
            &k,
            &[100.0, 200.0, 100.0, 100.0],
            Some(0),
            0.0,
            false,
            Scale(1.0),
        );
        let d1 = TabKey::Doc(1);
        assert_eq!(s.reorder_target(d1, 50.0), 0);
        assert_eq!(s.reorder_target(d1, 199.0), 0);
        assert_eq!(s.reorder_target(d1, 201.0), 1);
        assert_eq!(s.reorder_target(d1, 900.0), 2, "loading tabs do not count");
        assert_eq!(s.reorder_target(TabKey::Doc(3), 10.0), 0);
    }
}
