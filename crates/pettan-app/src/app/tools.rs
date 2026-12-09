//! Toolbar clicks, the crop and straighten tools, the detection overlay and their keys
//! (spec 05 §7.3, §7.5, §7.9, §7.10, §8.2, §8.3). The geometry is in `ui::tools`; this file only
//! keeps the drag state and turns finished gestures into commands for [`App::dispatch`].

use super::input::Drag;
use super::move_tool::MoveGrab;
use super::{App, Request};
use crate::ui::input::{Key, Modifiers, MouseButton};
use crate::ui::overlay;
use crate::ui::toolbar::{ToolButton, ToolbarLayout, ToolbarModel};
use crate::ui::tools::crop::{self, CropHit};
use crate::ui::tools::cursor::{self, CursorContext, CursorKind, Grip};
use crate::ui::tools::move_tool;
use crate::ui::tools::{
    constrain_move, straighten, tool_shortcut, CropModel, OutsideModel, ToolShortcut, ToolsModel,
};
use crate::ui::Part;
use pettan_core::command::{Command, Tool};
use pettan_core::geom::{Point, RotRect};
use pettan_core::history::Origin;
use pettan_core::model::{DocId, Frame};
use pettan_core::ops::{self, RotateMode};

/// A crop frame the user has changed, for the document and frame it was drawn on. When
/// either differs (another tab, or the frame changed by a crop, undo or rotation), the
/// initial frame is shown instead (spec 05 §8.2).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CropFrame {
    pub doc: DocId,
    pub frame: Frame,
    pub rect: RotRect,
}

/// What a crop drag changes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CropGrip {
    Handle(crop::Handle),
    Move,
    Rotate,
    /// Spanning a new rectangle from outside the initial frame.
    New,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ToolDrag {
    /// `from` is in canvas pixels. `Alt` is that of the press; `Shift` follows the latest
    /// mouse move (spec 05 §8.2).
    Crop {
        grip: CropGrip,
        start: RotRect,
        from: Point,
        mods: Modifiers,
    },
    /// The straighten line, in window pixels.
    Line { from: Point, to: Point },
}

/// Toolbar hover and tool state. Not part of the session or the view state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToolState {
    pub hover: Option<ToolButton>,
    pub crop: Option<CropFrame>,
    pub drag: Option<ToolDrag>,
}

impl App {
    fn toolbar_layout(&self) -> ToolbarLayout {
        ToolbarLayout::compute(self.layout().toolbar, self.scale)
    }

    fn tool_command(&mut self, command: Command) {
        self.dispatch(Request::new(command, Origin::Ui));
    }

    /// What the toolbar and the tools show (part of [`App::frame_model`]).
    pub fn tools_model(&self) -> ToolsModel {
        let active = self.session.active;
        let regions = match active {
            Some(id) if self.view.show_regions => self
                .session
                .valid_detection(id)
                .map(<[_]>::to_vec)
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        let rotating = matches!(
            self.ui.tools.drag,
            Some(ToolDrag::Crop {
                grip: CropGrip::Rotate,
                ..
            })
        );
        let line = match self.ui.tools.drag {
            Some(ToolDrag::Line { from, to }) => Some((from, to)),
            _ => None,
        };
        ToolsModel {
            toolbar: ToolbarModel {
                tool: self.view.tool,
                has_document: active.is_some(),
                hover: self.ui.tools.hover,
            },
            crop: self.crop_frame().map(|(_, _, rect)| CropModel { rect, rotating }),
            line,
            regions,
            move_handles: self.move_handles(),
            outside: self.outside_model(),
        }
    }

    /// The original extent and the shade around the canvas while the crop or straighten
    /// tool is active (spec 05 §6.3).
    fn outside_model(&self) -> Option<OutsideModel> {
        if !self.shows_outside() {
            return None;
        }
        let state = &self.session.doc(self.session.active?)?.state;
        let to_canvas = state.frame.base_to_canvas();
        Some(OutsideModel {
            extent: ops::original_extent(state).corners().map(|c| to_canvas.apply(c)),
            shade_canvas: (self.view.tool == Tool::Straighten).then_some(state.frame.size),
        })
    }

    /// The crop frame of the active document while the crop tool is active.
    pub fn crop_frame(&self) -> Option<(DocId, Frame, RotRect)> {
        if self.view.tool != Tool::Crop {
            return None;
        }
        let id = self.session.active?;
        let frame = self.session.doc(id)?.state.frame;
        let rect = match self.ui.tools.crop {
            Some(c) if c.doc == id && c.frame == frame => c.rect,
            _ => crop::initial_frame(frame.size),
        };
        Some((id, frame, rect))
    }

    fn set_crop_rect(&mut self, rect: RotRect) {
        if let Some((doc, frame, _)) = self.crop_frame() {
            self.ui.tools.crop = Some(CropFrame { doc, frame, rect });
            self.redraw = true;
        }
    }

    /// Switching tools drops the crop frame and any tool drag (spec 05 §8.2).
    pub(super) fn tool_changed(&mut self) {
        self.ui.tools.crop = None;
        self.ui.tools.drag = None;
    }

    pub(super) fn toolbar_hover(&mut self, pos: Option<Point>) {
        let hover = pos.and_then(|p| self.toolbar_layout().hit(p));
        if self.ui.tools.hover != hover {
            self.ui.tools.hover = hover;
            self.redraw = true;
        }
    }

    pub(super) fn toolbar_click(&mut self, pos: Point, button: MouseButton) {
        if button != MouseButton::Left {
            return;
        }
        if let Some(b) = self.toolbar_layout().hit(pos) {
            self.press_button(b);
        }
    }

    /// One click (spec 05 §7.3). The operations are disabled without a document.
    pub(super) fn press_button(&mut self, b: ToolButton) {
        if !b.is_tool() && self.session.active.is_none() {
            return;
        }
        self.tool_command(b.command());
    }

    /// A left press on the canvas. Returns whether a tool took it.
    pub(super) fn tool_mouse_down(&mut self, pos: Point, mods: Modifiers) -> bool {
        if self.canvas_view().is_none() {
            return false;
        }
        match self.view.tool {
            Tool::Crop => {
                let Some((grip, rect, p)) = self.crop_press(pos) else {
                    return false;
                };
                self.ui.tools.drag = Some(ToolDrag::Crop {
                    grip,
                    start: rect,
                    from: p,
                    mods,
                });
            }
            Tool::Straighten => {
                self.ui.tools.drag = Some(ToolDrag::Line { from: pos, to: pos });
            }
            // The move tool has its own drag (app/move_tool.rs); the hand tool pans (app/input.rs).
            Tool::Move | Tool::Hand => return false,
        }
        self.redraw = true;
        true
    }

    /// `live` is the modifier state of this mouse move, or `None` to keep the drag's (release).
    pub(super) fn tool_mouse_move(&mut self, pos: Point, live: Option<Modifiers>) {
        match self.ui.tools.drag {
            None => {}
            Some(ToolDrag::Line { from, .. }) => {
                self.ui.tools.drag = Some(ToolDrag::Line { from, to: pos });
                self.redraw = true;
            }
            Some(ToolDrag::Crop {
                grip,
                start,
                from,
                mods,
            }) => {
                // Window messages carry Shift but not Alt, so only Shift can change mid-drag.
                let mods = Modifiers {
                    shift: live.map_or(mods.shift, |m| m.shift),
                    ..mods
                };
                self.ui.tools.drag = Some(ToolDrag::Crop {
                    grip,
                    start,
                    from,
                    mods,
                });
                let Some((_, cv)) = self.canvas_view() else {
                    return;
                };
                let p = cv.to_canvas(pos);
                let rect = match grip {
                    CropGrip::Handle(h) => crop::resize(&start, h, p, mods.shift, mods.alt),
                    CropGrip::Move if mods.shift => {
                        crop::move_by(&start, from, from + constrain_move(p - from))
                    }
                    CropGrip::Move => crop::move_by(&start, from, p),
                    CropGrip::Rotate => crop::rotate_by(&start, from, p, mods.shift),
                    CropGrip::New => crop::new_frame(from, p).unwrap_or(start),
                };
                self.set_crop_rect(rect);
            }
        }
    }

    pub(super) fn tool_mouse_up(&mut self, pos: Point) {
        if self.ui.tools.drag.is_none() {
            return;
        }
        self.tool_mouse_move(pos, None);
        let drag = self.ui.tools.drag.take();
        self.redraw = true;
        if let Some(ToolDrag::Line { from, to }) = drag {
            // spec 05 §8.3: rotate(−δ, crop); short lines do nothing.
            let min = self.scale.px(straighten::MIN_LINE);
            if let Some(angle) = straighten::rotation_for_line(from, to, min) {
                self.tool_command(Command::Rotate {
                    document_id: None,
                    angle,
                    mode: RotateMode::Crop,
                });
            }
        }
    }

    /// The drag ends without effect (lost capture, `Esc`): a crop frame goes back to where
    /// the drag started.
    pub(super) fn tool_cancel_drag(&mut self) {
        match self.ui.tools.drag.take() {
            Some(ToolDrag::Crop { start, .. }) => self.set_crop_rect(start),
            Some(ToolDrag::Line { .. }) => self.redraw = true,
            None => {}
        }
    }

    /// Double click: inside a changed crop frame it crops (spec 05 §8.2); inside a detected
    /// region it extracts that region (§7.9).
    pub(super) fn tool_double_click(&mut self, pos: Point) {
        // The second press of the double click may have started a drag; it ends here.
        self.ui.tools.drag = None;
        if self.layout().hit(pos) != Some(Part::Canvas) {
            return;
        }
        let Some((id, cv)) = self.canvas_view() else {
            return;
        };
        let p = cv.to_canvas(pos);
        if let Some((_, frame, rect)) = self.crop_frame() {
            if rect.contains(p, 0.0) && !crop::is_initial(&rect, frame.size) {
                self.confirm_crop();
                return;
            }
        }
        if !self.view.show_regions {
            return;
        }
        let hit = self
            .session
            .valid_detection(id)
            .and_then(|regions| overlay::region_at(regions, p));
        if let Some(n) = hit {
            self.tool_command(Command::ExtractRegions {
                document_id: None,
                regions: None,
                indices: Some(vec![n]),
                margin: 0.0,
            });
        }
    }

    /// `Enter`: crops to the frame, which then covers the new canvas (spec 05 §8.2). The
    /// untouched initial frame would crop nothing, so it adds no history step.
    fn confirm_crop(&mut self) {
        let Some((_, frame, rect)) = self.crop_frame() else {
            return;
        };
        self.ui.tools.drag = None;
        if crop::is_initial(&rect, frame.size) {
            return;
        }
        self.tool_command(Command::Crop {
            document_id: None,
            rect: None,
            rotated_rect: Some(rect),
        });
        self.ui.tools.crop = None;
    }

    /// Keys of the toolbar and the tools (spec 05 §7.5). Returns whether the key was used.
    pub(super) fn tool_key(&mut self, key: Key, mods: Modifiers) -> bool {
        let Some(s) = tool_shortcut(key, mods) else {
            return false;
        };
        match s {
            ToolShortcut::Button(b) => self.press_button(b),
            ToolShortcut::ToggleRegions => self.toggle_regions(),
            ToolShortcut::Confirm if self.view.tool == Tool::Crop => self.confirm_crop(),
            ToolShortcut::Cancel if self.ui.tools.drag.is_some() => self.tool_cancel_drag(),
            ToolShortcut::Cancel if self.view.tool == Tool::Crop => {
                // Back to the initial frame (spec 05 §8.2).
                self.ui.tools.crop = None;
                self.redraw = true;
            }
            ToolShortcut::Confirm | ToolShortcut::Cancel => return false,
        }
        true
    }

    /// What a crop-tool press at window point `pos` grabs: the grip, the frame and the
    /// canvas point (spec 05 §8.2).
    fn crop_press(&self, pos: Point) -> Option<(CropGrip, RotRect, Point)> {
        let (_, cv) = self.canvas_view()?;
        let (_, frame, rect) = self.crop_frame()?;
        let p = cv.to_canvas(pos);
        let tol = self.scale.px(crop::HANDLE_GRAB) / cv.zoom;
        let grip = match crop::hit_test(&rect, p, tol) {
            CropHit::Handle(h) => CropGrip::Handle(h),
            CropHit::Inside => CropGrip::Move,
            CropHit::Outside if crop::is_initial(&rect, frame.size) => CropGrip::New,
            CropHit::Outside => CropGrip::Rotate,
        };
        Some((grip, rect, p))
    }

    /// The mouse cursor for the pointer's position and the current drag (spec 05 §7.10).
    pub fn cursor_kind(&self) -> CursorKind {
        let crop_grip = |g: CropGrip, rect: &RotRect| match g {
            CropGrip::Handle(h) => Grip::Resize(cursor::crop_handle_direction(rect, h)),
            CropGrip::Move => Grip::Translate,
            CropGrip::Rotate => Grip::Rotate,
            CropGrip::New => Grip::Draw,
        };
        let move_grip = |g: MoveGrab| match g {
            MoveGrab::Translate => Some(Grip::Translate),
            MoveGrab::Rotate => Some(Grip::Rotate),
            MoveGrab::Handle(i) => self
                .move_handles()
                .map(|hs| Grip::Resize(cursor::move_handle_direction(&hs, i))),
        };
        let drag = match (self.ui.drag, self.ui.tools.drag) {
            (Some(Drag::Move(d)), _) => move_grip(d.grab),
            (_, Some(ToolDrag::Crop { grip, .. })) => {
                let rect = self.crop_frame().map(|(_, _, r)| r);
                rect.map(|r| crop_grip(grip, &r))
            }
            (_, Some(ToolDrag::Line { .. })) => Some(Grip::Draw),
            _ => None,
        };
        let pos = self.ui.cursor;
        let over_canvas = self.ui.drag.is_none()
            && self.canvas_view().is_some()
            && pos.is_some_and(|p| self.layout().hit(p) == Some(Part::Canvas));
        let hover = match pos.filter(|_| over_canvas) {
            None => None,
            Some(p) => match self.view.tool {
                Tool::Hand => None,
                Tool::Move => self
                    .move_handles()
                    .map(|hs| cursor::move_grip(&hs, move_tool::hit(&hs, p, self.scale))),
                Tool::Crop => self.crop_press(p).map(|(g, r, _)| crop_grip(g, &r)),
                Tool::Straighten => Some(Grip::Draw),
            },
        };
        cursor::cursor_for(&CursorContext {
            panning: matches!(self.ui.drag, Some(Drag::Pan { .. })),
            drag,
            pan_ready: over_canvas && (self.ui.space || self.view.tool == Tool::Hand),
            hover,
        })
    }
}

#[cfg(test)]
mod tests;
