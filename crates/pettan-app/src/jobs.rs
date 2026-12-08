//! Worker pool for jobs and their completion queue (spec 05 §3, §4). OS-independent: the
//! COM initialisation of each worker, the reduced decode of previews and the wake-up of the
//! UI thread are injected.

use pettan_core::codec::Codec;
use pettan_core::image::Image;
use pettan_core::session::{Job, JobOutput};
use pettan_core::Result;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

/// A job handed to a worker. The reply stays on the UI thread, keyed by `id`.
pub struct JobTask {
    pub id: u64,
    pub job: Job,
    pub cancel: Arc<AtomicBool>,
}

pub struct JobDone {
    pub id: u64,
    pub result: Result<JobOutput>,
}

/// Work of the app itself that makes an image on a worker: rendering for the clipboard,
/// decoding a pasted bitmap with its mips (spec 05 §7.6). Not a session job.
pub type ImageWork = Box<dyn FnOnce(&AtomicBool) -> Result<Arc<Image>> + Send>;

pub struct ImageTask {
    pub id: u64,
    pub work: ImageWork,
    pub cancel: Arc<AtomicBool>,
}

pub struct ImageDone {
    pub id: u64,
    pub result: Result<Arc<Image>>,
}

/// A reduced decode of the file an `open_image` job is reading, shown until the full decode
/// ends (spec 05 §9.4). Already oriented like the full image will be.
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewImage {
    pub width: u32,
    pub height: u32,
    /// Premultiplied BGRA rows of `width * 4` bytes, ready for the display.
    pub pixels: Vec<u8>,
    /// Size of the full image (after orientation): the canvas the preview stands in for.
    pub full_width: u32,
    pub full_height: u32,
}

impl PreviewImage {
    /// Consistent sizes, and smaller than the full image (otherwise it is no preview).
    pub fn is_valid(&self) -> bool {
        self.width > 0
            && self.height > 0
            && self.width <= self.full_width
            && self.height <= self.full_height
            && (self.width < self.full_width || self.height < self.full_height)
            && self.pixels.len() == self.width as usize * self.height as usize * 4
    }
}

/// Makes previews (WIC's scaled decode on Windows, spec 05 §9.4).
pub trait PreviewDecoder: Send + Sync {
    /// A preview of `path` for a tab whose canvas viewport is `fit` (physical pixels), or
    /// `None` when the file has no fast reduced decode or the full decode would be about as
    /// fast. Never an error: the full decode reports problems with the file.
    fn decode_preview(&self, path: &Path, fit: (u32, u32)) -> Option<PreviewImage>;
}

/// Never makes a preview (platforms without a reduced decode).
pub struct NoPreview;

impl PreviewDecoder for NoPreview {
    fn decode_preview(&self, _: &Path, _: (u32, u32)) -> Option<PreviewImage> {
        None
    }
}

/// A preview request for the running `open_image` job `id`.
pub struct PreviewTask {
    pub id: u64,
    pub path: PathBuf,
    pub fit: (u32, u32),
    /// The job's cancel flag: a cancelled open needs no preview.
    pub cancel: Arc<AtomicBool>,
}

/// What a worker reports to the UI thread.
pub enum JobEvent {
    /// A preview for the job `id`. It may arrive after the job has finished; the UI then
    /// drops it.
    Preview {
        id: u64,
        image: PreviewImage,
    },
    Done(JobDone),
    /// An [`ImageTask`] finished.
    Image(ImageDone),
}

/// Where `App::dispatch` sends jobs. The real one is [`WorkerPool`]; tests run jobs inline.
pub trait JobRunner {
    fn submit(&mut self, task: JobTask);
    /// Asks for a preview of a running `open_image` (spec 05 §9.4). Runners that cannot
    /// make one drop the request.
    fn submit_preview(&mut self, task: PreviewTask) {
        let _ = task;
    }
    /// Clipboard work. Runners in tests that never copy or paste may leave it out: the task
    /// is then dropped and never answered.
    fn submit_image(&mut self, task: ImageTask) {
        drop(task);
    }
}

pub type Hook = Arc<dyn Fn() + Send + Sync>;

enum Work {
    // Boxed: a job carries a whole `DocState` snapshot, much larger than the other variants.
    Job(Box<JobTask>),
    Preview(PreviewTask),
    Image(ImageTask),
}

/// A fixed number of dedicated threads (2 in the app, spec 05 §3), started on the first job
/// so that nothing is spawned before the first frame (spec 05 §2).
pub struct WorkerPool {
    threads: usize,
    codec: Arc<dyn Codec>,
    previews: Arc<dyn PreviewDecoder>,
    /// Runs once at the start of each worker (`CoInitializeEx(MULTITHREADED)` on Windows).
    thread_init: Hook,
    /// Runs after each result is queued (`PostMessageW(WM_APP_JOB_DONE)` on Windows).
    notify: Hook,
    done: Sender<JobEvent>,
    queue: Option<Sender<Work>>,
}

/// Runs one piece of work. `None`: nothing to report (no preview, or the open was cancelled).
fn run_work(work: Work, codec: &dyn Codec, previews: &dyn PreviewDecoder) -> Option<JobEvent> {
    match work {
        Work::Job(task) => {
            let task = *task;
            let result = task.job.run(codec, &task.cancel);
            Some(JobEvent::Done(JobDone { id: task.id, result }))
        }
        Work::Preview(task) => {
            if task.cancel.load(Ordering::Relaxed) {
                return None;
            }
            previews
                .decode_preview(&task.path, task.fit)
                .filter(PreviewImage::is_valid)
                .map(|image| JobEvent::Preview { id: task.id, image })
        }
        Work::Image(task) => {
            let result = (task.work)(&task.cancel);
            Some(JobEvent::Image(ImageDone { id: task.id, result }))
        }
    }
}

impl WorkerPool {
    /// Returns the pool and the receiving end of the completion queue.
    pub fn new(
        threads: usize,
        codec: Arc<dyn Codec>,
        previews: Arc<dyn PreviewDecoder>,
        thread_init: Hook,
        notify: Hook,
    ) -> (WorkerPool, Receiver<JobEvent>) {
        let (done, done_rx) = mpsc::channel();
        let pool = WorkerPool {
            threads: threads.max(1),
            codec,
            previews,
            thread_init,
            notify,
            done,
            queue: None,
        };
        (pool, done_rx)
    }

    fn start(&mut self) -> &Sender<Work> {
        if self.queue.is_none() {
            let (tx, rx) = mpsc::channel::<Work>();
            let rx = Arc::new(Mutex::new(rx));
            for i in 0..self.threads {
                let rx = Arc::clone(&rx);
                let codec = Arc::clone(&self.codec);
                let previews = Arc::clone(&self.previews);
                let init = Arc::clone(&self.thread_init);
                let notify = Arc::clone(&self.notify);
                let done = self.done.clone();
                std::thread::Builder::new()
                    .name(format!("pettan-worker-{i}"))
                    .spawn(move || {
                        init();
                        loop {
                            // The lock is held only while waiting for the next task.
                            let work = match rx.lock() {
                                Ok(rx) => rx.recv(),
                                Err(_) => return,
                            };
                            let Ok(work) = work else { return };
                            let Some(event) = run_work(work, codec.as_ref(), previews.as_ref()) else {
                                continue;
                            };
                            if done.send(event).is_err() {
                                return;
                            }
                            notify();
                        }
                    })
                    .expect("failed to spawn a worker thread");
            }
            self.queue = Some(tx);
        }
        self.queue.as_ref().expect("just started")
    }

    pub fn started(&self) -> bool {
        self.queue.is_some()
    }
}

impl JobRunner for WorkerPool {
    fn submit(&mut self, task: JobTask) {
        // Sending fails only when every worker has exited, which happens only if the
        // completion receiver was dropped, i.e. the app is shutting down.
        let _ = self.start().send(Work::Job(Box::new(task)));
    }

    fn submit_preview(&mut self, task: PreviewTask) {
        let _ = self.start().send(Work::Preview(task));
    }

    fn submit_image(&mut self, task: ImageTask) {
        let _ = self.start().send(Work::Image(task));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pettan_core::codec::ImageCrateCodec;
    use pettan_core::command::Command;
    use pettan_core::history::Origin;
    use pettan_core::session::Session;
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;

    fn done(e: JobEvent) -> JobDone {
        match e {
            JobEvent::Done(d) => d,
            JobEvent::Preview { id, .. } => panic!("unexpected preview for job {id}"),
            JobEvent::Image(d) => panic!("unexpected image task {}", d.id),
        }
    }

    #[test]
    fn starts_lazily_and_reports_results() {
        let inits = Arc::new(AtomicUsize::new(0));
        let notes = Arc::new(AtomicUsize::new(0));
        let (i2, n2) = (Arc::clone(&inits), Arc::clone(&notes));
        let (mut pool, events) = WorkerPool::new(
            2,
            Arc::new(ImageCrateCodec),
            Arc::new(NoPreview),
            Arc::new(move || {
                i2.fetch_add(1, Ordering::SeqCst);
            }),
            Arc::new(move || {
                n2.fetch_add(1, Ordering::SeqCst);
            }),
        );
        assert!(!pool.started());
        assert_eq!(inits.load(Ordering::SeqCst), 0);

        let mut s = Session::new();
        for id in 0..3 {
            let cmd = Command::OpenImage {
                path: std::env::temp_dir()
                    .join(format!("pettan-missing-{id}.png"))
                    .display()
                    .to_string(),
            };
            let job = s.start_job(cmd, Origin::Ui).unwrap();
            pool.submit(JobTask {
                id,
                job,
                cancel: Arc::new(AtomicBool::new(false)),
            });
        }
        assert!(pool.started());
        let mut ids: Vec<u64> = (0..3)
            .map(|_| {
                let d = done(events.recv_timeout(Duration::from_secs(10)).unwrap());
                assert_eq!(d.result.unwrap_err().code, pettan_core::ErrorCode::NotFound);
                d.id
            })
            .collect();
        ids.sort();
        assert_eq!(ids, vec![0, 1, 2]);
        // Each result was announced; both workers ran their init hook.
        while notes.load(Ordering::SeqCst) < 3 {
            std::thread::yield_now();
        }
        while inits.load(Ordering::SeqCst) < 2 {
            std::thread::yield_now();
        }
    }

    /// Answers every request with a 2×1 preview of a 4×2 image, and counts the calls.
    struct FakePreview(AtomicUsize);

    impl PreviewDecoder for FakePreview {
        fn decode_preview(&self, path: &Path, fit: (u32, u32)) -> Option<PreviewImage> {
            self.0.fetch_add(1, Ordering::SeqCst);
            assert_eq!(fit, (640, 480));
            (path.extension()? == "jpg").then(|| PreviewImage {
                width: 2,
                height: 1,
                pixels: vec![255; 8],
                full_width: 4,
                full_height: 2,
            })
        }
    }

    #[test]
    fn previews_are_reported_unless_cancelled_or_unavailable() {
        let fake = Arc::new(FakePreview(AtomicUsize::new(0)));
        let (mut pool, events) = WorkerPool::new(
            1,
            Arc::new(ImageCrateCodec),
            Arc::clone(&fake) as Arc<dyn PreviewDecoder>,
            Arc::new(|| {}),
            Arc::new(|| {}),
        );
        let task = |id: u64, name: &str, cancelled: bool| PreviewTask {
            id,
            path: PathBuf::from(name),
            fit: (640, 480),
            cancel: Arc::new(AtomicBool::new(cancelled)),
        };
        pool.submit_preview(task(1, "a.jpg", true));
        pool.submit_preview(task(2, "b.png", false));
        pool.submit_preview(task(3, "c.jpg", false));
        // One worker works in order: only job 3 gets a preview, and the cancelled request
        // never reached the decoder.
        match events.recv_timeout(Duration::from_secs(10)).unwrap() {
            JobEvent::Preview { id, image } => {
                assert_eq!(id, 3);
                assert_eq!((image.width, image.full_width), (2, 4));
            }
            JobEvent::Done(d) => panic!("unexpected result of job {}", d.id),
            JobEvent::Image(d) => panic!("unexpected image task {}", d.id),
        }
        assert_eq!(fake.0.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn preview_validity() {
        let p = PreviewImage {
            width: 2,
            height: 1,
            pixels: vec![0; 8],
            full_width: 4,
            full_height: 2,
        };
        assert!(p.is_valid());
        assert!(!PreviewImage {
            pixels: vec![0; 7],
            ..p.clone()
        }
        .is_valid());
        assert!(!PreviewImage {
            full_width: 2,
            full_height: 1,
            ..p.clone()
        }
        .is_valid());
        assert!(!PreviewImage {
            full_width: 1,
            ..p.clone()
        }
        .is_valid());
        assert!(!PreviewImage {
            width: 0,
            pixels: vec![],
            ..p
        }
        .is_valid());
    }

    #[test]
    fn open_jobs_name_their_file() {
        let mut s = Session::new();
        let path = std::env::temp_dir().join("pettan-preview-path.jpg");
        let job = s
            .start_job(
                Command::OpenImage {
                    path: path.display().to_string(),
                },
                Origin::Ui,
            )
            .unwrap();
        assert_eq!(job.open_path(), Some(path.as_path()));
    }
}
