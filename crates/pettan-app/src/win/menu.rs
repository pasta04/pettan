//! Popup menus with `TrackPopupMenu` (spec 05 §7.6). The entries come from `ui::menu`.

use crate::ui::actions::Action;
use crate::ui::menu::MenuEntry;
use windows::core::HSTRING;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, SetForegroundWindow, TrackPopupMenu, HMENU, MF_CHECKED,
    MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    TPM_TOPALIGN,
};

/// Appends `entries` to `menu`; item ids are 1-based indices into `actions`.
fn build(menu: HMENU, entries: &[MenuEntry], actions: &mut Vec<Action>) -> windows::core::Result<()> {
    for e in entries {
        // SAFETY: `menu` is a live popup menu; the strings outlive each call.
        unsafe {
            match e {
                MenuEntry::Separator => AppendMenuW(menu, MF_SEPARATOR, 0, None)?,
                MenuEntry::Item {
                    action,
                    label,
                    enabled,
                    checked,
                } => {
                    actions.push(*action);
                    let mut flags = MF_STRING;
                    if !enabled {
                        flags |= MF_GRAYED;
                    }
                    if *checked {
                        flags |= MF_CHECKED;
                    }
                    let text = HSTRING::from(MenuEntry::display_text(*action, label));
                    AppendMenuW(menu, flags, actions.len(), &text)?;
                }
                MenuEntry::Sub { label, entries } => {
                    let sub = CreatePopupMenu()?;
                    build(sub, entries, actions)?;
                    // The parent owns the submenu from here on (DestroyMenu frees both).
                    AppendMenuW(menu, MF_POPUP, sub.0 as usize, &HSTRING::from(label.as_str()))?;
                }
            }
        }
    }
    Ok(())
}

/// Shows the menu at client point `at` of `hwnd` and returns the chosen action. Runs a
/// modal loop: the caller must not hold `App` (spec 05 §4.1).
pub fn popup(hwnd: HWND, entries: &[MenuEntry], at: (i32, i32)) -> Option<Action> {
    let mut actions = Vec::new();
    // SAFETY: the menu is created, shown and destroyed here; the point is a live local.
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        if build(menu, entries, &mut actions).is_err() {
            let _ = DestroyMenu(menu);
            return None;
        }
        let mut pt = POINT { x: at.0, y: at.1 };
        let _ = ClientToScreen(hwnd, &mut pt);
        // Without this the menu does not close when clicking elsewhere.
        let _ = SetForegroundWindow(hwnd);
        let id = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            None,
            hwnd,
            None,
        )
        .0;
        let _ = DestroyMenu(menu);
        usize::try_from(id)
            .ok()
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| actions.get(i).copied())
    }
}
