//! The control API for the Stream Deck plugin (spec 04 §5): JSON-RPC parsing, result
//! formatting, the `State` object and its throttled notifications. Pure.

use super::ConnId;
use crate::app::App;
use base64::Engine as _;
use pettan_core::command::{Command, CommandOutput, Tool};
use pettan_core::session::adjustments_json;
use pettan_core::Error;
use serde_json::{json, Value};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

/// At most one `state` notification per connection in this interval (spec 04 §5.2).
pub const STATE_INTERVAL: Duration = Duration::from_millis(33);

// JSON-RPC error codes.
const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
/// Command failures (spec 04 §5.1).
const COMMAND_ERROR: i64 = -32000;

/// What the connection thread does with one line.
#[derive(Debug)]
pub enum ControlAction {
    /// Write this line back.
    Reply(String),
    /// Dispatch on the UI thread; answer with [`format_execute`] unless `id` is `None`
    /// (a JSON-RPC notification gets no response).
    Execute {
        id: Option<Value>,
        command: Command,
    },
    /// Register on the UI thread and answer with the current state.
    Subscribe {
        id: Option<Value>,
    },
    Unsubscribe {
        id: Option<Value>,
    },
    None,
}

pub fn result_line(id: Value, result: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string()
}

fn error_line(id: Value, code: i64, message: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}).to_string()
}

fn command_error_line(id: Value, e: &Error) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {
        "code": COMMAND_ERROR, "message": e.message, "data": {"code": e.code.as_str()},
    }})
    .to_string()
}

/// Interprets one line from a control connection (spec 04 §5.1). Never fails: bad input
/// becomes an error reply.
pub fn handle_line(line: &str) -> ControlAction {
    let line = line.trim();
    if line.is_empty() {
        return ControlAction::None;
    }
    let Ok(msg) = serde_json::from_str::<Value>(line) else {
        return ControlAction::Reply(error_line(Value::Null, PARSE_ERROR, "Parse error"));
    };
    let Value::Object(obj) = msg else {
        return ControlAction::Reply(error_line(Value::Null, INVALID_REQUEST, "Invalid Request"));
    };
    let id = obj.get("id").cloned();
    if let Some(id) = &id {
        if !matches!(id, Value::String(_) | Value::Number(_)) {
            return ControlAction::Reply(error_line(Value::Null, INVALID_REQUEST, "Invalid Request"));
        }
    }
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        if obj.contains_key("result") || obj.contains_key("error") {
            return ControlAction::None;
        }
        return ControlAction::Reply(error_line(
            id.unwrap_or(Value::Null),
            INVALID_REQUEST,
            "Invalid Request",
        ));
    };
    let params = obj.get("params").cloned().unwrap_or(Value::Null);
    let reply_error = |code, message: &str| match &id {
        Some(id) => ControlAction::Reply(error_line(id.clone(), code, message)),
        None => ControlAction::None,
    };
    match method {
        "execute" => {
            let command = match params {
                Value::Object(mut p) if p.len() == 1 && p.contains_key("command") => {
                    p.remove("command").expect("checked")
                }
                _ => {
                    return reply_error(
                        INVALID_PARAMS,
                        "Invalid params: execute の params は {\"command\": <コマンド>} です",
                    )
                }
            };
            match Command::from_json(command) {
                Ok(command) => ControlAction::Execute { id, command },
                Err(e) => match id {
                    Some(id) => ControlAction::Reply(command_error_line(id, &e)),
                    None => ControlAction::None,
                },
            }
        }
        "subscribe" | "unsubscribe" => {
            let empty = match &params {
                Value::Null => true,
                Value::Object(p) => p.is_empty(),
                _ => false,
            };
            if !empty {
                return reply_error(INVALID_PARAMS, "Invalid params: params は {} です");
            }
            if method == "subscribe" {
                ControlAction::Subscribe { id }
            } else {
                ControlAction::Unsubscribe { id }
            }
        }
        _ => reply_error(METHOD_NOT_FOUND, "Method not found"),
    }
}

/// The response to `execute` (spec 04 §5.1). Runs in the reply closure on the UI thread.
pub fn format_execute(id: Value, result: Result<CommandOutput, Error>) -> String {
    match result {
        Ok(out) => {
            let mut json = out.json;
            if let (Some(img), Value::Object(map)) = (&out.image, &mut json) {
                map.insert(
                    "image_base64".into(),
                    Value::String(base64::engine::general_purpose::STANDARD.encode(&img.bytes)),
                );
            }
            result_line(id, json)
        }
        Err(e) => command_error_line(id, &e),
    }
}

fn tool_name(t: Tool) -> &'static str {
    match t {
        Tool::Hand => "hand",
        Tool::Move => "move",
        Tool::Crop => "crop",
        Tool::Straighten => "straighten",
    }
}

/// `State` of spec 04 §5.2.
pub fn state_json(app: &App) -> Value {
    let s = &app.session;
    let active = s.active.and_then(|id| s.doc(id)).map(|d| {
        let st = &d.state;
        let adjustments = st
            .layer(st.selected_layer)
            .map(|l| adjustments_json(l.adjust()))
            .unwrap_or(Value::Null);
        let zoom = app.view.views.get(&d.id).map_or(1.0, |v| v.zoom);
        json!({
            "document_id": d.id,
            "title": d.title,
            "dirty": d.dirty(),
            "width": st.canvas_width(),
            "height": st.canvas_height(),
            "angle": st.frame.fine_angle(),
            "zoom": zoom,
            "can_undo": d.history.can_undo(),
            "can_redo": d.history.can_redo(),
            "selected_layer_id": st.selected_layer,
            "adjustments": adjustments,
            "compare": app.view.compare,
            "tool": tool_name(app.view.tool),
        })
    });
    json!({"document_count": s.docs.len(), "active": active})
}

pub fn state_notification(state: &Value) -> String {
    json!({"jsonrpc": "2.0", "method": "state", "params": state}).to_string()
}

struct Subscriber {
    conn: ConnId,
    out: Sender<String>,
    last: Value,
    last_at: Instant,
}

/// Subscribed control connections and what each was last told (spec 04 §5.2). Lives on the
/// UI thread.
#[derive(Default)]
pub struct StateHub {
    subs: Vec<Subscriber>,
}

impl StateHub {
    pub fn is_empty(&self) -> bool {
        self.subs.is_empty()
    }

    /// Registers `conn`, which has just been sent `state` as the `subscribe` result.
    pub fn subscribe(&mut self, conn: ConnId, out: Sender<String>, state: Value, now: Instant) {
        self.unsubscribe(conn);
        self.subs.push(Subscriber {
            conn,
            out,
            last: state,
            last_at: now,
        });
    }

    pub fn unsubscribe(&mut self, conn: ConnId) {
        self.subs.retain(|s| s.conn != conn);
    }

    /// Sends `state` to every subscriber that has not seen it, at most once per
    /// [`STATE_INTERVAL`]. Returns how long until the next call is due when a subscriber had
    /// to wait; that call (with the state of that moment) sends the latest state only.
    pub fn publish(&mut self, state: &Value, now: Instant) -> Option<Duration> {
        let mut wait: Option<Duration> = None;
        let mut line: Option<String> = None;
        self.subs.retain_mut(|s| {
            if s.last == *state {
                return true;
            }
            let due = s.last_at + STATE_INTERVAL;
            if now < due {
                let w = due - now;
                wait = Some(wait.map_or(w, |x| x.min(w)));
                return true;
            }
            let text = line.get_or_insert_with(|| state_notification(state)).clone();
            s.last = state.clone();
            s.last_at = now;
            // A closed writer means the connection is gone.
            s.out.send(text).is_ok()
        });
        wait
    }
}
