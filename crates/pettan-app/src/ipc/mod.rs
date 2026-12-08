//! Pipe server logic (spec 04 §1, §3, §5; 05 §10), independent of the transport: a
//! connection is any `Read` for the incoming lines plus a channel to its writer thread, and
//! the UI thread is reached through a [`UiPort`]. The Win32 pipe itself is in `win/pipe.rs`.

pub mod control;
pub mod framing;
pub mod handshake;

#[cfg(test)]
mod tests;

use crate::app::{App, Request};
use control::{ControlAction, StateHub};
use framing::LineReader;
use handshake::Hello;
use pettan_core::command::Command;
use pettan_core::history::Origin;
use pettan_core::mcp::{format_call_result, McpAction, McpConnection};
use serde_json::{json, Value};
use std::io::{self, Read};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A client must send its handshake within this time (spec 04 §1.4).
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// Identifies a connection for the lifetime of the server.
pub type ConnId = u64;

/// What connection threads hand to the UI thread (spec 05 §3 `WM_APP_REQUEST`).
pub enum UiMessage {
    /// A command for `App::dispatch`.
    Request(Request),
    /// A control connection subscribes to `state` (spec 04 §5.2). The UI thread answers
    /// `id` with the current state.
    Subscribe {
        conn: ConnId,
        out: Sender<String>,
        id: Option<Value>,
    },
    /// Stops notifications; `reply` gets `{}` (absent when the connection closed).
    Unsubscribe {
        conn: ConnId,
        reply: Option<(Sender<String>, Value)>,
    },
    /// Bring the window to the front, restoring it if minimised (spec 04 §1.4 `activate`).
    Activate,
}

/// Queues a message for the UI thread and wakes it (`PostMessageW(WM_APP_REQUEST)`).
pub type UiPort = Arc<dyn Fn(UiMessage) + Send + Sync>;

/// One accepted connection, as its reader thread sees it.
pub struct Connection {
    pub id: ConnId,
    pub ui: UiPort,
    /// To this connection's writer thread. Replies hold clones; the writer ends when the
    /// last one is dropped.
    pub out: Sender<String>,
}

impl Connection {
    fn send(&self, line: String) {
        // A failed send means the writer already hit a broken pipe; the read loop sees the
        // end of the stream next.
        let _ = self.out.send(line);
    }
}

/// The reader side of a connection (spec 04 §1.5): handshake, then the role's loop until the
/// client closes. Never waits for the UI thread. `handshake_read` runs once the first line
/// has arrived, to lift the 5 s timeout. An error means the connection must be dropped
/// (a line over 64 MiB or a failed read).
pub fn serve<R: Read>(reader: R, conn: &Connection, handshake_read: impl FnOnce()) -> io::Result<()> {
    let mut lines = LineReader::new(reader);
    let first = loop {
        match lines.next_line()? {
            None => return Ok(()),
            Some(l) if l.iter().all(u8::is_ascii_whitespace) => continue,
            Some(l) => break l,
        }
    };
    handshake_read();
    let hello = match handshake::parse(&first) {
        Ok(h) => h,
        Err(refusal) => {
            conn.send(refusal);
            return Ok(());
        }
    };
    match hello {
        Hello::Open { paths, activate } => {
            // Fire and forget: failures are toasts on screen (spec 04 §1.4, 05 §4).
            for path in paths {
                (conn.ui)(UiMessage::Request(Request::new(
                    Command::OpenImage { path },
                    Origin::Open,
                )));
            }
            if activate {
                (conn.ui)(UiMessage::Activate);
            }
            conn.send(handshake::accept());
            Ok(())
        }
        Hello::Mcp => {
            conn.send(handshake::accept());
            serve_mcp(&mut lines, conn)
        }
        Hello::Control => {
            conn.send(handshake::accept());
            let mut subscribed = false;
            let r = serve_control(&mut lines, conn, &mut subscribed);
            if subscribed {
                (conn.ui)(UiMessage::Unsubscribe {
                    conn: conn.id,
                    reply: None,
                });
            }
            r
        }
    }
}

fn utf8(line: &[u8]) -> std::borrow::Cow<'_, str> {
    // Invalid UTF-8 is replaced; the JSON parser then answers with a parse error.
    String::from_utf8_lossy(line)
}

fn serve_mcp<R: Read>(lines: &mut LineReader<R>, conn: &Connection) -> io::Result<()> {
    let mut mcp = McpConnection::new();
    while let Some(line) = lines.next_line()? {
        match mcp.handle_line(&utf8(&line)) {
            McpAction::Reply(s) => conn.send(s),
            McpAction::Call { id, command } => {
                // The closure runs on the UI thread; it carries copies of what it needs
                // (spec 04 §1.5).
                let version = mcp.protocol_version();
                let out = conn.out.clone();
                let reply = Box::new(move |r| {
                    let _ = out.send(format_call_result(version, id, r));
                });
                (conn.ui)(UiMessage::Request(Request::with_reply(
                    command,
                    Origin::Mcp,
                    reply,
                )));
            }
            McpAction::None => {}
        }
    }
    Ok(())
}

fn serve_control<R: Read>(
    lines: &mut LineReader<R>,
    conn: &Connection,
    subscribed: &mut bool,
) -> io::Result<()> {
    while let Some(line) = lines.next_line()? {
        match control::handle_line(&utf8(&line)) {
            ControlAction::Reply(s) => conn.send(s),
            ControlAction::Execute { id, command } => {
                let req = match id {
                    Some(id) => {
                        let out = conn.out.clone();
                        let reply = Box::new(move |r| {
                            let _ = out.send(control::format_execute(id, r));
                        });
                        Request::with_reply(command, Origin::Control, reply)
                    }
                    None => Request::new(command, Origin::Control),
                };
                (conn.ui)(UiMessage::Request(req));
            }
            ControlAction::Subscribe { id } => {
                *subscribed = true;
                (conn.ui)(UiMessage::Subscribe {
                    conn: conn.id,
                    out: conn.out.clone(),
                    id,
                });
            }
            ControlAction::Unsubscribe { id } => {
                *subscribed = false;
                (conn.ui)(UiMessage::Unsubscribe {
                    conn: conn.id,
                    reply: id.map(|id| (conn.out.clone(), id)),
                });
            }
            ControlAction::None => {}
        }
    }
    Ok(())
}

/// Handles one message on the UI thread. Returns `true` when the window should come to the
/// front (the caller owns the window).
pub fn handle_ui_message(app: &mut App, hub: &mut StateHub, msg: UiMessage, now: Instant) -> bool {
    match msg {
        UiMessage::Request(req) => app.dispatch(req),
        UiMessage::Subscribe { conn, out, id } => {
            let state = control::state_json(app);
            if let Some(id) = id {
                let _ = out.send(control::result_line(id, state.clone()));
            }
            hub.subscribe(conn, out, state, now);
        }
        UiMessage::Unsubscribe { conn, reply } => {
            hub.unsubscribe(conn);
            if let Some((out, id)) = reply {
                let _ = out.send(control::result_line(id, json!({})));
            }
        }
        UiMessage::Activate => return true,
    }
    false
}

/// After any change on the UI thread (spec 05 §4 `after_change`): notify subscribers.
/// Returns when to call again for a throttled notification (spec 04 §5.2).
pub fn publish_state(app: &App, hub: &mut StateHub, now: Instant) -> Option<Duration> {
    if hub.is_empty() {
        return None;
    }
    hub.publish(&control::state_json(app), now)
}
