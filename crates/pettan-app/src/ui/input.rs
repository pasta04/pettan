//! OS-independent input events and the keyboard shortcuts (spec 05 §1.1, §7.5). The Win32
//! messages are translated into these in `win/window.rs`.

use pettan_core::geom::Point;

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
    Other,
}

/// Positions are window client pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Input {
    MouseMove {
        pos: Point,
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
    /// The second press of a left double click, after its `MouseDown`.
    DoubleClick {
        pos: Point,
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
}

/// What the window has to do after an input, outside the borrow of `App` (spec 05 §4.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// Show the open dialog and open the chosen files as new tabs.
    OpenDialog,
}

/// Keyboard shortcuts handled so far (spec 05 §7.5). The rest come with T5-1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortcut {
    Open,
    CloseTab,
    NextTab,
    PrevTab,
    /// 0-based tab index (`Ctrl+1`〜`Ctrl+9`).
    NthTab(usize),
    ZoomFit,
    ZoomActual,
    ZoomIn,
    ZoomOut,
}

pub fn shortcut(key: Key, m: Modifiers) -> Option<Shortcut> {
    let plain = !m.ctrl && !m.alt;
    match key {
        Key::Char('O') if m.ctrl && !m.shift && !m.alt => Some(Shortcut::Open),
        Key::Char('W') if m.ctrl && !m.shift && !m.alt => Some(Shortcut::CloseTab),
        Key::Tab if m.ctrl && !m.alt => Some(if m.shift {
            Shortcut::PrevTab
        } else {
            Shortcut::NextTab
        }),
        Key::Char(c @ '1'..='9') if m.ctrl && !m.shift && !m.alt => {
            Some(Shortcut::NthTab(c as usize - '1' as usize))
        }
        Key::Char('0') if plain && !m.shift => Some(Shortcut::ZoomFit),
        Key::Char('1') if plain && !m.shift => Some(Shortcut::ZoomActual),
        Key::Plus if plain => Some(Shortcut::ZoomIn),
        Key::Minus if plain => Some(Shortcut::ZoomOut),
        _ => None,
    }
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
    const NONE: Modifiers = Modifiers {
        ctrl: false,
        shift: false,
        alt: false,
    };

    #[test]
    fn shortcuts() {
        assert_eq!(shortcut(Key::Char('O'), CTRL), Some(Shortcut::Open));
        assert_eq!(shortcut(Key::Char('O'), NONE), None);
        assert_eq!(shortcut(Key::Char('W'), CTRL), Some(Shortcut::CloseTab));
        assert_eq!(shortcut(Key::Tab, CTRL), Some(Shortcut::NextTab));
        assert_eq!(shortcut(Key::Tab, CTRL_SHIFT), Some(Shortcut::PrevTab));
        assert_eq!(shortcut(Key::Tab, NONE), None);
        assert_eq!(shortcut(Key::Char('1'), CTRL), Some(Shortcut::NthTab(0)));
        assert_eq!(shortcut(Key::Char('9'), CTRL), Some(Shortcut::NthTab(8)));
        assert_eq!(shortcut(Key::Char('0'), NONE), Some(Shortcut::ZoomFit));
        assert_eq!(shortcut(Key::Char('1'), NONE), Some(Shortcut::ZoomActual));
        // "+" is Shift+";" on Japanese keyboards.
        assert_eq!(
            shortcut(Key::Plus, Modifiers { shift: true, ..NONE }),
            Some(Shortcut::ZoomIn)
        );
        assert_eq!(shortcut(Key::Minus, NONE), Some(Shortcut::ZoomOut));
        assert_eq!(shortcut(Key::Minus, CTRL), None);
    }
}
