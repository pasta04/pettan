use super::*;
use crate::codec::{io_error, Codec, Decoded, EncodeBuffer, EncodeOptions, FileFormat};
use crate::command::OutputImage;
use crate::error::{ErrorCode, Result};
use crate::history::Origin;
use crate::params::ParamKind;
use crate::session::Session;
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------------------------
// McpConnection (spec 04 §6 row 1)
// ---------------------------------------------------------------------------------------------

fn reply(conn: &mut McpConnection, line: &str) -> Value {
    match conn.handle_line(line) {
        McpAction::Reply(s) => {
            assert!(!s.contains('\n'), "one line: {s}");
            serde_json::from_str(&s).unwrap()
        }
        other => panic!("expected a reply to {line}, got {other:?}"),
    }
}

fn initialized(version: &str) -> McpConnection {
    let mut c = McpConnection::new();
    let r = reply(
        &mut c,
        &json!({"jsonrpc": "2.0", "id": 0, "method": "initialize",
                "params": {"protocolVersion": version, "capabilities": {},
                           "clientInfo": {"name": "test", "version": "0"}}})
        .to_string(),
    );
    assert!(r["result"].is_object(), "{r}");
    c
}

fn error_code(v: &Value) -> i64 {
    v["error"]["code"]
        .as_i64()
        .unwrap_or_else(|| panic!("not an error: {v}"))
}

#[test]
fn initialize_negotiates_version() {
    for (asked, agreed) in [
        ("2025-06-18", "2025-06-18"),
        ("2024-11-05", "2024-11-05"),
        ("2025-03-26", "2025-03-26"),
        ("2025-11-25", "2025-11-25"),
        ("1999-01-01", "2025-11-25"),
    ] {
        let mut c = McpConnection::new();
        let r = reply(
            &mut c,
            &format!(
                r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"protocolVersion":"{asked}"}}}}"#
            ),
        );
        assert_eq!(r["jsonrpc"], "2.0");
        assert_eq!(r["id"], 1);
        assert_eq!(r["result"]["protocolVersion"], agreed);
        assert_eq!(c.protocol_version().as_str(), agreed);
        assert_eq!(r["result"]["capabilities"], json!({"tools": {}}));
        assert_eq!(r["result"]["serverInfo"]["name"], "pettan");
        assert_eq!(r["result"]["serverInfo"]["version"], crate::VERSION);
        assert_eq!(r["result"]["instructions"], INSTRUCTIONS);
    }
    // No version at all: the newest.
    let mut c = McpConnection::new();
    let r = reply(
        &mut c,
        r#"{"jsonrpc":"2.0","id":"a","method":"initialize","params":{}}"#,
    );
    assert_eq!(r["id"], "a");
    assert_eq!(r["result"]["protocolVersion"], "2025-11-25");
}

#[test]
fn tools_list_has_every_tool() {
    let mut c = initialized("2025-06-18");
    assert!(matches!(
        c.handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#),
        McpAction::None
    ));
    let r = reply(&mut c, r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#);
    let tools = r["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 26);
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, tools::TOOL_NAMES);
    for t in tools {
        assert!(!t["description"].as_str().unwrap().is_empty(), "{t}");
        assert_eq!(t["inputSchema"]["type"], "object");
        assert_eq!(t["inputSchema"]["additionalProperties"], false);
        assert!(t.get("outputSchema").is_none());
    }
    assert!(r["result"].get("nextCursor").is_none());
}

#[test]
fn errors_at_protocol_level() {
    let mut c = McpConnection::new();
    // Parse error.
    let r = reply(&mut c, "{not json");
    assert_eq!(
        r,
        json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}})
    );
    // Batches are not supported.
    let r = reply(&mut c, r#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#);
    assert_eq!(error_code(&r), INVALID_REQUEST);
    assert_eq!(r["id"], Value::Null);
    // Before initialize: tools/* are refused, ping works.
    let r = reply(&mut c, r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#);
    assert_eq!(error_code(&r), SERVER_NOT_INITIALIZED);
    let r = reply(
        &mut c,
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"undo"}}"#,
    );
    assert_eq!(error_code(&r), SERVER_NOT_INITIALIZED);
    let r = reply(&mut c, r#"{"jsonrpc":"2.0","id":5,"method":"ping"}"#);
    assert_eq!(r["result"], json!({}));
    // Unknown method (request) and unknown notification.
    let r = reply(&mut c, r#"{"jsonrpc":"2.0","id":6,"method":"resources/list"}"#);
    assert_eq!(error_code(&r), METHOD_NOT_FOUND);
    assert_eq!(r["id"], 6);
    assert!(matches!(
        c.handle_line(r#"{"jsonrpc":"2.0","method":"notifications/whatever"}"#),
        McpAction::None
    ));
    assert!(matches!(
        c.handle_line(r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":1}}"#),
        McpAction::None
    ));
    // Empty lines and stray responses are ignored; CRLF is accepted.
    assert!(matches!(c.handle_line("   \r"), McpAction::None));
    assert!(matches!(
        c.handle_line(r#"{"jsonrpc":"2.0","id":9,"result":{}}"#),
        McpAction::None
    ));
    let r = reply(&mut c, "{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"ping\"}\r");
    assert_eq!(r["id"], 7);
    // No method and no result: invalid request.
    let r = reply(&mut c, r#"{"jsonrpc":"2.0","id":8}"#);
    assert_eq!(error_code(&r), INVALID_REQUEST);
}

#[test]
fn tools_call_conversion() {
    let mut c = initialized("2025-06-18");
    // Unknown tool, including commands that exist but are not exposed.
    for name in [
        "no_such_tool",
        "nudge_angle",
        "export_quick",
        "set_zoom",
        "auto_extract",
    ] {
        let r = reply(
            &mut c,
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name": name, "arguments": {}}})
                .to_string(),
        );
        assert_eq!(error_code(&r), INVALID_PARAMS);
        assert_eq!(r["error"]["message"], format!("Unknown tool: {name}"));
    }
    // A valid call becomes a command.
    match c.handle_line(
        r#"{"jsonrpc":"2.0","id":"x","method":"tools/call","params":{"name":"rotate","arguments":{"angle":2.5,"mode":"crop"}}}"#,
    ) {
        McpAction::Call { id, command } => {
            assert_eq!(id, json!("x"));
            assert!(matches!(command, Command::Rotate { angle, .. } if angle == 2.5));
        }
        other => panic!("{other:?}"),
    }
    // Missing arguments are an empty object.
    assert!(matches!(
        c.handle_line(r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_documents"}}"#),
        McpAction::Call {
            command: Command::ListDocuments {},
            ..
        }
    ));
    // Schema mismatches are tool results with invalid_argument, not JSON-RPC errors.
    for args in [
        json!({}),                           // missing angle
        json!({"angle": "ten"}),             // wrong type
        json!({"angle": 1, "bogus": true}),  // unknown field
        json!({"angle": 1, "type": "flip"}), // `type` is not an argument
        json!([1, 2]),                       // not an object
    ] {
        let r = reply(
            &mut c,
            &json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"rotate","arguments": args}})
                .to_string(),
        );
        let res = &r["result"];
        assert_eq!(res["isError"], true, "{args}: {r}");
        assert_eq!(res["structuredContent"]["error"]["code"], "invalid_argument");
        assert!(res["content"][0]["text"].as_str().unwrap().contains("rotate"));
    }
    // Exclusive arguments are checked too.
    let r = reply(
        &mut c,
        &json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"crop","arguments": {}}})
            .to_string(),
    );
    assert_eq!(
        r["result"]["structuredContent"]["error"]["code"],
        "invalid_argument"
    );
    // Missing name.
    let r = reply(
        &mut c,
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{}}"#,
    );
    assert_eq!(error_code(&r), INVALID_PARAMS);
}

#[test]
fn call_result_format() {
    let out = CommandOutput {
        json: json!({"document_id": 1, "width": 10}),
        image: Some(OutputImage {
            bytes: vec![1, 2, 3],
            mime_type: "image/jpeg",
        }),
    };
    let new: Value = serde_json::from_str(&format_call_result(
        ProtocolVersion::V2025_06_18,
        json!(7),
        Ok(out.clone()),
    ))
    .unwrap();
    assert_eq!(new["id"], 7);
    let res = &new["result"];
    assert_eq!(
        res["content"][0],
        json!({"type": "image", "data": "AQID", "mimeType": "image/jpeg"})
    );
    assert_eq!(res["content"][1]["type"], "text");
    let text: Value = serde_json::from_str(res["content"][1]["text"].as_str().unwrap()).unwrap();
    assert_eq!(text, out.json);
    assert_eq!(res["structuredContent"], out.json);
    assert_eq!(res["isError"], false);

    // Older revisions have no structuredContent.
    let old = call_result_value(ProtocolVersion::V2025_03_26, Ok(out));
    assert!(old.get("structuredContent").is_none());
    assert_eq!(old["content"].as_array().unwrap().len(), 2);

    let err = Error::new(ErrorCode::FileExists, "ファイルがすでにあります");
    let res = call_result_value(ProtocolVersion::V2025_11_25, Err(err.clone()));
    assert_eq!(
        res,
        json!({
            "content": [{"type": "text", "text": "ファイルがすでにあります"}],
            "structuredContent": {"error": {"code": "file_exists", "message": "ファイルがすでにあります"}},
            "isError": true,
        })
    );
    let res = call_result_value(ProtocolVersion::V2024_11_05, Err(err));
    assert_eq!(
        res,
        json!({"content": [{"type": "text", "text": "ファイルがすでにあります"}], "isError": true})
    );
}

// ---------------------------------------------------------------------------------------------
// Schema consistency (spec 04 §4.1, §6 row 2)
// ---------------------------------------------------------------------------------------------

/// Keywords the schemas may use. Keeping this list closed means the small validator below
/// really checks everything the schemas promise.
const KEYWORDS: &[&str] = &[
    "type",
    "description",
    "properties",
    "required",
    "additionalProperties",
    "items",
    "enum",
    "minimum",
    "maximum",
    "default",
    "pattern",
];

fn check_schema_shape(s: &Value, path: &str) {
    let obj = s
        .as_object()
        .unwrap_or_else(|| panic!("{path}: schema must be an object"));
    for k in obj.keys() {
        assert!(KEYWORDS.contains(&k.as_str()), "{path}: unsupported keyword {k}");
    }
    assert!(
        obj.get("description")
            .and_then(Value::as_str)
            .is_some_and(|d| !d.is_empty())
            || path.ends_with(']'),
        "{path}: every property needs a description"
    );
    if let Some(props) = obj.get("properties") {
        assert_eq!(obj["type"], "object", "{path}");
        assert_eq!(obj["additionalProperties"], false, "{path}");
        for (k, v) in props.as_object().unwrap() {
            check_schema_shape(v, &format!("{path}.{k}"));
        }
        for r in obj
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            assert!(
                props.get(r.as_str().unwrap()).is_some(),
                "{path}: required {r} is not a property"
            );
        }
    }
    if let Some(items) = obj.get("items") {
        check_schema_shape(items, &format!("{path}[]"));
    }
    if let Some(d) = obj.get("default") {
        validate(s, d, &format!("{path} (default)")).unwrap();
    }
}

/// A minimal JSON Schema validator for the keywords in [`KEYWORDS`].
fn validate(s: &Value, v: &Value, path: &str) -> std::result::Result<(), String> {
    let fail = |m: &str| Err(format!("{path}: {m} ({v})"));
    if let Some(t) = s.get("type").and_then(Value::as_str) {
        let ok = match t {
            "object" => v.is_object(),
            "array" => v.is_array(),
            "string" => v.is_string(),
            "boolean" => v.is_boolean(),
            "number" => v.is_number(),
            "integer" => v.is_i64() || v.is_u64(),
            _ => return fail(&format!("unknown type {t}")),
        };
        if !ok {
            return fail(&format!("expected {t}"));
        }
    }
    if let Some(e) = s.get("enum").and_then(Value::as_array) {
        if !e.contains(v) {
            return fail("not in enum");
        }
    }
    if let (Some(min), Some(x)) = (s.get("minimum").and_then(Value::as_f64), v.as_f64()) {
        if x < min {
            return fail("below minimum");
        }
    }
    if let (Some(max), Some(x)) = (s.get("maximum").and_then(Value::as_f64), v.as_f64()) {
        if x > max {
            return fail("above maximum");
        }
    }
    if let Some(p) = s.get("pattern").and_then(Value::as_str) {
        // The only pattern in use is the #rrggbb colour.
        assert_eq!(p, "^#[0-9a-fA-F]{6}$");
        let ok = v
            .as_str()
            .and_then(|x| x.strip_prefix('#'))
            .is_some_and(|h| h.len() == 6 && h.chars().all(|c| c.is_ascii_hexdigit()));
        if !ok {
            return fail("does not match pattern");
        }
    }
    if let Some(obj) = v.as_object() {
        let props = s.get("properties").and_then(Value::as_object);
        for r in s.get("required").and_then(Value::as_array).into_iter().flatten() {
            if !obj.contains_key(r.as_str().unwrap()) {
                return fail(&format!("missing required {r}"));
            }
        }
        for (k, x) in obj {
            match props.and_then(|p| p.get(k)) {
                Some(ps) => validate(ps, x, &format!("{path}.{k}"))?,
                None if s.get("additionalProperties") == Some(&Value::Bool(false)) => {
                    return fail(&format!("unknown property {k}"))
                }
                None => {}
            }
        }
    }
    if let (Some(items), Some(arr)) = (s.get("items"), v.as_array()) {
        for (i, x) in arr.iter().enumerate() {
            validate(items, x, &format!("{path}[{i}]"))?;
        }
    }
    Ok(())
}

/// Collects the dotted paths of every object property in `s`.
fn schema_paths(s: &Value, prefix: &str, out: &mut Vec<String>) {
    if let Some(props) = s.get("properties").and_then(Value::as_object) {
        for (k, v) in props {
            let p = if prefix.is_empty() {
                k.clone()
            } else {
                format!("{prefix}.{k}")
            };
            out.push(p.clone());
            schema_paths(v, &p, out);
        }
    }
    if let Some(items) = s.get("items") {
        schema_paths(items, &format!("{prefix}[]"), out);
    }
}

fn value_paths(v: &Value, prefix: &str, out: &mut Vec<String>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                let p = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                out.push(p.clone());
                value_paths(x, &p, out);
            }
        }
        Value::Array(a) => {
            for x in a {
                value_paths(x, &format!("{prefix}[]"), out);
            }
        }
        _ => {}
    }
}

/// Codec for these tests: decodes any existing file as a small smooth texture, writes raw
/// bytes. Exercises the session without depending on the `image-codec` feature.
struct FakeCodec;

impl Codec for FakeCodec {
    fn decode_file(&self, path: &Path) -> Result<Decoded> {
        std::fs::metadata(path).map_err(|e| io_error(path, &e))?;
        Ok(Decoded {
            image: crate::synth_texture_for_tests(96, 64),
            dpi: (96.0, 96.0),
            icc: None,
            format: FileFormat::Png,
        })
    }
    fn encode_file(&self, buf: &EncodeBuffer, _: &EncodeOptions, path: &Path) -> Result<u64> {
        std::fs::write(path, &buf.data).map_err(|e| io_error(path, &e))?;
        Ok(buf.data.len() as u64)
    }
    fn encode_memory(&self, buf: &EncodeBuffer, _: &EncodeOptions) -> Result<Vec<u8>> {
        Ok(buf.data.clone())
    }
}

/// Ids and paths available to the examples after [`setup`].
struct Ctx {
    dir: PathBuf,
    image: String,
    doc: u64,
    image_layer: u64,
    adj_layer: u64,
    /// Number of regions found by detect_regions, or None while detection is unsupported.
    regions: Option<usize>,
}

impl Ctx {
    fn out(&self, name: &str) -> String {
        self.dir.join(name).to_string_lossy().into_owned()
    }
}

/// Runs a tool exactly as the MCP server does: arguments → command → execute_blocking.
fn call(s: &mut Session, name: &str, args: Value) -> Result<CommandOutput> {
    let cmd = tools::to_command(name, Some(&args))?;
    s.execute_blocking(cmd, Origin::Mcp, &FakeCodec)
}

/// A session with one document that has two layers, something to undo and something to redo.
fn setup(dir: &Path, image: &str) -> (Session, Ctx) {
    let mut s = Session::new();
    let opened = call(&mut s, "open_image", json!({"path": image})).unwrap().json;
    let doc = opened["document"]["id"].as_u64().unwrap();
    let image_layer = opened["document"]["layers"][0]["id"].as_u64().unwrap();
    let added = call(&mut s, "add_layer", json!({"kind": "adjustment"}))
        .unwrap()
        .json;
    let adj_layer = added["layer"]["id"].as_u64().unwrap();
    call(&mut s, "rotate_90", json!({"direction": "cw"})).unwrap();
    call(&mut s, "undo", json!({})).unwrap();
    // Detection may still be unimplemented (T3-2); later examples adapt to either state.
    let regions = match call(&mut s, "detect_regions", json!({})) {
        Ok(out) => Some(out.json["regions"].as_array().map_or(0, Vec::len)),
        Err(e) => {
            assert_eq!(e.code, ErrorCode::Unsupported, "{e}");
            None
        }
    };
    let ctx = Ctx {
        dir: dir.to_path_buf(),
        image: image.to_string(),
        doc,
        image_layer,
        adj_layer,
        regions,
    };
    (s, ctx)
}

/// Examples per tool: the smallest arguments the schema allows, and examples that together
/// use every property. Each is (arguments, expected error or None for success).
fn examples(name: &str, c: &Ctx) -> Vec<(Value, Option<ErrorCode>)> {
    // Commands implemented by T3-2 may still answer `unsupported`.
    let det = c.regions.is_none().then_some(ErrorCode::Unsupported);
    let rr = json!({"cx": 40, "cy": 30, "width": 30, "height": 20, "angle": 5});
    let all_values = {
        let mut top = Map::new();
        let mut bin = Map::new();
        for p in crate::params::PARAMS {
            let v = match p.kind {
                ParamKind::Number => crate::params::f32_json(p.max),
                ParamKind::Bool => json!(true),
                ParamKind::Enum(vals) => json!(vals[vals.len() - 1]),
            };
            match p.name.strip_prefix("binarize.") {
                Some(k) => bin.insert(k.into(), v),
                None => top.insert(p.name.into(), v),
            };
        }
        top.insert("binarize".into(), Value::Object(bin));
        Value::Object(top)
    };
    let d = c.doc;
    match name {
        "list_documents" => vec![(json!({}), None)],
        "open_image" => vec![(json!({"path": c.image}), None)],
        "get_document_info" => vec![(json!({}), None), (json!({"document_id": d}), None)],
        "activate_document" => vec![(json!({"document_id": d}), None)],
        "close_document" => vec![
            (json!({}), Some(ErrorCode::UnsavedChanges)),
            (json!({"document_id": d, "discard": true}), None),
        ],
        "export" => vec![
            (json!({"path": c.out("min.png")}), None),
            (
                json!({"document_id": d, "path": c.out("full.jpg"), "format": "jpeg", "quality": 80,
                       "bit_depth": "auto", "overwrite": true, "background": "#102030"}),
                None,
            ),
            (json!({"path": c.out("deep.tif"), "bit_depth": 16}), None),
        ],
        "get_preview" => vec![
            (json!({}), None),
            (
                json!({"document_id": d, "max_size": 128, "region": {"x": 4, "y": 4, "width": 40, "height": 30},
                       "overlay": "grid", "adjustments": false}),
                None,
            ),
            // Overlaying regions needs a valid detection.
            (
                json!({"overlay": "regions"}),
                c.regions.is_none().then_some(ErrorCode::InvalidArgument),
            ),
        ],
        "detect_regions" => vec![
            (json!({}), det),
            (
                json!({"document_id": d, "background": "dark", "min_area_ratio": 0.01, "max_regions": 4}),
                det,
            ),
        ],
        "extract_regions" => vec![
            // Without a valid detection, the defaults point the caller to detect_regions.
            (
                json!({}),
                c.regions.is_none().then_some(ErrorCode::InvalidArgument),
            ),
            (json!({"document_id": d, "regions": [rr], "margin": 2}), None),
            (
                json!({"indices": [1]}),
                (c.regions.unwrap_or(0) == 0).then_some(ErrorCode::InvalidArgument),
            ),
        ],
        "estimate_skew" => vec![
            (json!({}), det),
            (json!({"document_id": d, "method": "content"}), det),
        ],
        "rotate" => vec![
            (json!({"angle": 3}), None),
            (json!({"document_id": d, "angle": -2.5, "mode": "crop"}), None),
        ],
        "rotate_90" => vec![
            (json!({"direction": "cw"}), None),
            (json!({"document_id": d, "direction": "180"}), None),
        ],
        "flip" => vec![
            (json!({"axis": "horizontal"}), None),
            (json!({"document_id": d, "axis": "vertical"}), None),
        ],
        "crop" => vec![
            (json!({"rect": {"x": 2, "y": 3, "width": 50, "height": 40}}), None),
            (json!({"document_id": d, "rotated_rect": rr}), None),
        ],
        "auto_trim" => vec![
            (json!({}), det),
            (json!({"document_id": d, "background": "light"}), det),
        ],
        "reset_frame" => vec![(json!({}), None), (json!({"document_id": d}), None)],
        "set_adjustments" => vec![
            (json!({"values": {}}), None),
            (
                json!({"document_id": d, "layer_id": c.adj_layer, "values": all_values}),
                None,
            ),
        ],
        "reset_adjustments" => vec![
            (json!({}), None),
            (
                json!({"document_id": d, "layer_id": c.image_layer, "params": ["contrast", "binarize.threshold"]}),
                None,
            ),
        ],
        "auto_adjust" => vec![
            (json!({"kind": "levels"}), det),
            (
                json!({"document_id": d, "layer_id": c.image_layer, "kind": "threshold"}),
                det,
            ),
        ],
        "list_layers" => vec![(json!({}), None), (json!({"document_id": d}), None)],
        "add_layer" => vec![
            (json!({"kind": "adjustment"}), None),
            (
                json!({"document_id": d, "kind": "image", "path": c.image, "name": "重ね", "index": 0}),
                None,
            ),
        ],
        "update_layer" => vec![
            (json!({"layer_id": c.adj_layer}), None),
            (
                json!({"document_id": d, "layer_id": c.image_layer, "name": "写真", "visible": false,
                       "opacity": 0.5, "blend": "multiply",
                       "transform": {"tx": 1, "ty": 2, "rotation": 3, "scale_x": 1.5, "scale_y": 0.5},
                       "index": 1}),
                None,
            ),
        ],
        "delete_layer" => vec![
            (json!({"layer_id": c.adj_layer}), None),
            (json!({"document_id": d, "layer_id": c.adj_layer}), None),
        ],
        "select_layer" => vec![
            (json!({"layer_id": c.adj_layer}), None),
            (json!({"document_id": d, "layer_id": c.image_layer}), None),
        ],
        "undo" => vec![(json!({}), None), (json!({"document_id": d}), None)],
        "redo" => vec![(json!({}), None), (json!({"document_id": d}), None)],
        _ => vec![],
    }
}

#[test]
fn schemas_are_well_formed() {
    for t in tools::list() {
        let name = t["name"].as_str().unwrap();
        let schema = &t["inputSchema"];
        let props = schema["properties"].as_object().unwrap();
        // document_id everywhere except list_documents / open_image; required for activate_document.
        let has_doc = props.contains_key("document_id");
        assert_eq!(
            has_doc,
            !matches!(name, "list_documents" | "open_image"),
            "{name}"
        );
        let required: Vec<&str> = schema
            .get("required")
            .and_then(Value::as_array)
            .map(|r| r.iter().map(|x| x.as_str().unwrap()).collect())
            .unwrap_or_default();
        assert_eq!(
            required.contains(&"document_id"),
            name == "activate_document",
            "{name}"
        );
        for (k, v) in props {
            check_schema_shape(v, &format!("{name}.{k}"));
        }
    }
    // set_adjustments.values lists every parameter of spec 01 §6 with its range.
    let list = tools::list();
    let set = list.iter().find(|t| t["name"] == "set_adjustments").unwrap();
    let values = &set["inputSchema"]["properties"]["values"];
    for p in crate::params::PARAMS {
        let s = match p.name.strip_prefix("binarize.") {
            Some(k) => &values["properties"]["binarize"]["properties"][k],
            None => &values["properties"][p.name],
        };
        assert!(s.is_object(), "{} missing", p.name);
        if p.kind == ParamKind::Number {
            assert_eq!(s["minimum"].as_f64().unwrap() as f32, p.min, "{}", p.name);
            assert_eq!(s["maximum"].as_f64().unwrap() as f32, p.max, "{}", p.name);
        }
    }
}

#[test]
fn every_tool_runs_with_schema_examples() {
    let dir = std::env::temp_dir().join(format!("pettan-mcp-tools-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let image = dir.join("in.png");
    std::fs::write(&image, b"fake").unwrap();
    let image = image.to_string_lossy().into_owned();

    let (_, probe) = setup(&dir, &image);
    for t in tools::list() {
        let name = t["name"].as_str().unwrap();
        let schema = &t["inputSchema"];
        let exs = examples(name, &probe);
        assert!(!exs.is_empty(), "{name}: no examples");

        // The examples conform to the schema, and together they use every property, so a
        // property the command does not accept would fail below.
        let mut want = Vec::new();
        schema_paths(schema, "", &mut want);
        let mut seen = Vec::new();
        for (args, _) in &exs {
            validate(schema, args, name).unwrap_or_else(|e| panic!("example does not fit the schema: {e}"));
            value_paths(args, "", &mut seen);
        }
        for p in &want {
            assert!(seen.contains(p), "{name}: no example uses {p}");
        }
        // The minimal example is exactly the required properties.
        let mut required: Vec<String> = schema
            .get("required")
            .and_then(Value::as_array)
            .map(|r| r.iter().map(|x| x.as_str().unwrap().to_string()).collect())
            .unwrap_or_default();
        // crop needs exactly one of rect / rotated_rect, which the schema cannot say.
        if name == "crop" {
            required.push("rect".into());
        }
        required.sort();
        let mut min_keys: Vec<String> = exs[0].0.as_object().unwrap().keys().cloned().collect();
        min_keys.sort();
        assert_eq!(min_keys, required, "{name}: first example should be minimal");

        for (args, expected) in exs {
            // A fresh session per call, so examples do not depend on each other.
            let (mut s, _) = setup(&dir, &image);
            let result = call(&mut s, name, args.clone());
            match (expected, result) {
                (None, Ok(out)) => {
                    assert!(out.json.is_object(), "{name}: {}", out.json);
                    assert_eq!(out.image.is_some(), name == "get_preview", "{name}");
                    let res = call_result_value(ProtocolVersion::V2025_06_18, Ok(out));
                    assert_eq!(res["isError"], false);
                }
                (None, Err(e)) => panic!("{name} {args}: {e}"),
                (Some(code), Err(e)) => assert_eq!(e.code, code, "{name} {args}: {e}"),
                (Some(code), Ok(out)) => {
                    panic!("{name} {args}: expected {}, got {}", code.as_str(), out.json)
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
