//! Every operation of the keyboard table and the menus (spec 05 §7.5, §7.6). Shortcuts and
//! menu items map to the same [`Action`], which `App::run_action` carries out. Pure.

use super::input::{Key, Modifiers};
use pettan_core::command::Tool;
use pettan_core::model::{BlendMode, DocId, LayerId};

/// Export file format of the export panel and the save dialog (spec 05 §7.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExportFormat {
    #[default]
    Jpeg,
    Png,
    Tiff,
}

impl ExportFormat {
    pub const ALL: [ExportFormat; 3] = [ExportFormat::Jpeg, ExportFormat::Png, ExportFormat::Tiff];
    pub const LABELS: &'static [&'static str] = &["JPEG", "PNG", "TIFF"];

    /// The `format` argument of `export` / `export_quick`.
    pub fn as_str(self) -> &'static str {
        match self {
            ExportFormat::Jpeg => "jpeg",
            ExportFormat::Png => "png",
            ExportFormat::Tiff => "tiff",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Jpeg => "jpg",
            ExportFormat::Png => "png",
            ExportFormat::Tiff => "tif",
        }
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&f| f == self).unwrap_or(0)
    }

    pub fn from_index(i: usize) -> ExportFormat {
        Self::ALL.get(i).copied().unwrap_or_default()
    }
}

const NTH_TAB_KEYS: [&str; 9] = [
    "Ctrl+1", "Ctrl+2", "Ctrl+3", "Ctrl+4", "Ctrl+5", "Ctrl+6", "Ctrl+7", "Ctrl+8", "Ctrl+9",
];

/// An operation of the GUI. Most become one `Command`; some open a dialog or a menu.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    Open,
    ExportDialog,
    QuickExport,
    CloseTab,
    NextTab,
    PrevTab,
    /// 0-based tab index (`Ctrl+1`〜`Ctrl+9`).
    NthTab(usize),
    Undo,
    Redo,
    Copy,
    PasteAsTab,
    PasteAsLayer,
    ZoomFit,
    ZoomActual,
    ZoomIn,
    ZoomOut,
    RotateCw,
    RotateCcw,
    FlipHorizontal,
    FlipVertical,
    /// The menu item of the compare view (the key works while held, spec 05 §7.5).
    ToggleCompare,
    ToggleRegions,
    AutoExtract,
    AutoStraighten,
    Tool(Tool),
    About,
    // Context menus (spec 05 §7.2, §7.4).
    CloseThisTab(DocId),
    CloseOtherTabs(DocId),
    CloseAllTabs,
    ExportTab(DocId),
    RenameLayer(LayerId),
    DeleteLayer(LayerId),
    SetBlend(LayerId, BlendMode),
}

impl Action {
    /// The shortcut shown next to the menu item (spec 05 §7.6).
    pub fn shortcut_label(self) -> Option<&'static str> {
        Some(match self {
            Action::Open => "Ctrl+O",
            Action::ExportDialog => "Ctrl+S",
            Action::QuickExport => "Ctrl+E",
            Action::CloseTab => "Ctrl+W",
            Action::NthTab(i) => NTH_TAB_KEYS.get(i)?,
            Action::NextTab => "Ctrl+Tab",
            Action::PrevTab => "Ctrl+Shift+Tab",
            Action::Undo => "Ctrl+Z",
            Action::Redo => "Ctrl+Y",
            Action::Copy => "Ctrl+C",
            Action::PasteAsTab => "Ctrl+V",
            Action::PasteAsLayer => "Ctrl+Shift+V",
            Action::ZoomFit => "0",
            Action::ZoomActual => "1",
            Action::ZoomIn => "+",
            Action::ZoomOut => "-",
            Action::RotateCw => "R",
            Action::RotateCcw => "Shift+R",
            Action::FlipHorizontal => "H",
            Action::FlipVertical => "Shift+H",
            Action::ToggleCompare => "\\",
            Action::ToggleRegions => "D",
            Action::AutoExtract => "Ctrl+D",
            Action::AutoStraighten => "Ctrl+L",
            Action::Tool(Tool::Move) => "V",
            Action::Tool(Tool::Crop) => "C",
            Action::Tool(Tool::Straighten) => "S",
            _ => return None,
        })
    }
}

/// The keyboard table of spec 05 §7.5. `\` (compare) and `Enter` / `Esc` / arrows (tools)
/// are handled by the app directly because they depend on the key being held or the tool.
pub fn action_for_key(key: Key, m: Modifiers) -> Option<Action> {
    let ctrl = m.ctrl && !m.alt;
    let plain = !m.ctrl && !m.alt;
    let a = match key {
        Key::Char('O') if ctrl && !m.shift => Action::Open,
        Key::Char('S') if ctrl => Action::ExportDialog,
        Key::Char('E') if ctrl && !m.shift => Action::QuickExport,
        Key::Char('W') if ctrl && !m.shift => Action::CloseTab,
        Key::Tab if ctrl => {
            if m.shift {
                Action::PrevTab
            } else {
                Action::NextTab
            }
        }
        Key::Char(c @ '1'..='9') if ctrl && !m.shift => Action::NthTab(c as usize - '1' as usize),
        Key::Char('Z') if ctrl => {
            if m.shift {
                Action::Redo
            } else {
                Action::Undo
            }
        }
        Key::Char('Y') if ctrl && !m.shift => Action::Redo,
        Key::Char('C') if ctrl && !m.shift => Action::Copy,
        Key::Char('V') if ctrl => {
            if m.shift {
                Action::PasteAsLayer
            } else {
                Action::PasteAsTab
            }
        }
        Key::Char('D') if ctrl && !m.shift => Action::AutoExtract,
        Key::Char('L') if ctrl && !m.shift => Action::AutoStraighten,
        Key::Char('0') if plain && !m.shift => Action::ZoomFit,
        Key::Char('1') if plain && !m.shift => Action::ZoomActual,
        // "+" is Shift+";" on Japanese keyboards.
        Key::Plus if plain => Action::ZoomIn,
        Key::Minus if plain => Action::ZoomOut,
        Key::Char('R') if plain => {
            if m.shift {
                Action::RotateCcw
            } else {
                Action::RotateCw
            }
        }
        Key::Char('H') if plain => {
            if m.shift {
                Action::FlipVertical
            } else {
                Action::FlipHorizontal
            }
        }
        Key::Char('D') if plain && !m.shift => Action::ToggleRegions,
        Key::Char('V') if plain && !m.shift => Action::Tool(Tool::Move),
        Key::Char('C') if plain && !m.shift => Action::Tool(Tool::Crop),
        Key::Char('S') if plain && !m.shift => Action::Tool(Tool::Straighten),
        _ => return None,
    };
    Some(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL: Modifiers = Modifiers {
        ctrl: true,
        shift: false,
        alt: false,
    };
    const CTRL_SHIFT: Modifiers = Modifiers {
        ctrl: true,
        shift: true,
        alt: false,
    };
    const SHIFT: Modifiers = Modifiers {
        ctrl: false,
        shift: true,
        alt: false,
    };
    const NONE: Modifiers = Modifiers {
        ctrl: false,
        shift: false,
        alt: false,
    };

    #[test]
    fn tab_and_zoom_keys() {
        assert_eq!(action_for_key(Key::Char('O'), CTRL), Some(Action::Open));
        assert_eq!(action_for_key(Key::Char('O'), NONE), None);
        assert_eq!(action_for_key(Key::Char('W'), CTRL), Some(Action::CloseTab));
        assert_eq!(action_for_key(Key::Tab, CTRL), Some(Action::NextTab));
        assert_eq!(action_for_key(Key::Tab, CTRL_SHIFT), Some(Action::PrevTab));
        assert_eq!(action_for_key(Key::Tab, NONE), None);
        assert_eq!(action_for_key(Key::Char('1'), CTRL), Some(Action::NthTab(0)));
        assert_eq!(action_for_key(Key::Char('9'), CTRL), Some(Action::NthTab(8)));
        assert_eq!(action_for_key(Key::Char('0'), NONE), Some(Action::ZoomFit));
        assert_eq!(action_for_key(Key::Char('1'), NONE), Some(Action::ZoomActual));
        assert_eq!(action_for_key(Key::Plus, SHIFT), Some(Action::ZoomIn));
        assert_eq!(action_for_key(Key::Minus, NONE), Some(Action::ZoomOut));
        assert_eq!(action_for_key(Key::Minus, CTRL), None);
    }

    #[test]
    fn editing_and_image_keys() {
        assert_eq!(action_for_key(Key::Char('S'), CTRL), Some(Action::ExportDialog));
        assert_eq!(
            action_for_key(Key::Char('S'), CTRL_SHIFT),
            Some(Action::ExportDialog)
        );
        assert_eq!(action_for_key(Key::Char('E'), CTRL), Some(Action::QuickExport));
        assert_eq!(action_for_key(Key::Char('Z'), CTRL), Some(Action::Undo));
        assert_eq!(action_for_key(Key::Char('Z'), CTRL_SHIFT), Some(Action::Redo));
        assert_eq!(action_for_key(Key::Char('Y'), CTRL), Some(Action::Redo));
        assert_eq!(action_for_key(Key::Char('C'), CTRL), Some(Action::Copy));
        assert_eq!(action_for_key(Key::Char('V'), CTRL), Some(Action::PasteAsTab));
        assert_eq!(
            action_for_key(Key::Char('V'), CTRL_SHIFT),
            Some(Action::PasteAsLayer)
        );
        assert_eq!(action_for_key(Key::Char('R'), NONE), Some(Action::RotateCw));
        assert_eq!(action_for_key(Key::Char('R'), SHIFT), Some(Action::RotateCcw));
        assert_eq!(action_for_key(Key::Char('H'), NONE), Some(Action::FlipHorizontal));
        assert_eq!(action_for_key(Key::Char('H'), SHIFT), Some(Action::FlipVertical));
        assert_eq!(action_for_key(Key::Char('D'), NONE), Some(Action::ToggleRegions));
        assert_eq!(action_for_key(Key::Char('D'), CTRL), Some(Action::AutoExtract));
        assert_eq!(action_for_key(Key::Char('L'), CTRL), Some(Action::AutoStraighten));
        assert_eq!(
            action_for_key(Key::Char('V'), NONE),
            Some(Action::Tool(Tool::Move))
        );
        assert_eq!(
            action_for_key(Key::Char('C'), NONE),
            Some(Action::Tool(Tool::Crop))
        );
        assert_eq!(
            action_for_key(Key::Char('S'), NONE),
            Some(Action::Tool(Tool::Straighten))
        );
    }

    #[test]
    fn every_key_action_has_a_label() {
        let keys = [
            Key::Char('O'),
            Key::Char('S'),
            Key::Char('E'),
            Key::Char('W'),
            Key::Char('Z'),
            Key::Char('Y'),
            Key::Char('C'),
            Key::Char('V'),
            Key::Char('R'),
            Key::Char('H'),
            Key::Char('D'),
            Key::Char('L'),
            Key::Char('0'),
            Key::Char('1'),
            Key::Plus,
            Key::Minus,
            Key::Tab,
        ];
        for k in keys {
            for m in [NONE, SHIFT, CTRL, CTRL_SHIFT] {
                if let Some(a) = action_for_key(k, m) {
                    assert!(a.shortcut_label().is_some(), "{a:?}");
                }
            }
        }
    }

    #[test]
    fn export_formats() {
        assert_eq!(ExportFormat::from_index(2), ExportFormat::Tiff);
        assert_eq!(ExportFormat::from_index(9), ExportFormat::Jpeg);
        assert_eq!(ExportFormat::Png.index(), 1);
        assert_eq!(ExportFormat::Tiff.extension(), "tif");
        assert_eq!(ExportFormat::Jpeg.as_str(), "jpeg");
    }
}
