//! Contents of the main menu and the context menus (spec 05 §7.2, §7.4, §7.6). Pure: the
//! window turns these into a `TrackPopupMenu` popup and reports the chosen [`Action`].

use super::actions::Action;
use pettan_core::command::Tool;
use pettan_core::model::{BlendMode, DocId, LayerId};

#[derive(Debug, Clone, PartialEq)]
pub enum MenuEntry {
    Item {
        action: Action,
        label: String,
        enabled: bool,
        checked: bool,
    },
    Separator,
    Sub {
        label: String,
        entries: Vec<MenuEntry>,
    },
}

impl MenuEntry {
    fn item(action: Action, label: &str, enabled: bool) -> MenuEntry {
        MenuEntry::Item {
            action,
            label: label.to_string(),
            enabled,
            checked: false,
        }
    }

    fn check(action: Action, label: &str, enabled: bool, checked: bool) -> MenuEntry {
        MenuEntry::Item {
            action,
            label: label.to_string(),
            enabled,
            checked,
        }
    }

    /// The text of a popup item: the label, then a tab and the shortcut (the OS menu
    /// right-aligns what follows the tab).
    pub fn display_text(action: Action, label: &str) -> String {
        match action.shortcut_label() {
            Some(k) => format!("{label}\t{k}"),
            None => label.to_string(),
        }
    }

    /// Every action in this entry and its submenus, in order.
    pub fn actions(entries: &[MenuEntry]) -> Vec<Action> {
        let mut out = Vec::new();
        for e in entries {
            match e {
                MenuEntry::Item { action, .. } => out.push(*action),
                MenuEntry::Sub { entries, .. } => out.extend(MenuEntry::actions(entries)),
                MenuEntry::Separator => {}
            }
        }
        out
    }
}

/// What decides which items are enabled or checked.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MenuState {
    pub has_doc: bool,
    pub tabs: usize,
    pub can_undo: bool,
    pub can_redo: bool,
    pub compare: bool,
    pub show_regions: bool,
    pub tool: Option<Tool>,
}

/// The "≡" menu: every operation of spec 05 §7.5 by section, then the version information.
pub fn main_menu(s: &MenuState) -> Vec<MenuEntry> {
    use MenuEntry as E;
    let d = s.has_doc;
    let file = vec![
        E::item(Action::Open, "開く…", true),
        E::item(Action::ExportDialog, "書き出し…", d),
        E::item(Action::QuickExport, "クイック書き出し", d),
        E::Separator,
        E::item(Action::CloseTab, "タブを閉じる", d),
    ];
    let edit = vec![
        E::item(Action::Undo, "元に戻す", d && s.can_undo),
        E::item(Action::Redo, "やり直す", d && s.can_redo),
        E::Separator,
        E::item(Action::Copy, "コピー", d),
        E::item(Action::PasteAsTab, "貼り付け(新規タブ)", true),
        E::item(Action::PasteAsLayer, "貼り付け(新規レイヤー)", d),
    ];
    let image = vec![
        E::item(Action::RotateCw, "右に 90 度回転", d),
        E::item(Action::RotateCcw, "左に 90 度回転", d),
        E::item(Action::FlipHorizontal, "左右反転", d),
        E::item(Action::FlipVertical, "上下反転", d),
        E::Separator,
        E::item(Action::AutoExtract, "自動切り出し", d),
        E::item(Action::AutoStraighten, "自動水平化", d),
    ];
    let tool = |t: Tool, label: &str| E::check(Action::Tool(t), label, true, s.tool == Some(t));
    let view = vec![
        E::item(Action::ZoomFit, "全体表示", d),
        E::item(Action::ZoomActual, "100%", d),
        E::item(Action::ZoomIn, "拡大", d),
        E::item(Action::ZoomOut, "縮小", d),
        E::Separator,
        E::check(Action::ToggleCompare, "補正前を表示", true, s.compare),
        E::check(Action::ToggleRegions, "検出枠を表示", true, s.show_regions),
        E::Separator,
        E::item(Action::NextTab, "次のタブ", s.tabs > 1),
        E::item(Action::PrevTab, "前のタブ", s.tabs > 1),
        E::Sub {
            label: "n 番目のタブ".to_string(),
            entries: (0..9)
                .map(|i| E::item(Action::NthTab(i), &format!("{} 番目のタブ", i + 1), i < s.tabs))
                .collect(),
        },
        E::Separator,
        tool(Tool::Hand, "手のひらツール"),
        tool(Tool::Move, "移動ツール"),
        tool(Tool::Crop, "切り抜きツール"),
        tool(Tool::Straighten, "水平化ツール"),
    ];
    let sub = |label: &str, entries| E::Sub {
        label: label.to_string(),
        entries,
    };
    vec![
        sub("ファイル", file),
        sub("編集", edit),
        sub("画像", image),
        sub("表示", view),
        E::Separator,
        E::item(Action::About, "バージョン情報", true),
    ]
}

/// Right click on a tab (spec 05 §7.2).
pub fn tab_menu(doc: DocId, tabs: usize) -> Vec<MenuEntry> {
    use MenuEntry as E;
    vec![
        E::item(Action::CloseThisTab(doc), "閉じる", true),
        E::item(Action::CloseOtherTabs(doc), "他を閉じる", tabs > 1),
        E::item(Action::CloseAllTabs, "すべて閉じる", true),
        E::Separator,
        E::item(Action::ExportTab(doc), "書き出し…", true),
    ]
}

/// Right click on a layer row (spec 05 §7.4).
pub fn layer_menu(layer: LayerId, can_delete: bool) -> Vec<MenuEntry> {
    vec![
        MenuEntry::item(Action::RenameLayer(layer), "改名", true),
        MenuEntry::item(Action::DeleteLayer(layer), "削除", can_delete),
    ]
}

pub const BLEND_MODES: [BlendMode; 7] = [
    BlendMode::Normal,
    BlendMode::Multiply,
    BlendMode::Screen,
    BlendMode::Overlay,
    BlendMode::Darken,
    BlendMode::Lighten,
    BlendMode::Difference,
];

pub fn blend_label(b: BlendMode) -> &'static str {
    match b {
        BlendMode::Normal => "通常",
        BlendMode::Multiply => "乗算",
        BlendMode::Screen => "スクリーン",
        BlendMode::Overlay => "オーバーレイ",
        BlendMode::Darken => "比較(暗)",
        BlendMode::Lighten => "比較(明)",
        BlendMode::Difference => "差の絶対値",
    }
}

/// The blend mode popup of the layer panel, with the current mode checked.
pub fn blend_menu(layer: LayerId, current: BlendMode) -> Vec<MenuEntry> {
    BLEND_MODES
        .iter()
        .map(|&b| MenuEntry::check(Action::SetBlend(layer, b), blend_label(b), true, b == current))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::actions::action_for_key;
    use crate::ui::input::{Key, Modifiers};

    #[test]
    fn main_menu_lists_every_keyboard_operation() {
        let s = MenuState {
            has_doc: true,
            tabs: 2,
            can_undo: true,
            can_redo: false,
            tool: Some(Tool::Crop),
            ..MenuState::default()
        };
        let menu = main_menu(&s);
        let actions = MenuEntry::actions(&menu);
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
            Key::Char('F'),
            Key::Char('D'),
            Key::Char('L'),
            Key::Char('0'),
            Key::Char('1'),
            Key::Plus,
            Key::Minus,
            Key::Tab,
        ];
        for k in keys {
            for (ctrl, shift) in [(false, false), (false, true), (true, false), (true, true)] {
                let m = Modifiers {
                    ctrl,
                    shift,
                    alt: false,
                };
                if let Some(a) = action_for_key(k, m) {
                    assert!(actions.contains(&a), "{a:?} missing from the main menu");
                }
            }
        }
        assert!(actions.contains(&Action::ToggleCompare));
        assert!(actions.contains(&Action::About));
        // Enabled and checked states follow the state.
        let find = |a: Action| {
            fn walk(es: &[MenuEntry], a: Action) -> Option<(bool, bool)> {
                es.iter().find_map(|e| match e {
                    MenuEntry::Item {
                        action,
                        enabled,
                        checked,
                        ..
                    } if *action == a => Some((*enabled, *checked)),
                    MenuEntry::Sub { entries, .. } => walk(entries, a),
                    _ => None,
                })
            }
            walk(&menu, a).unwrap()
        };
        assert_eq!(find(Action::Undo), (true, false));
        assert_eq!(find(Action::Redo), (false, false));
        assert_eq!(find(Action::Tool(Tool::Crop)), (true, true));
        assert_eq!(find(Action::Tool(Tool::Move)), (true, false));
    }

    #[test]
    fn display_text_has_the_shortcut_after_a_tab() {
        assert_eq!(
            MenuEntry::display_text(Action::Undo, "元に戻す"),
            "元に戻す\tCtrl+Z"
        );
        assert_eq!(
            MenuEntry::display_text(Action::About, "バージョン情報"),
            "バージョン情報"
        );
    }

    #[test]
    fn context_menus() {
        let m = tab_menu(3, 1);
        assert_eq!(MenuEntry::actions(&m)[0], Action::CloseThisTab(3));
        assert!(matches!(m[1], MenuEntry::Item { enabled: false, .. }));
        let m = blend_menu(2, BlendMode::Screen);
        assert_eq!(m.len(), 7);
        assert!(matches!(&m[2], MenuEntry::Item { checked: true, label, .. } if label == "スクリーン"));
        let m = layer_menu(5, false);
        assert!(matches!(m[1], MenuEntry::Item { enabled: false, .. }));
    }
}
