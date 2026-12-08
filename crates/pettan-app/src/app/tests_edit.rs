//! Editing through the window: the right panel, menus and shortcuts, closing with unsaved
//! changes, copy and paste, the move tool (spec 05 §7.4–§7.6, §8.1).

use super::*;
use crate::ui::actions::{Action, ExportFormat};
use crate::ui::input::{AfterExport, SaveRequest};
use crate::ui::panel::{ButtonId, ChoiceId, PanelHit, Section, SliderId};
use pettan_core::model::{Adjustments, BinarizeMethod, LayerKind};

fn part(h: &Harness, target: PanelHit) -> Rect {
    h.app
        .panel
        .geom
        .rows
        .iter()
        .flat_map(|r| r.parts.iter())
        .find(|(_, p)| *p == target)
        .map(|(r, _)| *r)
        .unwrap_or_else(|| panic!("{target:?} is not in the panel"))
}

fn press(h: &mut Harness, pos: Point) -> Option<Effect> {
    let e = click(h, pos, MouseButton::Left);
    paint(h);
    e
}

fn release(h: &mut Harness, pos: Point) {
    h.app.input(Input::MouseUp {
        pos,
        button: MouseButton::Left,
    });
    paint(h);
}

fn move_to(h: &mut Harness, pos: Point, m: Modifiers) {
    h.app.input(Input::MouseMove { pos, mods: m });
}

fn shift() -> Modifiers {
    Modifiers {
        shift: true,
        ..mods()
    }
}

fn adjust(h: &Harness) -> Adjustments {
    let d = h.app.session.doc(h.app.session.active.unwrap()).unwrap();
    d.state.layer(d.state.selected_layer).unwrap().adjust().clone()
}

fn typed(h: &mut Harness, text: &str) {
    for c in text.chars() {
        h.app.input(Input::Char(c));
    }
}

fn key_down(h: &mut Harness, key: Key, m: Modifiers) -> Option<Effect> {
    h.app.input(Input::KeyDown { key, mods: m })
}

/// A window with one 200 × 100 image, painted.
fn editor(name: &str) -> (Harness, Renders, DocId) {
    let (mut h, renders) = windowed(name);
    let id = h.open("e.png", 200, 100);
    paint(&mut h);
    (h, renders, id)
}

#[test]
fn slider_drag_is_one_undo_step_and_shift_is_finer() {
    let (mut h, _r, id) = editor("edit-slider");
    let track = h
        .app
        .panel
        .geom
        .slider_track(SliderId::Param("contrast"), Scale(1.0))
        .unwrap();
    let y = track.center().y;
    // Pressing at three quarters jumps there: contrast 50.
    press(&mut h, Point::new(track.x + track.width * 0.75, y));
    assert_eq!(adjust(&h).contrast, 50.0);
    // Shift drags at a tenth of the speed.
    move_to(
        &mut h,
        Point::new(track.x + track.width * 0.75 + track.width * 0.1, y),
        shift(),
    );
    assert_eq!(adjust(&h).contrast, 52.0);
    move_to(&mut h, Point::new(track.x + track.width * 0.95, y), mods());
    let c = adjust(&h).contrast;
    assert!(c > 60.0, "{c}");
    release(&mut h, Point::new(0.0, 0.0));
    // The whole drag is one entry.
    assert!(h.app.session.doc(id).unwrap().history.can_undo());
    key_down(&mut h, Key::Char('Z'), ctrl());
    assert_eq!(adjust(&h).contrast, 0.0);
    assert!(!h.app.session.doc(id).unwrap().history.can_undo());
    key_down(&mut h, Key::Char('Y'), ctrl());
    assert_eq!(adjust(&h).contrast, c);
}

#[test]
fn numeric_field_typing_enter_and_escape() {
    let (mut h, _r, _) = editor("edit-field");
    let field = part(&h, PanelHit::SliderField(SliderId::Param("exposure")));
    press(&mut h, field.center());
    assert!(h.app.editing_text());
    typed(&mut h, "1.5x");
    // Letter shortcuts are off while editing: "R" does not rotate.
    key_down(&mut h, Key::Char('R'), mods());
    key_down(&mut h, Key::Enter, mods());
    assert!(!h.app.editing_text());
    assert_eq!(adjust(&h).exposure, 1.5);
    assert_eq!(
        h.app
            .session
            .doc(h.app.session.active.unwrap())
            .unwrap()
            .state
            .frame
            .angle,
        0.0
    );

    // Black point is shown ×255; out-of-range values are clamped.
    let field = part(&h, PanelHit::SliderField(SliderId::Param("black_point")));
    press(&mut h, field.center());
    typed(&mut h, "51");
    key_down(&mut h, Key::Enter, mods());
    assert!((adjust(&h).black_point - 0.2).abs() < 1e-6);
    press(&mut h, field.center());
    typed(&mut h, "9");
    key_down(&mut h, Key::Escape, mods());
    assert!((adjust(&h).black_point - 0.2).abs() < 1e-6);
    // A press elsewhere applies the field.
    press(&mut h, field.center());
    typed(&mut h, "0");
    press(&mut h, Point::new(500.0, 400.0));
    assert_eq!(adjust(&h).black_point, 0.0);
}

#[test]
fn wheel_double_click_checks_and_choices() {
    let (mut h, _r, _) = editor("edit-wheel");
    let track = part(&h, PanelHit::SliderTrack(SliderId::Param("exposure")));
    h.app.input(Input::Wheel {
        pos: track.center(),
        notches: 2.0,
        horizontal: false,
        mods: mods(),
    });
    assert!((adjust(&h).exposure - 0.1).abs() < 1e-6);
    h.app.input(Input::DoubleClick { pos: track.center() });
    assert_eq!(adjust(&h).exposure, 0.0);

    // The wheel elsewhere scrolls the panel.
    let header = part(&h, PanelHit::Header(Section::Adjust));
    h.app.input(Input::Wheel {
        pos: Point::new(header.x + 5.0, header.center().y),
        notches: -3.0,
        horizontal: false,
        mods: mods(),
    });
    paint(&mut h);
    assert!(h.app.panel.scroll > 0.0);
    h.app.panel.scroll = 0.0;
    paint(&mut h);

    let gray = part(&h, PanelHit::Check("grayscale"));
    press(&mut h, gray.center());
    assert!(adjust(&h).grayscale);
    let enable = part(&h, PanelHit::Check("binarize.enabled"));
    press(&mut h, enable.center());
    assert!(adjust(&h).binarize.enabled);
    let local = part(&h, PanelHit::Choice(ChoiceId::BinarizeMethod, 1));
    press(&mut h, local.center());
    assert_eq!(adjust(&h).binarize.method, BinarizeMethod::Adaptive);
    // Radius and offset appear for the local method.
    part(&h, PanelHit::SliderTrack(SliderId::Param("binarize.radius")));
    // Reset everything.
    let reset = part(&h, PanelHit::Button(ButtonId::ResetAll));
    press(&mut h, reset.center());
    assert!(adjust(&h).is_identity());
}

#[test]
fn export_settings_and_sections() {
    let (mut h, _r, _) = editor("edit-export");
    let adj = part(&h, PanelHit::Header(Section::Adjust));
    press(&mut h, adj.center());
    assert!(!h.app.panel.open[0]);
    let png = part(&h, PanelHit::Choice(ChoiceId::ExportFormat, 1));
    press(&mut h, png.center());
    assert_eq!(h.app.panel.export.format, ExportFormat::Png);
    let req = h
        .app
        .save_request(h.app.session.active.unwrap(), AfterExport::Nothing)
        .unwrap();
    assert_eq!(req.file_name, "e_edit.png");
    assert!(req.folder.is_some());
    // Quality is only for JPEG.
    assert!(!h.app.panel.geom.rows.iter().any(|r| r
        .parts
        .iter()
        .any(|(_, p)| *p == PanelHit::SliderTrack(SliderId::Quality))));
    let jpeg = part(&h, PanelHit::Choice(ChoiceId::ExportFormat, 0));
    press(&mut h, jpeg.center());
    let q = part(&h, PanelHit::SliderField(SliderId::Quality));
    press(&mut h, q.center());
    typed(&mut h, "80");
    key_down(&mut h, Key::Enter, mods());
    assert_eq!(h.app.panel.export.quality, 80);
    // The export button opens the save dialog with these settings.
    let b = part(&h, PanelHit::Button(ButtonId::Export));
    match press(&mut h, b.center()) {
        Some(Effect::SaveDialog(SaveRequest {
            format,
            quality,
            file_name,
            ..
        })) => {
            assert_eq!((format, quality), (ExportFormat::Jpeg, 80));
            assert_eq!(file_name, "e_edit.jpg");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn save_dialog_export_then_close() {
    let (mut h, _r, id) = editor("edit-save");
    h.send(json!({"type": "flip", "axis": "horizontal"}), Origin::Ui);
    assert_eq!(h.app.quit_plan(), QuitPlan::ConfirmOne(id));
    let req = h.app.save_request(id, AfterExport::CloseTab).unwrap();
    let out = h.dir.join("out.jpg").display().to_string();
    h.app.export_to(&req, out.clone(), ExportFormat::Jpeg);
    h.run_jobs();
    assert!(std::path::Path::new(&out).exists());
    assert!(h.app.session.docs.is_empty(), "closed after the export");

    // Quitting: the window closes once the export is done.
    let id = h.open("q.png", 10, 10);
    h.send(json!({"type": "flip", "axis": "vertical"}), Origin::Ui);
    let req = h.app.save_request(id, AfterExport::Quit).unwrap();
    assert!(!h.app.take_quit_request());
    h.app
        .export_to(&req, h.dir.join("q.png").display().to_string(), ExportFormat::Png);
    h.run_jobs();
    assert!(h.app.take_quit_request());
    assert_eq!(h.app.quit_plan(), QuitPlan::Close);
}

#[test]
fn closing_several_tabs_asks_only_about_unsaved_ones() {
    let (mut h, _r, a) = editor("edit-close");
    let b = h.open("b.png", 10, 10);
    let c = h.open("c.png", 10, 10);
    h.send(json!({"type": "activate_document", "document_id": b}), Origin::Ui);
    h.send(json!({"type": "rotate_90", "direction": "cw"}), Origin::Ui);
    h.send(json!({"type": "activate_document", "document_id": c}), Origin::Ui);
    h.send(json!({"type": "rotate_90", "direction": "cw"}), Origin::Ui);
    assert_eq!(h.app.quit_plan(), QuitPlan::ConfirmMany(2));
    let e = h.app.run_action(Action::CloseOtherTabs(c));
    assert_eq!(e, Some(Effect::ConfirmClose(vec![b])));
    assert!(h.app.session.doc(a).is_none(), "the saved tab closed at once");
    h.app.discard_and_close(b);
    assert_eq!(h.app.session.docs.len(), 1);
    // A pasted (derived) document is named after its title.
    let img = Arc::new(pettan_core::image::Image::from_rgba8(1, 1, vec![0, 0, 0, 255]).unwrap());
    h.app.dispatch(Request::new(
        Command::NewDocumentFromImage {
            image: img,
            dpi: (96.0, 96.0),
        },
        Origin::Ui,
    ));
    let d = h.app.session.active.unwrap();
    let req = h.app.save_request(d, AfterExport::Nothing).unwrap();
    assert_eq!(req.file_name, "無題 1.jpg");
    assert_eq!(req.folder, None);
    // Quick export of a document without a source file opens the save dialog instead.
    assert!(matches!(
        h.app.run_action(Action::QuickExport),
        Some(Effect::SaveDialog(_))
    ));
}

#[test]
fn tab_drag_reorders_and_right_click_opens_the_menu() {
    let (mut h, _r, a) = editor("edit-tabs");
    let b = h.open("b.png", 10, 10);
    paint(&mut h);
    let ta = h.app.ui.painted.tabs.tabs[0].rect;
    let tb = h.app.ui.painted.tabs.tabs[1].rect;
    press(&mut h, ta.center());
    assert_eq!(h.app.session.active, Some(a));
    move_to(&mut h, Point::new(ta.center().x + 2.0, ta.center().y), mods());
    assert_eq!(h.app.session.docs[0].id, a, "not yet a drag");
    move_to(&mut h, Point::new(tb.right() - 2.0, tb.center().y), mods());
    let order: Vec<DocId> = h.app.session.docs.iter().map(|d| d.id).collect();
    assert_eq!(order, vec![b, a]);
    release(&mut h, Point::new(tb.right() - 2.0, tb.center().y));
    let t0 = h.app.ui.painted.tabs.tabs[0].rect;
    match click(&mut h, t0.center(), MouseButton::Right) {
        Some(Effect::Menu { entries, .. }) => {
            assert_eq!(
                crate::ui::menu::MenuEntry::actions(&entries)[0],
                Action::CloseThisTab(b)
            );
        }
        other => panic!("{other:?}"),
    }
    // The "≡" button opens the main menu.
    assert!(matches!(
        click(&mut h, Point::new(10.0, 10.0), MouseButton::Left),
        Some(Effect::Menu { .. })
    ));
}

#[test]
fn shortcuts_rotate_flip_compare_and_tools() {
    let (mut h, _r, id) = editor("edit-keys");
    key_down(&mut h, Key::Char('R'), mods());
    assert_eq!(h.app.session.doc(id).unwrap().state.canvas_width(), 100);
    key_down(&mut h, Key::Char('R'), shift());
    assert_eq!(h.app.session.doc(id).unwrap().state.canvas_width(), 200);
    key_down(&mut h, Key::Char('F'), mods());
    assert!(h.app.session.doc(id).unwrap().state.frame.flip_h);
    // H is the hand tool, the default (spec 05 §7.5).
    assert_eq!(h.app.view.tool, Tool::Hand);
    key_down(&mut h, Key::Char('V'), mods());
    key_down(&mut h, Key::Char('H'), mods());
    assert_eq!(h.app.view.tool, Tool::Hand);
    assert!(
        h.app.session.doc(id).unwrap().state.frame.flip_h,
        "H does not flip"
    );
    // "\" shows the uncorrected image while held.
    key_down(&mut h, Key::Backslash, mods());
    assert!(h.app.view.compare);
    key_down(&mut h, Key::Backslash, mods());
    h.app.input(Input::KeyUp { key: Key::Backslash });
    assert!(!h.app.view.compare);
    key_down(&mut h, Key::Char('C'), mods());
    assert_eq!(h.app.view.tool, Tool::Crop);
    key_down(&mut h, Key::Char('V'), mods());
    assert_eq!(h.app.view.tool, Tool::Move);
    assert_eq!(
        key_down(&mut h, Key::Char('V'), ctrl()),
        Some(Effect::Paste { as_layer: false })
    );
    assert_eq!(
        key_down(
            &mut h,
            Key::Char('V'),
            Modifiers {
                shift: true,
                ..ctrl()
            }
        ),
        Some(Effect::Paste { as_layer: true })
    );
    assert!(matches!(
        key_down(&mut h, Key::Char('S'), ctrl()),
        Some(Effect::SaveDialog(_))
    ));
}

#[test]
fn layer_panel_add_select_hide_rename_reorder_delete() {
    let (mut h, _r, id) = editor("edit-layers");
    // Collapse the adjustments so the layer list is on screen.
    let adj = part(&h, PanelHit::Header(Section::Adjust));
    press(&mut h, adj.center());
    let add = part(&h, PanelHit::Button(ButtonId::AddAdjustmentLayer));
    press(&mut h, add.center());
    let state = |h: &Harness| h.app.session.doc(id).unwrap().state.clone();
    assert_eq!(state(&h).layers.len(), 2);
    let adj_layer = state(&h).selected_layer;
    assert!(!state(&h).layers[1].is_image());

    // Rows are top first: the adjustment layer, then the background.
    let rows = h.app.panel.geom.layer_rows();
    assert_eq!(rows[0].0, adj_layer);
    let bg = rows[1].0;
    press(&mut h, rows[1].1.center());
    release(&mut h, rows[1].1.center());
    assert_eq!(state(&h).selected_layer, bg);

    // Visibility.
    let vis = part(&h, PanelHit::LayerVisible(adj_layer));
    press(&mut h, vis.center());
    assert!(!state(&h).layer(adj_layer).unwrap().visible);

    // Rename by double click; typing replaces the old name.
    let rows = h.app.panel.geom.layer_rows();
    h.app.input(Input::DoubleClick {
        pos: rows[1].1.center(),
    });
    assert!(h.app.editing_text());
    typed(&mut h, "紙");
    key_down(&mut h, Key::Enter, mods());
    assert_eq!(state(&h).layer(bg).unwrap().name, "紙");

    // Drag the background above the adjustment layer.
    paint(&mut h);
    let rows = h.app.panel.geom.layer_rows();
    let from = rows[1].1.center();
    press(&mut h, from);
    move_to(&mut h, Point::new(from.x, rows[0].1.y + 2.0), mods());
    assert_eq!(h.app.panel_model().layer_drop, Some(0));
    release(&mut h, Point::new(from.x, rows[0].1.y + 2.0));
    assert_eq!(state(&h).layers.last().unwrap().id, bg);
    assert!(h.app.panel_model().layer_drop.is_none());

    // Opacity field (0–100) and blend menu.
    let field = part(&h, PanelHit::SliderField(SliderId::Opacity));
    press(&mut h, field.center());
    typed(&mut h, "40");
    key_down(&mut h, Key::Enter, mods());
    assert!((state(&h).layer(bg).unwrap().opacity - 0.4).abs() < 1e-6);
    let blend = part(&h, PanelHit::Blend(bg));
    let Some(Effect::Menu { entries, .. }) = press(&mut h, blend.center()) else {
        panic!("blend menu");
    };
    let multiply = crate::ui::menu::MenuEntry::actions(&entries)[1];
    h.app.run_action(multiply);
    assert_eq!(
        state(&h).layer(bg).unwrap().blend,
        pettan_core::model::BlendMode::Multiply
    );

    // The last image layer cannot be deleted; the adjustment layer can.
    let model = h.app.panel_model();
    assert!(!model.selected.unwrap().can_delete);
    let rows = h.app.panel.geom.layer_rows();
    let adj_row = rows.iter().find(|(l, _)| *l == adj_layer).unwrap().1;
    match click(&mut h, adj_row.center(), MouseButton::Right) {
        Some(Effect::Menu { entries, .. }) => {
            let actions = crate::ui::menu::MenuEntry::actions(&entries);
            assert_eq!(
                actions,
                vec![Action::RenameLayer(adj_layer), Action::DeleteLayer(adj_layer)]
            );
            h.app.run_action(actions[1]);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(state(&h).layers.len(), 1);
    let add_image = part(&h, PanelHit::Button(ButtonId::AddImageLayer));
    assert!(matches!(
        press(&mut h, add_image.center()),
        Some(Effect::AddLayerDialog)
    ));
}

#[test]
fn move_tool_drags_scales_and_nudges_the_selected_image_layer() {
    let (mut h, _r, id) = editor("edit-move");
    assert!(h.app.move_handles().is_none(), "the hand tool shows no handles");
    h.send(json!({"type": "set_tool", "tool": "move"}), Origin::Ui);
    let layer = |h: &Harness| h.app.session.doc(id).unwrap().state.layers[0].clone();
    let transform = |h: &Harness| match layer(h).kind {
        LayerKind::Image { transform, .. } => transform,
        LayerKind::Adjustment { .. } => unreachable!(),
    };
    let handles = h.app.move_handles().expect("move tool and an image layer");
    let zoom = h.app.canvas_view().unwrap().1.zoom;
    assert_eq!(zoom, 1.0);
    // Drag the inside by (30, 20) screen pixels = canvas pixels at 100%.
    let inside = Point::new(
        (handles[0].x + handles[4].x) / 2.0,
        (handles[0].y + handles[4].y) / 2.0,
    );
    press(&mut h, inside);
    move_to(&mut h, Point::new(inside.x + 30.0, inside.y + 20.0), mods());
    release(&mut h, Point::new(inside.x + 30.0, inside.y + 20.0));
    let t = transform(&h);
    assert_eq!((t.tx, t.ty), (30.0, 20.0));
    // One undo step.
    key_down(&mut h, Key::Char('Z'), ctrl());
    assert_eq!(transform(&h).tx, 0.0);

    // The bottom-right handle doubles the size with the aspect ratio kept.
    let handles = h.app.move_handles().unwrap();
    press(&mut h, handles[4]);
    move_to(
        &mut h,
        Point::new(handles[4].x + 200.0, handles[4].y + 100.0),
        mods(),
    );
    release(&mut h, Point::new(0.0, 0.0));
    let t = transform(&h);
    assert!((t.scale_x - 2.0).abs() < 1e-9 && (t.scale_y - 2.0).abs() < 1e-9);

    // Arrow keys: 1 px, 10 with Shift.
    let before = transform(&h);
    key_down(&mut h, Key::Right, mods());
    key_down(&mut h, Key::Down, shift());
    let t = transform(&h);
    assert_eq!((t.tx - before.tx, t.ty - before.ty), (1.0, 10.0));

    // Nothing to move on an adjustment layer.
    h.send(json!({"type": "add_layer", "kind": "adjustment"}), Origin::Ui);
    assert!(h.app.move_handles().is_none());
    h.send(json!({"type": "set_tool", "tool": "crop"}), Origin::Ui);
    assert!(h.app.frame_model().tools.move_handles.is_none());
}

#[test]
fn shift_keeps_a_move_tool_drag_on_a_straight_line() {
    let (mut h, _r, id) = editor("edit-move-shift");
    h.send(json!({"type": "set_tool", "tool": "move"}), Origin::Ui);
    let offset = |h: &Harness| match h.app.session.doc(id).unwrap().state.layers[0].kind {
        LayerKind::Image { transform, .. } => (transform.tx, transform.ty),
        LayerKind::Adjustment { .. } => unreachable!(),
    };
    let handles = h.app.move_handles().unwrap();
    let inside = Point::new(
        (handles[0].x + handles[4].x) / 2.0,
        (handles[0].y + handles[4].y) / 2.0,
    );
    let at = |dx: f64, dy: f64| Point::new(inside.x + dx, inside.y + dy);
    press(&mut h, inside);
    // Mostly sideways with Shift: horizontal only.
    move_to(&mut h, at(30.0, 4.0), shift());
    assert_eq!(offset(&h), (30.0, 0.0));
    // Shift released mid-drag: free again; pressed again: back on the line, now diagonal.
    move_to(&mut h, at(30.0, 24.0), mods());
    assert_eq!(offset(&h), (30.0, 24.0));
    move_to(&mut h, at(30.0, 24.0), shift());
    assert_eq!(offset(&h), (27.0, 27.0));
    release(&mut h, at(30.0, 24.0));
    key_down(&mut h, Key::Char('Z'), ctrl());
    assert_eq!(offset(&h), (0.0, 0.0), "still one undo step");

    // After a quarter turn the base axes are swapped; the line still follows the screen.
    h.send(json!({"type": "rotate_90", "direction": "cw"}), Origin::Ui);
    paint(&mut h);
    let handles = h.app.move_handles().unwrap();
    let inside = Point::new(
        (handles[0].x + handles[4].x) / 2.0,
        (handles[0].y + handles[4].y) / 2.0,
    );
    let before = h.app.move_handles().unwrap();
    press(&mut h, inside);
    move_to(&mut h, Point::new(inside.x + 3.0, inside.y + 40.0), shift());
    release(&mut h, Point::new(inside.x + 3.0, inside.y + 40.0));
    let after = h.app.move_handles().unwrap();
    let (dx, dy) = (after[0].x - before[0].x, after[0].y - before[0].y);
    assert!(dx.abs() < 1e-9 && (dy - 40.0).abs() < 1e-9, "{dx}, {dy}");
}

#[test]
fn copy_renders_on_a_worker_and_paste_makes_a_tab_or_a_layer() {
    let (mut h, _r, id) = editor("edit-clip");
    key_down(&mut h, Key::Char('C'), ctrl());
    assert_eq!(h.app.jobs_running(), 1);
    let tasks: Vec<_> = h.queue.1.borrow_mut().drain(..).collect();
    for t in tasks {
        let result = (t.work)(&t.cancel);
        h.app.finish_image(crate::jobs::ImageDone { id: t.id, result });
    }
    assert_eq!(h.app.jobs_running(), 0);
    let dib = h.app.take_clipboard().unwrap().unwrap();
    assert_eq!(dib.len(), 124 + 200 * 100 * 4);

    // Paste the copy as a new tab, then as a layer of it.
    h.app.paste(ClipboardData::Dib(dib.clone()), false);
    let tasks: Vec<_> = h.queue.1.borrow_mut().drain(..).collect();
    for t in tasks {
        let result = (t.work)(&t.cancel);
        h.app.finish_image(crate::jobs::ImageDone { id: t.id, result });
    }
    let pasted = h.app.session.active.unwrap();
    assert_ne!(pasted, id);
    let d = h.app.session.doc(pasted).unwrap();
    assert_eq!(d.title, "無題 1");
    assert!(d.derived && d.dirty());
    h.app.paste(ClipboardData::Dib(dib), true);
    let tasks: Vec<_> = h.queue.1.borrow_mut().drain(..).collect();
    for t in tasks {
        let result = (t.work)(&t.cancel);
        h.app.finish_image(crate::jobs::ImageDone { id: t.id, result });
    }
    let d = h.app.session.doc(pasted).unwrap();
    assert_eq!(d.state.layers.len(), 2);
    assert_eq!(d.state.layers[1].name, "貼り付け");

    // Broken data and an empty clipboard are reported.
    h.app.paste(ClipboardData::Dib(vec![1, 2, 3]), false);
    let tasks: Vec<_> = h.queue.1.borrow_mut().drain(..).collect();
    for t in tasks {
        let result = (t.work)(&t.cancel);
        h.app.finish_image(crate::jobs::ImageDone { id: t.id, result });
    }
    assert!(h.app.frame_model().toast.unwrap().error);
    h.app.paste(ClipboardData::Empty, false);
    assert!(h.app.frame_model().toast.is_some());
    // Files are opened like the open dialog.
    let file = h.png("f.png", 4, 4);
    h.app.paste(ClipboardData::Files(vec![file.into()]), false);
    assert_eq!(h.app.pending_opens().len(), 1);
}

/// The editing snapshot scripts (scripts/ui-snapshots.ps1) run without errors, with
/// stand-ins for the generated assets.
#[test]
fn editing_snapshot_scripts_succeed() {
    for name in ["adjusted", "binarized", "layers"] {
        let (mut h, _r) = windowed(&format!("edit-snap-{name}"));
        h.open("scan_3items.png", 300, 200);
        h.png("scan_text.png", 200, 100);
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/snapshots");
        let text = std::fs::read_to_string(dir.join(format!("{name}.jsonl")))
            .unwrap()
            .replace("${ASSETS}", &h.dir.display().to_string().replace('\\', "/"));
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let r = h.send(serde_json::from_str(line).unwrap(), Origin::Ui);
            h.run_jobs();
            if let Err(e) = take_one(&r) {
                panic!("{name}: {line}: {e}");
            }
        }
    }
}

/// Windows sends down, up, then the double click as a down followed by `DoubleClick`.
#[test]
fn a_real_double_click_on_a_slider_resets_it_in_one_step() {
    let (mut h, _r, id) = editor("edit-dblclick");
    let track = h
        .app
        .panel
        .geom
        .slider_track(SliderId::Param("contrast"), Scale(1.0))
        .unwrap();
    let at = Point::new(track.x + track.width * 0.75, track.center().y);
    press(&mut h, at);
    release(&mut h, at);
    assert_eq!(adjust(&h).contrast, 50.0);
    press(&mut h, at);
    h.app.input(Input::DoubleClick { pos: at });
    // No drag goes on after the reset.
    move_to(&mut h, Point::new(track.right(), at.y), mods());
    release(&mut h, at);
    assert_eq!(adjust(&h).contrast, 0.0);
    key_down(&mut h, Key::Char('Z'), ctrl());
    assert_eq!(adjust(&h).contrast, 50.0, "the double click was one step");
    assert!(h.app.session.doc(id).unwrap().history.can_undo());
}

/// While a loading preview is shown, `session.active` is still the previous tab: the panel
/// and the move tool must not offer to edit it (spec 05 §9.4).
#[test]
fn the_panel_and_the_move_tool_wait_for_a_loading_preview() {
    let (mut h, _r, _) = editor("edit-preview");
    h.send(json!({"type": "set_tool", "tool": "move"}), Origin::Ui);
    assert!(h.app.panel_model().has_doc && h.app.move_handles().is_some());
    let path = h.png("big.png", 400, 200);
    h.send(json!({"type": "open_image", "path": path}), Origin::Ui);
    let job = h.queue.0.borrow()[0].id;
    h.app.job_event(crate::jobs::JobEvent::Preview {
        id: job,
        image: crate::jobs::PreviewImage {
            width: 100,
            height: 50,
            pixels: vec![255; 100 * 50 * 4],
            full_width: 400,
            full_height: 200,
        },
    });
    assert!(h.app.preview_shown());
    assert!(!h.app.panel_model().has_doc);
    assert!(h.app.panel_model().layers.is_empty());
    assert!(h.app.move_handles().is_none());
    h.run_jobs();
    assert!(h.app.panel_model().has_doc && h.app.move_handles().is_some());
}
