//! Mouse and keyboard input of the window (spec 05 §7.2, §7.5, §7.8). Pure: the window
//! translates Win32 messages into [`Input`] and carries out the returned [`Effect`].
//!
//! Anything that changes the session goes through [`App::dispatch`] as a command. Panning
//! and zooming around the cursor only change the view state, which is not a command.

use super::tools::ToolState;
use super::{App, Request};
use crate::ui::input::{shortcut, Effect, Input, Key, Modifiers, MouseButton, Shortcut};
use crate::ui::{theme, Layout, Painted, Part, TabHit, TabKey};
use crate::view;
use pettan_core::command::{Command, TabDirection, ZoomMode};
use pettan_core::geom::Point;
use pettan_core::history::Origin;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Drag {
    /// Moving the canvas with `Space` + drag or the middle button.
    Pan { last: Point, button: MouseButton },
}

/// Pointer, hover and drag state. Not part of the session or the view state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UiState {
    pub layout: Option<Layout>,
    /// Last pointer position in the window.
    pub cursor: Option<Point>,
    pub hover: Option<TabHit>,
    /// Geometry of the last frame; clicks are hit-tested against it.
    pub painted: Painted,
    pub tab_scroll: f64,
    /// The active tab the strip was last scrolled to.
    pub revealed: Option<TabKey>,
    pub space: bool,
    pub drag: Option<Drag>,
    /// Wheel movement not yet worth a whole zoom step (high-resolution wheels).
    pub wheel_rest: f64,
    /// Toolbar hover, crop frame and tool drags (spec 05 §7.3, §8).
    pub tools: ToolState,
}

impl App {
    /// Records what the last frame drew (spec 05 §1.1: hit-testing uses the drawn layout).
    pub fn painted(&mut self, painted: Painted) {
        self.ui.tab_scroll = painted.tabs.scroll;
        self.ui.revealed = self.session.active.map(TabKey::Doc);
        self.ui.painted = painted;
    }

    pub fn input(&mut self, ev: Input) -> Option<Effect> {
        match ev {
            Input::MouseMove { pos } => {
                self.mouse_move(pos);
                None
            }
            Input::MouseDown { pos, button, mods } => self.mouse_down(pos, button, mods),
            Input::MouseUp { pos, button } => {
                if matches!(self.ui.drag, Some(Drag::Pan { button: b, .. }) if b == button) {
                    self.end_drag();
                }
                if button == MouseButton::Left {
                    self.tool_mouse_up(pos);
                }
                None
            }
            Input::DoubleClick { pos } => {
                self.tool_double_click(pos);
                None
            }
            Input::CaptureLost => {
                self.end_drag();
                self.tool_cancel_drag();
                None
            }
            Input::MouseLeave => {
                self.end_drag();
                self.tool_cancel_drag();
                self.ui.cursor = None;
                self.set_hover(None);
                self.toolbar_hover(None);
                self.redraw = true;
                None
            }
            Input::Wheel {
                pos,
                notches,
                horizontal,
                mods,
            } => {
                self.wheel(pos, notches, horizontal, mods);
                None
            }
            Input::KeyDown { key, mods } => self.key_down(key, mods),
            Input::KeyUp { key } => {
                if key == Key::Space {
                    self.ui.space = false;
                }
                None
            }
        }
    }

    fn set_hover(&mut self, hover: Option<TabHit>) {
        if self.ui.hover != hover {
            self.ui.hover = hover;
            self.redraw = true;
        }
    }

    fn mouse_move(&mut self, pos: Point) {
        let before = self.ui.cursor;
        self.ui.cursor = Some(pos);
        if let Some(Drag::Pan { last, button }) = self.ui.drag {
            if let Some((id, _)) = self.canvas_view() {
                if let Some(v) = self.view.views.get_mut(&id) {
                    view::pan(v, pos.x - last.x, pos.y - last.y);
                }
            }
            self.ui.drag = Some(Drag::Pan { last: pos, button });
            self.update_render();
            self.redraw = true;
        }
        self.set_hover(self.ui.painted.tabs.hit(pos));
        self.toolbar_hover(Some(pos));
        self.tool_mouse_move(pos);
        // The status bar shows the canvas pixel under the pointer.
        let cell = |p: Option<Point>| {
            self.canvas_view()
                .and_then(|(_, cv)| p.and_then(|p| cv.pixel_at(p)))
        };
        if cell(before) != cell(Some(pos)) {
            self.redraw = true;
        }
    }

    fn mouse_down(&mut self, pos: Point, button: MouseButton, mods: Modifiers) -> Option<Effect> {
        self.ui.cursor = Some(pos);
        if button != MouseButton::Right {
            if let Some(r) = self.ui.painted.toast {
                if r.contains(pos) {
                    // Spec 05 §7.8: a click dismisses the toast.
                    self.dismiss_toast(self.toast_serial);
                    return None;
                }
            }
        }
        match self.layout().hit(pos) {
            Some(Part::Tabs) => self.tab_click(pos, button),
            Some(Part::Canvas) => {
                let pan = button == MouseButton::Middle || (button == MouseButton::Left && self.ui.space);
                if pan && self.canvas_view().is_some() {
                    self.ui.drag = Some(Drag::Pan { last: pos, button });
                    self.render.interactive = true;
                } else if button == MouseButton::Left {
                    self.tool_mouse_down(pos, mods);
                }
                None
            }
            Some(Part::Toolbar) => {
                self.toolbar_click(pos, button);
                None
            }
            _ => None,
        }
    }

    fn tab_click(&mut self, pos: Point, button: MouseButton) -> Option<Effect> {
        let hit = self.ui.painted.tabs.hit(pos)?;
        match (hit, button) {
            (TabHit::Plus, MouseButton::Left) => Some(Effect::OpenDialog),
            (TabHit::Tab(key), MouseButton::Left) => {
                if let TabKey::Doc(id) = key {
                    if self.session.active != Some(id) {
                        self.ui_command(Command::ActivateDocument { document_id: id });
                    }
                }
                None
            }
            (TabHit::Close(key), MouseButton::Left) | (TabHit::Tab(key), MouseButton::Middle) => {
                self.close_tab(key);
                None
            }
            // The tab context menu and reordering by drag come with T5-1.
            _ => None,
        }
    }

    /// Closes a tab, or cancels a loading one (spec 05 §7.2). Unsaved tabs answer with the
    /// `unsaved_changes` error until the confirmation dialog arrives (T5-1).
    pub fn close_tab(&mut self, key: TabKey) {
        match key {
            TabKey::Doc(id) => self.ui_command(Command::CloseDocument {
                document_id: Some(id),
                discard: false,
            }),
            TabKey::Loading(job) => self.cancel_open(job),
        }
    }

    fn ui_command(&mut self, command: Command) {
        self.dispatch(Request::new(command, Origin::Ui));
    }

    fn end_drag(&mut self) {
        if self.ui.drag.take().is_some() {
            self.render.interactive = false;
        }
    }

    fn wheel(&mut self, pos: Point, notches: f64, horizontal: bool, mods: Modifiers) {
        match self.layout().hit(pos) {
            Some(Part::Tabs) => {
                if self.ui.painted.tabs.scrollable() {
                    // Turning the wheel down scrolls towards the later tabs.
                    self.ui.tab_scroll -= notches * self.scale.px(theme::TAB_WHEEL_STEP);
                    self.ui.tab_scroll = self.ui.tab_scroll.max(0.0);
                    self.redraw = true;
                }
            }
            Some(Part::Canvas) => {
                let Some((id, cv)) = self.canvas_view() else {
                    return;
                };
                let step = self.scale.px(theme::WHEEL_PAN_STEP);
                let v = self.view.views.get_mut(&id).expect("active view");
                if horizontal {
                    view::pan(v, -notches * step, 0.0);
                } else if mods.shift {
                    view::pan(v, notches * step, 0.0);
                } else if mods.alt {
                    view::pan(v, 0.0, notches * step);
                } else {
                    // Whole zoom steps around the cursor (spec 05 §7.5).
                    self.ui.wheel_rest += notches;
                    let steps = self.ui.wheel_rest.trunc();
                    if steps == 0.0 {
                        return;
                    }
                    self.ui.wheel_rest -= steps;
                    let z = view::step_zoom(v.zoom, steps as i32);
                    view::zoom_at(v, cv.viewport, cv.canvas, z, pos);
                }
                self.update_render();
                self.redraw = true;
            }
            _ => {}
        }
    }

    fn key_down(&mut self, key: Key, mods: Modifiers) -> Option<Effect> {
        if key == Key::Space {
            self.ui.space = true;
            return None;
        }
        if self.tool_key(key, mods) {
            return None;
        }
        let tabs: Vec<_> = self.session.docs.iter().map(|d| d.id).collect();
        let zoom = |mode| Command::SetZoom {
            mode: Some(mode),
            value: None,
        };
        let cmd = match shortcut(key, mods)? {
            Shortcut::Open => return Some(Effect::OpenDialog),
            Shortcut::CloseTab => Command::CloseDocument {
                document_id: Some(self.session.active?),
                discard: false,
            },
            Shortcut::NextTab | Shortcut::PrevTab if tabs.len() < 2 => return None,
            Shortcut::NextTab => Command::SwitchTab {
                direction: TabDirection::Next,
            },
            Shortcut::PrevTab => Command::SwitchTab {
                direction: TabDirection::Prev,
            },
            Shortcut::NthTab(i) => Command::ActivateDocument {
                document_id: *tabs.get(i)?,
            },
            // View shortcuts without a tab do nothing (and show no error).
            _ if self.session.active.is_none() => return None,
            Shortcut::ZoomFit => zoom(ZoomMode::Fit),
            Shortcut::ZoomActual => zoom(ZoomMode::Actual),
            Shortcut::ZoomIn => zoom(ZoomMode::In),
            Shortcut::ZoomOut => zoom(ZoomMode::Out),
        };
        self.ui_command(cmd);
        None
    }
}
