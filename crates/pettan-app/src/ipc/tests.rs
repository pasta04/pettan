//! Connections driven with in-memory streams against a real `App` (jobs run inline).

use super::control::{StateHub, STATE_INTERVAL};
use super::*;
use crate::jobs::{JobDone, JobRunner, JobTask};
use crate::ui::Scale;
use pettan_core::codec::{Codec, EncodeBuffer, EncodeOptions, EncodePixel, FileFormat, ImageCrateCodec};
use pettan_core::geom::Size;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver};
use std::sync::Mutex;

#[derive(Clone, Default)]
struct Queue(Rc<RefCell<Vec<JobTask>>>);

impl JobRunner for Queue {
    fn submit(&mut self, task: JobTask) {
        self.0.borrow_mut().push(task);
    }
}

/// The UI thread: an `App`, the state hub and the queue the connection threads fill.
struct Ui {
    app: App,
    hub: StateHub,
    queue: Queue,
    inbox: Arc<Mutex<Vec<UiMessage>>>,
    activated: usize,
    dir: PathBuf,
}

impl Ui {
    fn new(name: &str) -> Ui {
        let queue = Queue::default();
        let mut app = App::new(Box::new(queue.clone()));
        app.set_viewport(Size::new(1000.0, 800.0), Scale(1.0));
        let dir = std::env::temp_dir().join(format!("pettan-ipc-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Ui {
            app,
            hub: StateHub::default(),
            queue,
            inbox: Arc::default(),
            activated: 0,
            dir,
        }
    }

    fn port(&self) -> UiPort {
        let inbox = Arc::clone(&self.inbox);
        Arc::new(move |m| inbox.lock().unwrap().push(m))
    }

    /// Runs one connection to the end and returns what it wrote so far.
    fn connect(&self, id: ConnId, input: &str) -> (io::Result<()>, Receiver<String>) {
        let (out, rx) = mpsc::channel();
        let conn = Connection {
            id,
            ui: self.port(),
            out,
        };
        let mut lifted = false;
        let r = serve(input.as_bytes(), &conn, || lifted = true);
        assert_eq!(lifted, !input.trim().is_empty());
        (r, rx)
    }

    /// Drains the inbox the way `WM_APP_REQUEST` does, then runs the jobs it started.
    fn pump(&mut self, now: Instant) {
        let msgs: Vec<UiMessage> = self.inbox.lock().unwrap().drain(..).collect();
        for m in msgs {
            if handle_ui_message(&mut self.app, &mut self.hub, m, now) {
                self.activated += 1;
            }
        }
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
}

fn lines(rx: &Receiver<String>) -> Vec<Value> {
    rx.try_iter()
        .map(|l| serde_json::from_str(&l).unwrap_or_else(|e| panic!("{l}: {e}")))
        .collect()
}

fn rpc(id: u64, method: &str, params: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string()
}

#[test]
fn mcp_replies_in_completion_order() {
    let mut ui = Ui::new("mcp");
    let path = ui.png("a.png", 40, 30);
    let input = [
        r#"{"pettan": 1, "role": "mcp"}"#.to_string(),
        rpc(1, "initialize", json!({"protocolVersion": "2025-03-26"})),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
        rpc(2, "tools/list", json!({})),
        rpc(
            3,
            "tools/call",
            json!({"name": "open_image", "arguments": {"path": path}}),
        ),
        rpc(4, "tools/call", json!({"name": "list_documents"})),
        rpc(
            5,
            "tools/call",
            json!({"name": "set_zoom", "arguments": {"mode": "fit"}}),
        ),
        String::new(),
        "not json".to_string(),
    ]
    .join("\r\n");
    let (r, rx) = ui.connect(1, &input);
    r.unwrap();
    // Everything the reader can answer alone is already written; nothing waited for the UI.
    let early = lines(&rx);
    assert_eq!(early[0]["ok"], true);
    assert_eq!(early[1]["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(early[2]["result"]["tools"].as_array().unwrap().len(), 26);
    assert_eq!(early[3]["error"]["code"], -32602, "view commands are not tools");
    assert_eq!(early[4]["error"]["code"], -32700);
    assert_eq!(early.len(), 5);
    assert_eq!(ui.inbox.lock().unwrap().len(), 2);

    ui.pump(Instant::now());
    // list_documents (immediate) finishes before open_image (a job).
    let late = lines(&rx);
    assert_eq!(late.len(), 2);
    assert_eq!(late[0]["id"], 4);
    assert_eq!(late[0]["result"]["isError"], false);
    // 2025-03-26 has no structuredContent.
    assert!(late[0]["result"].get("structuredContent").is_none());
    assert_eq!(late[1]["id"], 3);
    assert_eq!(late[1]["result"]["isError"], false, "{}", late[1]);
    assert_eq!(ui.app.session.docs.len(), 1);
    assert_eq!(ui.activated, 0);
}

#[test]
fn open_role_opens_and_activates() {
    let mut ui = Ui::new("open");
    let a = ui.png("a.png", 20, 10);
    let b = ui.png("b.png", 10, 20);
    let hello = handshake::open_request(&[a, b, "relative.png".into()]);
    let (r, rx) = ui.connect(1, &format!("\n{hello}\n{{\"ignored\": true}}\n"));
    r.unwrap();
    let out = lines(&rx);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0]["ok"], true);
    ui.pump(Instant::now());
    assert_eq!(ui.activated, 1);
    assert_eq!(ui.app.session.docs.len(), 2);
    // The relative path fails on screen (a toast), not on the pipe.
    assert!(ui.app.frame_model().toast.unwrap().error);

    // Only bring forward.
    let (r, rx) = ui.connect(2, r#"{"pettan":1,"role":"open","paths":[],"activate":true}"#);
    r.unwrap();
    assert_eq!(lines(&rx)[0]["ok"], true);
    ui.pump(Instant::now());
    assert_eq!(ui.activated, 2);
    assert_eq!(ui.app.session.docs.len(), 2);
}

#[test]
fn bad_handshakes_close_the_connection() {
    let ui = Ui::new("hello");
    let (r, rx) = ui.connect(
        1,
        "{\"pettan\": 9, \"role\": \"mcp\"}\n{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n",
    );
    r.unwrap();
    let out = lines(&rx);
    assert_eq!(out.len(), 1, "nothing after the refusal: {out:?}");
    assert_eq!(out[0]["error"], "unsupported protocol version");

    let (r, rx) = ui.connect(2, "");
    r.unwrap();
    assert!(lines(&rx).is_empty());

    // A line over the limit drops the connection.
    let (out, _rx) = mpsc::channel();
    let conn = Connection {
        id: 3,
        ui: ui.port(),
        out,
    };
    let big = format!(
        "{{\"pettan\":1,\"role\":\"mcp\"}}\n{}",
        "x".repeat(framing::MAX_LINE + 2)
    );
    let e = serve(big.as_bytes(), &conn, || {}).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::InvalidData);
    assert!(ui.inbox.lock().unwrap().is_empty());
}

#[test]
fn control_execute_and_subscribe() {
    let mut ui = Ui::new("control");
    let path = ui.png("a.png", 64, 48);
    let (_, _) = ui.connect(1, &handshake::open_request(&[path]));
    let t0 = Instant::now();
    ui.pump(t0);

    let input = [
        r#"{"pettan": 1, "role": "control", "client": "streamdeck/0.1.0"}"#.to_string(),
        rpc(1, "subscribe", json!({})),
        rpc(
            2,
            "execute",
            json!({"command": {"type": "set_adjustments", "values": {"contrast": 20}}}),
        ),
        rpc(3, "execute", json!({"command": {"type": "rotate", "angel": 3}})),
        rpc(4, "execute", json!({"command": {"type": "get_preview", "max_size": 32}})),
        rpc(5, "execute", json!({"command": {"type": "set_zoom", "mode": "actual"}})),
        rpc(6, "execute", json!({"cmd": {}})),
        rpc(7, "bogus", json!({})),
        rpc(8, "execute", json!({"command": {"type": "close_document", "document_id": 99}})),
        // A notification: executed, never answered.
        json!({"jsonrpc": "2.0", "method": "execute", "params": {"command": {"type": "set_tool", "tool": "crop"}}})
            .to_string(),
    ]
    .join("\n");
    let (r, rx) = ui.connect(2, &input);
    r.unwrap();
    let early = lines(&rx);
    assert_eq!(early[0]["ok"], true);
    // Parse problems are answered by the reader at once.
    let err = |v: &Value| (v["id"].as_u64().unwrap(), v["error"]["code"].as_i64().unwrap());
    assert_eq!(err(&early[1]), (3, -32000));
    assert_eq!(early[1]["error"]["data"]["code"], "invalid_argument");
    assert_eq!(err(&early[2]), (6, -32602));
    assert_eq!(err(&early[3]), (7, -32601));
    assert_eq!(early.len(), 4);

    ui.pump(t0);
    let out = lines(&rx);
    let by_id = |id: u64| {
        out.iter()
            .find(|v| v["id"] == id)
            .unwrap_or_else(|| panic!("{id}: {out:?}"))
    };
    let state = &by_id(1)["result"];
    assert_eq!(state["document_count"], 1);
    assert_eq!(state["active"]["adjustments"]["contrast"], 0.0);
    assert_eq!(state["active"]["tool"], "hand");
    assert_eq!(state["active"]["can_undo"], false);
    assert!(by_id(2)["result"].is_object());
    let preview = &by_id(4)["result"];
    assert!(preview["image_base64"].as_str().unwrap().len() > 100, "{preview}");
    assert_eq!(by_id(5)["result"]["zoom"], 1.0);
    assert_eq!(by_id(8)["error"]["data"]["code"], "not_found");
    assert_eq!(out.len(), 5, "no reply to the notification: {out:?}");
    // The client disconnected, so it was unsubscribed.
    assert!(ui.hub.is_empty());
}

#[test]
fn state_notifications_are_throttled_and_deduplicated() {
    let mut ui = Ui::new("state");
    let path = ui.png("a.png", 64, 48);
    let (_, _) = ui.connect(1, &handshake::open_request(&[path]));
    let t0 = Instant::now();
    ui.pump(t0);

    // Subscribe by hand so the connection stays open.
    let (out, rx) = mpsc::channel();
    (ui.port())(UiMessage::Subscribe {
        conn: 7,
        out: out.clone(),
        id: Some(json!(1)),
    });
    ui.pump(t0);
    assert_eq!(lines(&rx)[0]["id"], 1);
    assert_eq!(publish_state(&ui.app, &mut ui.hub, t0), None, "unchanged");

    let set = |ui: &mut Ui, contrast: i32, now| {
        let cmd =
            Command::from_json(json!({"type": "set_adjustments", "values": {"contrast": contrast}})).unwrap();
        (ui.port())(UiMessage::Request(Request::new(cmd, Origin::Control)));
        ui.pump(now);
        publish_state(&ui.app, &mut ui.hub, now)
    };
    // Within 33 ms of the last message: wait, and only the latest state goes out.
    let t1 = t0 + Duration::from_millis(10);
    assert_eq!(
        set(&mut ui, 10, t1),
        Some(STATE_INTERVAL - Duration::from_millis(10))
    );
    assert_eq!(
        set(&mut ui, 20, t1 + Duration::from_millis(5)),
        Some(Duration::from_millis(18))
    );
    assert!(lines(&rx).is_empty());
    let t2 = t0 + STATE_INTERVAL;
    assert_eq!(publish_state(&ui.app, &mut ui.hub, t2), None);
    let sent = lines(&rx);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["method"], "state");
    assert!(sent[0].get("id").is_none());
    assert_eq!(sent[0]["params"]["active"]["adjustments"]["contrast"], 20.0);
    assert_eq!(sent[0]["params"]["active"]["can_undo"], true);
    // Same state again: nothing.
    assert_eq!(publish_state(&ui.app, &mut ui.hub, t2 + STATE_INTERVAL), None);
    assert!(lines(&rx).is_empty());

    // View changes are part of the state.
    let cmd = Command::from_json(json!({"type": "set_compare", "on": true})).unwrap();
    (ui.port())(UiMessage::Request(Request::new(cmd, Origin::Control)));
    let t3 = t2 + Duration::from_secs(1);
    ui.pump(t3);
    assert_eq!(publish_state(&ui.app, &mut ui.hub, t3), None);
    assert_eq!(lines(&rx)[0]["params"]["active"]["compare"], true);

    // Unsubscribe answers {} and stops notifications.
    (ui.port())(UiMessage::Unsubscribe {
        conn: 7,
        reply: Some((out, json!(2))),
    });
    ui.pump(t3);
    assert_eq!(lines(&rx)[0]["result"], json!({}));
    assert!(ui.hub.is_empty());
    let t4 = t3 + Duration::from_secs(1);
    set(&mut ui, 30, t4);
    assert!(lines(&rx).is_empty());
}

#[test]
fn closed_subscribers_are_dropped() {
    let mut hub = StateHub::default();
    let (out, rx) = mpsc::channel();
    let t0 = Instant::now();
    hub.subscribe(1, out, json!({"a": 1}), t0);
    drop(rx);
    assert_eq!(hub.publish(&json!({"a": 2}), t0 + STATE_INTERVAL), None);
    assert!(hub.is_empty());
}
