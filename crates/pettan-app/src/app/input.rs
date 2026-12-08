//! Mouse and keyboard input of the window (spec 05 §7.2, §7.5, §7.8). Pure: the window
//! translates Win32 messages into [`Input`] and carries out the returned [`Effect`].
//!
//! Anything that changes the session goes through [`App::dispatch`] as a command. Panning
//! and zooming around the cursor only change the view state, which is not a command.

use super::move_tool::MoveDrag;
use super::tools::ToolState;
use super::{App, Request};
use crate::ui::actions::action_for_key;
use crate::ui::input::{Effect, Input, Key, Modifiers, MouseButton};
use crate::ui::{menu, theme, Layout, Painted, Part, TabHit, TabKey};
use crate::view;
use pettan_core::command::{Command, Tool};
use pettan_core::geom::Point;
use pettan_core::history::Origin;
use pettan_core::model::DocId;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Drag {
    /// Moving the canvas with the hand tool, `Space` + drag or the middle button.
    Pan { last: Point, button: MouseButton },
    /// A press on a document tab; reorders after moving (spec 05 §7.2).
    Tab { doc: DocId, start: Point, moving: bool },
    /// A press on the right panel (its state is in `App::panel`).
    Panel,
    /// The move tool (spec 05 §8.1).
    Move(MoveDrag),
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
    /// `\` is held: the compare view is on until it is released (spec 05 §7.5).
    pub compare_key: bool,
    /// Toolbar hover, crop frame and tool drags (spec 05 §7.3, §8).
    pub tools: ToolState,
}

impl App {
    /// Records what the last frame drew (spec 05 §1.1: hit-testing uses the drawn layout).
    pub fn painted(&mut self, painted: Painted) {
        self.ui.tab_scroll = painted.tabs.scroll;
        self.ui.revealed = self.session.active.map(TabKey::Doc);
        self.panel_painted(painted.panel.clone());
        self.ui.painted = painted;
    }

    pub fn input(&mut self, ev: Input) -> Option<Effect> {
        match ev {
            Input::MouseMove { pos, mods } => {
                self.mouse_move(pos, mods);
                None
            }
            Input::MouseDown { pos, button, mods } => self.mouse_down(pos, button, mods),
            Input::MouseUp { pos, button } => {
                let ends = match self.ui.drag {
                    Some(Drag::Pan { button: b, .. }) => b == button,
                    Some(_) => button == MouseButton::Left,
                    None => false,
                };
                if ends {
                    self.end_drag();
                }
                if button == MouseButton::Left {
                    self.tool_mouse_up(pos);
                }
                None
            }
            Input::DoubleClick { pos } => self.double_click(pos),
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
                self.panel_hover(None);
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
                match key {
                    Key::Space => self.ui.space = false,
                    Key::Backslash if self.ui.compare_key => {
                        self.ui.compare_key = false;
                        self.ui_command(Command::SetCompare { on: false });
                    }
                    _ => {}
                }
                None
            }
            Input::Char(c) => {
                self.panel_char(c);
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

    fn mouse_move(&mut self, pos: Point, mods: Modifiers) {
        let before = self.ui.cursor;
        self.ui.cursor = Some(pos);
        match self.ui.drag {
            Some(Drag::Pan { last, button }) => {
                if let Some((id, cv)) = self.canvas_view() {
                    let keep = self.scale.px(view::KEEP_VISIBLE);
                    if let Some(v) = self.view.views.get_mut(&id) {
                        view::pan(v, pos.x - last.x, pos.y - last.y);
                        view::clamp_center(v, cv.viewport_size(), cv.canvas, keep);
                    }
                }
                self.ui.drag = Some(Drag::Pan { last: pos, button });
                self.update_render();
                self.redraw = true;
            }
            Some(Drag::Tab { doc, start, moving }) => {
                let moving = moving || start.dist(pos) >= self.scale.px(theme::DRAG_THRESHOLD);
                self.ui.drag = Some(Drag::Tab { doc, start, moving });
                if moving {
                    let to = self.ui.painted.tabs.reorder_target(TabKey::Doc(doc), pos.x);
                    let from = self.session.docs.iter().position(|d| d.id == doc);
                    if from.is_some() && from != Some(to) {
                        self.ui_command(Command::MoveDocument {
                            document_id: Some(doc),
                            index: to as i64,
                        });
                    }
                }
            }
            Some(Drag::Panel) => {
                self.panel_drag_move(pos, mods);
            }
            Some(Drag::Move(d)) => self.move_drag(&d, pos, mods),
            None => {}
        }
        self.set_hover(self.ui.painted.tabs.hit(pos));
        if self.ui.drag.is_none() {
            self.panel_hover(Some(pos));
        }
        self.toolbar_hover(Some(pos));
        self.tool_mouse_move(pos, Some(mods));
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
        let part = self.layout().hit(pos);
        if part != Some(Part::Panel) {
            // A press anywhere else applies the field being edited.
            self.commit_edit();
        }
        match part {
            Some(Part::MenuButton) if button == MouseButton::Left => Some(self.main_menu()),
            Some(Part::Tabs) => self.tab_click(pos, button),
            Some(Part::Panel) => {
                let effect = self.panel_mouse_down(pos, button, mods);
                if self.panel.drag.is_some() {
                    self.ui.drag = Some(Drag::Panel);
                }
                effect
            }
            Some(Part::Canvas) => {
                // The hand tool pans with the left button (spec 05 §8.4).
                let pan = button == MouseButton::Middle
                    || (button == MouseButton::Left && (self.ui.space || self.view.tool == Tool::Hand));
                if pan && self.canvas_view().is_some() {
                    self.ui.drag = Some(Drag::Pan { last: pos, button });
                    self.render.interactive = true;
                } else if button == MouseButton::Left {
                    if self.view.tool == Tool::Move {
                        if let Some(d) = self.move_press(pos) {
                            self.ui.drag = Some(Drag::Move(d));
                        }
                    } else {
                        self.tool_mouse_down(pos, mods);
                    }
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

    /// After the `MouseDown` of the second press (spec 05 §7.4, §7.9, §8.2).
    fn double_click(&mut self, pos: Point) -> Option<Effect> {
        match self.layout().hit(pos) {
            Some(Part::Panel) => self.panel_double_click(pos),
            _ => {
                self.tool_double_click(pos);
                None
            }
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
                    self.ui.drag = Some(Drag::Tab {
                        doc: id,
                        start: pos,
                        moving: false,
                    });
                }
                None
            }
            (TabHit::Close(key), MouseButton::Left) | (TabHit::Tab(key), MouseButton::Middle) => {
                self.close_tab(key)
            }
            (TabHit::Tab(TabKey::Doc(id)) | TabHit::Close(TabKey::Doc(id)), MouseButton::Right) => {
                Some(Effect::Menu {
                    entries: menu::tab_menu(id, self.session.docs.len()),
                    at: pos,
                })
            }
            _ => None,
        }
    }

    fn ui_command(&mut self, command: Command) {
        self.dispatch(Request::new(command, Origin::Ui));
    }

    fn end_drag(&mut self) {
        match self.ui.drag.take() {
            Some(Drag::Pan { .. }) => self.render.interactive = false,
            Some(Drag::Panel) => self.panel_drag_end(),
            Some(Drag::Move(d)) => self.move_release(&d),
            Some(Drag::Tab { .. }) | None => {}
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
            Some(Part::Panel) if !horizontal => self.panel_wheel(pos, notches),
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
                // Anchored at the cursor unless that would push the image out (spec 05 §5).
                view::clamp_center(
                    v,
                    cv.viewport_size(),
                    cv.canvas,
                    self.scale.px(view::KEEP_VISIBLE),
                );
                self.update_render();
                self.redraw = true;
            }
            _ => {}
        }
    }

    fn key_down(&mut self, key: Key, mods: Modifiers) -> Option<Effect> {
        // A text field takes its keys first; letter shortcuts are off meanwhile (spec 05 §7.5).
        if self.panel_key(key, mods) {
            return None;
        }
        // The toolbar and tools own their keys (ui/tools); ui/actions has the rest.
        if self.tool_key(key, mods) {
            return None;
        }
        match key {
            Key::Space => {
                self.ui.space = true;
                return None;
            }
            Key::Backslash if !mods.ctrl && !mods.alt => {
                // Held: compare view until released (key repeat sends more key-downs).
                if !self.ui.compare_key {
                    self.ui.compare_key = true;
                    self.ui_command(Command::SetCompare { on: true });
                }
                return None;
            }
            Key::Left | Key::Right | Key::Up | Key::Down => {
                self.move_arrow(key, mods);
                return None;
            }
            _ => {}
        }
        let action = action_for_key(key, mods)?;
        self.run_action(action)
    }
}
