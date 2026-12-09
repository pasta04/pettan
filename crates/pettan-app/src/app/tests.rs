use super::*;
use crate::renderer::{render_stage, RenderResult, RenderRunner, ViewRender};
use crate::ui::input::{Effect, Input, Key, Modifiers, MouseButton};
use crate::ui::{paint_frame, Color, Painter, TabHit, TabKey, TextStyle};
use pettan_core::codec::{Codec, EncodeBuffer, EncodeOptions, EncodePixel, FileFormat, ImageCrateCodec};
use pettan_core::command::Tool;
use pettan_core::geom::{Point, Rect};
use pettan_core::ops::Quarter;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Mutex;

/// Holds submitted jobs (and clipboard tasks) until the test runs them, like a worker that
/// has not finished yet.
#[derive(Clone, Default)]
struct Queue(
    Rc<RefCell<Vec<JobTask>>>,
    Rc<RefCell<Vec<crate::jobs::ImageTask>>>,
);

impl JobRunner for Queue {
    fn submit(&mut self, task: JobTask) {
        self.0.borrow_mut().push(task);
    }

    fn submit_image(&mut self, task: crate::jobs::ImageTask) {
        self.1.borrow_mut().push(task);
    }
}

struct Harness {
    app: App,
    queue: Queue,
    dir: PathBuf,
}

type Replies = Arc<Mutex<Vec<Result<CommandOutput>>>>;

impl Harness {
    fn new(name: &str) -> Harness {
        let queue = Queue::default();
        let mut app = App::new(Box::new(queue.clone()));
        app.set_viewport(Size::new(1000.0, 800.0), Scale(1.0));
        let dir = std::env::temp_dir().join(format!("pettan-app-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Harness { app, queue, dir }
    }

    /// Dispatches and returns the reply slot.
    fn send(&mut self, cmd: serde_json::Value, origin: Origin) -> Replies {
        let replies: Replies = Arc::default();
        let r = Arc::clone(&replies);
        let cmd = Command::from_json(cmd).unwrap();
        self.app.dispatch(Request::with_reply(
            cmd,
            origin,
            Box::new(move |res| r.lock().unwrap().push(res)),
        ));
        replies
    }

    /// Runs every queued job, as the workers would, and hands the results back.
    fn run_jobs(&mut self) {
        let tasks: Vec<JobTask> = self.queue.0.borrow_mut().drain(..).collect();
        for t in tasks {
            let result = t.job.run(&ImageCrateCodec, &t.cancel);
            self.app.finish(JobDone { id: t.id, result });
        }
    }

    fn png(&self, name: &str, w: u32, h: u32) -> String {
        let path = self.dir.join(name);
        let buf = EncodeBuffer {
            width: w,
            height: h,
            pixel: EncodePixel::Rgb8,
            data: vec![128; (w * h * 3) as usize],
        };
        let opts = EncodeOptions {
            format: FileFormat::Png,
            quality: 92,
            dpi: (96.0, 96.0),
            icc: None,
            metadata_from: None,
        };
        ImageCrateCodec.encode_file(&buf, &opts, &path).unwrap();
        path.display().to_string()
    }

    fn open(&mut self, name: &str, w: u32, h: u32) -> DocId {
        let path = self.png(name, w, h);
        let r = self.send(json!({"type": "open_image", "path": path}), Origin::Ui);
        self.run_jobs();
        let out = take_one(&r).unwrap();
        out.json["document"]["id"].as_u64().unwrap() as DocId
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn take_one(r: &Replies) -> Result<CommandOutput> {
    let mut v = r.lock().unwrap();
    assert_eq!(v.len(), 1, "exactly one reply");
    v.pop().unwrap()
}

#[test]
fn open_image_runs_as_a_job_and_creates_a_fitted_view() {
    let mut h = Harness::new("open");
    let path = h.png("a.png", 2000, 400);
    let r = h.send(json!({"type": "open_image", "path": path}), Origin::Open);
    // Not done yet: a loading tab and the busy indicator.
    assert!(r.lock().unwrap().is_empty());
    assert_eq!(h.app.jobs_running(), 1);
    assert_eq!(h.app.pending_opens()[0].name, "a.png");
    assert!(h.app.frame_model().busy);
    assert!(h.app.take_redraw());

    h.run_jobs();
    let out = take_one(&r).unwrap();
    assert_eq!(out.json["document"]["width"], 2000);
    assert_eq!(h.app.jobs_running(), 0);
    assert!(h.app.pending_opens().is_empty());
    let id = h.app.session.active.unwrap();
    let v = h.app.view.views[&id];
    assert!(v.fit);
    assert!((v.zoom - 968.0 / 2000.0).abs() < 1e-12);
    let m = h.app.frame_model();
    assert!(!m.busy);
    assert_eq!(m.image.unwrap().width, 2000);
    assert!(h.app.take_redraw());
    assert!(!h.app.take_redraw());
}

#[test]
fn errors_toast_only_for_on_screen_entrances() {
    let mut h = Harness::new("errors");
    let missing = h.dir.join("missing.png").display().to_string();
    let r = h.send(json!({"type": "open_image", "path": missing}), Origin::Mcp);
    h.run_jobs();
    assert_eq!(take_one(&r).unwrap_err().code, ErrorCode::NotFound);
    assert!(h.app.frame_model().toast.is_none());

    let r = h.send(json!({"type": "open_image", "path": missing}), Origin::Open);
    h.run_jobs();
    assert_eq!(take_one(&r).unwrap_err().code, ErrorCode::NotFound);
    let t = h.app.frame_model().toast.unwrap();
    assert!(t.error);
    assert!(t.message.contains("missing.png"));

    // Errors before the job starts are replied at once.
    let r = h.send(json!({"type": "open_image", "path": "relative.png"}), Origin::Ui);
    assert_eq!(take_one(&r).unwrap_err().code, ErrorCode::InvalidArgument);
    assert_eq!(h.app.jobs_running(), 0);

    let serial = h.app.toast_serial();
    h.app.dismiss_toast(serial - 1);
    assert!(
        h.app.frame_model().toast.is_some(),
        "an older timer does not hide a newer toast"
    );
    h.app.dismiss_toast(serial);
    assert!(h.app.frame_model().toast.is_none());
}

#[test]
fn view_commands_change_the_view_state() {
    let mut h = Harness::new("view");
    let r = h.send(json!({"type": "set_zoom", "mode": "actual"}), Origin::Control);
    assert_eq!(take_one(&r).unwrap_err().code, ErrorCode::NotFound);

    let id = h.open("v.png", 4000, 4000);
    let r = h.send(json!({"type": "set_zoom", "mode": "actual"}), Origin::Mcp);
    assert_eq!(take_one(&r).unwrap().json, json!({"zoom": 1.0}));
    assert!(!h.app.view.views[&id].fit);

    let r = h.send(json!({"type": "nudge_zoom", "steps": 2}), Origin::Mcp);
    assert_eq!(take_one(&r).unwrap().json["zoom"], 1.5625);
    let r = h.send(json!({"type": "set_zoom", "mode": "out"}), Origin::Mcp);
    assert_eq!(take_one(&r).unwrap().json["zoom"], 1.25);
    let r = h.send(json!({"type": "set_zoom", "value": 100}), Origin::Mcp);
    assert_eq!(take_one(&r).unwrap().json["zoom"], 32.0);
    let r = h.send(json!({"type": "set_zoom", "value": 0}), Origin::Mcp);
    assert_eq!(take_one(&r).unwrap_err().code, ErrorCode::InvalidArgument);
    let r = h.send(json!({"type": "set_zoom", "mode": "fit"}), Origin::Mcp);
    assert_eq!(take_one(&r).unwrap().json["zoom"], 768.0 / 4000.0);
    assert!(h.app.view.views[&id].fit);

    let r = h.send(json!({"type": "set_show_regions"}), Origin::Ui);
    assert_eq!(take_one(&r).unwrap().json, json!({"on": true}));
    let r = h.send(json!({"type": "set_show_regions", "on": false}), Origin::Ui);
    assert_eq!(take_one(&r).unwrap().json, json!({"on": false}));
    h.send(json!({"type": "set_compare", "on": true}), Origin::Ui);
    h.send(json!({"type": "set_tool", "tool": "crop"}), Origin::Ui);
    assert!(h.app.view.compare);
    assert_eq!(h.app.view.tool, Tool::Crop);
}

#[test]
fn immediate_commands_apply_and_refit_on_frame_change() {
    let mut h = Harness::new("immediate");
    let id = h.open("r.png", 2000, 400);
    let before = h.app.view.views[&id].zoom;
    let r = h.send(json!({"type": "rotate_90", "direction": "cw"}), Origin::Ui);
    assert_eq!(take_one(&r).unwrap().json, json!({"width": 400, "height": 2000}));
    let after = h.app.view.views[&id];
    assert!(after.fit);
    assert!(
        (after.zoom - 768.0 / 2000.0).abs() < 1e-12,
        "{before} -> {}",
        after.zoom
    );

    // Not fitted: the zoom stays, the centre moves to the new canvas centre.
    h.send(json!({"type": "set_zoom", "value": 2}), Origin::Ui);
    h.app.dispatch(Request::new(
        Command::Rotate90 {
            document_id: None,
            direction: Quarter::Cw,
        },
        Origin::Ui,
    ));
    let v = h.app.view.views[&id];
    assert_eq!(v.zoom, 2.0);
    assert_eq!((v.center.x, v.center.y), (1000.0, 200.0));
}

#[test]
fn export_is_wired_and_marks_the_document_saved() {
    let mut h = Harness::new("export");
    h.open("e.png", 64, 32);
    h.send(json!({"type": "flip", "axis": "horizontal"}), Origin::Ui);
    assert!(h.app.session.docs[0].dirty());
    let out = h.dir.join("out.png").display().to_string();
    let r = h.send(json!({"type": "export", "path": out}), Origin::Ui);
    assert_eq!(h.app.jobs_running(), 1);
    h.run_jobs();
    let json = take_one(&r).unwrap().json;
    assert_eq!(json["width"], 64);
    assert!(std::path::Path::new(&out).exists());
    assert!(!h.app.session.docs[0].dirty());

    // Second export without overwrite: file_exists, before any job runs.
    let r = h.send(json!({"type": "export", "path": out}), Origin::Mcp);
    assert_eq!(take_one(&r).unwrap_err().code, ErrorCode::FileExists);
}

#[test]
fn closing_a_tab_cancels_its_jobs() {
    let mut h = Harness::new("close");
    h.open("c.png", 64, 32);
    let out = h.dir.join("c-out.png").display().to_string();
    let r = h.send(json!({"type": "export", "path": out}), Origin::Ui);
    let c = h.send(json!({"type": "close_document"}), Origin::Ui);
    assert!(take_one(&c).is_ok(), "an unedited tab closes without discard");
    h.run_jobs();
    assert_eq!(take_one(&r).unwrap_err().code, ErrorCode::Cancelled);
    assert!(h.app.view.views.is_empty());
    assert!(
        h.app.frame_model().toast.is_none(),
        "cancellation is not an error to show"
    );
}

#[test]
fn cancelling_a_loading_tab_drops_the_result() {
    let mut h = Harness::new("cancel-open");
    let path = h.png("slow.png", 8, 8);
    let r = h.send(json!({"type": "open_image", "path": path}), Origin::Ui);
    let job = h.app.pending_opens()[0].job;
    h.app.cancel_open(job);
    h.run_jobs();
    assert_eq!(take_one(&r).unwrap_err().code, ErrorCode::Cancelled);
    assert!(h.app.session.docs.is_empty());
}

#[test]
fn viewport_changes_refit_fitted_views() {
    let mut h = Harness::new("viewport");
    let id = h.open("w.png", 1000, 1000);
    assert!((h.app.view.views[&id].zoom - 0.768).abs() < 1e-12);
    h.app.set_viewport(Size::new(532.0, 532.0), Scale(1.0));
    assert!((h.app.view.views[&id].zoom - 0.5).abs() < 1e-12);
    // At 200 % the fit margin doubles.
    h.app.set_viewport(Size::new(564.0, 564.0), Scale(2.0));
    assert!((h.app.view.views[&id].zoom - 0.5).abs() < 1e-12);
}

/// Records render requests instead of rendering.
#[derive(Clone, Default)]
struct Renders(Rc<RefCell<Vec<ViewRender>>>);

impl RenderRunner for Renders {
    fn request(&mut self, r: ViewRender) {
        self.0.borrow_mut().push(r);
    }
}

impl Renders {
    fn take(&self) -> Vec<ViewRender> {
        self.0.borrow_mut().drain(..).collect()
    }
}

fn rendered(r: &ViewRender, final_stage: bool) -> RenderResult {
    let v = render_stage(r, r.scale, final_stage, &AtomicBool::new(false)).unwrap();
    RenderResult::Image(Arc::new(v))
}

/// A window of 1400 × 900 at 100%: canvas at (44, 34), 1068 × 842.
fn windowed(name: &str) -> (Harness, Renders) {
    let mut h = Harness::new(name);
    let renders = Renders::default();
    h.app.set_renderer(Box::new(renders.clone()));
    h.app.set_client(Size::new(1400.0, 900.0), Scale(1.0));
    (h, renders)
}

/// Text measured as 7 px per character, so tab geometry is predictable.
struct Measure;

impl Painter for Measure {
    fn fill_rect(&mut self, _: Rect, _: Color) {}
    fn stroke_rect(&mut self, _: Rect, _: Color, _: f64) {}
    fn fill_rounded_rect(&mut self, _: Rect, _: f64, _: Color) {}
    fn line(&mut self, _: Point, _: Point, _: Color, _: f64) {}
    fn polygon(&mut self, _: &[Point], _: Option<Color>, _: Option<(Color, f64)>) {}
    fn text(&mut self, _: &str, _: Rect, _: TextStyle, _: Color) {}
    fn measure_text(&mut self, s: &str, _: TextStyle) -> Size {
        Size::new(s.chars().count() as f64 * 7.0, 12.0)
    }
    fn push_clip(&mut self, _: Rect) {}
    fn pop_clip(&mut self) {}
    fn draw_canvas_bitmap(&mut self, _: Rect, _: f64, _: bool) {}
    fn draw_canvas_underlay(&mut self, _: Rect, _: bool) {}
}

/// Paints a frame, as the window does before input is hit-tested.
fn paint(h: &mut Harness) {
    let model = h.app.frame_model();
    let painted = paint_frame(&mut Measure, &h.app.layout(), Scale(1.0), &model);
    h.app.painted(painted);
}

#[test]
fn opening_requests_a_render_of_the_visible_canvas() {
    let (mut h, renders) = windowed("render");
    assert!(h.app.render_settled());
    let id = h.open("big.png", 2000, 1000);
    let reqs = renders.take();
    assert_eq!(reqs.len(), 1);
    let r = &reqs[0];
    assert_eq!(r.doc, id);
    assert_eq!(r.region, Rect::new(0.0, 0.0, 2000.0, 1000.0));
    assert!((r.scale - 1036.0 / 2000.0).abs() < 1e-12);
    assert!(r.adjustments && !r.interactive);
    assert!(!h.app.render_settled());
    assert!(!h.app.canvas_shown());

    // Nothing changed: no new request.
    h.app.set_client(Size::new(1400.0, 900.0), Scale(1.0));
    h.send(json!({"type": "set_show_regions", "on": false}), Origin::Ui);
    assert!(renders.take().is_empty());

    // The coarse stage is shown but does not settle; the final one does.
    h.app.render_done(rendered(r, false));
    assert!(h.app.canvas_shown() && !h.app.render_settled());
    h.app.render_done(rendered(r, true));
    assert!(h.app.render_settled());
    let c = h.app.frame_model().canvas.unwrap();
    assert_eq!(c.bitmap.unwrap(), c.view.canvas_on_screen());
    assert!(!c.nearest());

    // Compare mode renders without adjustments; a stale result is dropped.
    h.send(json!({"type": "set_compare", "on": true}), Origin::Ui);
    let reqs = renders.take();
    assert_eq!(reqs.len(), 1);
    assert!(!reqs[0].adjustments);
    assert_eq!(reqs[0].generation, r.generation + 1);
    h.app.render_done(rendered(r, true));
    assert!(!h.app.render_settled(), "an older generation is ignored");
}

#[test]
fn zooming_in_renders_only_the_visible_part() {
    let (mut h, renders) = windowed("render-zoom");
    h.open("z.png", 1000, 800);
    renders.take();
    h.send(json!({"type": "set_zoom", "value": 4}), Origin::Ui);
    let reqs = renders.take();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].scale, 1.0);
    let r = reqs[0].region;
    // 1068 × 842 window pixels at 400% around the centre (500, 400).
    assert!(
        (r.width - 268.0).abs() <= 1.0 && (r.height - 211.5).abs() <= 1.5,
        "{r:?}"
    );
    assert!((r.center().x - 500.0).abs() <= 1.0 && (r.center().y - 400.0).abs() <= 1.0);
    h.app.render_done(rendered(&reqs[0], true));
    assert!(h.app.frame_model().canvas.unwrap().nearest());
}

fn overview(r: &ViewRender) -> RenderResult {
    let v = crate::renderer::render_overview(r, &AtomicBool::new(false))
        .expect("an overview was asked for")
        .unwrap();
    RenderResult::Image(Arc::new(v))
}

#[test]
fn an_underlay_of_the_whole_canvas_fills_in_after_zooming_out() {
    // Issue #22: zooming out from 400% showed the background until the new result came.
    let (mut h, renders) = windowed("render-underlay");
    let id = h.open("u.png", 1000, 800);
    let reqs = renders.take();
    assert_eq!(reqs[0].overview, None, "the fitted view covers the canvas");
    h.app.render_done(rendered(&reqs[0], true));
    let canvas = |h: &Harness| h.app.frame_model().canvas.unwrap();
    assert_eq!(canvas(&h).underlay, Some(canvas(&h).view.canvas_on_screen()));

    // Zoomed in: the underlay from the fitted view is still current, so none is asked for.
    h.send(json!({"type": "set_zoom", "value": 4}), Origin::Ui);
    let reqs = renders.take();
    assert_eq!(reqs[0].overview, None);
    h.app.render_done(rendered(&reqs[0], true));

    // An edit makes it stale: the next request asks for an overview after its final stage.
    h.send(
        json!({"type": "set_adjustments", "values": {"contrast": 30}}),
        Origin::Ui,
    );
    let reqs = renders.take();
    let r = reqs.last().unwrap();
    let scale = r.overview.expect("an overview");
    assert_eq!(scale, 1.0, "800,000 pixels need no reduction");
    h.app.render_done(rendered(r, true));
    // Meanwhile an older revision's underlay still shows (same frame).
    assert!(canvas(&h).underlay.is_some());
    h.app.render_done(overview(r));
    assert!(h.app.underlay_image().unwrap().revision == h.app.session.doc(id).unwrap().revision);

    // Zoom out: the result covers the middle only; the underlay covers the canvas.
    h.send(json!({"type": "set_zoom", "value": 1}), Origin::Ui);
    let reqs = renders.take();
    assert_eq!(reqs[0].overview, None, "the underlay is current");
    let c = canvas(&h);
    assert_eq!(c.underlay, Some(c.view.canvas_on_screen()));
    assert!(c.bitmap.unwrap().width < c.view.canvas_on_screen().width);

    // An overview for an older revision is dropped.
    h.send(
        json!({"type": "set_adjustments", "values": {"contrast": 10}}),
        Origin::Ui,
    );
    let mut stale = renders.take().pop().unwrap();
    // At 100% the request covers the canvas and needs no overview; make one anyway.
    stale.overview = Some(1.0);
    h.send(
        json!({"type": "set_adjustments", "values": {"contrast": 20}}),
        Origin::Ui,
    );
    let before = h.app.underlay_image().unwrap().revision;
    h.app.render_done(overview(&stale));
    assert_eq!(h.app.underlay_image().unwrap().revision, before);

    // A new frame (rotation) changes what canvas coordinates mean: no underlay until a new one.
    h.send(json!({"type": "rotate_90", "direction": "cw"}), Origin::Ui);
    assert!(canvas(&h).underlay.is_none());
}

#[test]
fn crop_and_straighten_tools_render_around_the_canvas() {
    // Issue #10: a crop of a larger image; the crop tool shows the pixels outside it.
    let (mut h, renders) = windowed("render-outside");
    h.open("o.png", 1000, 800);
    h.send(
        json!({"type": "crop", "rect": {"x": 100, "y": 100, "width": 200, "height": 100}}),
        Origin::Ui,
    );
    renders.take();
    // Move tool: only the canvas.
    let c = h.app.frame_model().canvas.unwrap();
    assert!(!c.outside);
    assert!(h.app.frame_model().tools.outside.is_none());

    h.send(json!({"type": "set_tool", "tool": "crop"}), Origin::Ui);
    let reqs = renders.take();
    assert_eq!(reqs.len(), 1);
    // At 100% around (100, 50): the viewport (1068 × 842) limited to the image, which lies
    // at (-100, -100)–(900, 700) in canvas pixels.
    assert_eq!(reqs[0].region, Rect::new(-100.0, -100.0, 734.0, 571.0));
    let v = rendered(&reqs[0], true);
    let RenderResult::Image(img) = &v else { panic!() };
    // Canvas (-50, -50) is outside the canvas but on the image: opaque.
    let i = ((50 * img.width + 50) * 4) as usize;
    assert_eq!(img.pixels[i + 3], 255);
    h.app.render_done(v);
    let m = h.app.frame_model();
    assert!(m.canvas.unwrap().outside);
    let o = m.tools.outside.unwrap();
    assert!(
        o.shade_canvas.is_none(),
        "the crop tool shades outside its own frame"
    );
    assert!(o.extent[0].dist(Point::new(-100.0, -100.0)) < 1e-9);
    assert!(o.extent[2].dist(Point::new(900.0, 700.0)) < 1e-9);
    // Dragging the crop frame changes no render input: no new request.
    h.app.tool_mouse_down(Point::new(600.0, 400.0), mods());
    h.app.tool_mouse_move(Point::new(560.0, 380.0), None);
    assert!(renders.take().is_empty());
    h.app.tool_cancel_drag();

    // Straighten: the same region, the canvas shaded.
    h.send(json!({"type": "set_tool", "tool": "straighten"}), Origin::Ui);
    assert!(renders.take().is_empty(), "same region, same revision");
    let o = h.app.frame_model().tools.outside.unwrap();
    assert_eq!(o.shade_canvas, Some(Size::new(200.0, 100.0)));

    // Back to the move tool: the canvas only again.
    h.send(json!({"type": "set_tool", "tool": "move"}), Origin::Ui);
    let reqs = renders.take();
    assert_eq!(reqs[0].region, Rect::new(0.0, 0.0, 200.0, 100.0));
}

#[test]
fn switching_tabs_waits_for_the_new_document() {
    let (mut h, renders) = windowed("render-tabs");
    let a = h.open("a.png", 300, 200);
    let ra = renders.take().pop().unwrap();
    h.app.render_done(rendered(&ra, true));
    let b = h.open("b.png", 300, 200);
    let rb = renders.take().pop().unwrap();
    assert_eq!(rb.doc, b);
    assert!(h.app.shown_image().is_none(), "a's pixels are not shown for b");
    h.send(json!({"type": "activate_document", "document_id": a}), Origin::Ui);
    let ra2 = renders.take().pop().unwrap();
    assert_eq!(ra2.doc, a);
    // b's result arrives late and is dropped.
    h.app.render_done(rendered(&rb, true));
    assert!(!h.app.render_settled());
    h.send(json!({"type": "close_document", "document_id": a}), Origin::Ui);
    h.send(json!({"type": "close_document", "document_id": b}), Origin::Ui);
    assert!(h.app.render_settled() && h.app.canvas_shown());
    assert!(h.app.frame_model().canvas.is_none());
}

fn mods() -> Modifiers {
    Modifiers::default()
}

fn ctrl() -> Modifiers {
    Modifiers { ctrl: true, ..mods() }
}

fn click(h: &mut Harness, pos: Point, button: MouseButton) -> Option<Effect> {
    h.app.input(Input::MouseDown {
        pos,
        button,
        mods: mods(),
    })
}

#[test]
fn wheel_zooms_around_the_cursor_and_drag_pans() {
    let (mut h, renders) = windowed("input-zoom");
    let id = h.open("p.png", 4000, 3000);
    renders.take();
    let pos = Point::new(300.0, 200.0);
    let before = h.app.canvas_view().unwrap().1.to_canvas(pos);
    let wheel = |notches| Input::Wheel {
        pos,
        notches,
        horizontal: false,
        mods: mods(),
    };
    h.app.input(wheel(1.0));
    let v = h.app.view.views[&id];
    assert!(!v.fit);
    assert!((v.zoom - view::step_zoom(1036.0 / 4000.0, 1)).abs() < 1e-12);
    let after = h.app.canvas_view().unwrap().1.to_canvas(pos);
    assert!((before.x - after.x).abs() < 2.0 && (before.y - after.y).abs() < 2.0);
    assert_eq!(renders.take().len(), 1);

    // Half a notch does nothing yet; the second half zooms.
    let z = h.app.view.views[&id].zoom;
    h.app.input(wheel(0.5));
    assert_eq!(h.app.view.views[&id].zoom, z);
    h.app.input(wheel(0.5));
    assert!(h.app.view.views[&id].zoom > z);

    // Middle-button drag pans; the render is marked interactive meanwhile.
    renders.take();
    let c = h.app.view.views[&id].center;
    click(&mut h, Point::new(500.0, 500.0), MouseButton::Middle);
    h.app.input(Input::MouseMove {
        mods: Modifiers::default(),
        pos: Point::new(540.0, 480.0),
    });
    let v = h.app.view.views[&id];
    assert!((v.center.x - (c.x - 40.0 / v.zoom)).abs() < 1e-9);
    assert!((v.center.y - (c.y + 20.0 / v.zoom)).abs() < 1e-9);
    assert!(renders.take().last().unwrap().interactive);
    h.app.input(Input::MouseUp {
        pos: Point::new(540.0, 480.0),
        button: MouseButton::Middle,
    });
    let end = Point::new(600.0, 600.0);
    h.app.input(Input::MouseMove {
        pos: end,
        mods: Modifiers::default(),
    });
    assert_eq!(h.app.view.views[&id].center, v.center, "no drag after release");

    // The status bar shows the canvas pixel under the pointer.
    let cv = h.app.canvas_view().unwrap().1;
    assert_eq!(h.app.frame_model().image.unwrap().cursor, cv.pixel_at(end));
    h.app.input(Input::MouseLeave);
    assert_eq!(h.app.frame_model().image.unwrap().cursor, None);
}

/// Spec 05 §5: zooming with the cursor outside the image, panning and `set_zoom` never push
/// the image out of the viewport.
#[test]
fn zoom_and_pan_keep_the_image_in_view() {
    let (mut h, _renders) = windowed("input-keep");
    let id = h.open("k.png", 400, 300);
    let visible = |h: &Harness| h.app.canvas_view().unwrap().1.visible_region();
    let wheel = |pos| Input::Wheel {
        pos,
        notches: 1.0,
        horizontal: false,
        mods: mods(),
    };
    let corner = h.app.canvas_view().unwrap().1.viewport;
    let corner = Point::new(corner.right() - 2.0, corner.bottom() - 2.0);
    for _ in 0..25 {
        h.app.input(wheel(corner));
        assert!(visible(&h).is_some(), "zoom {}", h.app.view.views[&id].zoom);
    }
    let shown = |h: &Harness| {
        let (_, cv) = h.app.canvas_view().unwrap();
        let r = cv.canvas_on_screen();
        let vp = cv.viewport;
        (
            r.right().min(vp.right()) - r.x.max(vp.x),
            r.bottom().min(vp.bottom()) - r.y.max(vp.y),
        )
    };
    let (w, hh) = shown(&h);
    assert!(w >= 63.0 && hh >= 63.0, "{w} × {hh}");

    // A long middle-button drag stops with 64 px still on screen.
    click(&mut h, Point::new(500.0, 400.0), MouseButton::Middle);
    h.app.input(Input::MouseMove {
        pos: Point::new(-50000.0, -50000.0),
        mods: mods(),
    });
    h.app.input(Input::MouseUp {
        pos: Point::new(-50000.0, -50000.0),
        button: MouseButton::Middle,
    });
    let (w, hh) = shown(&h);
    assert!(w >= 63.0 && hh >= 63.0, "{w} × {hh}");

    // Zooming in by command around that far-off centre keeps the image too.
    h.send(json!({"type": "set_zoom", "value": 32}), Origin::Ui);
    let (w, hh) = shown(&h);
    assert!(w >= 63.0 && hh >= 63.0, "{w} × {hh}");
    // Fit still centres the whole image.
    h.send(json!({"type": "set_zoom", "mode": "fit"}), Origin::Ui);
    assert_eq!(h.app.view.views[&id].center, Point::new(200.0, 150.0));
}

#[test]
fn tabs_switch_close_and_open() {
    let (mut h, _renders) = windowed("input-tabs");
    let a = h.open("a.png", 64, 64);
    let b = h.open("b.png", 64, 64);
    assert_eq!(h.app.session.active, Some(b));
    paint(&mut h);
    let tabs = h.app.ui.painted.tabs.clone();
    assert_eq!(tabs.tabs.len(), 2);
    let ta = tabs.tabs[0];
    assert_eq!(ta.key, TabKey::Doc(a));

    // Hover, then a click on the first tab activates it.
    let p = ta.rect.center();
    h.app.input(Input::MouseMove {
        pos: p,
        mods: Modifiers::default(),
    });
    assert_eq!(h.app.frame_model().hover, Some(TabHit::Tab(TabKey::Doc(a))));
    click(&mut h, p, MouseButton::Left);
    assert_eq!(h.app.session.active, Some(a));
    assert!(h.app.frame_model().reveal_active_tab);
    paint(&mut h);
    assert!(!h.app.frame_model().reveal_active_tab);

    // "+" and Ctrl+O ask the window for the open dialog.
    let plus = h.app.ui.painted.tabs.plus.center();
    assert_eq!(click(&mut h, plus, MouseButton::Left), Some(Effect::OpenDialog));
    let key = |k| Input::KeyDown { key: k, mods: ctrl() };
    assert_eq!(h.app.input(key(Key::Char('O'))), Some(Effect::OpenDialog));

    // Ctrl+2 and Ctrl+Tab switch.
    h.app.input(key(Key::Char('2')));
    assert_eq!(h.app.session.active, Some(b));
    h.app.input(key(Key::Tab));
    assert_eq!(h.app.session.active, Some(a));

    // The "×" closes; a middle click closes too.
    let close = h.app.ui.painted.tabs.tabs[0].close.center();
    click(&mut h, close, MouseButton::Left);
    assert_eq!(h.app.session.docs.len(), 1);
    paint(&mut h);
    let tb = h.app.ui.painted.tabs.tabs[0];
    click(&mut h, tb.rect.center(), MouseButton::Middle);
    assert!(h.app.session.docs.is_empty());
}

#[test]
fn unsaved_tab_is_not_closed_silently_and_loading_tab_cancels() {
    let (mut h, _renders) = windowed("input-close");
    h.open("d.png", 64, 64);
    h.send(json!({"type": "flip", "axis": "horizontal"}), Origin::Ui);
    let id = h.app.session.active.unwrap();
    // Unsaved: the window has to ask first (spec 05 §7.6).
    let e = h.app.input(Input::KeyDown {
        key: Key::Char('W'),
        mods: ctrl(),
    });
    assert_eq!(e, Some(Effect::ConfirmClose(vec![id])));
    assert_eq!(h.app.session.docs.len(), 1);
    assert!(h.app.tab_items()[0].dirty);

    // A loading tab is listed after the documents and its "×" cancels the open.
    let path = h.png("l.png", 8, 8);
    let r = h.send(json!({"type": "open_image", "path": path}), Origin::Ui);
    let items = h.app.tab_items();
    assert_eq!(items.len(), 2);
    assert!(matches!(items[1].key, TabKey::Loading(_)));
    paint(&mut h);
    let close = h.app.ui.painted.tabs.tabs[1].close.center();
    click(&mut h, close, MouseButton::Left);
    assert_eq!(h.app.tab_items().len(), 1, "the loading tab disappears at once");
    h.run_jobs();
    assert_eq!(take_one(&r).unwrap_err().code, ErrorCode::Cancelled);
    assert_eq!(h.app.session.docs.len(), 1);
}

#[test]
fn toast_click_dismisses() {
    let (mut h, _renders) = windowed("input-toast");
    h.app.show_toast("テスト".into(), false);
    paint(&mut h);
    let r = h.app.ui.painted.toast.unwrap();
    click(&mut h, r.center(), MouseButton::Left);
    assert!(h.app.frame_model().toast.is_none());
}

#[test]
fn status_bar_angle_is_the_fine_angle() {
    // spec 05 §7.7 / 01 §5: quarter turns are not part of the displayed angle.
    let mut h = Harness::new("fine_angle");
    h.open("a.png", 300, 200);
    h.send(json!({"type": "rotate_90", "direction": "cw"}), Origin::Ui);
    let angle = |h: &Harness| h.app.frame_model().image.unwrap().angle;
    assert_eq!(angle(&h), 0.0);
    h.send(json!({"type": "rotate", "angle": 1.5}), Origin::Ui);
    assert!((angle(&h) - 1.5).abs() < 1e-9, "{}", angle(&h));
}

#[path = "tests_edit.rs"]
mod edit;

#[path = "tests_regions.rs"]
mod regions;
