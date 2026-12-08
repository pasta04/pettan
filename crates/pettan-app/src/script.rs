//! `--script`: runs a JSONL file of commands one after another (spec 05 §12). Pure.

use crate::app::{App, Request};
use pettan_core::command::{Command, CommandOutput};
use pettan_core::history::Origin;
use pettan_core::{Error, Result};
use std::sync::{Arc, Mutex};

type Slot = Arc<Mutex<Option<Result<CommandOutput>>>>;

pub struct Script {
    /// (1-based line number, command)
    lines: Vec<(usize, Command)>,
    next: usize,
    /// The reply of the command in flight, with its line number.
    waiting: Option<(usize, Slot)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptStatus {
    /// Waiting for the startup files, or for the command in flight.
    Running,
    Done,
    /// The text for `<path>.err`.
    Failed(String),
}

fn line_error(line: usize, e: &Error) -> String {
    format!("{line} 行目: {} ({})\n", e.message, e.code.as_str())
}

impl Script {
    /// One command per line; blank lines are skipped. Returns the `.err` text on failure.
    pub fn parse(text: &str) -> std::result::Result<Script, String> {
        let mut lines = Vec::new();
        for (i, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let cmd = serde_json::from_str(line)
                .map_err(|e| Error::invalid(format!("JSON として読めません: {e}")))
                .and_then(Command::from_json)
                .map_err(|e| line_error(i + 1, &e))?;
            lines.push((i + 1, cmd));
        }
        Ok(Script {
            lines,
            next: 0,
            waiting: None,
        })
    }

    /// Advances as far as possible. Call after every event that may have finished a command.
    /// Starts only once the files of the command line are open.
    pub fn step(&mut self, app: &mut App) -> ScriptStatus {
        if self.next == 0 && self.waiting.is_none() && !app.pending_opens().is_empty() {
            return ScriptStatus::Running;
        }
        loop {
            if let Some((line, slot)) = &self.waiting {
                let reply = slot.lock().ok().and_then(|mut s| s.take());
                match reply {
                    None => return ScriptStatus::Running,
                    Some(Err(e)) => return ScriptStatus::Failed(line_error(*line, &e)),
                    Some(Ok(_)) => self.waiting = None,
                }
            }
            let Some((line, cmd)) = self.lines.get(self.next).cloned() else {
                return ScriptStatus::Done;
            };
            self.next += 1;
            let slot: Slot = Arc::default();
            let s2 = Arc::clone(&slot);
            self.waiting = Some((line, slot));
            app.dispatch(Request::with_reply(
                cmd,
                Origin::Script,
                Box::new(move |r| {
                    if let Ok(mut s) = s2.lock() {
                        *s = Some(r);
                    }
                }),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::{JobDone, JobRunner, JobTask};
    use pettan_core::codec::{Codec, EncodeBuffer, EncodeOptions, EncodePixel, FileFormat, ImageCrateCodec};
    use pettan_core::geom::Size;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Clone, Default)]
    struct Queue(Rc<RefCell<Vec<JobTask>>>);

    impl JobRunner for Queue {
        fn submit(&mut self, task: JobTask) {
            self.0.borrow_mut().push(task);
        }
    }

    fn run_jobs(app: &mut App, q: &Queue) {
        let tasks: Vec<JobTask> = q.0.borrow_mut().drain(..).collect();
        for t in tasks {
            let result = t.job.run(&ImageCrateCodec, &t.cancel);
            app.finish(JobDone { id: t.id, result });
        }
    }

    fn png(dir: &std::path::Path, name: &str) -> String {
        let path = dir.join(name);
        let buf = EncodeBuffer {
            width: 40,
            height: 20,
            pixel: EncodePixel::Rgb8,
            data: vec![90; 40 * 20 * 3],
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

    #[test]
    fn parse_errors_name_the_line() {
        let e = Script::parse("{\"type\":\"set_zoom\",\"mode\":\"fit\"}\n\nnot json\n")
            .err()
            .unwrap();
        assert!(e.starts_with("3 行目: "), "{e}");
        let e = Script::parse("{\"type\":\"set_zoom\"}").err().unwrap();
        assert!(e.starts_with("1 行目: ") && e.contains("invalid_argument"), "{e}");
        assert_eq!(Script::parse("\n  \n").unwrap().lines.len(), 0);
    }

    #[test]
    fn runs_commands_in_order_waiting_for_jobs() {
        let dir = std::env::temp_dir().join(format!("pettan-script-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = png(&dir, "a.png");
        let b = png(&dir, "b.png");
        let q = Queue::default();
        let mut app = App::new(Box::new(q.clone()));
        app.set_viewport(Size::new(800.0, 600.0), crate::ui::Scale(1.0));

        // A file from the command line is still opening: the script waits for it.
        app.dispatch(Request::new(Command::OpenImage { path: a }, Origin::Open));
        let text = format!(
            "{}\n{}\n{}\n",
            serde_json::json!({"type": "open_image", "path": b}),
            r#"{"type":"set_zoom","value":4}"#,
            r#"{"type":"activate_document","document_id":99}"#,
        );
        let mut s = Script::parse(&text).unwrap();
        assert_eq!(s.step(&mut app), ScriptStatus::Running);
        assert_eq!(app.session.docs.len(), 0);
        run_jobs(&mut app, &q);
        // Line 1 starts a job and waits for it.
        assert_eq!(s.step(&mut app), ScriptStatus::Running);
        assert_eq!(app.jobs_running(), 1);
        run_jobs(&mut app, &q);
        // Line 2 completes at once; line 3 fails.
        let st = s.step(&mut app);
        assert_eq!(app.session.docs.len(), 2);
        let id = app.session.active.unwrap();
        assert_eq!(app.view.views[&id].zoom, 4.0);
        match st {
            ScriptStatus::Failed(e) => assert!(e.starts_with("3 行目: ") && e.contains("not_found"), "{e}"),
            other => panic!("expected a failure: {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_script_is_done_at_once() {
        let mut app = App::new(Box::new(Queue::default()));
        assert_eq!(Script::parse("").unwrap().step(&mut app), ScriptStatus::Done);
    }

    /// The UI snapshot scripts run by `scripts/ui-snapshots.ps1` (spec 08 §3.2) parse.
    #[test]
    fn snapshot_scripts_parse() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/snapshots");
        let assets = if cfg!(windows) { "C:/assets" } else { "/assets" };
        let mut n = 0;
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "jsonl") {
                // ui-snapshots.ps1 substitutes the asset folder.
                let text = std::fs::read_to_string(&path)
                    .unwrap()
                    .replace("${ASSETS}", assets);
                let s = Script::parse(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                assert!(!s.lines.is_empty(), "{}", path.display());
                n += 1;
            }
        }
        assert!(n >= 3);
    }
}
