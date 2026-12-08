//! Left toolbar (spec 05 §7.3): four tool buttons, a separator and the one-click
//! operations, each with a tooltip. Layout, hit-testing and the icon shapes are pure; the
//! icons are drawn as paths through [`Painter`].

use super::{text_style, theme, Color, Painter, Scale, TextAlign};
use pettan_core::command::{Command, Tool};
use pettan_core::geom::{Point, Rect};
use pettan_core::ops::{Axis, Quarter};

/// Button side, in DIPs (spec 05 §7.3).
pub const BUTTON_SIZE: f64 = 36.0;
/// Space above the first button and between buttons.
pub const BUTTON_GAP: f64 = 4.0;
/// Space above and below the separator.
pub const SEPARATOR_MARGIN: f64 = 6.0;
pub const BUTTON_RADIUS: f64 = 4.0;
/// Icons are designed on a 24-unit grid shown at this size (DIPs).
pub const ICON_SIZE: f64 = 20.0;
pub const ICON_STROKE: f64 = 1.5;
/// Tooltip: gap from the toolbar, height and side padding.
pub const TOOLTIP_GAP: f64 = 6.0;
pub const TOOLTIP_HEIGHT: f64 = 24.0;
pub const TOOLTIP_PADDING: f64 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolButton {
    Tool(Tool),
    RotateLeft,
    RotateRight,
    FlipHorizontal,
    FlipVertical,
    AutoExtract,
    AutoStraighten,
}

/// Top to bottom; a separator follows the tools (spec 05 §7.3).
pub const BUTTONS: [ToolButton; 10] = [
    ToolButton::Tool(Tool::Hand),
    ToolButton::Tool(Tool::Move),
    ToolButton::Tool(Tool::Crop),
    ToolButton::Tool(Tool::Straighten),
    ToolButton::RotateLeft,
    ToolButton::RotateRight,
    ToolButton::FlipHorizontal,
    ToolButton::FlipVertical,
    ToolButton::AutoExtract,
    ToolButton::AutoStraighten,
];

impl ToolButton {
    pub fn name(self) -> &'static str {
        match self {
            ToolButton::Tool(Tool::Hand) => "手のひら",
            ToolButton::Tool(Tool::Move) => "移動",
            ToolButton::Tool(Tool::Crop) => "切り抜き",
            ToolButton::Tool(Tool::Straighten) => "水平化",
            ToolButton::RotateLeft => "左に 90 度回転",
            ToolButton::RotateRight => "右に 90 度回転",
            ToolButton::FlipHorizontal => "左右反転",
            ToolButton::FlipVertical => "上下反転",
            ToolButton::AutoExtract => "自動切り出し",
            ToolButton::AutoStraighten => "自動水平化",
        }
    }

    /// The key of spec 05 §7.5.
    pub fn shortcut(self) -> &'static str {
        match self {
            ToolButton::Tool(Tool::Hand) => "H",
            ToolButton::Tool(Tool::Move) => "V",
            ToolButton::Tool(Tool::Crop) => "C",
            ToolButton::Tool(Tool::Straighten) => "S",
            ToolButton::RotateLeft => "Shift+R",
            ToolButton::RotateRight => "R",
            ToolButton::FlipHorizontal => "F",
            ToolButton::FlipVertical => "Shift+F",
            ToolButton::AutoExtract => "Ctrl+D",
            ToolButton::AutoStraighten => "Ctrl+L",
        }
    }

    pub fn tooltip(self) -> String {
        format!("{} ({})", self.name(), self.shortcut())
    }

    pub fn is_tool(self) -> bool {
        matches!(self, ToolButton::Tool(_))
    }

    /// The command the button (or its key) dispatches.
    pub fn command(self) -> Command {
        match self {
            ToolButton::Tool(tool) => Command::SetTool { tool },
            ToolButton::RotateLeft => Command::Rotate90 {
                document_id: None,
                direction: Quarter::Ccw,
            },
            ToolButton::RotateRight => Command::Rotate90 {
                document_id: None,
                direction: Quarter::Cw,
            },
            ToolButton::FlipHorizontal => Command::Flip {
                document_id: None,
                axis: Axis::Horizontal,
            },
            ToolButton::FlipVertical => Command::Flip {
                document_id: None,
                axis: Axis::Vertical,
            },
            ToolButton::AutoExtract => Command::AutoExtract { document_id: None },
            ToolButton::AutoStraighten => Command::AutoStraighten {
                document_id: None,
                method: Default::default(),
            },
        }
    }
}

/// Where the buttons and the separator are, in window pixels.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToolbarLayout {
    pub buttons: Vec<(ToolButton, Rect)>,
    pub separator: Option<Rect>,
}

impl ToolbarLayout {
    /// Buttons that do not fit the toolbar's height are left out.
    pub fn compute(toolbar: Rect, scale: Scale) -> ToolbarLayout {
        let size = scale.px(BUTTON_SIZE).min(toolbar.width);
        let gap = scale.px(BUTTON_GAP);
        let x = (toolbar.x + (toolbar.width - size) / 2.0).floor();
        let mut y = toolbar.y + gap;
        let mut out = ToolbarLayout::default();
        for b in BUTTONS {
            if !b.is_tool() && out.separator.is_none() {
                let m = scale.px(SEPARATOR_MARGIN);
                let line = scale.line(theme::BORDER_WIDTH);
                let sep = Rect::new(x, y - gap + m, size, line);
                y = sep.bottom() + m;
                if sep.bottom() > toolbar.bottom() {
                    break;
                }
                out.separator = Some(sep);
            }
            let r = Rect::new(x, y, size, size);
            if r.bottom() > toolbar.bottom() || size <= 0.0 {
                break;
            }
            out.buttons.push((b, r));
            y = r.bottom() + gap;
        }
        out
    }

    pub fn hit(&self, p: Point) -> Option<ToolButton> {
        self.buttons.iter().find(|(_, r)| r.contains(p)).map(|&(b, _)| b)
    }

    pub fn rect_of(&self, b: ToolButton) -> Option<Rect> {
        self.buttons.iter().find(|(x, _)| *x == b).map(|&(_, r)| r)
    }
}

/// What the toolbar shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ToolbarModel {
    pub tool: Tool,
    /// The one-click operations need a document.
    pub has_document: bool,
    pub hover: Option<ToolButton>,
}

impl Default for ToolbarModel {
    fn default() -> Self {
        ToolbarModel {
            tool: Tool::Hand,
            has_document: false,
            hover: None,
        }
    }
}

impl ToolbarModel {
    pub fn enabled(&self, b: ToolButton) -> bool {
        b.is_tool() || self.has_document
    }
}

/// One stroke of an icon, on the 24-unit grid.
#[derive(Debug, Clone, PartialEq)]
pub enum Stroke {
    /// An open path.
    Line(Vec<(f64, f64)>),
    /// A closed outline.
    Outline(Vec<(f64, f64)>),
    /// A filled closed shape.
    Fill(Vec<(f64, f64)>),
}

/// `n + 1` points on a circle around `(cx, cy)`, from angle `a0` to `a1` (degrees,
/// clockwise from the x axis).
fn arc(cx: f64, cy: f64, r: f64, a0: f64, a1: f64, n: usize) -> Vec<(f64, f64)> {
    (0..=n)
        .map(|i| {
            let a = (a0 + (a1 - a0) * i as f64 / n as f64).to_radians();
            (cx + r * a.cos(), cy + r * a.sin())
        })
        .collect()
}

/// A filled arrow head with its tip at `tip`, pointing along `(dx, dy)` (unit vector).
fn head(tip: (f64, f64), (dx, dy): (f64, f64), len: f64, half: f64) -> Stroke {
    let base = (tip.0 - dx * len, tip.1 - dy * len);
    Stroke::Fill(vec![
        tip,
        (base.0 - dy * half, base.1 + dx * half),
        (base.0 + dy * half, base.1 - dx * half),
    ])
}

fn mirror_x(strokes: Vec<Stroke>) -> Vec<Stroke> {
    map_points(strokes, |(x, y)| (24.0 - x, y))
}

fn transpose(strokes: Vec<Stroke>) -> Vec<Stroke> {
    map_points(strokes, |(x, y)| (y, x))
}

fn map_points(strokes: Vec<Stroke>, f: impl Fn((f64, f64)) -> (f64, f64)) -> Vec<Stroke> {
    let m = |v: Vec<(f64, f64)>| v.into_iter().map(&f).collect();
    strokes
        .into_iter()
        .map(|s| match s {
            Stroke::Line(v) => Stroke::Line(m(v)),
            Stroke::Outline(v) => Stroke::Outline(m(v)),
            Stroke::Fill(v) => Stroke::Fill(m(v)),
        })
        .collect()
}

fn flip_icon() -> Vec<Stroke> {
    vec![
        Stroke::Line(vec![(12.0, 2.0), (12.0, 22.0)]),
        Stroke::Fill(vec![(10.0, 5.0), (10.0, 19.0), (2.0, 19.0)]),
        Stroke::Outline(vec![(14.0, 5.0), (14.0, 19.0), (22.0, 19.0)]),
    ]
}

/// An open hand: four fingers, the thumb on the left and the palm.
fn hand_icon() -> Vec<Stroke> {
    // A finger from the palm line up to a rounded tip of radius 1.5.
    let finger = |x: f64, top: f64| {
        let mut v = vec![(x - 1.5, 12.0)];
        v.extend(arc(x, top, 1.5, 180.0, 360.0, 8));
        v.push((x + 1.5, 12.0));
        Stroke::Line(v)
    };
    // The thumb leans out to the left, tip centred on (3.4, 12.8).
    let mut thumb = vec![(5.9, 18.4)];
    thumb.extend(arc(3.4, 12.8, 1.2, 145.0, 325.0, 8));
    thumb.extend([(5.0, 13.0), (5.0, 12.0)]);
    vec![
        finger(6.5, 6.0),
        finger(9.5, 3.5),
        finger(12.5, 4.0),
        finger(15.5, 6.5),
        Stroke::Line(thumb),
        Stroke::Line(vec![
            (5.9, 18.4),
            (8.0, 21.5),
            (15.0, 21.5),
            (17.0, 17.0),
            (17.0, 12.0),
        ]),
    ]
}

fn rotate_right_icon() -> Vec<Stroke> {
    // From the lower left over the top to the right, head pointing down.
    let path = arc(12.0, 13.0, 8.0, 150.0, 355.0, 24);
    let end = (
        12.0 + 8.0 * 2f64.to_radians().cos(),
        13.0 + 8.0 * 2f64.to_radians().sin(),
    );
    let mut s = vec![Stroke::Line(path)];
    s.push(head((end.0, end.1 + 1.5), (0.0, 1.0), 5.0, 3.5));
    s
}

fn rotated_square(cx: f64, cy: f64, half: f64, deg: f64) -> Vec<(f64, f64)> {
    let (s, c) = deg.to_radians().sin_cos();
    [(-half, -half), (half, -half), (half, half), (-half, half)]
        .iter()
        .map(|&(x, y)| (cx + c * x - s * y, cy + s * x + c * y))
        .collect()
}

/// The icon of each button (spec 05 §7.3 for the tools).
pub fn icon(b: ToolButton) -> Vec<Stroke> {
    match b {
        ToolButton::Tool(Tool::Hand) => hand_icon(),
        // Cross of arrows.
        ToolButton::Tool(Tool::Move) => vec![
            Stroke::Line(vec![(12.0, 5.0), (12.0, 19.0)]),
            Stroke::Line(vec![(5.0, 12.0), (19.0, 12.0)]),
            head((12.0, 1.5), (0.0, -1.0), 5.0, 3.5),
            head((12.0, 22.5), (0.0, 1.0), 5.0, 3.5),
            head((1.5, 12.0), (-1.0, 0.0), 5.0, 3.5),
            head((22.5, 12.0), (1.0, 0.0), 5.0, 3.5),
        ],
        // Two L shapes.
        ToolButton::Tool(Tool::Crop) => vec![
            Stroke::Line(vec![(6.0, 1.0), (6.0, 18.0), (23.0, 18.0)]),
            Stroke::Line(vec![(1.0, 6.0), (18.0, 6.0), (18.0, 23.0)]),
        ],
        // A slanted line and a level one.
        ToolButton::Tool(Tool::Straighten) => vec![
            Stroke::Line(vec![(2.0, 20.0), (22.0, 20.0)]),
            Stroke::Line(vec![(3.0, 15.0), (21.0, 5.0)]),
            Stroke::Fill(arc(3.0, 15.0, 1.8, 0.0, 360.0, 12)),
            Stroke::Fill(arc(21.0, 5.0, 1.8, 0.0, 360.0, 12)),
        ],
        ToolButton::RotateRight => rotate_right_icon(),
        ToolButton::RotateLeft => mirror_x(rotate_right_icon()),
        ToolButton::FlipHorizontal => flip_icon(),
        ToolButton::FlipVertical => transpose(flip_icon()),
        // Several pieces inside a scanned page.
        ToolButton::AutoExtract => vec![
            Stroke::Line(vec![(1.0, 7.0), (1.0, 1.0), (7.0, 1.0)]),
            Stroke::Line(vec![(17.0, 1.0), (23.0, 1.0), (23.0, 7.0)]),
            Stroke::Line(vec![(23.0, 17.0), (23.0, 23.0), (17.0, 23.0)]),
            Stroke::Line(vec![(7.0, 23.0), (1.0, 23.0), (1.0, 17.0)]),
            Stroke::Outline(vec![(5.0, 5.0), (11.0, 5.0), (11.0, 13.0), (5.0, 13.0)]),
            Stroke::Outline(rotated_square(15.5, 15.0, 3.8, -12.0)),
        ],
        // A tilted page over a level line.
        ToolButton::AutoStraighten => vec![
            Stroke::Outline(rotated_square(12.0, 10.0, 6.0, -12.0)),
            Stroke::Line(vec![(2.0, 21.5), (22.0, 21.5)]),
        ],
    }
}

/// Draws the icon of `b` centred in `r`.
pub fn paint_icon(p: &mut dyn Painter, b: ToolButton, r: Rect, color: Color, scale: Scale) {
    let size = scale.px(ICON_SIZE);
    let k = size / 24.0;
    let o = Point::new(
        r.x + ((r.width - size) / 2.0).round(),
        r.y + ((r.height - size) / 2.0).round(),
    );
    let at = |v: &[(f64, f64)]| -> Vec<Point> {
        v.iter()
            .map(|&(x, y)| Point::new(o.x + x * k, o.y + y * k))
            .collect()
    };
    let w = (ICON_STROKE * scale.0).max(1.0);
    for s in icon(b) {
        match s {
            Stroke::Line(v) => p.polyline(&at(&v), color, w),
            Stroke::Outline(v) => p.polygon(&at(&v), None, Some((color, w))),
            Stroke::Fill(v) => p.polygon(&at(&v), Some(color), Some((color, w * 0.5))),
        }
    }
}

pub fn paint_toolbar(p: &mut dyn Painter, layout: &ToolbarLayout, m: &ToolbarModel, scale: Scale) {
    use theme::*;
    let radius = scale.px(BUTTON_RADIUS);
    for &(b, r) in &layout.buttons {
        let enabled = m.enabled(b);
        let selected = b == ToolButton::Tool(m.tool);
        if selected {
            p.fill_rounded_rect(r, radius, ACCENT);
        } else if enabled && m.hover == Some(b) {
            p.fill_rounded_rect(r, radius, HOVER);
        }
        let color = if enabled { TEXT } else { TEXT_WEAK.with_alpha(110) };
        paint_icon(p, b, r, color, scale);
    }
    if let Some(sep) = layout.separator {
        p.fill_rect(sep, BORDER);
    }
}

/// Where the tooltip of a button goes: right of the toolbar, vertically centred on the
/// button, kept inside the window.
pub fn tooltip_rect(button: Rect, toolbar: Rect, text_width: f64, client: Rect, scale: Scale) -> Rect {
    let h = scale.px(TOOLTIP_HEIGHT);
    let w = text_width.ceil() + 2.0 * scale.px(TOOLTIP_PADDING);
    let x = toolbar.right() + scale.px(TOOLTIP_GAP);
    let y = (button.center().y - h / 2.0).round();
    let y = y.min(client.bottom() - h).max(client.y);
    Rect::new(x, y, w, h)
}

pub fn paint_tooltip(
    p: &mut dyn Painter,
    layout: &ToolbarLayout,
    toolbar: Rect,
    client: Rect,
    b: ToolButton,
    scale: Scale,
) {
    let Some(br) = layout.rect_of(b) else { return };
    let style = text_style(scale, theme::FONT_SIZE, TextAlign::Center);
    let text = b.tooltip();
    let size = p.measure_text(&text, style);
    let r = tooltip_rect(br, toolbar, size.width, client, scale);
    p.fill_rounded_rect(r, scale.px(BUTTON_RADIUS), theme::TOAST_BACKGROUND);
    p.stroke_rect(r, theme::BORDER, scale.line(theme::BORDER_WIDTH));
    p.text(&text, r, style, theme::TEXT);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_are_stacked_with_a_separator_after_the_tools() {
        let tb = Rect::new(0.0, 34.0, 44.0, 842.0);
        let l = ToolbarLayout::compute(tb, Scale(1.0));
        assert_eq!(l.buttons.len(), 10);
        assert_eq!(
            l.buttons[0],
            (ToolButton::Tool(Tool::Hand), Rect::new(4.0, 38.0, 36.0, 36.0))
        );
        assert_eq!(l.buttons[1].1, Rect::new(4.0, 78.0, 36.0, 36.0));
        let sep = l.separator.unwrap();
        // Between the last tool and the first operation.
        assert!(sep.y > l.buttons[3].1.bottom() && sep.bottom() < l.buttons[4].1.y);
        assert_eq!(sep.y, l.buttons[3].1.bottom() + 6.0);
        assert_eq!(l.buttons[4].1.y, sep.bottom() + 6.0);
        assert!(l.buttons.last().unwrap().1.bottom() <= tb.bottom());
    }

    #[test]
    fn hit_testing_and_short_toolbars() {
        let tb = Rect::new(0.0, 34.0, 44.0, 842.0);
        let l = ToolbarLayout::compute(tb, Scale(1.0));
        assert_eq!(l.hit(Point::new(20.0, 50.0)), Some(ToolButton::Tool(Tool::Hand)));
        assert_eq!(l.hit(Point::new(20.0, 76.0)), None, "gap between buttons");
        let (b, r) = l.buttons[4];
        assert_eq!(l.hit(r.center()), Some(b));
        // A short window keeps only what fits.
        let l = ToolbarLayout::compute(Rect::new(0.0, 34.0, 44.0, 100.0), Scale(1.0));
        assert_eq!(l.buttons.len(), 2);
        assert!(l.separator.is_none());
        // 150%: buttons scale with the DPI.
        let l = ToolbarLayout::compute(Rect::new(0.0, 51.0, 66.0, 1200.0), Scale(1.5));
        assert_eq!(l.buttons[0].1, Rect::new(6.0, 57.0, 54.0, 54.0));
        assert_eq!(l.buttons.len(), 10);
        // The smallest window (500 DIP high: 442 for the toolbar) still shows every button.
        let l = ToolbarLayout::compute(Rect::new(0.0, 34.0, 44.0, 442.0), Scale(1.0));
        assert_eq!(l.buttons.len(), 10);
    }

    #[test]
    fn buttons_map_to_commands_and_tooltips() {
        assert!(matches!(
            ToolButton::Tool(Tool::Crop).command(),
            Command::SetTool { tool: Tool::Crop }
        ));
        assert!(matches!(
            ToolButton::RotateLeft.command(),
            Command::Rotate90 {
                document_id: None,
                direction: Quarter::Ccw
            }
        ));
        assert!(matches!(
            ToolButton::FlipVertical.command(),
            Command::Flip {
                axis: Axis::Vertical,
                ..
            }
        ));
        assert_eq!(ToolButton::FlipVertical.tooltip(), "上下反転 (Shift+F)");
        assert_eq!(ToolButton::Tool(Tool::Hand).tooltip(), "手のひら (H)");
        assert_eq!(ToolbarModel::default().tool, Tool::Hand);
        assert_eq!(ToolButton::AutoExtract.tooltip(), "自動切り出し (Ctrl+D)");
        let m = ToolbarModel::default();
        assert!(m.enabled(ToolButton::Tool(Tool::Straighten)));
        assert!(!m.enabled(ToolButton::AutoStraighten));
    }

    #[test]
    fn icons_stay_on_their_grid() {
        for b in BUTTONS {
            let strokes = icon(b);
            assert!(!strokes.is_empty());
            for s in strokes {
                let (Stroke::Line(v) | Stroke::Outline(v) | Stroke::Fill(v)) = s;
                assert!(v.len() >= 2, "{b:?}");
                for (x, y) in v {
                    assert!(
                        (0.0..=24.0).contains(&x) && (0.0..=24.0).contains(&y),
                        "{b:?}: {x}, {y}"
                    );
                }
            }
        }
    }

    #[test]
    fn tooltip_sits_beside_the_toolbar_inside_the_window() {
        let tb = Rect::new(0.0, 34.0, 44.0, 842.0);
        let client = Rect::new(0.0, 0.0, 1400.0, 900.0);
        let r = tooltip_rect(Rect::new(4.0, 38.0, 36.0, 36.0), tb, 100.0, client, Scale(1.0));
        assert_eq!(r, Rect::new(50.0, 44.0, 116.0, 24.0));
        let r = tooltip_rect(Rect::new(4.0, 890.0, 36.0, 36.0), tb, 100.0, client, Scale(1.0));
        assert_eq!(r.bottom(), 900.0);
    }
}
