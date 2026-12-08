use super::*;
use pettan_core::codec::{Codec, EncodeBuffer, EncodeOptions, EncodePixel, FileFormat, ImageCrateCodec};
use pettan_core::command::Tool;
use pettan_core::ops::Quarter;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Mutex;

/// Holds submitted jobs until the test runs them, like a worker that has not finished yet.
#[derive(Clone, Default)]
struct Queue(Rc<RefCell<Vec<JobTask>>>);

impl JobRunner for Queue {
    fn submit(&mut self, task: JobTask) {
        self.0.borrow_mut().push(task);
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
