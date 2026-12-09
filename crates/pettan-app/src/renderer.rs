//! The render thread (spec 05 §3, §6.1). OS-independent: the wake-up of the UI thread is
//! injected, so the thread itself is tested on Linux.
//!
//! The thread keeps only the latest request. A newer request cancels the one in progress.
//! Each request is answered in up to two stages: a coarse one first, then the real scale.
//! A request may also ask for an overview of the whole canvas after them (spec 05 §6.2).

use crate::jobs::Hook;
use pettan_core::geom::Rect;
use pettan_core::model::{DocId, DocState};
use pettan_core::render::{render_bgra, OutFormat, Quality, RenderRequest};
use pettan_core::{Error, ErrorCode};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};

/// A coarse stage is skipped when its output would be smaller than this (spec 05 §6.1).
pub const COARSE_MIN_PIXELS: f64 = 300_000.0;

/// Largest overview of the whole canvas, in output pixels (spec 05 §6.2): about 10 ms for a
/// 24-megapixel image, and sharp enough for the moment it shows.
pub const OVERVIEW_PIXELS: f64 = 1_000_000.0;

/// The scale of an overview of a `width` × `height` canvas (spec 05 §6.2).
pub fn overview_scale(width: f64, height: f64) -> f64 {
    (OVERVIEW_PIXELS / (width * height)).sqrt().min(1.0)
}

/// What the view needs drawn (spec 05 §6.1).
#[derive(Debug, Clone)]
pub struct ViewRender {
    pub doc: DocId,
    pub generation: u64,
    /// The document revision of `state`.
    pub revision: u64,
    /// Snapshot of the document.
    pub state: DocState,
    /// Visible canvas area, already intersected with the canvas.
    pub region: Rect,
    /// `min(zoom, 1)`.
    pub scale: f64,
    pub adjustments: bool,
    /// The user is panning or zooming: the coarse stage uses `scale / 4` instead of `scale / 2`.
    pub interactive: bool,
    /// Also render the whole canvas at this scale after the final stage (spec 05 §6.2).
    pub overview: Option<f64>,
}

/// Pixels of one stage, premultiplied BGRA rows of `width * 4` bytes.
#[derive(Debug)]
pub struct RenderedView {
    pub doc: DocId,
    pub generation: u64,
    /// The document revision rendered (0 for the preview of a file being opened).
    pub revision: u64,
    /// Canvas area the pixels cover. Slightly larger than the requested region when the
    /// output size was rounded up.
    pub region: Rect,
    /// Output pixels per canvas pixel actually used.
    pub scale: f64,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    /// The last stage of its request.
    pub final_stage: bool,
    /// The whole canvas, rendered after the final stage (spec 05 §6.2).
    pub overview: bool,
}

/// One answer of the render thread.
#[derive(Debug)]
pub enum RenderResult {
    Image(Arc<RenderedView>),
    /// The request failed (not cancelled). The UI stops waiting for it.
    Failed {
        generation: u64,
        error: Error,
    },
}

impl RenderResult {
    pub fn generation(&self) -> u64 {
        match self {
            RenderResult::Image(v) => v.generation,
            RenderResult::Failed { generation, .. } => *generation,
        }
    }
}

/// Where `App` sends render requests. The real one is [`RenderThread`].
pub trait RenderRunner {
    fn request(&mut self, r: ViewRender);
}

/// Discards requests (`App` before the window exists, and tests that do not look at it).
pub struct NoRenderer;

impl RenderRunner for NoRenderer {
    fn request(&mut self, _: ViewRender) {}
}

/// The scales to render `r` at, coarse first; the last entry is the real scale.
pub fn stages(r: &ViewRender) -> Vec<f64> {
    let coarse = r.scale / if r.interactive { 4.0 } else { 2.0 };
    let pixels = (r.region.width * coarse) * (r.region.height * coarse);
    if pixels < COARSE_MIN_PIXELS {
        vec![r.scale]
    } else {
        vec![coarse, r.scale]
    }
}

/// Renders `r` at `scale` (one stage). `Err` with `cancelled` when superseded.
pub fn render_stage(
    r: &ViewRender,
    scale: f64,
    final_stage: bool,
    cancel: &AtomicBool,
) -> pettan_core::Result<RenderedView> {
    render_region(r, r.region, scale, final_stage, false, cancel)
}

/// Renders the whole canvas of `r` at its overview scale. `None` if none was asked for.
pub fn render_overview(r: &ViewRender, cancel: &AtomicBool) -> Option<pettan_core::Result<RenderedView>> {
    let scale = r.overview?;
    let size = r.state.frame.size;
    let canvas = Rect::new(0.0, 0.0, size.width, size.height);
    Some(render_region(r, canvas, scale, false, true, cancel))
}

fn render_region(
    r: &ViewRender,
    region: Rect,
    scale: f64,
    final_stage: bool,
    overview: bool,
    cancel: &AtomicBool,
) -> pettan_core::Result<RenderedView> {
    let req = RenderRequest {
        region,
        scale,
        quality: Quality::Preview,
        adjustments: r.adjustments,
        out: OutFormat::Bgra8Premul,
    };
    let (width, height, pixels) = render_bgra(&r.state, &req, cancel)?;
    Ok(RenderedView {
        doc: r.doc,
        generation: r.generation,
        revision: r.revision,
        region: Rect::new(region.x, region.y, width as f64 / scale, height as f64 / scale),
        scale,
        width,
        height,
        pixels,
        final_stage,
        overview,
    })
}

#[derive(Default)]
struct Slot {
    pending: Option<ViewRender>,
    /// Cancel flag of the request being rendered.
    current: Option<Arc<AtomicBool>>,
    shutdown: bool,
}

struct Shared {
    slot: Mutex<Slot>,
    wake: Condvar,
}

/// The render thread, started on the first request (spec 05 §2: not before the first frame).
pub struct RenderThread {
    shared: Arc<Shared>,
    notify: Hook,
    results: Sender<RenderResult>,
    started: bool,
}

impl RenderThread {
    /// Returns the thread handle and the receiving end of its results. `notify` runs after
    /// each result is queued (`PostMessageW(WM_APP_RENDER_DONE)` on Windows).
    pub fn new(notify: Hook) -> (RenderThread, Receiver<RenderResult>) {
        let (results, rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            slot: Mutex::new(Slot::default()),
            wake: Condvar::new(),
        });
        (
            RenderThread {
                shared,
                notify,
                results,
                started: false,
            },
            rx,
        )
    }

    fn start(&mut self) {
        if self.started {
            return;
        }
        self.started = true;
        let shared = Arc::clone(&self.shared);
        let notify = Arc::clone(&self.notify);
        let results = self.results.clone();
        std::thread::Builder::new()
            .name("pettan-render".into())
            .spawn(move || render_loop(&shared, &results, notify.as_ref()))
            .expect("failed to spawn the render thread");
    }

    pub fn started(&self) -> bool {
        self.started
    }
}

impl RenderRunner for RenderThread {
    fn request(&mut self, r: ViewRender) {
        self.start();
        let Ok(mut slot) = self.shared.slot.lock() else {
            return;
        };
        if let Some(c) = &slot.current {
            c.store(true, Ordering::Relaxed);
        }
        slot.pending = Some(r);
        self.shared.wake.notify_one();
    }
}

impl Drop for RenderThread {
    fn drop(&mut self) {
        if let Ok(mut slot) = self.shared.slot.lock() {
            slot.shutdown = true;
            if let Some(c) = &slot.current {
                c.store(true, Ordering::Relaxed);
            }
        }
        self.shared.wake.notify_one();
    }
}

fn render_loop(shared: &Shared, results: &Sender<RenderResult>, notify: &(dyn Fn() + Send + Sync)) {
    loop {
        let (req, cancel) = {
            let Ok(mut slot) = shared.slot.lock() else { return };
            loop {
                if slot.shutdown {
                    return;
                }
                if let Some(r) = slot.pending.take() {
                    let cancel = Arc::new(AtomicBool::new(false));
                    slot.current = Some(Arc::clone(&cancel));
                    break (r, cancel);
                }
                slot = match shared.wake.wait(slot) {
                    Ok(s) => s,
                    Err(_) => return,
                };
            }
        };
        let scales = stages(&req);
        let last = scales.len() - 1;
        let mut finished = false;
        for (i, &scale) in scales.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let out = match render_stage(&req, scale, i == last, &cancel) {
                Ok(v) => RenderResult::Image(Arc::new(v)),
                Err(e) if e.code == ErrorCode::Cancelled => break,
                Err(error) => RenderResult::Failed {
                    generation: req.generation,
                    error,
                },
            };
            let failed = matches!(out, RenderResult::Failed { .. });
            if results.send(out).is_err() {
                return;
            }
            notify();
            if failed {
                break;
            }
            finished = i == last;
        }
        // The overview comes last so it never delays what the view shows. A failure is not
        // reported: the view only lacks the underlay.
        if finished && !cancel.load(Ordering::Relaxed) {
            if let Some(Ok(v)) = render_overview(&req, &cancel) {
                if results.send(RenderResult::Image(Arc::new(v))).is_err() {
                    return;
                }
                notify();
            }
        }
        if let Ok(mut slot) = shared.slot.lock() {
            slot.current = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pettan_core::image::Image;
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;

    fn state(w: u32, h: u32) -> DocState {
        let img = Image::from_rgba8(w, h, vec![200; (w * h * 4) as usize]).unwrap();
        DocState::from_image(Arc::new(img), 1)
    }

    fn request(generation: u64, w: u32, h: u32, scale: f64, interactive: bool) -> ViewRender {
        ViewRender {
            doc: 1,
            generation,
            revision: 1,
            state: state(w, h),
            region: Rect::new(0.0, 0.0, w as f64, h as f64),
            scale,
            adjustments: true,
            interactive,
            overview: None,
        }
    }

    #[test]
    fn coarse_stage_only_for_large_outputs() {
        let mut r = request(1, 8, 8, 1.0, false);
        let mut at = |w: f64, h: f64, scale: f64, interactive: bool| {
            r.region = Rect::new(0.0, 0.0, w, h);
            r.scale = scale;
            r.interactive = interactive;
            stages(&r)
        };
        assert_eq!(at(800.0, 600.0, 1.0, false), vec![1.0]);
        // 1000 × 750 coarse output.
        assert_eq!(at(2000.0, 1500.0, 1.0, false), vec![0.5, 1.0]);
        // 500 × 375 coarse output while panning: skipped.
        assert_eq!(at(2000.0, 1500.0, 1.0, true), vec![1.0]);
        assert_eq!(at(3000.0, 2000.0, 1.0, true), vec![0.25, 1.0]);
        assert_eq!(at(4000.0, 3000.0, 0.25, false), vec![0.25]);
    }

    #[test]
    fn stage_covers_the_rounded_up_region() {
        let mut r = request(3, 101, 51, 0.5, false);
        r.region = Rect::new(10.0, 0.0, 91.0, 51.0);
        let v = render_stage(&r, 0.5, true, &AtomicBool::new(false)).unwrap();
        assert_eq!((v.width, v.height), (46, 26));
        assert_eq!(v.region, Rect::new(10.0, 0.0, 92.0, 52.0));
        assert_eq!(v.pixels.len(), 46 * 26 * 4);
        assert!(v.final_stage);
        assert_eq!(v.generation, 3);
    }

    #[test]
    fn answers_the_latest_request_in_stages() {
        let notes = Arc::new(AtomicUsize::new(0));
        let n2 = Arc::clone(&notes);
        let (mut t, rx) = RenderThread::new(Arc::new(move || {
            n2.fetch_add(1, Ordering::SeqCst);
        }));
        assert!(!t.started());
        for g in 1..=5 {
            t.request(request(g, 1200, 1000, 1.0, false));
        }
        assert!(t.started());
        // Older requests may be answered or dropped, but the last one always finishes,
        // coarse stage first.
        let mut last_gen5 = Vec::new();
        loop {
            let r = rx.recv_timeout(Duration::from_secs(30)).expect("render result");
            let RenderResult::Image(v) = r else {
                panic!("render failed: {r:?}")
            };
            assert!(v.generation <= 5);
            if v.generation == 5 {
                last_gen5.push((v.scale, v.final_stage));
                if v.final_stage {
                    break;
                }
            }
        }
        assert_eq!(last_gen5, vec![(0.5, false), (1.0, true)]);
        // The thread sends a result and then notifies, so the last notification can
        // trail the result we just received.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while notes.load(Ordering::SeqCst) < 2 && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(notes.load(Ordering::SeqCst) >= 2);
    }

    #[test]
    fn overview_follows_the_final_stage() {
        assert_eq!(overview_scale(800.0, 600.0), 1.0);
        assert!((overview_scale(6000.0, 4000.0) - (1.0f64 / 24.0).sqrt()).abs() < 1e-12);

        let (mut t, rx) = RenderThread::new(Arc::new(|| {}));
        let mut r = request(4, 400, 200, 1.0, false);
        r.region = Rect::new(100.0, 50.0, 100.0, 50.0);
        r.overview = Some(0.25);
        t.request(r);
        let mut got = Vec::new();
        while got.len() < 2 {
            match rx.recv_timeout(Duration::from_secs(10)).unwrap() {
                RenderResult::Image(v) => got.push(v),
                other => panic!("render failed: {other:?}"),
            }
        }
        assert!(got[0].final_stage && !got[0].overview);
        assert_eq!(got[0].region, Rect::new(100.0, 50.0, 100.0, 50.0));
        let o = &got[1];
        assert!(o.overview && !o.final_stage);
        assert_eq!((o.width, o.height, o.revision), (100, 50, 1));
        assert_eq!(o.region, Rect::new(0.0, 0.0, 400.0, 200.0));
    }

    #[test]
    fn failures_are_reported() {
        let (mut t, rx) = RenderThread::new(Arc::new(|| {}));
        let mut r = request(7, 10, 10, 1.0, false);
        r.region = Rect::new(0.0, 0.0, 0.0, 10.0);
        t.request(r);
        match rx.recv_timeout(Duration::from_secs(10)).unwrap() {
            RenderResult::Failed { generation, error } => {
                assert_eq!(generation, 7);
                assert_eq!(error.code, ErrorCode::InvalidArgument);
            }
            other => panic!("expected a failure: {other:?}"),
        }
    }
}
