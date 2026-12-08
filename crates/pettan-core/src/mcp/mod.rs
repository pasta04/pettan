//! MCP protocol handling without I/O (spec 04 §3). The caller owns the transport (stdio or a
//! pipe) and the execution of commands; this module only turns lines into actions and results
//! into lines.

pub mod tools;

#[cfg(test)]
mod tests;

use crate::command::{Command, CommandOutput};
use crate::error::Error;
use base64::Engine as _;
use serde_json::{json, Map, Value};

/// MCP protocol revisions this server speaks, oldest first (spec 04 §3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProtocolVersion {
    V2024_11_05,
    V2025_03_26,
    V2025_06_18,
    V2025_11_25,
}

impl ProtocolVersion {
    /// Supported revisions, preferred (newest) first.
    pub const SUPPORTED: [ProtocolVersion; 4] = [
        ProtocolVersion::V2025_11_25,
        ProtocolVersion::V2025_06_18,
        ProtocolVersion::V2025_03_26,
        ProtocolVersion::V2024_11_05,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ProtocolVersion::V2024_11_05 => "2024-11-05",
            ProtocolVersion::V2025_03_26 => "2025-03-26",
            ProtocolVersion::V2025_06_18 => "2025-06-18",
            ProtocolVersion::V2025_11_25 => "2025-11-25",
        }
    }

    pub fn parse(s: &str) -> Option<ProtocolVersion> {
        Self::SUPPORTED.into_iter().find(|v| v.as_str() == s)
    }

    /// The revision to answer with: the requested one if supported, else the newest (spec 04 §3.2).
    pub fn negotiate(requested: Option<&str>) -> ProtocolVersion {
        requested.and_then(Self::parse).unwrap_or(Self::SUPPORTED[0])
    }

    /// `structuredContent` in tool results exists since 2025-06-18 (spec 04 §3.3).
    pub fn has_structured_content(self) -> bool {
        self >= ProtocolVersion::V2025_06_18
    }
}

/// What the caller should do with one incoming line.
#[derive(Debug)]
pub enum McpAction {
    /// Write this line back as is.
    Reply(String),
    /// Execute `command` and pass the outcome to [`format_call_result`] with this `id`.
    Call { id: Value, command: Command },
    /// Nothing to send (notifications, responses, empty lines).
    None,
}

/// Per-connection protocol state: whether `initialize` happened and the agreed revision.
#[derive(Debug, Clone)]
pub struct McpConnection {
    initialized: bool,
    version: ProtocolVersion,
}

impl Default for McpConnection {
    fn default() -> Self {
        Self::new()
    }
}

// JSON-RPC error codes (spec 04 §3.1).
pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const SERVER_NOT_INITIALIZED: i64 = -32002;

/// The `instructions` text returned by `initialize` (spec 04 §3.2, verbatim).
pub const INSTRUCTIONS: &str =
    "pettan は画像編集ソフトです。ツールで行った編集は GUI に即座に反映され、利用者は元に戻せます。

座標: 単位はドキュメントの現在のキャンバスのピクセル。原点は左上、x は右、y は下。
角度: 度。時計回りが正。回転矩形は {cx, cy, width, height, angle}。
document_id を省略すると、アクティブなタブが対象になります。

スキャン画像から原稿を切り出す手順:
1. open_image で開く
2. detect_regions で原稿を検出する
3. get_preview(overlay: \"regions\") で検出結果を目で確認する
4. 問題なければ extract_regions。検出が不正確な領域は、get_preview(overlay: \"grid\") で座標を読み取り、
   regions に回転矩形を指定して extract_regions する
5. 切り出した各ドキュメントを get_preview で確認し、必要なら rotate / crop / set_adjustments で直す
6. export で保存する

検出は、スキャナーの台のような一様な背景を前提にしています。机の上などをカメラで撮った写真(模様のある背景、
遠近のゆがみ)では検出できません。その場合は get_preview(overlay: \"grid\") で座標を読み取り、regions を指定してください。

get_preview の画像は縮小されています。応答の scale を掛けるとキャンバス座標になります
(キャンバス x = region.x + プレビュー x × scale)。細部は region を指定して拡大して確認してください。";

fn rpc_result(id: Value, result: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string()
}

fn rpc_error(id: Value, code: i64, message: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}).to_string()
}

impl McpConnection {
    pub fn new() -> Self {
        McpConnection {
            initialized: false,
            version: ProtocolVersion::SUPPORTED[0],
        }
    }

    pub fn is_initialized(&self) -> bool {
        self.initialized
    }

    /// The agreed revision (the newest until `initialize` says otherwise).
    pub fn protocol_version(&self) -> ProtocolVersion {
        self.version
    }

    /// Interprets one line of JSON-RPC (spec 04 §3.1). Never fails: malformed input becomes an
    /// error reply.
    pub fn handle_line(&mut self, line: &str) -> McpAction {
        let line = line.trim();
        if line.is_empty() {
            return McpAction::None;
        }
        let msg: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => return McpAction::Reply(rpc_error(Value::Null, PARSE_ERROR, "Parse error")),
        };
        let Value::Object(obj) = msg else {
            // Batches (arrays) are not supported, nor are bare values.
            return McpAction::Reply(rpc_error(Value::Null, INVALID_REQUEST, "Invalid Request"));
        };
        let id = obj.get("id").cloned();
        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            if obj.contains_key("result") || obj.contains_key("error") {
                // A response to a request we never send; nothing to do.
                return McpAction::None;
            }
            return McpAction::Reply(rpc_error(
                id.unwrap_or(Value::Null),
                INVALID_REQUEST,
                "Invalid Request",
            ));
        };
        let Some(id) = id else {
            // Notifications: `notifications/initialized` needs nothing, cancellation is optional
            // (a headless call finishes before the next line is read), others are ignored.
            return McpAction::None;
        };
        if !matches!(id, Value::String(_) | Value::Number(_)) {
            return McpAction::Reply(rpc_error(Value::Null, INVALID_REQUEST, "Invalid Request"));
        }
        let params = obj.get("params").cloned().unwrap_or(Value::Null);
        match method {
            "initialize" => {
                let requested = params.get("protocolVersion").and_then(Value::as_str);
                self.version = ProtocolVersion::negotiate(requested);
                self.initialized = true;
                McpAction::Reply(rpc_result(
                    id,
                    json!({
                        "protocolVersion": self.version.as_str(),
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "pettan", "version": crate::VERSION},
                        "instructions": INSTRUCTIONS,
                    }),
                ))
            }
            "ping" => McpAction::Reply(rpc_result(id, json!({}))),
            "tools/list" | "tools/call" if !self.initialized => {
                McpAction::Reply(rpc_error(id, SERVER_NOT_INITIALIZED, "Server not initialized"))
            }
            "tools/list" => McpAction::Reply(rpc_result(id, json!({"tools": tools::list()}))),
            "tools/call" => self.tools_call(id, &params),
            _ => McpAction::Reply(rpc_error(id, METHOD_NOT_FOUND, "Method not found")),
        }
    }

    fn tools_call(&self, id: Value, params: &Value) -> McpAction {
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return McpAction::Reply(rpc_error(id, INVALID_PARAMS, "Invalid params: name is required"));
        };
        if !tools::is_tool(name) {
            return McpAction::Reply(rpc_error(id, INVALID_PARAMS, &format!("Unknown tool: {name}")));
        }
        // Argument problems are tool results, not JSON-RPC errors, so the model can read the
        // message and fix the call (spec 04 §3.3).
        match tools::to_command(name, params.get("arguments")) {
            Ok(command) => McpAction::Call { id, command },
            Err(e) => McpAction::Reply(format_call_result(self.version, id, Err(e))),
        }
    }
}

/// Formats the outcome of a `tools/call` as a complete JSON-RPC response line (spec 04 §3.3).
/// Depends only on `version`, so it can run on any thread.
pub fn format_call_result(
    version: ProtocolVersion,
    id: Value,
    result: Result<CommandOutput, Error>,
) -> String {
    rpc_result(id, call_result_value(version, result))
}

/// The `result` object of a `tools/call` response.
pub fn call_result_value(version: ProtocolVersion, result: Result<CommandOutput, Error>) -> Value {
    let mut out = Map::new();
    let mut content = Vec::new();
    let (structured, is_error) = match result {
        Ok(output) => {
            if let Some(img) = &output.image {
                content.push(json!({
                    "type": "image",
                    "data": base64::engine::general_purpose::STANDARD.encode(&img.bytes),
                    "mimeType": img.mime_type,
                }));
            }
            content.push(json!({"type": "text", "text": output.json.to_string()}));
            (output.json, false)
        }
        Err(e) => {
            content.push(json!({"type": "text", "text": e.message}));
            (
                json!({"error": {"code": e.code.as_str(), "message": e.message}}),
                true,
            )
        }
    };
    out.insert("content".into(), Value::Array(content));
    if version.has_structured_content() {
        out.insert("structuredContent".into(), structured);
    }
    out.insert("isError".into(), Value::Bool(is_error));
    Value::Object(out)
}
