//! Worker pool for jobs and their completion queue (spec 05 §3, §4). OS-independent: the
//! COM initialisation of each worker and the wake-up of the UI thread are injected.

use pettan_core::codec::Codec;
use pettan_core::image::Image;
use pettan_core::session::{Job, JobOutput};
use pettan_core::Result;
use std::sync::atomic::AtomicBool;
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

/// Where `App::dispatch` sends jobs. The real one is [`WorkerPool`]; tests run jobs inline.
pub trait JobRunner {
    fn submit(&mut self, task: JobTask);
    /// Clipboard work. Runners in tests that never copy or paste may leave it out: the task
    /// is then dropped and never answered.
    fn submit_image(&mut self, task: ImageTask) {
        drop(task);
    }
}

enum Task {
    Job(JobTask),
    Image(ImageTask),
}

pub type Hook = Arc<dyn Fn() + Send + Sync>;

/// A fixed number of dedicated threads (2 in the app, spec 05 §3), started on the first job
/// so that nothing is spawned before the first frame (spec 05 §2).
pub struct WorkerPool {
    threads: usize,
    codec: Arc<dyn Codec>,
    /// Runs once at the start of each worker (`CoInitializeEx(MULTITHREADED)` on Windows).
    thread_init: Hook,
    /// Runs after each result is queued (`PostMessageW(WM_APP_JOB_DONE)` on Windows).
    notify: Hook,
    done: Sender<JobDone>,
    images_done: Sender<ImageDone>,
    images_rx: Option<Receiver<ImageDone>>,
    queue: Option<Sender<Task>>,
}

impl WorkerPool {
    /// Returns the pool and the receiving end of the completion queue.
    pub fn new(
        threads: usize,
        codec: Arc<dyn Codec>,
        thread_init: Hook,
        notify: Hook,
    ) -> (WorkerPool, Receiver<JobDone>) {
        let (done, done_rx) = mpsc::channel();
        let (images_done, images_rx) = mpsc::channel();
        let pool = WorkerPool {
            threads: threads.max(1),
            codec,
            thread_init,
            notify,
            done,
            images_done,
            images_rx: Some(images_rx),
            queue: None,
        };
        (pool, done_rx)
    }

    /// The completion queue of [`ImageTask`]s (taken once). Results are announced with the
    /// same `notify` hook as jobs.
    pub fn take_image_results(&mut self) -> Option<Receiver<ImageDone>> {
        self.images_rx.take()
    }

    fn start(&mut self) -> &Sender<Task> {
        if self.queue.is_none() {
            let (tx, rx) = mpsc::channel::<Task>();
            let rx = Arc::new(Mutex::new(rx));
            for i in 0..self.threads {
                let rx = Arc::clone(&rx);
                let codec = Arc::clone(&self.codec);
                let init = Arc::clone(&self.thread_init);
                let notify = Arc::clone(&self.notify);
                let done = self.done.clone();
                let images_done = self.images_done.clone();
                std::thread::Builder::new()
                    .name(format!("pettan-worker-{i}"))
                    .spawn(move || {
                        init();
                        loop {
                            // The lock is held only while waiting for the next task.
                            let task = match rx.lock() {
                                Ok(rx) => rx.recv(),
                                Err(_) => return,
                            };
                            let Ok(task) = task else { return };
                            let sent = match task {
                                Task::Job(task) => {
                                    let result = task.job.run(codec.as_ref(), &task.cancel);
                                    done.send(JobDone { id: task.id, result }).is_ok()
                                }
                                Task::Image(task) => {
                                    let result = (task.work)(&task.cancel);
                                    images_done.send(ImageDone { id: task.id, result }).is_ok()
                                }
                            };
                            if !sent {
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
        let _ = self.start().send(Task::Job(task));
    }

    fn submit_image(&mut self, task: ImageTask) {
        let _ = self.start().send(Task::Image(task));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pettan_core::codec::ImageCrateCodec;
    use pettan_core::command::Command;
    use pettan_core::history::Origin;
    use pettan_core::session::Session;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[test]
    fn starts_lazily_and_reports_results() {
        let inits = Arc::new(AtomicUsize::new(0));
        let notes = Arc::new(AtomicUsize::new(0));
        let (i2, n2) = (Arc::clone(&inits), Arc::clone(&notes));
        let (mut pool, done) = WorkerPool::new(
            2,
            Arc::new(ImageCrateCodec),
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
                let d = done.recv_timeout(Duration::from_secs(10)).unwrap();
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
}
