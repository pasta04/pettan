use super::*;
use crate::app::Request;
use crate::jobs::{JobDone, JobRunner, JobTask, PreviewTask};
use crate::renderer::{render_stage, RenderResult, RenderRunner, ViewRender};
use crate::ui::{Scale, TabKey};
use pettan_core::codec::{Codec, EncodeBuffer, EncodeOptions, EncodePixel, FileFormat, ImageCrateCodec};
use pettan_core::command::CommandOutput;
use pettan_core::history::Origin;
use pettan_core::ErrorCode;
use serde_json::json;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

#[derive(Clone, Default)]
struct Runner {
    jobs: Rc<RefCell<Vec<JobTask>>>,
    previews: Rc<RefCell<Vec<PreviewTask>>>,
}

impl JobRunner for Runner {
    fn submit(&mut self, task: JobTask) {
        self.jobs.borrow_mut().push(task);
    }
    fn submit_preview(&mut self, task: PreviewTask) {
        self.previews.borrow_mut().push(task);
    }
}

#[derive(Clone, Default)]
struct Renders(Rc<RefCell<Vec<ViewRender>>>);

impl RenderRunner for Renders {
    fn request(&mut self, r: ViewRender) {
        self.0.borrow_mut().push(r);
    }
}

impl Renders {
    fn last(&self) -> Option<ViewRender> {
        let last = self.0.borrow_mut().pop();
        self.0.borrow_mut().clear();
        last
    }
}

type Replies = Arc<Mutex<Vec<Result<CommandOutput>>>>;

struct H {
    app: App,
    runner: Runner,
    renders: Renders,
    dir: PathBuf,
}

impl Drop for H {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A window of 1400 × 900 at 100%: canvas viewport 1068 × 842.
fn harness(name: &str) -> H {
    let runner = Runner::default();
    let renders = Renders::default();
    let mut app = App::new(Box::new(runner.clone()));
    app.set_renderer(Box::new(renders.clone()));
    app.set_client(Size::new(1400.0, 900.0), Scale(1.0));
    let dir = std::env::temp_dir().join(format!("pettan-preview-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    H {
        app,
        runner,
        renders,
        dir,
    }
}

impl H {
    fn png(&self, name: &str, w: u32, h: u32) -> String {
        let path = self.dir.join(name);
        let buf = EncodeBuffer {
            width: w,
            height: h,
            pixel: EncodePixel::Rgb8,
            data: vec![90; (w * h * 3) as usize],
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

    fn send(&mut self, cmd: serde_json::Value, origin: Origin) -> Replies {
        let replies: Replies = Arc::default();
        let r = Arc::clone(&replies);
        self.app.dispatch(Request::with_reply(
            Command::from_json(cmd).unwrap(),
            origin,
            Box::new(move |res| r.lock().unwrap().push(res)),
        ));
        replies
    }

    /// Starts opening `name` (w × h); returns the job id from its preview request.
    fn start_open(&mut self, name: &str, w: u32, h: u32) -> (u64, Replies) {
        let path = self.png(name, w, h);
        let r = self.send(json!({"type": "open_image", "path": path}), Origin::Open);
        let task = self
            .runner
            .previews
            .borrow_mut()
            .pop()
            .expect("a preview request");
        assert_eq!(task.path, PathBuf::from(&path));
        // The canvas viewport of the window.
        assert_eq!(task.fit, (1068, 842));
        (task.id, r)
    }

    fn run_jobs(&mut self) {
        let tasks: Vec<JobTask> = self.runner.jobs.borrow_mut().drain(..).collect();
        for t in tasks {
            let result = t.job.run(&ImageCrateCodec, &t.cancel);
            self.app.job_event(JobEvent::Done(JobDone { id: t.id, result }));
        }
    }

    /// Answers the latest render request.
    fn render(&mut self, final_stage: bool) -> ViewRender {
        let r = self.renders.last().expect("a render request");
        let v = render_stage(&r, r.scale, final_stage, &AtomicBool::new(false)).unwrap();
        self.app.render_done(RenderResult::Image(Arc::new(v)));
        r
    }
}

fn preview(w: u32, h: u32, full: (u32, u32)) -> PreviewImage {
    PreviewImage {
        width: w,
        height: h,
        pixels: vec![200; (w * h * 4) as usize],
        full_width: full.0,
        full_height: full.1,
    }
}

fn err(r: &Replies) -> ErrorCode {
    let v = r.lock().unwrap();
    assert_eq!(v.len(), 1);
    v[0].as_ref().unwrap_err().code
}

#[test]
fn preview_stands_in_until_the_full_render_replaces_it() {
    let mut h = harness("flow");
    let (job, reply) = h.start_open("a.png", 2000, 1000);
    assert_eq!(h.app.jobs_running(), 1);
    assert!(!h.app.canvas_has_image() && !h.app.preview_shown());
    assert!(
        h.app.waiting_for_first_image(),
        "the GPU device waits (spec 05 §2 step 7)"
    );
    h.app.take_redraw();

    h.app.job_event(JobEvent::Preview {
        id: job,
        image: preview(500, 250, (2000, 1000)),
    });
    assert!(h.app.preview_shown() && h.app.canvas_has_image() && !h.app.canvas_final());
    assert!(!h.app.waiting_for_first_image());
    assert!(h.app.take_redraw());
    let tabs = h.app.tab_items();
    assert_eq!(tabs.len(), 1);
    assert_eq!(tabs[0].key, TabKey::Loading(job));
    assert!(tabs[0].active, "the loading tab shows the preview");
    let m = h.app.frame_model();
    let c = m.canvas.expect("the preview is drawn on the canvas");
    assert_eq!(c.bitmap, Some(c.view.canvas_on_screen()));
    assert!(
        (c.view.zoom - 1036.0 / 2000.0).abs() < 1e-12,
        "fitted like the new tab"
    );
    assert!(m.image.is_none(), "no document yet");
    let shown = h.app.shown_image().unwrap();
    assert_eq!((shown.doc, shown.scale, shown.final_stage), (NO_DOC, 0.25, false));

    // GUI edits have nothing to act on yet; other entrances see the session as it is.
    let r = h.send(json!({"type": "rotate_90", "direction": "cw"}), Origin::Ui);
    assert_eq!(err(&r), ErrorCode::Conflict);
    assert!(h.app.has_toast());
    let r = h.send(json!({"type": "rotate_90", "direction": "cw"}), Origin::Mcp);
    assert_eq!(err(&r), ErrorCode::NotFound);
    let r = h.send(json!({"type": "set_tool", "tool": "crop"}), Origin::Ui);
    assert!(r.lock().unwrap()[0].is_ok());
    assert!(h.app.preview_shown());

    h.run_jobs();
    assert!(reply.lock().unwrap()[0].is_ok());
    let id = h.app.session.active.unwrap();
    assert!(!h.app.preview_shown());
    // The preview is now the document's coarse result, until the render arrives.
    let shown = h.app.shown_image().unwrap();
    assert_eq!((shown.doc, shown.scale, shown.final_stage), (id, 0.25, false));
    assert_eq!(shown.region, Rect::new(0.0, 0.0, 2000.0, 1000.0));
    let promoted_generation = shown.generation;
    assert!(h.app.canvas_has_image() && !h.app.canvas_final());
    assert!(h.app.tab_items()[0].active);
    assert!(h.app.frame_model().image.is_some());
    let r = h.render(true);
    assert_eq!(r.doc, id);
    assert!(
        r.generation > promoted_generation,
        "never mistaken for each other"
    );
    assert!(h.app.canvas_final());
    let shown = h.app.shown_image().unwrap();
    assert!(shown.final_stage && shown.generation == r.generation);
}

#[test]
fn late_invalid_and_cancelled_previews_are_not_shown() {
    let mut h = harness("late");
    let (job, _) = h.start_open("a.png", 300, 200);
    h.run_jobs();
    h.app.job_event(JobEvent::Preview {
        id: job,
        image: preview(30, 20, (300, 200)),
    });
    assert!(!h.app.preview_shown(), "the job has already ended");

    let (job, reply) = h.start_open("b.png", 300, 200);
    h.app.job_event(JobEvent::Preview {
        id: job,
        image: preview(300, 200, (300, 200)),
    });
    assert!(!h.app.preview_shown(), "not smaller than the image");
    h.app.job_event(JobEvent::Preview {
        id: job,
        image: preview(30, 20, (300, 200)),
    });
    assert!(h.app.preview_shown());
    // Closing the loading tab removes the preview at once and shows `a.png` again.
    h.renders.last();
    h.app.cancel_open(job);
    assert!(!h.app.preview_shown());
    assert!(!h.app.waiting_for_first_image(), "nothing is being opened");
    let a = h.app.session.active.unwrap();
    assert_eq!(h.renders.last().unwrap().doc, a);
    h.run_jobs();
    assert_eq!(err(&reply), ErrorCode::Cancelled);
    assert_eq!(h.app.session.docs.len(), 1);
}

#[test]
fn picking_another_tab_ends_the_preview() {
    let mut h = harness("tabs");
    let (job_a, _) = h.start_open("a.png", 300, 200);
    h.run_jobs();
    let a = h.app.session.active.unwrap();
    h.render(true);
    let (job_b, _) = h.start_open("b.png", 400, 200);
    assert_ne!(job_a, job_b);
    h.app.job_event(JobEvent::Preview {
        id: job_b,
        image: preview(40, 20, (400, 200)),
    });
    // `a` is hidden: no canvas view (mouse input does nothing), its tab is not highlighted.
    assert!(h.app.canvas_view().is_none());
    let tabs = h.app.tab_items();
    assert!(!tabs[0].active && tabs[1].active);
    let r = h.send(json!({"type": "set_zoom", "mode": "in"}), Origin::Ui);
    assert_eq!(err(&r), ErrorCode::Conflict);

    // Naming the document is allowed and brings it back; the preview does not return.
    h.send(json!({"type": "activate_document", "document_id": a}), Origin::Ui);
    assert!(!h.app.preview_shown());
    assert_eq!(h.renders.last().unwrap().doc, a);
    let r = h.send(json!({"type": "set_zoom", "mode": "in"}), Origin::Ui);
    assert!(r.lock().unwrap()[0].is_ok());

    // When `b` finishes it becomes active as usual, without the dropped preview.
    h.run_jobs();
    let b = h.app.session.active.unwrap();
    assert_ne!(a, b);
    assert!(h.app.shown_image().is_none());
    assert_eq!(h.renders.last().unwrap().doc, b);
}

#[test]
fn which_commands_aim_at_the_hidden_document() {
    let c = |v: serde_json::Value| Command::from_json(v).unwrap();
    assert!(targets_active_document(&c(json!({"type": "undo"}))));
    assert!(targets_active_document(&c(
        json!({"type": "set_zoom", "mode": "fit"})
    )));
    assert!(targets_active_document(&c(
        json!({"type": "export", "path": "C:/a.png"})
    )));
    assert!(!targets_active_document(&c(
        json!({"type": "undo", "document_id": 3})
    )));
    assert!(!targets_active_document(&c(
        json!({"type": "activate_document", "document_id": 3})
    )));
    assert!(!targets_active_document(&c(
        json!({"type": "open_image", "path": "C:/a.png"})
    )));
    assert!(!targets_active_document(&c(
        json!({"type": "switch_tab", "direction": "next"})
    )));
    assert!(!targets_active_document(&c(
        json!({"type": "set_compare", "on": true})
    )));
    assert!(!targets_active_document(&c(json!({"type": "list_documents"}))));
}
