//! End-to-end tests against the real pettan.exe (spec 08 §3.1). Run on the Windows CI with
//! `cargo test --release -p pettan-e2e -- --test-threads=1` after building the executables
//! and generating the assets (spec 07 §5).
#![cfg(windows)]

use base64::Engine as _;
use pettan_core::codec::{Codec, ImageCrateCodec};
use pettan_core::geom::RotRect;
use pettan_core::synth::{item_seed, item_texture, ItemKind, SynthItem};
use pettan_e2e::{asset, eventually, exe, pipe_name, tmpdir, App, Bridge, Control};
use serde_json::{json, Value};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// The items of `scan_3items` and the seed they were drawn with (pettan-headless assets.rs).
const SCAN_SEED: u64 = 3;
const SCAN_ITEMS: [(f64, f64, f64, f64, f64); 3] = [
    (520.0, 480.0, 700.0, 500.0, -4.0),
    (1560.0, 540.0, 600.0, 800.0, 6.0),
    (900.0, 1320.0, 1000.0, 600.0, 2.0),
];

fn truth() -> Vec<(SynthItem, u64)> {
    SCAN_ITEMS
        .iter()
        .enumerate()
        .map(|(i, &(cx, cy, width, height, angle))| {
            (
                SynthItem {
                    rect: RotRect {
                        cx,
                        cy,
                        width,
                        height,
                        angle,
                    },
                    kind: ItemKind::Photo,
                },
                item_seed(SCAN_SEED, i),
            )
        })
        .collect()
}

fn rot_rect(v: &Value) -> RotRect {
    serde_json::from_value(json!({
        "cx": v["cx"], "cy": v["cy"], "width": v["width"], "height": v["height"], "angle": v["angle"],
    }))
    .unwrap()
}

/// Mean absolute difference (8-bit units) between an export and the item's texture.
fn texture_error(exported: &Path, item: &SynthItem, seed: u64) -> f64 {
    let img = ImageCrateCodec.decode_file(exported).unwrap().image;
    let tex = item_texture(item, seed);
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

fn open(mcp: &mut Bridge, path: &Path) -> Value {
    mcp.ok("open_image", json!({"path": path}))
}

#[test]
fn mcp_scan_flow() {
    let app = App::start("mcp_scan_flow");
    let dir = tmpdir("mcp_scan_flow");
    let mut mcp = Bridge::start(&app.name);
    let list = mcp.request("tools/list", json!({}));
    assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 26);

    let scan = asset("scan_3items.png");
    let opened = open(&mut mcp, &scan);
    assert_eq!(opened["document"]["width"], 2400);
    assert_eq!(opened["document"]["height"], 1750);

    let truth = truth();
    let detect = mcp.ok("detect_regions", json!({}));
    let regions = detect["regions"].as_array().unwrap().clone();
    assert_eq!(regions.len(), 3, "{detect}");
    let mut order = vec![0; regions.len()];
    for (k, r) in regions.iter().enumerate() {
        let got = rot_rect(r);
        let d = |t: &SynthItem| (t.rect.cx - got.cx).hypot(t.rect.cy - got.cy);
        let (i, (t, _)) = truth
            .iter()
            .enumerate()
            .min_by(|a, b| d(&a.1 .0).total_cmp(&d(&b.1 .0)))
            .unwrap();
        order[k] = i;
        assert!(d(t) <= 2.0, "{r}");
        assert!((t.rect.angle - got.angle).abs() <= 0.15, "{r}");
    }

    let preview = mcp.tool("get_preview", json!({"overlay": "regions"}));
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
    assert_eq!(
        preview["structuredContent"]["width"].as_u64().unwrap(),
        decoded.width as u64
    );

    let extracted = mcp.ok("extract_regions", json!({}));
    let docs = extracted["documents"].as_array().unwrap().clone();
    assert_eq!(docs.len(), 3);
    for (k, doc) in docs.iter().enumerate() {
        let path = dir.join(format!("item{k}.png"));
        let res = mcp.ok("export", json!({"document_id": doc["id"], "path": path}));
        assert_eq!(res["format"], "png");
        let (item, seed) = &truth[order[k]];
        let file = ImageCrateCodec.decode_file(&path).unwrap().image;
        assert_eq!(file.width as u64, res["width"].as_u64().unwrap());
        assert!((file.width as f64 - item.rect.width).abs() <= 4.0, "{res}");
        assert!((file.height as f64 - item.rect.height).abs() <= 4.0, "{res}");
        let err = texture_error(&path, item, *seed);
        assert!(err <= 4.0, "item {k}: mean abs error {err:.2}");
    }
    let list = mcp.ok("list_documents", json!({}));
    assert_eq!(list["documents"].as_array().unwrap().len(), 4, "{list}");
    drop(mcp);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mcp_adjust_export() {
    let app = App::start("mcp_adjust_export");
    let dir = tmpdir("mcp_adjust_export");
    let mut mcp = Bridge::start(&app.name);
    open(&mut mcp, &asset("scan_3items.png"));
    mcp.ok(
        "set_adjustments",
        json!({"values": {"contrast": 20, "saturation": -10}}),
    );

    let jpg = dir.join("out.jpg");
    let r = mcp.ok("export", json!({"path": jpg, "quality": 80}));
    assert_eq!(
        (r["format"].as_str(), r["bit_depth"].as_u64()),
        (Some("jpeg"), Some(8)),
        "{r}"
    );
    assert_eq!(&std::fs::read(&jpg).unwrap()[..2], &[0xFF, 0xD8]);

    let tif = dir.join("out16.tif");
    let r = mcp.ok("export", json!({"path": tif, "bit_depth": 16}));
    assert_eq!(
        (r["format"].as_str(), r["bit_depth"].as_u64()),
        (Some("tiff"), Some(16)),
        "{r}"
    );
    let img = ImageCrateCodec.decode_file(&tif).unwrap().image;
    assert_eq!(img.format.bit_depth(), 16);
    assert_eq!((img.width, img.height), (2400, 1750));

    mcp.ok(
        "set_adjustments",
        json!({"values": {"binarize": {"enabled": true}}}),
    );
    let png = dir.join("out1.png");
    let r = mcp.ok("export", json!({"path": png}));
    assert_eq!(
        (r["format"].as_str(), r["bit_depth"].as_u64()),
        (Some("png"), Some(1)),
        "{r}"
    );
    let bytes = std::fs::read(&png).unwrap();
    assert_eq!(&bytes[1..4], b"PNG");
    assert_eq!(bytes[24], 1, "IHDR bit depth");
    drop(mcp);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mcp_errors() {
    let app = App::start("mcp_errors");
    let dir = tmpdir("mcp_errors");
    let mut mcp = Bridge::start(&app.name);
    assert_eq!(
        mcp.err("open_image", json!({"path": dir.join("missing.png")})),
        "not_found"
    );
    let doc = open(&mut mcp, &asset("scan_3items.png"))["document"]["id"].clone();
    mcp.ok("rotate_90", json!({"direction": "cw"}));
    assert_eq!(
        mcp.err("close_document", json!({"document_id": doc})),
        "unsaved_changes"
    );
    let existing = dir.join("exists.png");
    std::fs::write(&existing, b"keep me").unwrap();
    assert_eq!(mcp.err("export", json!({"path": existing})), "file_exists");
    assert_eq!(std::fs::read(&existing).unwrap(), b"keep me");
    // Unknown tools are JSON-RPC errors.
    let v = mcp.request(
        "tools/call",
        json!({"name": "set_zoom", "arguments": {"mode": "fit"}}),
    );
    assert_eq!(v["error"]["code"], -32602, "{v}");
    mcp.ok("close_document", json!({"document_id": doc, "discard": true}));
    drop(mcp);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Whether nothing serves pipe `name` (opening it fails with ERROR_FILE_NOT_FOUND).
fn pipe_absent(name: &str) -> bool {
    let path = format!(r"\\.\pipe\{name}");
    matches!(
        std::fs::OpenOptions::new().read(true).write(true).open(path),
        Err(e) if e.raw_os_error() == Some(2)
    )
}

#[test]
fn bridge_autostart() {
    let name = pipe_name("bridge_autostart");
    // Nothing serves `name` yet. `initialize` (in `start`), `tools/list` and `ping` are
    // answered by the bridge itself: pettan.exe is not started for them (issue #21).
    let mut mcp = Bridge::start(&name);
    let tools = mcp.request("tools/list", json!({}));
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"open_image") && names.contains(&"export"),
        "{tools}"
    );
    assert_eq!(mcp.request("ping", json!({}))["result"], json!({}));
    std::thread::sleep(Duration::from_millis(500));
    assert!(pipe_absent(&name), "pettan.exe started before any tool call");

    // The first tool call starts pettan.exe (spec 04 §2 step 2) and is answered by it.
    let list = mcp.ok("list_documents", json!({}));
    assert_eq!(list["documents"], json!([]));
    let app = App::attach(&name);
    // From here on lines are relayed: pettan answers ping too.
    assert_eq!(mcp.request("ping", json!({}))["result"], json!({}));
    let doc = open(&mut mcp, &asset("scan_3items.png"));
    assert!(doc["document"]["id"].is_number(), "{doc}");
    drop(mcp);
    drop(app);
}

#[test]
fn second_instance() {
    let app = App::start("second_instance");
    let mut mcp = Bridge::start(&app.name);
    let scan = asset("scan_3items.png");
    let mut second = Command::new(exe("pettan.exe"))
        .env("PETTAN_PIPE", &app.name)
        .arg(&scan)
        .spawn()
        .unwrap();
    let status = eventually(Duration::from_secs(15), || second.try_wait().unwrap()).unwrap_or_else(|| {
        let _ = second.kill();
        panic!("the second pettan.exe did not exit");
    });
    assert!(status.success(), "{status}");
    // The open runs as a job; the tab appears shortly after.
    let docs = eventually(Duration::from_secs(15), || {
        let list = mcp.ok("list_documents", json!({}));
        let docs = list["documents"].as_array().unwrap().clone();
        (!docs.is_empty()).then_some(docs)
    })
    .expect("the forwarded file was not opened");
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0]["width"], 2400);
    drop(mcp);
}

#[test]
fn control_state() {
    let app = App::start("control_state");
    let mut ctl = Control::connect(&app.name);
    let mut mcp = Bridge::start(&app.name);
    let sub = ctl.request("subscribe", json!({}));
    assert_eq!(sub["result"]["document_count"], 0, "{sub}");
    assert_eq!(sub["result"]["active"], Value::Null);

    open(&mut mcp, &asset("scan_3items.png"));
    mcp.ok("set_adjustments", json!({"values": {"contrast": 20}}));
    let s = ctl.wait_state(|s| s["active"]["adjustments"]["contrast"] == 20.0);
    assert_eq!(s["document_count"], 1);
    assert_eq!(s["active"]["can_undo"], true);
    assert_eq!(s["active"]["width"], 2400);

    // View commands through the control API show up too.
    let r = ctl.execute(json!({"type": "set_compare", "on": true}));
    assert!(r["result"].is_object(), "{r}");
    ctl.wait_state(|s| s["active"]["compare"] == true);
    // Errors are JSON-RPC errors with the pettan error code.
    let r = ctl.execute(json!({"type": "activate_document", "document_id": 99}));
    assert_eq!(r["error"]["code"], -32000, "{r}");
    assert_eq!(r["error"]["data"]["code"], "not_found");
    let r = ctl.request("unsubscribe", json!({}));
    assert_eq!(r["result"], json!({}));
    drop(mcp);
}

#[test]
fn undo_shared() {
    let app = App::start("undo_shared");
    let mut mcp = Bridge::start(&app.name);
    let mut ctl = Control::connect(&app.name);
    let doc = open(&mut mcp, &asset("scan_3items.png"))["document"]["id"].clone();
    mcp.ok("rotate_90", json!({"direction": "cw"}));
    let info = mcp.ok("get_document_info", json!({"document_id": doc}));
    assert_eq!(
        (info["width"].as_u64(), info["height"].as_u64()),
        (Some(1750), Some(2400))
    );

    let r = ctl.execute(json!({"type": "undo"}));
    assert!(r["result"].is_object(), "{r}");
    let info = mcp.ok("get_document_info", json!({"document_id": doc}));
    assert_eq!(
        (info["width"].as_u64(), info["height"].as_u64()),
        (Some(2400), Some(1750))
    );
    assert_eq!(info["can_undo"], false);
    assert_eq!(info["can_redo"], true);
    drop(mcp);
}
