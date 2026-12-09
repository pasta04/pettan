//! The toolbar and the tools driven through `App::input`, as the window does.

use super::*;
use crate::jobs::{JobDone, JobRunner, JobTask};
use crate::ui::input::{Input, Key, Modifiers};
use crate::ui::tools::crop::Handle;
use crate::ui::{paint_frame, Color, Painter, Scale, TextStyle};
use pettan_core::codec::{Codec, EncodeBuffer, EncodeOptions, EncodePixel, FileFormat, ImageCrateCodec};
use pettan_core::geom::{Rect, Size};
use serde_json::json;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

#[derive(Clone, Default)]
struct Queue(Rc<RefCell<Vec<JobTask>>>);

impl JobRunner for Queue {
    fn submit(&mut self, task: JobTask) {
        self.0.borrow_mut().push(task);
    }
}

/// A 1400 × 900 window at 100%: toolbar at x 0..44, canvas at (44, 34), 1068 × 842.
struct Win {
    app: App,
    queue: Queue,
    dir: PathBuf,
}

impl Win {
    fn new(name: &str) -> Win {
        let queue = Queue::default();
        let mut app = App::new(Box::new(queue.clone()));
        app.set_client(Size::new(1400.0, 900.0), Scale(1.0));
        let dir = std::env::temp_dir().join(format!("pettan-tools-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Win { app, queue, dir }
    }

    fn run_jobs(&mut self) {
        let tasks: Vec<JobTask> = self.queue.0.borrow_mut().drain(..).collect();
        for t in tasks {
            let result = t.job.run(&ImageCrateCodec, &t.cancel);
            self.app.finish(JobDone { id: t.id, result });
        }
    }

    /// Opens a `w × h` image whose left half is dark and right half light.
    fn open(&mut self, w: u32, h: u32) -> DocId {
        let path = self.dir.join(format!("{w}x{h}.png"));
        let mut data = vec![0u8; (w * h * 3) as usize];
        for (i, px) in data.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            let v = if (i as u32 % w) < w / 2 { 40 } else { 220 };
            *px = [v, v, v];
        }
        let buf = EncodeBuffer {
            width: w,
            height: h,
            pixel: EncodePixel::Rgb8,
            data,
        };
        let opts = EncodeOptions {
            format: FileFormat::Png,
            quality: 92,
            dpi: (96.0, 96.0),
            icc: None,
            metadata_from: None,
        };
        ImageCrateCodec.encode_file(&buf, &opts, &path).unwrap();
        self.command(json!({"type": "open_image", "path": path.display().to_string()}));
        self.run_jobs();
        self.app.session.active.unwrap()
    }

    fn command(&mut self, v: serde_json::Value) {
        let cmd = Command::from_json(v).unwrap();
        self.app.dispatch(Request::new(cmd, Origin::Script));
    }

    fn down(&mut self, pos: Point, mods: Modifiers) {
        self.app.input(Input::MouseDown {
            pos,
            button: MouseButton::Left,
            mods,
        });
    }

    /// A drag with `mods` held throughout.
    fn drag(&mut self, from: Point, to: Point, mods: Modifiers) {
        self.down(from, mods);
        self.app.input(Input::MouseMove { pos: to, mods });
        self.app.input(Input::MouseUp {
            pos: to,
            button: MouseButton::Left,
        });
    }

    fn key(&mut self, key: Key, mods: Modifiers) {
        self.app.input(Input::KeyDown { key, mods });
    }

    fn screen(&self, p: Point) -> Point {
        self.app.canvas_view().unwrap().1.to_screen(p)
    }

    fn canvas_size(&self) -> Size {
        let id = self.app.session.active.unwrap();
        self.app.session.doc(id).unwrap().state.frame.size
    }

    fn crop_rect(&self) -> RotRect {
        self.app.crop_frame().unwrap().2
    }
}

impl Drop for Win {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn none() -> Modifiers {
    Modifiers::default()
}

fn shift() -> Modifiers {
    Modifiers {
        shift: true,
        ..none()
    }
}

fn ctrl() -> Modifiers {
    Modifiers { ctrl: true, ..none() }
}

#[test]
fn toolbar_buttons_select_tools_and_run_operations() {
    let mut w = Win::new("toolbar");
    let layout = w.app.toolbar_layout();
    let at = |b: ToolButton| layout.rect_of(b).unwrap().center();

    // Tools work without a document; operations are disabled.
    w.down(at(ToolButton::Tool(Tool::Crop)), none());
    assert_eq!(w.app.view.tool, Tool::Crop);
    w.down(at(ToolButton::RotateRight), none());
    assert!(w.app.session.docs.is_empty());

    let id = w.open(40, 20);
    w.down(at(ToolButton::RotateRight), none());
    assert_eq!(w.canvas_size(), Size::new(20.0, 40.0));
    w.down(at(ToolButton::RotateLeft), none());
    assert_eq!(w.canvas_size(), Size::new(40.0, 20.0));
    w.down(at(ToolButton::FlipHorizontal), none());
    assert!(w.app.session.doc(id).unwrap().state.frame.flip_h);

    // Hover shows the tooltip of the button under the pointer.
    w.app.input(Input::MouseMove {
        pos: at(ToolButton::AutoExtract),
        mods: Modifiers::default(),
    });
    let m = w.app.frame_model();
    assert_eq!(m.tools.toolbar.hover, Some(ToolButton::AutoExtract));
    assert!(m.tools.toolbar.has_document);
    assert_eq!(m.tools.toolbar.tool, Tool::Crop);
    w.app.input(Input::MouseLeave);
    assert_eq!(w.app.frame_model().tools.toolbar.hover, None);
}

#[test]
fn shortcuts_of_the_tools() {
    let mut w = Win::new("keys");
    assert_eq!(w.app.view.tool, Tool::Hand, "the default tool");
    w.key(Key::Char('C'), none());
    assert_eq!(w.app.view.tool, Tool::Crop);
    w.key(Key::Char('S'), none());
    assert_eq!(w.app.view.tool, Tool::Straighten);
    w.key(Key::Char('V'), none());
    assert_eq!(w.app.view.tool, Tool::Move);
    w.key(Key::Char('H'), none());
    assert_eq!(w.app.view.tool, Tool::Hand);
    w.key(Key::Char('D'), none());
    assert!(w.app.view.show_regions);
    w.key(Key::Char('D'), none());
    assert!(!w.app.view.show_regions);
    // Without a document the operations do nothing (and show no error).
    w.key(Key::Char('R'), none());
    assert!(!w.app.has_toast());

    w.open(40, 20);
    w.key(Key::Char('R'), none());
    assert_eq!(w.canvas_size(), Size::new(20.0, 40.0));
    w.key(Key::Char('R'), shift());
    assert_eq!(w.canvas_size(), Size::new(40.0, 20.0));
    w.key(Key::Char('F'), shift());
    let f = w
        .app
        .session
        .doc(w.app.session.active.unwrap())
        .unwrap()
        .state
        .frame;
    assert!(f.flip_h && f.angle == 180.0);
    // Ctrl+L and Ctrl+D start jobs.
    w.key(Key::Char('L'), ctrl());
    w.key(Key::Char('D'), ctrl());
    assert_eq!(w.app.jobs_running(), 2);
    w.run_jobs();
    assert!(!w.app.has_toast(), "auto jobs succeed");
}

#[test]
fn crop_frame_drag_enter_and_escape() {
    let mut w = Win::new("crop");
    w.open(400, 200);
    w.command(json!({"type": "set_tool", "tool": "crop"}));
    let canvas = w.canvas_size();
    assert!(crop::is_initial(&w.crop_rect(), canvas));
    let m = w.app.frame_model();
    assert_eq!(m.tools.crop.unwrap().rect, crop::initial_frame(canvas));
    assert_eq!(
        crate::ui::statusbar::status_items(&m).0[3].text,
        "400 × 200、0.00°"
    );

    // Enter on the untouched frame crops nothing.
    let rev = w.app.session.doc(1).unwrap().revision;
    w.key(Key::Enter, none());
    assert_eq!(w.app.session.doc(1).unwrap().revision, rev);

    // Drag the bottom-right corner in by (100, 50) canvas pixels.
    let zoom = w.app.canvas_view().unwrap().1.zoom;
    let from = w.screen(Point::new(400.0, 200.0));
    let to = w.screen(Point::new(300.0, 150.0));
    w.drag(from, to, none());
    let r = w.crop_rect();
    assert!(
        (r.width - 300.0).abs() < 1.0 / zoom && (r.height - 150.0).abs() < 1.0 / zoom,
        "{r:?}"
    );
    assert!((r.cx - 150.0).abs() < 1.0 / zoom && (r.cy - 75.0).abs() < 1.0 / zoom);

    // Esc puts the initial frame back.
    w.key(Key::Escape, none());
    assert!(crop::is_initial(&w.crop_rect(), canvas));

    // Drag the left edge, then move the frame, then crop with Enter.
    let from = w.screen(Point::new(0.0, 100.0));
    let to = w.screen(Point::new(100.0, 100.0));
    w.drag(from, to, none());
    let r = w.crop_rect();
    assert!((r.width - 300.0).abs() < 1.0 / zoom, "{r:?}");
    let before = w.crop_rect();
    w.drag(
        w.screen(Point::new(250.0, 100.0)),
        w.screen(Point::new(240.0, 100.0)),
        none(),
    );
    let r = w.crop_rect();
    assert!((r.cx - (before.cx - 10.0)).abs() < 1.0 / zoom);
    w.key(Key::Enter, none());
    let size = w.canvas_size();
    assert_eq!(size, Size::new(300.0f64.round(), 200.0));
    // The frame now covers the new canvas.
    assert!(crop::is_initial(&w.crop_rect(), size));
    assert!(w.app.session.doc(1).unwrap().history.can_undo());

    // Switching tools drops a changed frame.
    w.drag(
        w.screen(Point::new(0.0, 0.0)),
        w.screen(Point::new(30.0, 30.0)),
        none(),
    );
    assert!(!crop::is_initial(&w.crop_rect(), size));
    w.key(Key::Char('V'), none());
    w.key(Key::Char('C'), none());
    assert!(crop::is_initial(&w.crop_rect(), size));
}

#[test]
fn shift_keeps_a_crop_frame_move_on_a_straight_line() {
    let mut w = Win::new("crop-move-shift");
    w.open(400, 200);
    w.command(json!({"type": "set_tool", "tool": "crop"}));
    // Make the frame smaller so that it can move.
    w.drag(
        w.screen(Point::new(400.0, 200.0)),
        w.screen(Point::new(200.0, 100.0)),
        none(),
    );
    let r = w.crop_rect();
    let c = r.center();
    let from = w.screen(c);
    let zoom = w.app.canvas_view().unwrap().1.zoom;
    let screen_off = |dx: f64, dy: f64| Point::new(from.x + dx * zoom, from.y + dy * zoom);

    // Shift held from the press: horizontal only.
    w.drag(from, screen_off(40.0, 6.0), shift());
    let t = w.crop_rect();
    assert!((t.cx - (r.cx + 40.0)).abs() < 1e-9 && t.cy == r.cy, "{t:?}");
    w.key(Key::Escape, none());

    // Shift pressed only after the press also counts, and it is kept for the release.
    let r = w.crop_rect();
    let from = w.screen(r.center());
    let to = Point::new(from.x + 5.0 * zoom, from.y - 50.0 * zoom);
    w.down(from, none());
    w.app.input(Input::MouseMove {
        pos: to,
        mods: none(),
    });
    assert!((w.crop_rect().cx - (r.cx + 5.0)).abs() < 1e-9);
    w.app.input(Input::MouseMove {
        pos: to,
        mods: shift(),
    });
    w.app.input(Input::MouseUp {
        pos: to,
        button: MouseButton::Left,
    });
    let t = w.crop_rect();
    assert!(t.cx == r.cx && (t.cy - (r.cy - 50.0)).abs() < 1e-9, "{t:?}");
}

#[test]
fn crop_frame_rotates_outside_and_new_rect_from_outside_the_initial_frame() {
    let mut w = Win::new("crop-rotate");
    w.open(400, 200);
    w.command(json!({"type": "set_tool", "tool": "crop"}));
    // Outside the initial frame: span a new rectangle.
    let a = w.screen(Point::new(-50.0, 50.0));
    let b = w.screen(Point::new(200.0, 150.0));
    w.drag(a, b, none());
    let r = w.crop_rect();
    assert!(
        (r.width - 250.0).abs() < 2.0 && (r.height - 100.0).abs() < 2.0,
        "{r:?}"
    );
    assert_eq!(r.angle, 0.0);

    // Outside a changed frame: turn it around its centre, Shift snaps to whole degrees.
    let c = r.center();
    let from = w.screen(Point::new(c.x + 200.0, c.y));
    let to = w.screen(Point::new(c.x + 200.0, c.y + 7.0));
    w.down(from, shift());
    w.app.input(Input::MouseMove {
        pos: to,
        mods: shift(),
    });
    assert!(w.app.frame_model().tools.crop.unwrap().rotating);
    w.app.input(Input::MouseUp {
        pos: to,
        button: MouseButton::Left,
    });
    let t = w.crop_rect();
    assert_eq!(t.angle, 2.0);
    assert_eq!(t.center(), c);
    assert!(!w.app.frame_model().tools.crop.unwrap().rotating);

    // A lost capture puts the frame back where the drag started.
    w.down(w.screen(c), none());
    w.app.input(Input::MouseMove {
        pos: w.screen(Point::new(c.x + 30.0, c.y)),
        mods: Modifiers::default(),
    });
    w.app.input(Input::CaptureLost);
    assert_eq!(w.crop_rect(), t);

    // Double click inside crops.
    w.down(w.screen(c), none());
    w.app.input(Input::DoubleClick { pos: w.screen(c) });
    w.app.input(Input::MouseUp {
        pos: w.screen(c),
        button: MouseButton::Left,
    });
    let size = w.canvas_size();
    assert!((size.width - t.width.round()).abs() < 1e-9 && (size.height - t.height.round()).abs() < 1e-9);
}

/// Spec 05 §7.10: the cursor shows what a press would do.
#[test]
fn cursor_follows_the_tool_and_the_pointer() {
    use crate::ui::tools::cursor::CursorKind::*;
    let mut w = Win::new("cursor");
    w.open(400, 200);
    w.command(json!({"type": "set_zoom", "value": 1}));
    let hover = |w: &mut Win, p: Point| {
        w.app.input(Input::MouseMove { pos: p, mods: none() });
        w.app.cursor_kind()
    };
    let canvas = |w: &Win, x: f64, y: f64| w.screen(Point::new(x, y));
    let hover_at = |w: &mut Win, x: f64, y: f64| {
        let p = canvas(w, x, y);
        hover(w, p)
    };

    // Hand tool (the default): open hand over the canvas, closed while dragging.
    let mid = canvas(&w, 200.0, 100.0);
    assert_eq!(hover(&mut w, mid), Hand);
    w.down(mid, none());
    assert_eq!(w.app.cursor_kind(), Grabbing);
    w.app.input(Input::MouseUp {
        pos: mid,
        button: MouseButton::Left,
    });
    assert_eq!(w.app.cursor_kind(), Hand);
    // The toolbar and the panel keep the arrow.
    assert_eq!(hover(&mut w, Point::new(20.0, 400.0)), Arrow);

    // Move tool: inside, handles and outside.
    w.key(Key::Char('V'), none());
    let mid = canvas(&w, 200.0, 100.0);
    assert_eq!(hover(&mut w, mid), Move);
    assert_eq!(hover_at(&mut w, 400.0, 100.0), SizeWe);
    assert_eq!(hover_at(&mut w, 200.0, 0.0), SizeNs);
    assert_eq!(hover_at(&mut w, 400.0, 200.0), SizeNwse);
    assert_eq!(hover_at(&mut w, 0.0, 200.0), SizeNesw);
    assert_eq!(hover_at(&mut w, 500.0, 100.0), Rotate);
    // Space turns any tool into the hand until released.
    w.key(Key::Space, none());
    assert_eq!(w.app.cursor_kind(), Hand);
    w.app.input(Input::KeyUp { key: Key::Space });
    assert_eq!(w.app.cursor_kind(), Rotate);
    // A rotation keeps its cursor wherever the pointer goes.
    w.down(canvas(&w, 500.0, 100.0), none());
    assert_eq!(hover(&mut w, mid), Rotate);
    w.app.input(Input::MouseUp {
        pos: mid,
        button: MouseButton::Left,
    });
    // The middle button pans with any tool.
    w.app.input(Input::MouseDown {
        pos: mid,
        button: MouseButton::Middle,
        mods: none(),
    });
    assert_eq!(w.app.cursor_kind(), Grabbing);
    w.app.input(Input::MouseUp {
        pos: mid,
        button: MouseButton::Middle,
    });

    // Crop tool: the untouched frame covers the canvas, so outside draws a new one.
    w.key(Key::Char('C'), none());
    let mid = canvas(&w, 200.0, 100.0);
    assert_eq!(hover(&mut w, mid), Move);
    assert_eq!(hover_at(&mut w, 0.0, 0.0), SizeNwse);
    assert_eq!(hover_at(&mut w, 450.0, 100.0), Cross);
    // Straighten tool: a crosshair.
    w.key(Key::Char('S'), none());
    assert_eq!(hover(&mut w, mid), Cross);
}

#[test]
fn handles_are_grabbed_by_screen_distance() {
    let mut w = Win::new("crop-grab");
    w.open(400, 200);
    w.command(json!({"type": "set_tool", "tool": "crop"}));
    let corner = w.screen(Point::new(400.0, 0.0));
    // 6 px away on screen is within the 8 DIP grab distance, whatever the zoom.
    w.down(Point::new(corner.x + 4.0, corner.y - 4.0), none());
    assert!(matches!(
        w.app.ui.tools.drag,
        Some(ToolDrag::Crop {
            grip: CropGrip::Handle(Handle { sx: 1, sy: -1 }),
            ..
        })
    ));
}

#[test]
fn straighten_line_rotates_by_its_deviation() {
    let mut w = Win::new("straighten");
    let id = w.open(400, 200);
    w.key(Key::Char('S'), none());
    // Too short: nothing.
    w.drag(Point::new(300.0, 300.0), Point::new(305.0, 302.0), none());
    assert!(!w.app.session.doc(id).unwrap().history.can_undo());

    // Sloping down by 2°: rotate(−2, crop).
    let a = Point::new(300.0, 300.0);
    let t = 2f64.to_radians();
    let b = Point::new(300.0 + 400.0 * t.cos(), 300.0 + 400.0 * t.sin());
    w.down(a, none());
    w.app.input(Input::MouseMove {
        pos: b,
        mods: Modifiers::default(),
    });
    assert_eq!(w.app.frame_model().tools.line, Some((a, b)));
    w.app.input(Input::MouseUp {
        pos: b,
        button: MouseButton::Left,
    });
    assert_eq!(w.app.frame_model().tools.line, None);
    let d = w.app.session.doc(id).unwrap();
    assert!(
        (d.state.frame.fine_angle() + 2.0).abs() < 1e-9,
        "{}",
        d.state.frame.fine_angle()
    );
    // `crop` mode: smaller than the original, no transparent corners.
    assert!(d.state.frame.size.width < 400.0 && d.state.frame.size.height < 200.0);
}

#[test]
fn regions_are_shown_and_extracted_by_double_click() {
    let mut w = Win::new("regions");
    let id = w.open(400, 200);
    // No detection yet: D shows nothing.
    w.key(Key::Char('D'), none());
    assert!(w.app.frame_model().tools.regions.is_empty());
    w.key(Key::Char('D'), none());

    // Store a detection result directly, as `detect_regions` would.
    let frame = w.app.session.doc(id).unwrap().state.frame;
    let region = pettan_core::model::Region {
        index: 1,
        rect: RotRect {
            cx: 100.0,
            cy: 100.0,
            width: 120.0,
            height: 80.0,
            angle: 0.0,
        },
        confidence: 0.9,
    };
    w.app.session.detections.insert(
        id,
        pettan_core::model::Detection {
            frame,
            regions: vec![region],
        },
    );
    w.command(json!({"type": "set_show_regions", "on": true}));
    assert_eq!(w.app.frame_model().tools.regions, vec![region]);

    // Double click outside a region does nothing; inside it extracts that region.
    w.app.input(Input::DoubleClick {
        pos: w.screen(Point::new(300.0, 100.0)),
    });
    assert_eq!(w.app.session.docs.len(), 1);
    w.app.input(Input::DoubleClick {
        pos: w.screen(Point::new(110.0, 90.0)),
    });
    assert_eq!(w.app.session.docs.len(), 2);
    let new = &w.app.session.docs[1];
    assert_eq!(new.state.frame.size, Size::new(120.0, 80.0));

    // Hidden with D: not drawn, and double clicks do nothing.
    w.key(Key::Char('D'), none());
    assert!(w.app.frame_model().tools.regions.is_empty());
    w.app.input(Input::DoubleClick {
        pos: w.screen(Point::new(110.0, 90.0)),
    });
    assert_eq!(w.app.session.docs.len(), 2);
}

/// The hand tool (spec 05 §8.4): a left drag pans and never changes the document; a double
/// click inside a detected region still extracts it.
#[test]
fn hand_tool_pans_and_still_extracts_regions() {
    let mut w = Win::new("hand");
    let id = w.open(4000, 2000);
    assert_eq!(w.app.view.tool, Tool::Hand);
    w.command(json!({"type": "set_zoom", "value": 1}));
    let before = w.app.view.views[&id].center;
    let from = Point::new(600.0, 400.0);
    w.drag(from, Point::new(640.0, 380.0), none());
    let after = w.app.view.views[&id].center;
    assert_eq!(after, Point::new(before.x - 40.0, before.y + 20.0));
    let doc = w.app.session.doc(id).unwrap();
    assert!(!doc.history.can_undo(), "nothing moved");
    assert!(w.app.move_handles().is_none());
    assert!(w.app.ui.drag.is_none(), "the pan ended with the button");

    // The window sends a press, then the double click.
    let frame = w.app.session.doc(id).unwrap().state.frame;
    let region = pettan_core::model::Region {
        index: 1,
        rect: RotRect {
            cx: after.x,
            cy: after.y,
            width: 120.0,
            height: 80.0,
            angle: 0.0,
        },
        confidence: 0.9,
    };
    w.app.session.detections.insert(
        id,
        pettan_core::model::Detection {
            frame,
            regions: vec![region],
        },
    );
    w.command(json!({"type": "set_show_regions", "on": true}));
    let inside = w.screen(region.rect.center());
    w.down(inside, none());
    w.app.input(Input::DoubleClick { pos: inside });
    w.app.input(Input::MouseUp {
        pos: inside,
        button: MouseButton::Left,
    });
    assert_eq!(w.app.session.docs.len(), 2);
}

/// Records what is drawn, to check that the overlays and the toolbar reach the painter.
#[derive(Default)]
struct Rec {
    polygons: Vec<(usize, Option<Color>)>,
    polylines: usize,
    texts: Vec<String>,
    clips: i32,
}

impl Painter for Rec {
    fn fill_rect(&mut self, _: Rect, _: Color) {}
    fn stroke_rect(&mut self, _: Rect, _: Color, _: f64) {}
    fn fill_rounded_rect(&mut self, _: Rect, _: f64, _: Color) {}
    fn line(&mut self, _: Point, _: Point, _: Color, _: f64) {}
    fn polygon(&mut self, points: &[Point], fill: Option<Color>, _: Option<(Color, f64)>) {
        self.polygons.push((points.len(), fill));
    }
    fn polyline(&mut self, _: &[Point], _: Color, _: f64) {
        self.polylines += 1;
    }
    fn text(&mut self, s: &str, _: Rect, _: TextStyle, _: Color) {
        self.texts.push(s.to_string());
    }
    fn measure_text(&mut self, s: &str, _: TextStyle) -> Size {
        Size::new(s.chars().count() as f64 * 7.0, 12.0)
    }
    fn push_clip(&mut self, _: Rect) {
        self.clips += 1;
    }
    fn pop_clip(&mut self) {
        self.clips -= 1;
    }
    fn draw_canvas_bitmap(&mut self, _: Rect, _: f64, _: bool) {}
    fn draw_canvas_underlay(&mut self, _: Rect, _: bool) {}
}

#[test]
fn frame_paints_toolbar_crop_shade_and_tooltip() {
    let mut w = Win::new("paint");
    w.open(400, 200);
    w.command(json!({"type": "set_tool", "tool": "crop"}));
    let pos = w
        .app
        .toolbar_layout()
        .rect_of(ToolButton::RotateLeft)
        .unwrap()
        .center();
    w.app.input(Input::MouseMove {
        pos,
        mods: Modifiers::default(),
    });
    let mut rec = Rec::default();
    paint_frame(&mut rec, &w.app.layout(), Scale(1.0), &w.app.frame_model());
    assert_eq!(rec.clips, 0);
    // The shade is one 10-point figure filled with 50% black.
    assert!(rec.polygons.contains(&(10, Some(crop::SHADE))));
    assert!(rec.polylines > 0, "icons are paths");
    assert!(rec.texts.contains(&"左に 90 度回転 (Shift+R)".to_string()));
    assert!(rec.texts.contains(&"400 × 200、0.00°".to_string()));
}
