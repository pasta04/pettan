//! Input on the right panel (spec 05 §7.4): sliders with gestures, numeric fields, check
//! boxes, the layer list (select, visibility, rename, drag to reorder) and the export
//! settings. Every change of the document is a command through [`App::dispatch`].

use super::{App, Request};
use crate::ui::input::{Effect, Key, Modifiers, MouseButton};
use crate::ui::menu;
use crate::ui::panel::{
    ButtonId, ChoiceId, EditTarget, Editing, ExportSettings, LayerItem, PanelGeom, PanelHit, PanelModel, Row,
    Section, SelectedLayer, SliderId,
};
use crate::ui::panel_adjust::{self, param_scale};
use crate::ui::panel_export::QUALITY;
use crate::ui::panel_layers::OPACITY;
use crate::ui::widgets::{EditKey, SliderDrag, SliderScale, TextEdit};
use crate::ui::{actions::ExportFormat, theme};
use pettan_core::command::{AutoAdjustKind, Command, NewLayerKind};
use pettan_core::geom::Point;
use pettan_core::history::Origin;
use pettan_core::model::{DocId, LayerId};
use pettan_core::params;
use serde_json::{json, Value};

/// A press on the panel that is still held.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PanelDrag {
    /// Dragging a slider; `gesture` is the document whose history groups the drag.
    Slider {
        id: SliderId,
        drag: SliderDrag,
        gesture: Option<DocId>,
    },
    /// Dragging the scroll bar thumb.
    Thumb { start_y: f64, start_scroll: f64 },
    /// A press on a layer row; becomes a reorder after moving (spec 05 §7.4).
    Layer {
        id: LayerId,
        start: Point,
        moving: bool,
        drop: Option<usize>,
    },
}

/// Panel state of the window. Not part of the session; the export settings live until the
/// app exits (spec 05 §7.4).
#[derive(Debug, Clone, PartialEq)]
pub struct PanelState {
    /// Indexed by [`Section::index`]; all open at first (spec 05 §7.4).
    pub open: [bool; 3],
    pub scroll: f64,
    pub hover: Option<PanelHit>,
    pub editing: Option<Editing>,
    pub export: ExportSettings,
    pub drag: Option<PanelDrag>,
    /// The panel as last drawn.
    pub geom: PanelGeom,
}

impl Default for PanelState {
    fn default() -> Self {
        PanelState {
            open: [true; 3],
            scroll: 0.0,
            hover: None,
            editing: None,
            export: ExportSettings::default(),
            drag: None,
            geom: PanelGeom::default(),
        }
    }
}

/// `{"contrast": v}` or `{"binarize": {"threshold": v}}` for a dotted parameter name.
pub fn values_json(name: &str, v: Value) -> Value {
    match name.split_once('.') {
        Some((group, field)) => json!({ group: { field: v } }),
        None => json!({ name: v }),
    }
}

fn slider_scale(id: SliderId) -> SliderScale {
    match id {
        SliderId::Param(name) => param_scale(name),
        SliderId::Opacity => OPACITY,
        SliderId::Quality => QUALITY,
    }
}

/// Insertion position `drop` (0 = above the top row) of the layer at list row `from`, as
/// `update_layer.index` counted from the bottom; `None` when the order would not change.
pub fn reorder_index(n: usize, from: usize, drop: usize) -> Option<i64> {
    let top = if drop > from { drop - 1 } else { drop };
    let top = top.min(n.saturating_sub(1));
    (top != from).then(|| (n - 1 - top) as i64)
}

impl App {
    /// What the panel shows (spec 05 §7.4).
    /// The document the panel and the move tool edit: none while a loading preview stands
    /// in for the canvas, because `session.active` is still the previous tab then (spec 05 §9.4).
    pub(super) fn edited_doc(&self) -> Option<DocId> {
        self.session.active.filter(|_| !self.preview_shown())
    }

    pub fn panel_model(&self) -> PanelModel {
        let doc = self.edited_doc().and_then(|id| self.session.doc(id));
        let mut m = PanelModel {
            open: self.panel.open,
            has_doc: doc.is_some(),
            export: self.panel.export,
            scroll: self.panel.scroll,
            hover: self.panel.hover,
            editing: self.panel.editing.clone(),
            layer_drop: match self.panel.drag {
                Some(PanelDrag::Layer {
                    moving: true, drop, ..
                }) => drop,
                _ => None,
            },
            ..PanelModel::default()
        };
        if let Some(d) = doc {
            let s = &d.state;
            let images = s.layers.iter().filter(|l| l.is_image()).count();
            m.layers = s
                .layers
                .iter()
                .rev()
                .map(|l| LayerItem {
                    id: l.id,
                    name: l.name.clone(),
                    image: l.is_image(),
                    visible: l.visible,
                    selected: l.id == s.selected_layer,
                })
                .collect();
            if let Some(l) = s.layer(s.selected_layer) {
                m.adjust = Some(l.adjust().clone());
                m.selected = Some(SelectedLayer {
                    id: l.id,
                    opacity: l.opacity,
                    blend: l.blend,
                    can_delete: !(l.is_image() && images == 1),
                });
            }
        }
        m
    }

    fn panel_command(&mut self, command: Command) {
        self.dispatch(Request::new(command, Origin::Ui));
    }

    fn selected_layer(&self) -> Option<LayerId> {
        let d = self.session.doc(self.edited_doc()?)?;
        Some(d.state.selected_layer)
    }

    fn slider_value(&self, id: SliderId) -> Option<f64> {
        let m = self.panel_model();
        match id {
            SliderId::Param(name) => m.adjust.map(|a| panel_adjust::number(&a, name)),
            SliderId::Opacity => m.selected.map(|s| s.opacity as f64),
            SliderId::Quality => Some(m.export.quality as f64),
        }
    }

    /// Sets a slider to `v` (internal units): a command for the document, or the export
    /// setting.
    fn set_slider(&mut self, id: SliderId, v: f64) {
        match id {
            SliderId::Param(name) => self.panel_command(Command::SetAdjustments {
                document_id: None,
                layer_id: None,
                values: values_json(name, json!(v)),
            }),
            SliderId::Opacity => {
                let Some(layer_id) = self.selected_layer() else {
                    return;
                };
                self.panel_command(update_layer(layer_id, |c| {
                    if let Command::UpdateLayer { opacity, .. } = c {
                        *opacity = Some(v as f32);
                    }
                }));
            }
            SliderId::Quality => {
                self.panel.export.quality = v.round().clamp(1.0, 100.0) as u32;
                self.redraw = true;
            }
        }
    }

    fn button_enabled(&self, id: ButtonId) -> bool {
        self.panel_model().rows().iter().any(|r| match r {
            Row::Buttons(bs) => bs.iter().any(|b| b.id == id && b.enabled),
            Row::Slider { extra: Some(b), .. } => b.id == id && b.enabled,
            _ => false,
        })
    }

    /// Records the panel geometry of the last frame.
    pub(super) fn panel_painted(&mut self, geom: PanelGeom) {
        self.panel.scroll = geom.scroll;
        self.panel.geom = geom;
    }

    pub(super) fn panel_hover(&mut self, pos: Option<Point>) {
        let hover = pos.and_then(|p| self.panel.geom.hit(p));
        if hover != self.panel.hover {
            self.panel.hover = hover;
            self.redraw = true;
        }
    }

    /// A press on the panel.
    pub(super) fn panel_mouse_down(
        &mut self,
        pos: Point,
        button: MouseButton,
        mods: Modifiers,
    ) -> Option<Effect> {
        let hit = self.panel.geom.hit(pos);
        if let Some(e) = &self.panel.editing {
            let on_editor = match (e.target, hit) {
                (EditTarget::Slider(s), Some(PanelHit::SliderField(h))) => s == h,
                (EditTarget::LayerName(l), Some(PanelHit::LayerName(h))) => l == h,
                _ => false,
            };
            if on_editor {
                return None;
            }
            self.commit_edit();
        }
        let hit = self.panel.geom.hit(pos)?;
        if button == MouseButton::Right {
            if let PanelHit::LayerName(id) = hit {
                if self.selected_layer() != Some(id) {
                    self.panel_command(Command::SelectLayer {
                        document_id: None,
                        layer_id: id,
                    });
                }
                let can_delete = self.panel_model().selected.is_some_and(|s| s.can_delete);
                return Some(Effect::Menu {
                    entries: menu::layer_menu(id, can_delete),
                    at: pos,
                });
            }
            return None;
        }
        if button != MouseButton::Left {
            return None;
        }
        let _ = mods;
        match hit {
            PanelHit::Header(s) => {
                self.panel.open[s.index()] = !self.panel.open[s.index()];
                self.redraw = true;
            }
            PanelHit::Scrollbar => {
                self.panel.drag = Some(PanelDrag::Thumb {
                    start_y: pos.y,
                    start_scroll: self.panel.scroll,
                });
            }
            PanelHit::Button(b) => return self.panel_button(b),
            PanelHit::SliderTrack(id) => {
                let track = self.panel.geom.slider_track(id, self.scale)?;
                self.slider_value(id)?;
                let gesture = match id {
                    SliderId::Quality => None,
                    _ => self.session.active,
                };
                if let Some(doc) = gesture {
                    self.panel_command(Command::BeginGesture {
                        document_id: Some(doc),
                    });
                }
                let drag = SliderDrag::start(track, pos.x);
                self.panel.drag = Some(PanelDrag::Slider { id, drag, gesture });
                self.set_slider(id, slider_scale(id).value_at(drag.fraction));
            }
            PanelHit::SliderField(id) => {
                let v = self.slider_value(id)?;
                let text = slider_scale(id).display(v);
                self.panel.editing = Some(Editing {
                    target: EditTarget::Slider(id),
                    edit: TextEdit::new(&text, true),
                });
                self.redraw = true;
            }
            PanelHit::Check(param) => {
                let on = self
                    .panel_model()
                    .adjust
                    .is_some_and(|a| panel_adjust::flag(&a, param));
                self.panel_command(Command::SetAdjustments {
                    document_id: None,
                    layer_id: None,
                    values: values_json(param, json!(!on)),
                });
            }
            PanelHit::Choice(ChoiceId::BinarizeMethod, i) => {
                let method = params::BINARIZE_METHODS.get(i)?;
                self.panel_command(Command::SetAdjustments {
                    document_id: None,
                    layer_id: None,
                    values: values_json("binarize.method", json!(method)),
                });
            }
            PanelHit::Choice(ChoiceId::ExportFormat, i) => {
                self.panel.export.format = ExportFormat::from_index(i);
                self.redraw = true;
            }
            PanelHit::Blend(layer) => {
                let current = self.panel_model().selected?.blend;
                let r = self
                    .panel
                    .geom
                    .rows
                    .iter()
                    .flat_map(|g| g.parts.iter())
                    .find(|(_, h)| *h == hit)
                    .map(|(r, _)| *r)?;
                return Some(Effect::Menu {
                    entries: menu::blend_menu(layer, current),
                    at: Point::new(r.x, r.bottom()),
                });
            }
            PanelHit::LayerVisible(id) => {
                let visible = self.panel_model().layers.iter().find(|l| l.id == id)?.visible;
                self.panel_command(update_layer(id, |c| {
                    if let Command::UpdateLayer { visible: v, .. } = c {
                        *v = Some(!visible);
                    }
                }));
            }
            PanelHit::LayerName(id) => {
                if self.selected_layer() != Some(id) {
                    self.panel_command(Command::SelectLayer {
                        document_id: None,
                        layer_id: id,
                    });
                }
                self.panel.drag = Some(PanelDrag::Layer {
                    id,
                    start: pos,
                    moving: false,
                    drop: None,
                });
            }
        }
        None
    }

    fn panel_button(&mut self, b: ButtonId) -> Option<Effect> {
        if !self.button_enabled(b) {
            return None;
        }
        let auto = |kind| Command::AutoAdjust {
            document_id: None,
            layer_id: None,
            kind,
        };
        let cmd = match b {
            ButtonId::AutoLevels => auto(AutoAdjustKind::Levels),
            ButtonId::AutoWhiteBalance => auto(AutoAdjustKind::WhiteBalance),
            ButtonId::AutoThreshold => auto(AutoAdjustKind::Threshold),
            ButtonId::ResetAll => Command::ResetAdjustments {
                document_id: None,
                layer_id: None,
                params: None,
            },
            ButtonId::AddImageLayer => return Some(Effect::AddLayerDialog),
            ButtonId::AddAdjustmentLayer => Command::AddLayer {
                document_id: None,
                kind: NewLayerKind::Adjustment,
                path: None,
                name: None,
                index: None,
            },
            ButtonId::DeleteLayer => Command::DeleteLayer {
                document_id: None,
                layer_id: self.selected_layer()?,
            },
            ButtonId::Export => {
                let doc = self.session.active?;
                return self
                    .save_request(doc, crate::ui::input::AfterExport::Nothing)
                    .map(Effect::SaveDialog);
            }
            ButtonId::QuickExport => return self.quick_export(),
        };
        self.panel_command(cmd);
        None
    }

    /// The second press of a double click: sliders go back to their default, layer names
    /// are renamed (spec 05 §7.4); anything else is a plain press.
    /// The second press of a double click; its `MouseDown` has already been handled, so a
    /// slider press has started a drag (spec 05 §7.4).
    pub(super) fn panel_double_click(&mut self, pos: Point) -> Option<Effect> {
        match self.panel.geom.hit(pos) {
            Some(PanelHit::SliderTrack(id)) => {
                self.slider_value(id)?;
                // Reset inside the press's gesture, then end it: one undo step for the whole
                // double click, and no drag continues after it.
                match id {
                    SliderId::Param(name) => self.panel_command(Command::ResetAdjustments {
                        document_id: None,
                        layer_id: None,
                        params: Some(vec![name.to_string()]),
                    }),
                    other => self.set_slider(other, slider_scale(other).default),
                }
                self.panel_drag_end();
                None
            }
            Some(PanelHit::LayerName(id)) => {
                self.start_rename(id);
                None
            }
            // Buttons, checks and choices: the second press counts as another press.
            _ => self.panel_mouse_down(pos, MouseButton::Left, Modifiers::default()),
        }
    }

    /// Starts editing a layer name (double click or the context menu).
    pub(super) fn start_rename(&mut self, id: LayerId) {
        let Some(name) = self
            .panel_model()
            .layers
            .into_iter()
            .find(|l| l.id == id)
            .map(|l| l.name)
        else {
            return;
        };
        self.panel.open[Section::Layers.index()] = true;
        self.panel.drag = None;
        self.panel.editing = Some(Editing {
            target: EditTarget::LayerName(id),
            edit: TextEdit::new(&name, false),
        });
        self.redraw = true;
    }

    /// Pointer movement while a panel press is held. Returns whether a drag consumed it.
    pub(super) fn panel_drag_move(&mut self, pos: Point, mods: Modifiers) -> bool {
        let Some(drag) = self.panel.drag else { return false };
        match drag {
            PanelDrag::Slider {
                id,
                mut drag,
                gesture,
            } => {
                let Some(track) = self.panel.geom.slider_track(id, self.scale) else {
                    return true;
                };
                let before = drag.fraction;
                let f = drag.moved(track, pos.x, mods.shift);
                self.panel.drag = Some(PanelDrag::Slider { id, drag, gesture });
                if f != before {
                    let scale = slider_scale(id);
                    let v = scale.value_at(f);
                    if self.slider_value(id).is_some_and(|cur| (cur - v).abs() > 1e-9) {
                        self.set_slider(id, v);
                    }
                }
            }
            PanelDrag::Thumb {
                start_y,
                start_scroll,
            } => {
                self.panel.scroll = self
                    .panel
                    .geom
                    .scroll_for_thumb_delta(start_scroll, pos.y - start_y);
                self.redraw = true;
            }
            PanelDrag::Layer {
                id, start, moving, ..
            } => {
                let moving = moving || start.dist(pos) >= self.scale.px(theme::DRAG_THRESHOLD);
                let drop = if moving {
                    self.panel.geom.layer_drop(pos.y)
                } else {
                    None
                };
                self.panel.drag = Some(PanelDrag::Layer {
                    id,
                    start,
                    moving,
                    drop,
                });
                self.redraw = true;
            }
        }
        true
    }

    /// The button was released (or the capture lost) during a panel press.
    pub(super) fn panel_drag_end(&mut self) {
        let Some(drag) = self.panel.drag.take() else {
            return;
        };
        match drag {
            PanelDrag::Slider {
                gesture: Some(doc), ..
            } => {
                if self.session.doc(doc).is_some() {
                    self.panel_command(Command::EndGesture {
                        document_id: Some(doc),
                    });
                }
            }
            PanelDrag::Layer {
                id,
                moving: true,
                drop: Some(drop),
                ..
            } => {
                let layers = self.panel_model().layers;
                if let Some(from) = layers.iter().position(|l| l.id == id) {
                    if let Some(index) = reorder_index(layers.len(), from, drop) {
                        self.panel_command(update_layer(id, |c| {
                            if let Command::UpdateLayer { index: i, .. } = c {
                                *i = Some(index);
                            }
                        }));
                    }
                }
            }
            _ => {}
        }
        self.redraw = true;
    }

    /// The wheel over the panel: one step on a slider (spec 05 §7.4), else scrolling.
    pub(super) fn panel_wheel(&mut self, pos: Point, notches: f64) {
        match self.panel.geom.hit(pos) {
            Some(PanelHit::SliderTrack(id) | PanelHit::SliderField(id)) => {
                let Some(v) = self.slider_value(id) else { return };
                let scale = slider_scale(id);
                match id {
                    SliderId::Param(name) => self.panel_command(Command::NudgeAdjustment {
                        document_id: None,
                        layer_id: None,
                        param: name.to_string(),
                        delta: (scale.step * notches) as f32,
                    }),
                    other => self.set_slider(other, scale.snap(v + scale.step * notches)),
                }
            }
            _ => {
                let step = self.scale.px(theme::PANEL_WHEEL_STEP);
                let max = self.panel.geom.max_scroll();
                self.panel.scroll = (self.panel.scroll - notches * step).clamp(0.0, max);
                self.panel_hover(self.ui.cursor);
                self.redraw = true;
            }
        }
    }

    /// Whether a text field is being edited (letter shortcuts are off, spec 05 §7.5).
    pub fn editing_text(&self) -> bool {
        self.panel.editing.is_some()
    }

    /// Keys for the text field being edited. Returns whether the key was consumed.
    pub(super) fn panel_key(&mut self, key: Key, mods: Modifiers) -> bool {
        let Some(e) = &mut self.panel.editing else {
            return false;
        };
        let k = match key {
            Key::Enter => {
                self.commit_edit();
                return true;
            }
            Key::Escape => {
                self.panel.editing = None;
                self.redraw = true;
                return true;
            }
            Key::Backspace => EditKey::Backspace,
            Key::Delete => EditKey::Delete,
            Key::Left => EditKey::Left,
            Key::Right => EditKey::Right,
            Key::Home => EditKey::Home,
            Key::End => EditKey::End,
            // Ctrl shortcuts still work; plain keys belong to the field.
            _ => return !mods.ctrl && !mods.alt,
        };
        e.edit.key(k);
        self.redraw = true;
        true
    }

    pub(super) fn panel_char(&mut self, c: char) {
        if let Some(e) = &mut self.panel.editing {
            if e.edit.insert(c) {
                self.redraw = true;
            }
        }
    }

    /// Applies the field being edited (Enter, or a press elsewhere).
    pub fn commit_edit(&mut self) {
        let Some(e) = self.panel.editing.take() else {
            return;
        };
        self.redraw = true;
        match e.target {
            EditTarget::Slider(id) => {
                let Some(d) = e.edit.number() else { return };
                let scale = slider_scale(id);
                let v = scale.from_display(d);
                if self.slider_value(id).is_some_and(|cur| (cur - v).abs() > 1e-9) {
                    self.set_slider(id, v);
                }
            }
            EditTarget::LayerName(id) => {
                let name = e.edit.text.trim().to_string();
                let same = self
                    .panel_model()
                    .layers
                    .iter()
                    .any(|l| l.id == id && l.name == name);
                if name.is_empty() || same {
                    return;
                }
                self.panel_command(update_layer(id, |c| {
                    if let Command::UpdateLayer { name: n, .. } = c {
                        *n = Some(name.clone());
                    }
                }));
            }
        }
    }
}

/// An `update_layer` of the active document with every field empty, then `set` fills one.
fn update_layer(layer_id: LayerId, set: impl FnOnce(&mut Command)) -> Command {
    let mut c = Command::UpdateLayer {
        document_id: None,
        layer_id,
        name: None,
        visible: None,
        opacity: None,
        blend: None,
        transform: None,
        index: None,
    };
    set(&mut c);
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_for_dotted_names() {
        assert_eq!(values_json("contrast", json!(5)), json!({"contrast": 5}));
        assert_eq!(
            values_json("binarize.threshold", json!(90)),
            json!({"binarize": {"threshold": 90}})
        );
    }

    #[test]
    fn reorder_to_bottom_based_index() {
        // Rows top first: [A, B, C] (indices from the bottom: A=2, B=1, C=0).
        assert_eq!(reorder_index(3, 0, 0), None);
        assert_eq!(reorder_index(3, 0, 1), None);
        assert_eq!(reorder_index(3, 0, 3), Some(0), "A to the bottom");
        assert_eq!(reorder_index(3, 2, 0), Some(2), "C to the top");
        assert_eq!(reorder_index(3, 2, 1), Some(1));
        assert_eq!(reorder_index(3, 1, 3), Some(0));
    }
}
