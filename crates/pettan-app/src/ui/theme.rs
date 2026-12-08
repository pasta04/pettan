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
