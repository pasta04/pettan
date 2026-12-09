//! Layout, hit-testing and drawing of the UI (spec 05 §7).
//!
//! Everything here is plain Rust on `pettan_core::geom` types (spec 05 §1.1): no Win32 or
//! Direct2D types. Drawing goes through [`Painter`], implemented for Direct2D in `win/`.
//! All coordinates are physical pixels; DIPs are converted with [`Scale`].

pub mod actions;
pub mod canvas;
pub mod cursor_image;
pub mod input;
pub mod menu;
pub mod overlay;
pub mod panel;
pub mod panel_adjust;
pub mod panel_export;
pub mod panel_layers;
pub mod statusbar;
pub mod tabbar;
pub mod theme;
pub mod toolbar;
pub mod tools;
pub mod widgets;

use pettan_core::geom::{Point, Rect, Size};

pub use canvas::CanvasModel;
pub use statusbar::BUSY_TEXT;
pub use tabbar::{TabHit, TabItem, TabKey, TabStrip};
pub use tools::ToolsModel;

/// sRGB colour with straight alpha.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn hex(rgb: u32) -> Color {
        Color {
            r: (rgb >> 16) as u8,
            g: (rgb >> 8) as u8,
            b: rgb as u8,
            a: 255,
        }
    }

    pub const fn with_alpha(self, a: u8) -> Color {
        Color { a, ..self }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextAlign {
    Leading,
    Center,
    Trailing,
}

/// Text is laid out in one line, vertically centred in its rectangle, and clipped.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextStyle {
    /// Font size in physical pixels.
    pub size: f64,
    pub align: TextAlign,
}

/// The drawing surface. Implemented on `ID2D1RenderTarget` in `win/` (spec 05 §1.1).
pub trait Painter {
    fn fill_rect(&mut self, r: Rect, color: Color);
    fn stroke_rect(&mut self, r: Rect, color: Color, width: f64);
    fn fill_rounded_rect(&mut self, r: Rect, radius: f64, color: Color);
    fn line(&mut self, a: Point, b: Point, color: Color, width: f64);
    fn polygon(&mut self, points: &[Point], fill: Option<Color>, stroke: Option<(Color, f64)>);
    /// An open path through `points` (toolbar icons, spec 05 §7.3). The default draws the
    /// segments one by one; Direct2D draws one path so the joints are clean.
    fn polyline(&mut self, points: &[Point], color: Color, width: f64) {
        for w in points.windows(2) {
            self.line(w[0], w[1], color, width);
        }
    }
    fn text(&mut self, s: &str, r: Rect, style: TextStyle, color: Color);
    fn measure_text(&mut self, s: &str, style: TextStyle) -> Size;
    fn push_clip(&mut self, r: Rect);
    fn pop_clip(&mut self);
    /// The canvas checkerboard (spec 05 §6.2): `dark` over `area`, `light` on every other
    /// `cell`-pixel square counted from `origin`. A large canvas has thousands of squares, so
    /// Direct2D fills the area once with a tiled pattern instead (issue #5).
    fn fill_checker(&mut self, area: Rect, origin: Point, cell: f64, dark: Color, light: Color) {
        canvas::fill_checker_squares(self, area, origin, cell, dark, light);
    }
    /// Draws the latest render result (spec 05 §6.2).
    fn draw_canvas_bitmap(&mut self, dest: Rect, opacity: f64, nearest: bool);
    /// Draws the underlay, the render of the whole canvas (spec 05 §6.2).
    fn draw_canvas_underlay(&mut self, dest: Rect, nearest: bool);
}

/// DIP → physical pixel factor (`GetDpiForWindow / 96`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scale(pub f64);

impl Scale {
    pub fn from_dpi(dpi: u32) -> Scale {
        Scale(if dpi == 0 { 1.0 } else { dpi as f64 / 96.0 })
    }

    /// A DIP length in whole pixels, so edges stay crisp.
    pub fn px(self, dip: f64) -> f64 {
        (dip * self.0).round()
    }

    /// A line width in whole pixels, never thinner than one.
    pub fn line(self, dip: f64) -> f64 {
        self.px(dip).max(1.0)
    }
}

/// Rectangles of the window's parts (spec 05 §7.1), in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    pub client: Rect,
    pub tabbar: Rect,
    pub menu_button: Rect,
    pub tabs: Rect,
    pub toolbar: Rect,
    pub canvas: Rect,
    pub panel: Rect,
    pub statusbar: Rect,
}

impl Layout {
    /// Lays out a client area of `client` pixels. Parts shrink (never below zero) when the
    /// window is smaller than its minimum, e.g. with `--window-size`.
    pub fn compute(client: Size, scale: Scale) -> Layout {
        let w = client.width.max(0.0);
        let h = client.height.max(0.0);
        let tab_h = scale.px(theme::TABBAR_HEIGHT).min(h);
        let status_h = scale.px(theme::STATUSBAR_HEIGHT).min(h - tab_h);
        let middle_y = tab_h;
        let middle_h = h - tab_h - status_h;
        let tool_w = scale.px(theme::TOOLBAR_WIDTH).min(w);
        let panel_w = scale.px(theme::PANEL_WIDTH).min(w - tool_w);
        let menu_w = scale.px(theme::MENU_BUTTON_WIDTH).min(w);
        Layout {
            client: Rect::new(0.0, 0.0, w, h),
            tabbar: Rect::new(0.0, 0.0, w, tab_h),
            menu_button: Rect::new(0.0, 0.0, menu_w, tab_h),
            tabs: Rect::new(menu_w, 0.0, w - menu_w, tab_h),
            toolbar: Rect::new(0.0, middle_y, tool_w, middle_h),
            canvas: Rect::new(tool_w, middle_y, w - tool_w - panel_w, middle_h),
            panel: Rect::new(w - panel_w, middle_y, panel_w, middle_h),
            statusbar: Rect::new(0.0, h - status_h, w, status_h),
        }
    }

    /// The part under `p`, for routing mouse input.
    pub fn hit(&self, p: Point) -> Option<Part> {
        let parts = [
            (self.menu_button, Part::MenuButton),
            (self.tabs, Part::Tabs),
            (self.toolbar, Part::Toolbar),
            (self.canvas, Part::Canvas),
            (self.panel, Part::Panel),
            (self.statusbar, Part::StatusBar),
        ];
        parts
            .iter()
            .find(|(r, _)| !r.is_empty() && r.contains(p))
            .map(|&(_, part)| part)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    MenuButton,
    Tabs,
    Toolbar,
    Canvas,
    Panel,
    StatusBar,
}

/// A transient message at the bottom of the canvas (spec 05 §7.8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub message: String,
    pub error: bool,
}

/// Where a toast whose text is `text_width` pixels wide goes inside `canvas`.
pub fn toast_rect(canvas: Rect, text_width: f64, scale: Scale) -> Rect {
    let pad = scale.px(theme::TOAST_PADDING);
    let h = scale.px(theme::TOAST_HEIGHT);
    let max_w = (canvas.width - 2.0 * pad).max(0.0);
    let w = (text_width.ceil() + 2.0 * pad).min(max_w);
    let x = (canvas.x + (canvas.width - w) / 2.0).round();
    let y = canvas.bottom() - scale.px(theme::TOAST_BOTTOM_MARGIN) - h;
    Rect::new(x, y, w, h)
}

/// What the frame shows besides its fixed parts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FrameModel {
    /// Status bar values of the active document.
    pub image: Option<ImageInfo>,
    /// At least one job is running (spec 05 §4).
    pub busy: bool,
    pub toast: Option<Toast>,
    pub canvas: Option<CanvasModel>,
    pub tabs: Vec<TabItem>,
    pub tab_scroll: f64,
    /// Scroll the tab strip so the active tab is visible (it just changed).
    pub reveal_active_tab: bool,
    pub hover: Option<TabHit>,
    /// The right panel (spec 05 §7.4).
    pub panel: panel::PanelModel,
    /// Toolbar, crop frame, straighten line and detected regions (spec 05 §7.3, §7.9, §8).
    pub tools: ToolsModel,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImageInfo {
    pub width: u32,
    pub height: u32,
    pub dpi: f64,
    pub zoom: f64,
    /// Frame angle in degrees.
    pub angle: f64,
    /// Canvas pixel under the mouse.
    pub cursor: Option<(i64, i64)>,
    /// Number of valid detected regions, when there is a detection result.
    pub detections: Option<usize>,
}

/// Geometry of what was drawn, for hit-testing the next input against the screen.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Painted {
    pub tabs: TabStrip,
    pub toast: Option<Rect>,
    pub panel: panel::PanelGeom,
}

fn text_style(scale: Scale, size_dip: f64, align: TextAlign) -> TextStyle {
    TextStyle {
        size: scale.px(size_dip),
        align,
    }
}

/// Draws the whole window (spec 05 §7.1) and returns what input is hit-tested against.
pub fn paint_frame(p: &mut dyn Painter, layout: &Layout, scale: Scale, model: &FrameModel) -> Painted {
    use theme::*;
    p.fill_rect(layout.client, BACKGROUND);
    if let Some(c) = &model.canvas {
        canvas::paint_canvas(p, c, scale);
        tools::paint_overlays(p, &c.view, &model.tools, scale);
    }
    for r in [layout.tabbar, layout.toolbar, layout.panel, layout.statusbar] {
        p.fill_rect(r, PANEL);
    }

    let bw = scale.line(BORDER_WIDTH);
    let t = layout.tabbar;
    p.fill_rect(Rect::new(t.x, t.bottom() - bw, t.width, bw), BORDER);
    let tb = layout.toolbar;
    p.fill_rect(Rect::new(tb.right() - bw, tb.y, bw, tb.height), BORDER);
    let pn = layout.panel;
    p.fill_rect(Rect::new(pn.x, pn.y, bw, pn.height), BORDER);
    let sb = layout.statusbar;
    p.fill_rect(Rect::new(sb.x, sb.y, sb.width, bw), BORDER);
    let mb = layout.menu_button;
    p.fill_rect(Rect::new(mb.right() - bw, mb.y, bw, mb.height - bw), BORDER);
    let toolbar_layout = toolbar::ToolbarLayout::compute(layout.toolbar, scale);
    toolbar::paint_toolbar(p, &toolbar_layout, &model.tools.toolbar, scale);

    p.text(
        "≡",
        layout.menu_button,
        text_style(scale, MENU_GLYPH_SIZE, TextAlign::Center),
        TEXT,
    );
    let tabs = tabbar::paint_tabs(
        p,
        layout.tabs,
        &model.tabs,
        model.tab_scroll,
        model.reveal_active_tab,
        model.hover,
        scale,
    );

    let pad = scale.px(STATUS_PADDING);
    let inner = Rect::new(
        sb.x + pad,
        sb.y + bw,
        (sb.width - 2.0 * pad).max(0.0),
        (sb.height - bw).max(0.0),
    );
    statusbar::paint_status(p, inner, model, scale);
    let panel = panel::paint_panel(p, layout.panel, &model.panel, scale);

    let mut toast_rect_out = None;
    if let Some(toast) = &model.toast {
        let style = text_style(scale, FONT_SIZE, TextAlign::Center);
        let size = p.measure_text(&toast.message, style);
        let r = toast_rect(layout.canvas, size.width, scale);
        if !r.is_empty() {
            p.fill_rounded_rect(r, scale.px(TOAST_RADIUS), TOAST_BACKGROUND);
            if toast.error {
                let bar = Rect::new(r.x, r.y, scale.px(TOAST_ERROR_BAR), r.height);
                p.push_clip(r);
                p.fill_rounded_rect(bar, scale.px(TOAST_RADIUS).min(bar.width), WARNING);
                p.pop_clip();
            }
            let pad = scale.px(TOAST_PADDING);
            let text_r = Rect::new(r.x + pad, r.y, (r.width - 2.0 * pad).max(0.0), r.height);
            p.text(&toast.message, text_r, style, TEXT);
            toast_rect_out = Some(r);
        }
    }
    if let Some(b) = model.tools.toolbar.hover {
        // Last, so the tooltip lies over the canvas.
        toolbar::paint_tooltip(p, &toolbar_layout, layout.toolbar, layout.client, b, scale);
    }
    Painted {
        tabs,
        toast: toast_rect_out,
        panel,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_at_100_percent() {
        let l = Layout::compute(Size::new(1400.0, 900.0), Scale(1.0));
        assert_eq!(l.tabbar, Rect::new(0.0, 0.0, 1400.0, 34.0));
        assert_eq!(l.menu_button, Rect::new(0.0, 0.0, 34.0, 34.0));
        assert_eq!(l.tabs, Rect::new(34.0, 0.0, 1366.0, 34.0));
        assert_eq!(l.toolbar, Rect::new(0.0, 34.0, 44.0, 842.0));
        assert_eq!(l.canvas, Rect::new(44.0, 34.0, 1068.0, 842.0));
        assert_eq!(l.panel, Rect::new(1112.0, 34.0, 288.0, 842.0));
        assert_eq!(l.statusbar, Rect::new(0.0, 876.0, 1400.0, 24.0));
    }

    #[test]
    fn layout_scales_and_tiles_the_window() {
        let l = Layout::compute(Size::new(2000.0, 1200.0), Scale::from_dpi(144));
        assert_eq!(l.tabbar.height, 51.0);
        assert_eq!(l.toolbar.width, 66.0);
        assert_eq!(l.panel.width, 432.0);
        assert_eq!(l.statusbar.height, 36.0);
        // The middle row is exactly covered by toolbar, canvas and panel.
        assert_eq!(l.toolbar.width + l.canvas.width + l.panel.width, 2000.0);
        assert_eq!(l.tabbar.height + l.canvas.height + l.statusbar.height, 1200.0);
        assert_eq!(l.canvas.right(), l.panel.x);
    }

    #[test]
    fn layout_never_goes_negative() {
        let l = Layout::compute(Size::new(200.0, 40.0), Scale(1.0));
        for r in [l.tabbar, l.toolbar, l.canvas, l.panel, l.statusbar] {
            assert!(r.width >= 0.0 && r.height >= 0.0, "{r:?}");
        }
        assert_eq!(l.canvas.width, 0.0);
    }

    #[test]
    fn hit_testing() {
        let l = Layout::compute(Size::new(1400.0, 900.0), Scale(1.0));
        assert_eq!(l.hit(Point::new(10.0, 10.0)), Some(Part::MenuButton));
        assert_eq!(l.hit(Point::new(100.0, 10.0)), Some(Part::Tabs));
        assert_eq!(l.hit(Point::new(10.0, 100.0)), Some(Part::Toolbar));
        assert_eq!(l.hit(Point::new(500.0, 400.0)), Some(Part::Canvas));
        assert_eq!(l.hit(Point::new(1200.0, 400.0)), Some(Part::Panel));
        assert_eq!(l.hit(Point::new(700.0, 890.0)), Some(Part::StatusBar));
        assert_eq!(l.hit(Point::new(-1.0, 10.0)), None);
    }

    #[test]
    fn scale_rounding() {
        assert_eq!(Scale::from_dpi(120).px(34.0), 43.0);
        assert_eq!(Scale(1.0).line(0.4), 1.0);
        assert_eq!(Scale::from_dpi(0), Scale(1.0));
    }

    #[test]
    fn toast_is_centred_and_bounded() {
        let canvas = Rect::new(44.0, 34.0, 1000.0, 800.0);
        let r = toast_rect(canvas, 200.0, Scale(1.0));
        assert_eq!(r, Rect::new(44.0 + 384.0, 834.0 - 24.0 - 32.0, 232.0, 32.0));
        let r = toast_rect(canvas, 5000.0, Scale(1.0));
        assert_eq!(r.width, 968.0);
        assert!(r.x >= canvas.x);
    }

    /// Records calls so drawing can be checked without a GPU.
    #[derive(Default)]
    struct Recorder {
        fills: Vec<(Rect, Color)>,
        texts: Vec<String>,
        clips: i32,
        bitmaps: Vec<(Rect, bool)>,
        underlays: Vec<Rect>,
    }

    impl Painter for Recorder {
        fn fill_rect(&mut self, r: Rect, color: Color) {
            self.fills.push((r, color));
        }
        fn stroke_rect(&mut self, _: Rect, _: Color, _: f64) {}
        fn fill_rounded_rect(&mut self, r: Rect, _: f64, color: Color) {
            self.fills.push((r, color));
        }
        fn line(&mut self, _: Point, _: Point, _: Color, _: f64) {}
        fn polygon(&mut self, _: &[Point], _: Option<Color>, _: Option<(Color, f64)>) {}
        fn text(&mut self, s: &str, _: Rect, _: TextStyle, _: Color) {
            self.texts.push(s.to_string());
        }
        fn measure_text(&mut self, s: &str, style: TextStyle) -> Size {
            Size::new(s.chars().count() as f64 * style.size, style.size)
        }
        fn push_clip(&mut self, _: Rect) {
            self.clips += 1;
        }
        fn pop_clip(&mut self) {
            self.clips -= 1;
        }
        fn draw_canvas_bitmap(&mut self, dest: Rect, _: f64, nearest: bool) {
            self.bitmaps.push((dest, nearest));
        }
        fn draw_canvas_underlay(&mut self, dest: Rect, _: bool) {
            self.underlays.push(dest);
        }
    }

    #[test]
    fn paints_bars_status_and_toast() {
        let l = Layout::compute(Size::new(1400.0, 900.0), Scale(1.0));
        let mut rec = Recorder::default();
        let model = FrameModel {
            image: Some(ImageInfo {
                width: 4960,
                height: 7016,
                dpi: 600.0,
                zoom: 0.25,
                angle: 0.0,
                cursor: None,
                detections: None,
            }),
            busy: true,
            toast: Some(Toast {
                message: "開けません".into(),
                error: true,
            }),
            tabs: vec![TabItem {
                key: TabKey::Doc(1),
                title: "scan.png".into(),
                dirty: true,
                active: true,
            }],
            ..FrameModel::default()
        };
        let painted = paint_frame(&mut rec, &l, Scale(1.0), &model);
        assert_eq!(painted.tabs.tabs.len(), 1);
        assert!(painted.toast.is_some());
        assert!(rec.texts.contains(&"● scan.png".to_string()));
        assert_eq!(rec.fills[0], (l.client, theme::BACKGROUND));
        assert!(rec.fills.contains(&(l.panel, theme::PANEL)));
        assert!(rec.fills.iter().any(|&(_, c)| c == theme::WARNING));
        assert_eq!(rec.clips, 0);
        assert!(rec.texts.contains(&"4960 × 7016 px".to_string()));
        assert!(rec.texts.contains(&"25%".to_string()));
        assert!(rec.texts.contains(&BUSY_TEXT.to_string()));
        assert!(rec.texts.contains(&"開けません".to_string()));
    }

    #[test]
    fn outside_mode_fills_the_viewport_with_checkerboard() {
        // Crop and straighten tools (spec 05 §6.3): the checkerboard covers the whole viewport,
        // not just the canvas, so areas without pixels read as transparent.
        use crate::view::{CanvasView, ViewState};
        let l = Layout::compute(Size::new(1400.0, 900.0), Scale(1.0));
        let v = ViewState {
            zoom: 1.0,
            center: Point::new(50.0, 50.0),
            fit: false,
        };
        let view = CanvasView::new(l.canvas, Size::new(100.0, 100.0), &v);
        let dest = view.rect_to_screen(Rect::new(-200.0, -200.0, 500.0, 500.0));
        let mut model = FrameModel {
            canvas: Some(CanvasModel {
                view,
                bitmap: Some(dest),
                underlay: None,
                outside: true,
            }),
            ..FrameModel::default()
        };
        let mut rec = Recorder::default();
        paint_frame(&mut rec, &l, Scale(1.0), &model);
        assert!(rec.fills.contains(&(l.canvas, theme::CHECKER_DARK)));
        assert_eq!(rec.bitmaps, vec![(dest, false)]);
        assert_eq!(rec.clips, 0);
        // Without it, only the canvas gets the checkerboard.
        model.canvas.as_mut().unwrap().outside = false;
        let mut rec = Recorder::default();
        paint_frame(&mut rec, &l, Scale(1.0), &model);
        assert!(rec
            .fills
            .contains(&(view.canvas_on_screen(), theme::CHECKER_DARK)));
        assert!(!rec.fills.contains(&(l.canvas, theme::CHECKER_DARK)));
        assert_eq!(rec.clips, 0);
    }

    #[test]
    fn paints_the_canvas_with_checkerboard_and_bitmap() {
        use crate::view::{CanvasView, ViewState};
        let l = Layout::compute(Size::new(1400.0, 900.0), Scale(1.0));
        let v = ViewState {
            zoom: 4.0,
            center: Point::new(50.0, 50.0),
            fit: false,
        };
        let view = CanvasView::new(l.canvas, Size::new(100.0, 100.0), &v);
        let dest = view.canvas_on_screen();
        let model = FrameModel {
            canvas: Some(CanvasModel {
                view,
                bitmap: Some(dest),
                underlay: None,
                outside: false,
            }),
            ..FrameModel::default()
        };
        let mut rec = Recorder::default();
        paint_frame(&mut rec, &l, Scale(1.0), &model);
        // 400 × 400 px of canvas: dark underneath, then 8 px light squares.
        assert!(rec.fills.contains(&(dest, theme::CHECKER_DARK)));
        let light = rec
            .fills
            .iter()
            .filter(|(_, c)| *c == theme::CHECKER_LIGHT)
            .count();
        assert_eq!(light, 50 * 50 / 2);
        assert_eq!(rec.bitmaps, vec![(dest, true)]);
        assert_eq!(rec.clips, 0);
    }

    #[test]
    fn the_underlay_shows_only_where_the_latest_result_does_not_reach() {
        use crate::view::{CanvasView, ViewState};
        // Issue #22: zoomed out after a render at 400%, the result covers a small part.
        let l = Layout::compute(Size::new(1400.0, 900.0), Scale(1.0));
        let v = ViewState {
            zoom: 2.0,
            center: Point::new(50.0, 50.0),
            fit: false,
        };
        let view = CanvasView::new(l.canvas, Size::new(100.0, 100.0), &v);
        let canvas = view.canvas_on_screen();
        let dest = view.rect_to_screen(Rect::new(25.0, 25.0, 50.0, 50.0));
        let mut model = FrameModel {
            canvas: Some(CanvasModel {
                view,
                bitmap: Some(dest),
                underlay: Some(canvas),
                outside: false,
            }),
            ..FrameModel::default()
        };
        let mut rec = Recorder::default();
        paint_frame(&mut rec, &l, Scale(1.0), &model);
        // Drawn once per piece around the result, each clipped; then the result on top.
        assert_eq!(rec.underlays, vec![canvas; 4]);
        assert_eq!(rec.bitmaps, vec![(dest, false)]);
        assert_eq!(rec.clips, 0);

        // A result covering the canvas leaves nothing for the underlay.
        model.canvas.as_mut().unwrap().bitmap = Some(canvas);
        let mut rec = Recorder::default();
        paint_frame(&mut rec, &l, Scale(1.0), &model);
        assert!(rec.underlays.is_empty());
        // No result yet: the underlay fills the canvas.
        model.canvas.as_mut().unwrap().bitmap = None;
        let mut rec = Recorder::default();
        paint_frame(&mut rec, &l, Scale(1.0), &model);
        assert_eq!(rec.underlays, vec![canvas]);
    }
}
