//! Colours and dimensions (spec 05 §7.1). Dimensions are DIPs (96 DPI pixels).

use super::Color;

pub const BACKGROUND: Color = Color::hex(0x1e1e1e);
pub const PANEL: Color = Color::hex(0x2b2b2b);
pub const BORDER: Color = Color::hex(0x3c3c3c);
pub const TEXT: Color = Color::hex(0xe6e6e6);
pub const TEXT_WEAK: Color = Color::hex(0x9a9a9a);
pub const ACCENT: Color = Color::hex(0x4c9aff);
pub const HOVER: Color = Color::hex(0x383838);
pub const WARNING: Color = Color::hex(0xff6b6b);

pub const TABBAR_HEIGHT: f64 = 34.0;
pub const MENU_BUTTON_WIDTH: f64 = 34.0;
pub const TOOLBAR_WIDTH: f64 = 44.0;
pub const PANEL_WIDTH: f64 = 288.0;
pub const STATUSBAR_HEIGHT: f64 = 24.0;
pub const BORDER_WIDTH: f64 = 1.0;

pub const MIN_WINDOW_WIDTH: f64 = 800.0;
pub const MIN_WINDOW_HEIGHT: f64 = 500.0;

/// "Yu Gothic UI" 12 DIP, falling back to "Segoe UI" (spec 05 §7).
pub const FONT_FAMILY: &str = "Yu Gothic UI";
pub const FONT_FALLBACK: &str = "Segoe UI";
pub const FONT_SIZE: f64 = 12.0;
pub const MENU_GLYPH_SIZE: f64 = 16.0;

/// Spacing inside the status bar between items and around its text.
pub const STATUS_PADDING: f64 = 8.0;

/// Toast (spec 05 §7.8).
pub const TOAST_HEIGHT: f64 = 32.0;
pub const TOAST_BOTTOM_MARGIN: f64 = 24.0;
pub const TOAST_PADDING: f64 = 16.0;
pub const TOAST_RADIUS: f64 = 6.0;
pub const TOAST_ERROR_BAR: f64 = 4.0;
pub const TOAST_SECONDS: u64 = 5;
pub const TOAST_BACKGROUND: Color = Color::hex(0x383838);

/// Tab bar (spec 05 §7.2).
pub const TAB_MIN_WIDTH: f64 = 80.0;
pub const TAB_MAX_WIDTH: f64 = 220.0;
/// Space left of the title and right of the close button.
pub const TAB_PADDING: f64 = 10.0;
/// Gap between the title and the close button.
pub const TAB_GAP: f64 = 6.0;
pub const TAB_CLOSE_SIZE: f64 = 18.0;
pub const TAB_UNDERLINE: f64 = 2.0;
pub const TAB_PLUS_WIDTH: f64 = 34.0;
/// Horizontal scroll of the tab strip per wheel notch.
pub const TAB_WHEEL_STEP: f64 = 60.0;
pub const TAB_GLYPH_SIZE: f64 = 14.0;

/// Canvas (spec 05 §6.2).
pub const CHECKER_CELL: f64 = 8.0;
pub const CHECKER_DARK: Color = Color::hex(0x3a3a3a);
pub const CHECKER_LIGHT: Color = Color::hex(0x444444);
/// From this zoom on, canvas pixels are drawn as squares (nearest neighbour).
pub const NEAREST_ZOOM: f64 = 4.0;
/// Pan per wheel notch with Shift / Alt (spec 05 §7.5).
pub const WHEEL_PAN_STEP: f64 = 64.0;

/// Widgets of the right panel (spec 05 §7.4).
pub const BUTTON: Color = Color::hex(0x3a3a3a);
pub const BUTTON_HOVER: Color = Color::hex(0x474747);
pub const BUTTON_RADIUS: f64 = 3.0;
pub const BUTTON_HEIGHT: f64 = 24.0;
pub const BUTTON_GAP: f64 = 6.0;
/// Space left and right of a button label.
pub const BUTTON_TEXT_PADDING: f64 = 8.0;
pub const FIELD: Color = Color::hex(0x232323);
pub const FIELD_HEIGHT: f64 = 20.0;
pub const FIELD_PADDING: f64 = 4.0;
pub const SELECTION: Color = Color::hex(0x2f5f9e);
pub const CHECK_SIZE: f64 = 14.0;
pub const CHECK_BORDER: Color = Color::hex(0x6a6a6a);
pub const SLIDER_LABEL_WIDTH: f64 = 96.0;
pub const SLIDER_FIELD_WIDTH: f64 = 48.0;
/// Between the bar and the numeric field.
pub const SLIDER_GAP: f64 = 8.0;
pub const SLIDER_BAR_HEIGHT: f64 = 3.0;
pub const SLIDER_BAR: Color = Color::hex(0x4a4a4a);
pub const SLIDER_KNOB: f64 = 12.0;
pub const KNOB: Color = Color::hex(0xc8c8c8);
pub const PANEL_PADDING: f64 = 10.0;
pub const ROW_HEIGHT: f64 = 26.0;
pub const LAYER_ROW_HEIGHT: f64 = 32.0;
pub const SECTION_HEADER_HEIGHT: f64 = 30.0;
/// A sub-heading of the adjustment section ("光", "レベル", …).
pub const GROUP_HEIGHT: f64 = 22.0;
/// Space after the last row of an open section.
pub const SECTION_GAP: f64 = 8.0;
pub const SCROLLBAR_WIDTH: f64 = 6.0;
pub const SCROLLBAR: Color = Color::hex(0x555555);
/// Panel scroll per wheel notch.
pub const PANEL_WHEEL_STEP: f64 = 52.0;
/// A press turns into a drag (tab or layer reordering) after moving this far.
pub const DRAG_THRESHOLD: f64 = 4.0;
/// Insertion marker while reordering.
pub const DROP_MARKER: f64 = 2.0;

/// Move tool (spec 05 §8.1).
pub const HANDLE_SIZE: f64 = 8.0;
/// Extra reach around a handle for hit-testing.
pub const HANDLE_SLOP: f64 = 3.0;
pub const OUTLINE: Color = Color::hex(0x4c9aff);
pub const HANDLE_FILL: Color = Color::hex(0xffffff);
/// Rotation snaps to this with Shift.
pub const ROTATE_SNAP_DEG: f64 = 15.0;
