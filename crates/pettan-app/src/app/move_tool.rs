//! The move tool on the canvas (spec 05 §8.1): drag, scale with the handles and rotate
//! the selected image layer, and nudge it with the arrow keys. Each drag is one gesture,
//! so it is undone in one step.

use super::{App, Request};
use crate::ui::input::{Key, Modifiers};
use crate::ui::tools::move_tool::{self, LayerBox, MoveHit};
use pettan_core::command::{Command, Tool};
use pettan_core::geom::Point;
use pettan_core::history::Origin;
use pettan_core::model::{DocId, LayerId, LayerKind, LayerTransform};
use pettan_core::ops::TransformPatch;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MoveGrab {
    Translate,
    Handle(usize),
    Rotate,
}

/// A move-tool drag in progress.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MoveDrag {
    pub doc: DocId,
    pub layer: LayerId,
    pub grab: MoveGrab,
    /// Where the press was, in base space.
    pub start: Point,
    /// The layer when the press started.
    pub layer_box: LayerBox,
}

fn transform_command(layer_id: LayerId, t: &LayerTransform) -> Command {
    Command::UpdateLayer {
        document_id: None,
        layer_id,
        name: None,
        visible: None,
        opacity: None,
        blend: None,
        transform: Some(TransformPatch {
            tx: Some(t.tx),
            ty: Some(t.ty),
            rotation: Some(t.rotation),
            scale_x: Some(t.scale_x),
            scale_y: Some(t.scale_y),
        }),
        index: None,
    }
}

impl App {
    /// The selected image layer of the active document, if the move tool can act on it.
    fn move_target(&self) -> Option<(DocId, LayerId, LayerBox)> {
        let id = self.edited_doc()?;
        let d = self.session.doc(id)?;
        let l = d.state.layer(d.state.selected_layer)?;
        match &l.kind {
            LayerKind::Image {
                pixels, transform, ..
            } => Some((
                id,
                l.id,
                LayerBox {
                    width: pixels.width as f64,
                    height: pixels.height as f64,
                    transform: *transform,
                },
            )),
            // Adjustment layers have nothing to move (spec 05 §8.1).
            LayerKind::Adjustment { .. } => None,
        }
    }

    /// Window point → base point of the active document.
    fn screen_to_base(&self, pos: Point) -> Option<Point> {
        let (id, cv) = self.canvas_view()?;
        let frame = self.session.doc(id)?.state.frame;
        Some(frame.canvas_to_base().apply(cv.to_canvas(pos)))
    }

    /// Outline handles of the selected image layer in window pixels, while the move tool
    /// is active.
    pub fn move_handles(&self) -> Option<[Point; 8]> {
        if self.view.tool != Tool::Move {
            return None;
        }
        let (id, _, b) = self.move_target()?;
        let (_, cv) = self.canvas_view()?;
        let frame = self.session.doc(id)?.state.frame;
        Some(b.handles_canvas(&frame).map(|p| cv.to_screen(p)))
    }

    /// A left press on the canvas with the move tool. Returns the drag it starts.
    pub(super) fn move_press(&mut self, pos: Point) -> Option<MoveDrag> {
        let handles = self.move_handles()?;
        let (doc, layer, layer_box) = self.move_target()?;
        let grab = match move_tool::hit(&handles, pos, self.scale) {
            MoveHit::Handle(i) => MoveGrab::Handle(i),
            MoveHit::Inside => MoveGrab::Translate,
            MoveHit::Outside => MoveGrab::Rotate,
        };
        let start = self.screen_to_base(pos)?;
        self.dispatch(Request::new(
            Command::BeginGesture {
                document_id: Some(doc),
            },
            Origin::Ui,
        ));
        Some(MoveDrag {
            doc,
            layer,
            grab,
            start,
            layer_box,
        })
    }

    pub(super) fn move_drag(&mut self, d: &MoveDrag, pos: Point, mods: Modifiers) {
        if self.session.active != Some(d.doc) {
            return;
        }
        let Some(q) = self.screen_to_base(pos) else { return };
        let t = match d.grab {
            MoveGrab::Translate => move_tool::moved(&d.layer_box.transform, q - d.start),
            MoveGrab::Handle(i) => move_tool::scaled(&d.layer_box, i, q, mods.shift),
            MoveGrab::Rotate => move_tool::rotated(&d.layer_box, d.start, q, mods.shift),
        };
        let current = self.move_target().map(|(_, _, b)| b.transform);
        if current != Some(t) {
            self.dispatch(Request::new(transform_command(d.layer, &t), Origin::Ui));
        }
    }

    pub(super) fn move_release(&mut self, d: &MoveDrag) {
        if self.session.doc(d.doc).is_some() {
            self.dispatch(Request::new(
                Command::EndGesture {
                    document_id: Some(d.doc),
                },
                Origin::Ui,
            ));
        }
    }

    /// Arrow keys move the selected image layer by 1 canvas pixel, 10 with Shift
    /// (spec 05 §8.1). Returns whether the key was used.
    pub(super) fn move_arrow(&mut self, key: Key, mods: Modifiers) -> bool {
        if self.view.tool != Tool::Move || mods.ctrl || mods.alt {
            return false;
        }
        let step = if mods.shift { 10.0 } else { 1.0 };
        let d = match key {
            Key::Left => Point::new(-step, 0.0),
            Key::Right => Point::new(step, 0.0),
            Key::Up => Point::new(0.0, -step),
            Key::Down => Point::new(0.0, step),
            _ => return false,
        };
        let Some((doc, layer, b)) = self.move_target() else {
            return false;
        };
        let frame = self.session.doc(doc).expect("active").state.frame;
        let t = move_tool::moved(&b.transform, frame.canvas_to_base().apply_vec(d));
        self.dispatch(Request::new(transform_command(layer, &t), Origin::Ui));
        true
    }
}
