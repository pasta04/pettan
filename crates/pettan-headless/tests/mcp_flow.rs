//! End-to-end MCP flow over stdio against the headless server (spec 04 §6 row 3, spec 07 §4):
//! initialize → open_image → detect_regions → get_preview → extract_regions → export, then the
//! exported files are checked against the synthetic originals.

use base64::Engine as _;
use pettan_core::codec::{Codec, ImageCrateCodec};
use pettan_core::geom::RotRect;
use pettan_core::synth::{item_texture, ItemKind, SynthItem};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_pettan-headless");

fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("pettan-headless-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

struct Server {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl Server {
    fn start() -> Server {
        let mut child = Command::new(BIN)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("start pettan-headless");
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Server {
            child,
            stdin,
            stdout,
            next_id: 0,
        }
    }

    fn send(&mut self, msg: &Value) {
        let s = self.stdin.as_mut().unwrap();
        writeln!(s, "{msg}").unwrap();
        s.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        let v: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("bad reply {line:?}: {e}"));
        assert_eq!(v["id"], id, "{v}");
        v
    }

    /// Calls a tool and returns its result object (content, structuredContent, isError).
    fn tool(&mut self, name: &str, args: Value) -> Value {
        let v = self.request("tools/call", json!({"name": name, "arguments": args}));
        v["result"].clone()
    }

    fn ok(&mut self, name: &str, args: Value) -> Value {
        let r = self.tool(name, args.clone());
        assert_eq!(r["isError"], false, "{name} {args}: {r}");
        r["structuredContent"].clone()
    }

    fn finish(mut self) {
        drop(self.stdin.take());
        let status = self.child.wait().unwrap();
        assert!(status.success(), "{status}");
    }
}

fn rot_rect(v: &Value) -> RotRect {
    serde_json::from_value(json!({
        "cx": v["cx"], "cy": v["cy"], "width": v["width"], "height": v["height"], "angle": v["angle"],
    }))
    .unwrap()
}

/// Mean absolute difference (8-bit units) between the export and the item's own texture,
/// over the interior (the outermost pixels mix with the background).
fn texture_error(exported: &Path, item: &SynthItem, seed: u64) -> f64 {
    let img = ImageCrateCodec.decode_file(exported).unwrap().image;
    let tex = item_texture(item, seed);
    // Detected rectangles may differ by a pixel or two; align the centres.
    let ox = (tex.width as i64 - img.width as i64) / 2;
    let oy = (tex.height as i64 - img.height as i64) / 2;
    let (mut sum, mut n) = (0.0, 0u64);
    let border = 4;
    for y in border..img.height.saturating_sub(border) {
        for x in border..img.width.saturating_sub(border) {
            let (tx, ty) = (x as i64 + ox, y as i64 + oy);
            if tx < 0 || ty < 0 || tx >= tex.width as i64 || ty >= tex.height as i64 {
                continue;
            }
            let a = img.rgba_f32(x, y);
            let b = tex.rgba_f32(tx as u32, ty as u32);
            for c in 0..3 {
                sum += ((a[c] - b[c]).abs() * 255.0) as f64;
            }
            n += 3;
        }
    }
    sum / n.max(1) as f64
}

#[test]
fn scan_flow_over_stdio() {
    let dir = tmpdir("flow");
    let scan = dir.join("scan.png");
    let out = Command::new(BIN)
        .args(["--make-asset", "scan_3items"])
        .arg(&scan)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let asset: Value = serde_json::from_slice(&out.stdout).unwrap();
    let truth: Vec<(SynthItem, u64)> = asset["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|it| {
            (
                SynthItem {
                    rect: rot_rect(it),
                    kind: ItemKind::Photo,
                },
                it["seed"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(truth.len(), 3);

    let mut srv = Server::start();
    let init = srv.request(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}),
    );
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    srv.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let list = srv.request("tools/list", json!({}));
    assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 26);

    let opened = srv.ok("open_image", json!({"path": scan}));
    assert_eq!(opened["document"]["width"], asset["width"]);
    assert_eq!(opened["document"]["height"], asset["height"]);

    // Detection is task T3-2. Until it lands the server answers `unsupported`, and the flow
    // continues with the true rectangles, as a model would after reading the grid preview.
    let detect = srv.tool("detect_regions", json!({}));
    let detected = detect["isError"] == false;
    let mut order: Vec<usize> = (0..truth.len()).collect();
    if detected {
        let regions = detect["structuredContent"]["regions"].as_array().unwrap().clone();
        assert_eq!(regions.len(), 3, "{detect}");
        for (k, r) in regions.iter().enumerate() {
            let got = rot_rect(r);
            // Match by centre: `index` is reading order, not the generation order.
            let (i, (t, _)) = truth
                .iter()
                .enumerate()
                .min_by(|a, b| {
                    let d = |t: &SynthItem| (t.rect.cx - got.cx).hypot(t.rect.cy - got.cy);
                    d(&a.1 .0).total_cmp(&d(&b.1 .0))
                })
                .unwrap();
            order[k] = i;
            assert!((t.rect.cx - got.cx).hypot(t.rect.cy - got.cy) <= 2.0, "{r}");
            assert!((t.rect.angle - got.angle).abs() <= 0.15, "{r}");
            assert!((t.rect.width - got.width).abs() <= 4.0, "{r}");
            assert!((t.rect.height - got.height).abs() <= 4.0, "{r}");
        }
    } else {
        assert_eq!(
            detect["structuredContent"]["error"]["code"], "unsupported",
            "{detect}"
        );
    }

    let overlay = if detected { "regions" } else { "grid" };
    let preview = srv.tool("get_preview", json!({"overlay": overlay}));
    assert_eq!(preview["isError"], false, "{preview}");
    let image = &preview["content"][0];
    assert_eq!(image["type"], "image");
    assert_eq!(image["mimeType"], "image/jpeg");
    let jpeg = base64::engine::general_purpose::STANDARD
        .decode(image["data"].as_str().unwrap())
        .unwrap();
    let jpeg_path = dir.join("preview.jpg");
    std::fs::write(&jpeg_path, jpeg).unwrap();
    let decoded = ImageCrateCodec.decode_file(&jpeg_path).unwrap().image;
    let meta = &preview["structuredContent"];
    assert_eq!(meta["width"].as_u64().unwrap(), decoded.width as u64);
    assert_eq!(meta["height"].as_u64().unwrap(), decoded.height as u64);
    assert_eq!(decoded.width.max(decoded.height), 1568);
    assert!(meta.get("image").is_none());

    let extracted = if detected {
        srv.ok("extract_regions", json!({}))
    } else {
        let regions: Vec<Value> = truth
            .iter()
            .map(|(t, _)| {
                json!({"cx": t.rect.cx, "cy": t.rect.cy, "width": t.rect.width,
                       "height": t.rect.height, "angle": t.rect.angle})
            })
            .collect();
        srv.ok("extract_regions", json!({"regions": regions}))
    };
    let docs = extracted["documents"].as_array().unwrap().clone();
    assert_eq!(docs.len(), 3);

    for (k, doc) in docs.iter().enumerate() {
        let path = dir.join(format!("item{k}.png"));
        let res = srv.ok("export", json!({"document_id": doc["id"], "path": path}));
        assert_eq!(res["format"], "png");
        assert_eq!(res["width"], doc["width"]);
        assert_eq!(res["height"], doc["height"]);
        let (item, seed) = &truth[order[k]];
        let file = ImageCrateCodec.decode_file(&path).unwrap().image;
        assert_eq!(file.width as u64, res["width"].as_u64().unwrap());
        assert!((file.width as f64 - item.rect.width).abs() <= 4.0, "{res}");
        assert!((file.height as f64 - item.rect.height).abs() <= 4.0, "{res}");
        let err = texture_error(&path, item, *seed);
        assert!(err <= 4.0, "item {k}: mean abs error {err:.2}");
    }

    // Errors come back as tool results the model can read.
    let again = srv.tool(
        "export",
        json!({"document_id": docs[0]["id"], "path": dir.join("item0.png")}),
    );
    assert_eq!(again["isError"], true);
    assert_eq!(again["structuredContent"]["error"]["code"], "file_exists");
    let missing = srv.tool("open_image", json!({"path": dir.join("missing.png")}));
    assert_eq!(missing["structuredContent"]["error"]["code"], "not_found");

    srv.finish();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn make_asset_kinds() {
    let dir = tmpdir("assets");
    for (kind, file, w, h, depth) in [
        ("scan_text", "text.png", 2000, 1500, 8),
        ("gray16", "gray.tif", 1600, 1200, 16),
    ] {
        let path = dir.join(file);
        let out = Command::new(BIN)
            .args(["--make-asset", kind])
            .arg(&path)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let info: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(info["bit_depth"], depth);
        let img = ImageCrateCodec.decode_file(&path).unwrap().image;
        assert_eq!((img.width, img.height), (w, h));
        assert_eq!(img.format.bit_depth(), depth);
    }
    // Wrong extension and unknown kinds fail with a message.
    let out = Command::new(BIN)
        .args(["--make-asset", "gray16"])
        .arg(dir.join("gray.png"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains(".tif"));
    let out = Command::new(BIN)
        .args(["--make-asset", "nope"])
        .arg(dir.join("x.png"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    let _ = std::fs::remove_dir_all(&dir);
}
