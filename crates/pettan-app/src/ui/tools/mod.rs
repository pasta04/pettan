//! Canvas tools (spec 05 §8) and what they draw over the canvas. Pure.
//!
//! Move (§8.1), crop (§8.2), straighten (§8.3), the detection overlay (§7.9) and the keys of
//! spec 05 §7.5 that belong to the toolbar and the tools.

pub mod crop;
pub mod move_tool;
pub mod straighten;

use super::input::{Key, Modifiers};
use super::toolbar::{ToolButton, ToolbarModel};
use super::{overlay, Painter, Scale};
use crate::view::CanvasView;
use pettan_core::command::Tool;
use pettan_core::geom::{Point, RotRect};
use pettan_core::model::Region;

/// What the toolbar and the tools show in a frame.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToolsModel {
    pub toolbar: ToolbarModel,
    /// The crop frame (canvas coordinates) while the crop tool is active on a document.
    pub crop: Option<CropModel>,
    /// The straighten line being drawn, in window pixels.
    pub line: Option<(Point, Point)>,
    /// Detected regions to outline (spec 05 §7.9).
    pub regions: Vec<Region>,
    /// Handles of the selected image layer for the move tool, in window pixels (spec 05 §8.1).
    pub move_handles: Option<[Point; 8]>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CropModel {
    pub rect: RotRect,
    /// Being turned: the guides become a 9 × 9 grid (spec 05 §8.2).
    pub rotating: bool,
}

/// Keys of spec 05 §7.5 handled by the toolbar and the tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolShortcut {
    /// The same as clicking the toolbar button.
    Button(ToolButton),
    /// `D`: `set_show_regions` without `on` (toggle).
    ToggleRegions,
    /// `Enter`: confirm inside a tool.
    Confirm,
    /// `Esc`: cancel inside a tool.
    Cancel,
}

pub fn tool_shortcut(key: Key, m: Modifiers) -> Option<ToolShortcut> {
    use ToolShortcut::*;
    let plain = !m.ctrl && !m.alt && !m.shift;
    let shift_only = m.shift && !m.ctrl && !m.alt;
    let ctrl_only = m.ctrl && !m.shift && !m.alt;
    Some(match key {
        Key::Char('V') if plain => Button(ToolButton::Tool(Tool::Move)),
        Key::Char('C') if plain => Button(ToolButton::Tool(Tool::Crop)),
        Key::Char('S') if plain => Button(ToolButton::Tool(Tool::Straighten)),
        Key::Char('R') if plain => Button(ToolButton::RotateRight),
        Key::Char('R') if shift_only => Button(ToolButton::RotateLeft),
        Key::Char('H') if plain => Button(ToolButton::FlipHorizontal),
        Key::Char('H') if shift_only => Button(ToolButton::FlipVertical),
        Key::Char('D') if plain => ToggleRegions,
        Key::Char('D') if ctrl_only => Button(ToolButton::AutoExtract),
        Key::Char('L') if ctrl_only => Button(ToolButton::AutoStraighten),
        Key::Enter if plain => Confirm,
        Key::Escape if plain => Cancel,
        _ => return None,
    })
}

/// Draws regions, the crop frame and the straighten line over the canvas viewport.
pub fn paint_overlays(p: &mut dyn Painter, cv: &CanvasView, m: &ToolsModel, scale: Scale) {
    if cv.viewport.is_empty() {
        return;
    }
    p.push_clip(cv.viewport);
    overlay::paint_regions(p, cv, &m.regions, scale);
    if let Some(c) = &m.crop {
        crop::paint_crop(p, cv, &c.rect, c.rotating, scale);
    }
    if let Some((a, b)) = m.line {
        straighten::paint_line(p, a, b, scale);
    }
    if let Some(h) = &m.move_handles {
        move_tool::paint(p, h, scale);
    }
    p.pop_clip();
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Modifiers = Modifiers {
        ctrl: false,
        shift: false,
        alt: false,
    };
    const SHIFT: Modifiers = Modifiers { shift: true, ..NONE };
    const CTRL: Modifiers = Modifiers { ctrl: true, ..NONE };

    #[test]
    fn keys_of_the_tools() {
        use ToolShortcut::*;
        let k = |c| Key::Char(c);
        assert_eq!(
            tool_shortcut(k('V'), NONE),
            Some(Button(ToolButton::Tool(Tool::Move)))
        );
        assert_eq!(
            tool_shortcut(k('C'), NONE),
            Some(Button(ToolButton::Tool(Tool::Crop)))
        );
        assert_eq!(
            tool_shortcut(k('S'), NONE),
            Some(Button(ToolButton::Tool(Tool::Straighten)))
        );
        // Ctrl+C / Ctrl+S / Ctrl+V are copy, export and paste (T5-1), not tools.
        assert_eq!(tool_shortcut(k('C'), CTRL), None);
        assert_eq!(tool_shortcut(k('S'), CTRL), None);
        assert_eq!(tool_shortcut(k('V'), CTRL), None);
        assert_eq!(tool_shortcut(k('R'), NONE), Some(Button(ToolButton::RotateRight)));
        assert_eq!(tool_shortcut(k('R'), SHIFT), Some(Button(ToolButton::RotateLeft)));
        assert_eq!(
            tool_shortcut(k('H'), NONE),
            Some(Button(ToolButton::FlipHorizontal))
        );
        assert_eq!(
            tool_shortcut(k('H'), SHIFT),
            Some(Button(ToolButton::FlipVertical))
        );
        assert_eq!(tool_shortcut(k('D'), NONE), Some(ToggleRegions));
        assert_eq!(tool_shortcut(k('D'), CTRL), Some(Button(ToolButton::AutoExtract)));
        assert_eq!(
            tool_shortcut(k('L'), CTRL),
            Some(Button(ToolButton::AutoStraighten))
        );
        assert_eq!(tool_shortcut(k('L'), NONE), None);
        assert_eq!(tool_shortcut(Key::Enter, NONE), Some(Confirm));
        assert_eq!(tool_shortcut(Key::Escape, NONE), Some(Cancel));
        assert_eq!(tool_shortcut(k('Z'), CTRL), None);
    }
}
