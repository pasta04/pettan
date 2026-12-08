//! OS-independent input events and the keyboard shortcuts (spec 05 §1.1, §7.5). The Win32
//! messages are translated into these in `win/window.rs`.

use super::actions::ExportFormat;
use super::menu::MenuEntry;
use pettan_core::geom::Point;
use pettan_core::model::DocId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

/// Keys the UI reacts to. Letters are upper case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Tab,
    Space,
    Plus,
    Minus,
    Enter,
    Escape,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    /// `\` (compare view while held, spec 05 §7.5).
    Backslash,
    Other,
}

/// Positions are window client pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Input {
    MouseMove {
        pos: Point,
        mods: Modifiers,
    },
    MouseDown {
        pos: Point,
        button: MouseButton,
        mods: Modifiers,
    },
    MouseUp {
        pos: Point,
        button: MouseButton,
    },
    /// The pointer left the window.
    MouseLeave,
    /// The window lost the mouse capture: any drag ends.
    CaptureLost,
    /// `notches` > 0: wheel turned away from the user (or tilted right when `horizontal`).
    Wheel {
        pos: Point,
        notches: f64,
        horizontal: bool,
        mods: Modifiers,
    },
    KeyDown {
        key: Key,
        mods: Modifiers,
    },
    KeyUp {
        key: Key,
    },
    /// A typed character (`WM_CHAR`), for text fields. Control characters are not sent.
    Char(char),
    /// The second press of a double click (`WM_LBUTTONDBLCLK`), sent instead of `MouseDown`.
    DoubleClick {
        pos: Point,
        mods: Modifiers,
    },
}

/// What the window has to do after an input, outside the borrow of `App` (spec 05 §4.1).
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// Show the open dialog and open the chosen files as new tabs.
    OpenDialog,
    /// Show the open dialog and add the chosen files as image layers of the active tab.
    AddLayerDialog,
    /// Show the save dialog for `doc` and export there (spec 05 §7.6).
    SaveDialog(SaveRequest),
    /// Ask about unsaved changes before closing these tabs, one after another (spec 05 §7.6).
    ConfirmClose(Vec<DocId>),
    /// Show a popup menu at a window point (`TrackPopupMenu`, spec 05 §7.6).
    Menu { entries: Vec<MenuEntry>, at: Point },
    /// Read the clipboard and paste it as a new tab or a new layer (spec 05 §7.6).
    Paste { as_layer: bool },
    /// Show the version information.
    About,
}

/// What the save dialog is for.
#[derive(Debug, Clone, PartialEq)]
pub struct SaveRequest {
    pub doc: DocId,
    /// Proposed file name with extension (spec 05 §7.6).
    pub file_name: String,
    /// Folder to start in (the folder of the source file).
    pub folder: Option<String>,
    pub format: ExportFormat,
    pub quality: u32,
    /// What to do once the export succeeded.
    pub then: AfterExport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterExport {
    Nothing,
    /// Close the tab (the unsaved-changes dialog chose "書き出す").
    CloseTab,
    /// Close the window (the same, when quitting).
    Quit,
}
