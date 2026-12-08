//! The bridge answers the MCP client itself until a tool is called (spec 04 §2, issue #21).
//!
//! MCP clients start every registered server when they start, and send `initialize` and
//! `tools/list` at once. Connecting to pettan at that point would launch pettan.exe (and open
//! its window) every time Claude Desktop or Claude Code starts. The bridge therefore runs the
//! same protocol handling as pettan itself (`pettan_core::mcp`) for everything that needs no
//! document, and connects only for the first `tools/call`. It then replays `initialize` on
//! the new connection and relays lines unchanged from there on.

use pettan_core::mcp::{format_call_result, McpAction, McpConnection};
use pettan_core::{Error, ErrorCode};
use serde_json::Value;

/// What to do with one line from the MCP client.
#[derive(Debug, PartialEq)]
pub enum Step {
    /// Write this line (without its `\n`) to stdout.
    Reply(String),
    /// Nothing to send (notifications, responses, empty lines).
    Nothing,
    /// The line calls a tool: connect to pettan (launching it if needed), [`Deferred::replay`],
    /// then forward the line.
    Connect,
}

/// Protocol state before pettan is connected.
#[derive(Debug, Default)]
pub struct Deferred {
    conn: McpConnection,
    /// The client's `initialize` request, replayed on the pipe before the first call.
    initialize: Option<String>,
}

/// `notifications/initialized`, sent after the replayed `initialize` (MCP lifecycle).
pub const INITIALIZED: &str = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;

fn method(line: &str) -> Option<String> {
    let v: Value = serde_json::from_str(line).ok()?;
    v.get("method")?.as_str().map(str::to_string)
}

impl Deferred {
    pub fn new() -> Deferred {
        Deferred::default()
    }

    pub fn on_line(&mut self, line: &[u8]) -> Step {
        let text = String::from_utf8_lossy(line);
        let text = text.trim();
        match self.conn.handle_line(text) {
            McpAction::Reply(reply) => {
                if self.conn.is_initialized() && method(text).as_deref() == Some("initialize") {
                    self.initialize = Some(text.to_string());
                }
                Step::Reply(reply)
            }
            // `tools/call` is only a `Call` after `initialize`, with a known tool and valid
            // arguments; everything else was answered above, exactly as pettan would.
            McpAction::Call { .. } => Step::Connect,
            McpAction::None => Step::Nothing,
        }
    }

    /// The lines that bring a new pipe connection to where the client is: its `initialize`
    /// request (the answer is read and dropped: the client has had one) and
    /// [`INITIALIZED`]. `Connect` comes only after `initialize`, so it is there.
    pub fn replay(&self) -> Option<&str> {
        self.initialize.as_deref()
    }

    /// The answer to a `tools/call` when pettan cannot be reached: a tool error the model
    /// can read and pass on. The bridge stays as it is, so the next call tries again.
    pub fn unreachable(&self, line: &[u8], message: &str) -> String {
        let id = serde_json::from_slice::<Value>(line)
            .ok()
            .and_then(|v| v.get("id").cloned())
            .unwrap_or(Value::Null);
        let error = Error::new(ErrorCode::Io, format!("pettan に接続できませんでした: {message}"));
        format_call_result(self.conn.protocol_version(), id, Err(error))
    }
}

/// Whether the answer to the replayed `initialize` accepted it.
pub fn initialize_ok(reply: &[u8]) -> bool {
    serde_json::from_slice::<Value>(reply).is_ok_and(|v| v.get("result").is_some_and(Value::is_object))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn line(v: Value) -> Vec<u8> {
        v.to_string().into_bytes()
    }

    fn reply(step: Step) -> Value {
        match step {
            Step::Reply(r) => serde_json::from_str(&r).unwrap(),
            other => panic!("expected a reply: {other:?}"),
        }
    }

    #[test]
    fn answers_the_handshake_and_lists_tools_without_pettan() {
        let mut d = Deferred::new();
        let init = line(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}}));
        let r = reply(d.on_line(&init));
        assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(r["result"]["serverInfo"]["name"], "pettan");
        assert_eq!(r["result"]["instructions"], pettan_core::mcp::INSTRUCTIONS);
        assert_eq!(d.replay(), Some(std::str::from_utf8(&init).unwrap()));

        assert_eq!(d.on_line(INITIALIZED.as_bytes()), Step::Nothing);
        let r = reply(d.on_line(&line(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}))));
        // The same list pettan answers with.
        assert_eq!(r["result"]["tools"], json!(pettan_core::mcp::tools::list()));
        let r = reply(d.on_line(&line(json!({"jsonrpc": "2.0", "id": "p", "method": "ping"}))));
        assert_eq!(r, json!({"jsonrpc": "2.0", "id": "p", "result": {}}));
        let r = reply(d.on_line(&line(
            json!({"jsonrpc": "2.0", "id": 3, "method": "prompts/list"}),
        )));
        assert_eq!(r["error"]["code"], -32601);
        assert_eq!(d.on_line(b"\n"), Step::Nothing);
    }

    #[test]
    fn a_tool_call_needs_pettan() {
        let mut d = Deferred::new();
        let call = line(json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call",
            "params": {"name": "list_documents", "arguments": {}}}));
        // Before `initialize` it is refused like pettan does, without connecting.
        assert_eq!(reply(d.on_line(&call))["error"]["code"], -32002);
        d.on_line(&line(
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
        ));
        assert_eq!(d.on_line(&call), Step::Connect);
        // Unknown tools and bad arguments are answered here too.
        let unknown =
            line(json!({"jsonrpc": "2.0", "id": 8, "method": "tools/call", "params": {"name": "nope"}}));
        assert_eq!(reply(d.on_line(&unknown))["error"]["code"], -32602);
        let bad = line(json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call",
            "params": {"name": "open_image", "arguments": {}}}));
        assert_eq!(reply(d.on_line(&bad))["result"]["isError"], true);

        // Unreachable: a tool error with the call's id.
        let r: Value = serde_json::from_str(&d.unreachable(&call, "10 秒以内に応答しませんでした")).unwrap();
        assert_eq!(r["id"], 7);
        assert_eq!(r["result"]["isError"], true);
        assert_eq!(r["result"]["structuredContent"]["error"]["code"], "io");
    }

    #[test]
    fn replayed_initialize_reply() {
        assert!(initialize_ok(
            br#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18"}}"#
        ));
        assert!(!initialize_ok(
            br#"{"jsonrpc":"2.0","id":1,"error":{"code":-32600}}"#
        ));
        assert!(!initialize_ok(b"garbage"));
    }
}
