use super::*;
use crate::codec::{Codec, Decoded, EncodeBuffer, EncodeOptions, EncodePixel, FileFormat};
use crate::geom::RotRect;
use serde_json::json;
use std::sync::Mutex;
use std::time::Duration;

/// Deterministic codec for tests: a tiny raw container, no compression.
struct RawCodec;

const MAGIC: &[u8; 4] = b"PTRW";

fn tag(p: EncodePixel) -> u8 {
    [
        EncodePixel::Bilevel,
        EncodePixel::Gray8,
        EncodePixel::Gray16,
        EncodePixel::Rgb8,
        EncodePixel::Rgb16,
        EncodePixel::Rgba8,
        EncodePixel::Rgba16,
    ]
    .iter()
    .position(|x| *x == p)
    .unwrap() as u8
}

fn raw_bytes(buf: &EncodeBuffer) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&buf.width.to_le_bytes());
    out.extend_from_slice(&buf.height.to_le_bytes());
    out.push(tag(buf.pixel));
    out.extend_from_slice(&buf.data);
    out
}

/// Parses a raw file into (width, height, pixel tag, data).
fn parse_raw(bytes: &[u8]) -> (u32, u32, u8, Vec<u8>) {
    assert_eq!(&bytes[..4], MAGIC);
    let w = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    let h = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
    (w, h, bytes[12], bytes[13..].to_vec())
}

impl Codec for RawCodec {
    fn decode_file(&self, path: &Path) -> Result<Decoded> {
        let bytes = std::fs::read(path).map_err(|e| io_error(path, &e))?;
        if bytes.len() < 13 || &bytes[..4] != MAGIC {
            return Err(Error::unsupported_format("not a raw test file"));
        }
        let (w, h, t, data) = parse_raw(&bytes);
        let image = match t {
            5 => Image::new(w, h, PixelFormat::Rgba8, data)?,
            6 => Image::new(w, h, PixelFormat::Rgba16, data)?,
            _ => return Err(Error::unsupported_format("unsupported raw layout")),
        };
        Ok(Decoded {
            image,
            dpi: (300.0, 300.0),
            icc: None,
            format: FileFormat::Png,
        })
    }
    fn encode_file(&self, buf: &EncodeBuffer, _: &EncodeOptions, path: &Path) -> Result<u64> {
        let b = raw_bytes(buf);
        std::fs::write(path, &b).map_err(|e| io_error(path, &e))?;
        Ok(b.len() as u64)
    }
    fn encode_memory(&self, buf: &EncodeBuffer, _: &EncodeOptions) -> Result<Vec<u8>> {
        Ok(raw_bytes(buf))
    }
}

fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("pettan-session-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Writes an RGBA8 test image: a horizontal gradient so crops are identifiable.
fn write_image(dir: &Path, name: &str, w: u32, h: u32) -> PathBuf {
    let mut data = Vec::new();
    for y in 0..h {
        for x in 0..w {
            data.extend_from_slice(&[(x % 256) as u8, (y % 256) as u8, 100, 255]);
        }
    }
    let p = dir.join(name);
    let buf = EncodeBuffer {
        width: w,
        height: h,
        pixel: EncodePixel::Rgba8,
        data,
    };
    std::fs::write(&p, raw_bytes(&buf)).unwrap();
    p
}

struct T {
    s: Session,
    now: Arc<Mutex<Instant>>,
}

impl T {
    fn new() -> T {
        let now = Arc::new(Mutex::new(Instant::now()));
        let mut s = Session::new();
        let n = now.clone();
        s.set_clock(Arc::new(move || *n.lock().unwrap()));
        T { s, now }
    }
    fn advance(&self, ms: u64) {
        *self.now.lock().unwrap() += Duration::from_millis(ms);
    }
    fn run(&mut self, v: Value) -> Result<CommandOutput> {
        self.run_as(v, Origin::Mcp)
    }
    fn run_as(&mut self, v: Value, origin: Origin) -> Result<CommandOutput> {
        let cmd = Command::from_json(v)?;
        self.s.execute_blocking(cmd, origin, &RawCodec)
    }
    fn ok(&mut self, v: Value) -> Value {
        self.run(v.clone()).unwrap_or_else(|e| panic!("{v}: {e}")).json
    }
    fn err(&mut self, v: Value) -> ErrorCode {
        self.run(v.clone())
            .err()
            .unwrap_or_else(|| panic!("{v} should fail"))
            .code
    }
    fn open(&mut self, path: &Path) -> DocId {
        let v = self.ok(json!({"type": "open_image", "path": path.to_str().unwrap()}));
        v["document"]["id"].as_u64().unwrap() as DocId
    }
    fn info(&mut self) -> Value {
        self.ok(json!({"type": "get_document_info"}))
    }
}

fn opened(name: &str, w: u32, h: u32) -> (T, PathBuf, DocId) {
    let dir = tmpdir(name);
    let p = write_image(&dir, "scan.png", w, h);
    let mut t = T::new();
    let id = t.open(&p);
    (t, dir, id)
}

#[test]
fn open_and_describe() {
    let (mut t, dir, id) = opened("open", 40, 30);
    let info = t.info();
    assert_eq!(info["id"], json!(id));
    assert_eq!(info["title"], json!("scan.png"));
    assert_eq!(
        (info["width"].clone(), info["height"].clone()),
        (json!(40), json!(30))
    );
    assert_eq!(info["dirty"], json!(false));
    assert_eq!(info["dpi"], json!([300.0, 300.0]));
    assert_eq!(info["layers"][0]["name"], json!("背景"));
    assert_eq!(info["layers"][0]["bit_depth"], json!(8));
    assert_eq!(
        info["layers"][0]["adjustments"]["binarize"]["threshold"],
        json!(128.0)
    );
    assert_eq!(info["can_undo"], json!(false));
    assert_eq!(info["detection"], Value::Null);
    let list = t.ok(json!({"type": "list_documents"}));
    assert_eq!(list["active_document_id"], json!(id));
    assert_eq!(list["documents"].as_array().unwrap().len(), 1);
    // Failures.
    assert_eq!(
        t.err(json!({"type": "open_image", "path": "relative.png"})),
        ErrorCode::InvalidArgument
    );
    let missing = dir.join("missing.png");
    assert_eq!(
        t.err(json!({"type": "open_image", "path": missing.to_str().unwrap()})),
        ErrorCode::NotFound
    );
    assert_eq!(
        t.err(json!({"type": "get_document_info", "document_id": 99})),
        ErrorCode::NotFound
    );
}

#[test]
fn no_open_tab_is_not_found() {
    let mut t = T::new();
    assert_eq!(t.err(json!({"type": "get_document_info"})), ErrorCode::NotFound);
    assert_eq!(t.err(json!({"type": "rotate", "angle": 3})), ErrorCode::NotFound);
    assert_eq!(
        t.err(json!({"type": "switch_tab", "direction": "next"})),
        ErrorCode::NotFound
    );
    assert_eq!(
        t.ok(json!({"type": "list_documents"}))["active_document_id"],
        Value::Null
    );
}

#[test]
fn geometry_commands_and_undo() {
    let (mut t, _dir, _) = opened("geom", 40, 30);
    assert_eq!(
        t.ok(json!({"type": "rotate_90", "direction": "cw"})),
        json!({"width": 30, "height": 40})
    );
    assert_eq!(t.info()["dirty"], json!(true));
    assert_eq!(t.ok(json!({"type": "flip", "axis": "horizontal"})), json!({}));
    assert_eq!(
        t.ok(json!({"type": "crop", "rect": {"x": 2, "y": 3, "width": 20, "height": 10}})),
        json!({"width": 20, "height": 10})
    );
    let r = t.ok(
        json!({"type": "crop", "rotated_rect": {"cx": 10, "cy": 5, "width": 8, "height": 6, "angle": 2}}),
    );
    assert_eq!(r, json!({"width": 8, "height": 6}));
    let a = t.ok(json!({"type": "nudge_angle", "delta": 0.5}));
    assert!((a["angle"].as_f64().unwrap() + 1.5).abs() < 1e-9, "{a}");
    assert_eq!(t.ok(json!({"type": "reset_angle"})), json!({"angle": 0}));
    assert_eq!(
        t.ok(json!({"type": "rotate", "angle": 30, "mode": "keep"})),
        json!({"width": 8, "height": 6})
    );
    assert_eq!(
        t.ok(json!({"type": "reset_frame"})),
        json!({"width": 40, "height": 30})
    );
    assert_eq!(
        t.ok(json!({"type": "undo"})),
        json!({"label": "フレームのリセット"})
    );
    assert_eq!(t.ok(json!({"type": "undo"})), json!({"label": "回転"}));
    assert_eq!(t.ok(json!({"type": "redo"})), json!({"label": "回転"}));
    // Failures.
    assert_eq!(
        t.err(json!({"type": "crop", "rect": {"x": 0, "y": 0, "width": 0.2, "height": 5}})),
        ErrorCode::InvalidArgument
    );
    assert_eq!(t.err(json!({"type": "crop"})), ErrorCode::InvalidArgument);
    assert_eq!(
        t.err(json!({"type": "rotate_90", "direction": "left"})),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        t.ok(json!({"type": "redo"})),
        json!({"label": "フレームのリセット"})
    );
    assert_eq!(t.err(json!({"type": "redo"})), ErrorCode::InvalidArgument);
    let mut fresh = T::new();
    let dir = tmpdir("geom2");
    fresh.open(&write_image(&dir, "a.png", 4, 4));
    assert_eq!(fresh.err(json!({"type": "undo"})), ErrorCode::InvalidArgument);
}

#[test]
fn repeated_straightening_does_not_shrink() {
    // Issue #11: the kept area comes from the original extent, not the current canvas.
    let (mut t, _dir, _) = opened("straighten", 400, 300);
    let once = t.ok(json!({"type": "rotate", "angle": 3, "mode": "crop"}));
    let twice = t.ok(json!({"type": "rotate", "angle": 3, "mode": "crop"}));
    let back = t.ok(json!({"type": "rotate", "angle": -6, "mode": "crop"}));
    assert_eq!(back, json!({"width": 400, "height": 300}));
    let (mut t2, _dir2, _) = opened("straighten2", 400, 300);
    assert_eq!(
        t2.ok(json!({"type": "rotate", "angle": 6, "mode": "crop"})),
        twice
    );
    assert_ne!(once, twice);
    // Undo walks back through the same sizes.
    t.ok(json!({"type": "undo"}));
    assert_eq!(
        (t.info()["width"].clone(), t.info()["height"].clone()),
        (twice["width"].clone(), twice["height"].clone())
    );
    t.ok(json!({"type": "undo"}));
    assert_eq!(t.info()["width"], once["width"]);
}

#[test]
fn nudges_coalesce_with_clock() {
    let (mut t, _dir, _) = opened("coalesce", 20, 20);
    for _ in 0..3 {
        t.ok(json!({"type": "nudge_angle", "delta": 0.1}));
        t.advance(500);
    }
    t.advance(1000);
    t.ok(json!({"type": "nudge_angle", "delta": 0.1}));
    t.ok(json!({"type": "undo"}));
    let a = t.info()["frame"]["angle"].as_f64().unwrap();
    assert!(
        (a + 0.3).abs() < 1e-9,
        "three nudges undone as one step remain: {a}"
    );
    t.ok(json!({"type": "undo"}));
    assert_eq!(t.info()["can_undo"], json!(false));
}

#[test]
fn adjustments() {
    let (mut t, _dir, _) = opened("adjust", 20, 20);
    let r =
        t.ok(json!({"type": "set_adjustments", "values": {"contrast": 20, "binarize": {"enabled": true}}}));
    assert_eq!(r["adjustments"]["contrast"], json!(20.0));
    assert_eq!(r["adjustments"]["binarize"]["enabled"], json!(true));
    let r = t.ok(json!({"type": "nudge_adjustment", "param": "exposure", "delta": 0.1}));
    assert_eq!(r, json!({"param": "exposure", "value": 0.1}));
    let r = t.ok(json!({"type": "nudge_adjustment", "param": "binarize.method", "delta": 1}));
    assert_eq!(r["value"], json!("adaptive"));
    let r = t.ok(json!({"type": "reset_adjustments", "params": ["contrast"]}));
    assert_eq!(r["adjustments"]["contrast"], json!(0.0));
    assert_eq!(r["adjustments"]["exposure"], json!(0.1));
    let r = t.ok(json!({"type": "reset_adjustments"}));
    assert_eq!(r["adjustments"]["binarize"]["enabled"], json!(false));
    // Failures.
    assert_eq!(
        t.err(json!({"type": "nudge_adjustment", "param": "bogus", "delta": 1})),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        t.err(json!({"type": "set_adjustments", "values": {"bogus": 1}})),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        t.err(json!({"type": "set_adjustments", "layer_id": 9, "values": {}})),
        ErrorCode::NotFound
    );
}

#[test]
fn layers() {
    let (mut t, dir, _) = opened("layers", 20, 20);
    let a = t.ok(json!({"type": "add_layer", "kind": "adjustment"}));
    assert_eq!(a["layer"]["name"], json!("調整 1"));
    assert_eq!(a["layer"]["id"], json!(2));
    assert!(a["layer"].get("transform").is_none());
    let b = t.ok(json!({"type": "add_layer", "kind": "adjustment", "index": 0}));
    assert_eq!(b["layer"]["name"], json!("調整 2"));
    let over = write_image(&dir, "over.png", 8, 8);
    let c = t.ok(json!({"type": "add_layer", "kind": "image", "path": over.to_str().unwrap()}));
    assert_eq!(c["layer"]["name"], json!("over"));
    assert_eq!(c["layer"]["transform"]["tx"], json!(6.0));
    let list = t.ok(json!({"type": "list_layers"}));
    let ids: Vec<u64> = list["layers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["id"].as_u64().unwrap())
        .collect();
    assert_eq!(ids, vec![4, 2, 1, 3], "top to bottom");
    assert_eq!(list["selected_layer_id"], json!(4));
    let u = t.ok(
        json!({"type": "update_layer", "layer_id": 2, "opacity": 0.3, "blend": "multiply", "name": "影"}),
    );
    assert_eq!(
        (u["layer"]["opacity"].clone(), u["layer"]["blend"].clone()),
        (json!(0.3), json!("multiply"))
    );
    let rev = t.s.doc(1).unwrap().revision;
    t.ok(json!({"type": "select_layer", "layer_id": 1}));
    assert_eq!(
        t.s.doc(1).unwrap().revision,
        rev,
        "selection does not advance the revision"
    );
    assert_eq!(t.ok(json!({"type": "delete_layer", "layer_id": 4})), json!({}));
    // Failures.
    assert_eq!(
        t.err(json!({"type": "delete_layer", "layer_id": 1})),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        t.err(json!({"type": "delete_layer", "layer_id": 42})),
        ErrorCode::NotFound
    );
    assert_eq!(
        t.err(json!({"type": "add_layer", "kind": "image"})),
        ErrorCode::InvalidArgument
    );
    let missing = dir.join("nope.png");
    assert_eq!(
        t.err(json!({"type": "add_layer", "kind": "image", "path": missing.to_str().unwrap()})),
        ErrorCode::NotFound
    );
    assert_eq!(
        t.err(json!({"type": "update_layer", "layer_id": 2, "transform": {"tx": 1}})),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        t.err(json!({"type": "update_layer", "layer_id": 2, "name": "  "})),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        t.err(json!({"type": "select_layer", "layer_id": 42})),
        ErrorCode::NotFound
    );
}

#[test]
fn tabs_close_activate_switch() {
    let dir = tmpdir("tabs");
    let mut t = T::new();
    let a = t.open(&write_image(&dir, "a.png", 4, 4));
    let b = t.open(&write_image(&dir, "b.png", 4, 4));
    let c = t.open(&write_image(&dir, "c.png", 4, 4));
    assert_eq!(t.s.active, Some(c));
    assert_eq!(
        t.ok(json!({"type": "switch_tab", "direction": "next"})),
        json!({"active_document_id": a})
    );
    assert_eq!(
        t.ok(json!({"type": "switch_tab", "direction": "prev"})),
        json!({"active_document_id": c})
    );
    t.ok(json!({"type": "activate_document", "document_id": b}));
    t.ok(json!({"type": "rotate_90", "direction": "cw"}));
    assert_eq!(
        t.err(json!({"type": "close_document"})),
        ErrorCode::UnsavedChanges
    );
    t.ok(json!({"type": "close_document", "discard": true}));
    assert_eq!(t.s.active, Some(c), "right neighbour");
    t.ok(json!({"type": "close_document"}));
    assert_eq!(t.s.active, Some(a), "left neighbour when there is no right one");
    t.ok(json!({"type": "close_document", "document_id": a}));
    assert_eq!(t.s.active, None);
    assert_eq!(
        t.err(json!({"type": "activate_document", "document_id": a})),
        ErrorCode::NotFound
    );
    assert_eq!(
        t.err(json!({"type": "activate_document"})),
        ErrorCode::InvalidArgument
    );
}

#[test]
fn move_document_reorders_tabs() {
    let dir = tmpdir("move");
    let mut t = T::new();
    let a = t.open(&write_image(&dir, "a.png", 4, 4));
    let b = t.open(&write_image(&dir, "b.png", 4, 4));
    let c = t.open(&write_image(&dir, "c.png", 4, 4));
    let order = |t: &T| t.s.docs.iter().map(|d| d.id).collect::<Vec<_>>();
    assert_eq!(
        t.ok(json!({"type": "move_document", "document_id": c, "index": 0})),
        json!({"index": 0})
    );
    assert_eq!(order(&t), vec![c, a, b]);
    // Clamped; the active tab is the default target and stays active.
    t.ok(json!({"type": "move_document", "index": 99}));
    assert_eq!(order(&t), vec![a, b, c]);
    t.ok(json!({"type": "move_document", "document_id": a, "index": -5}));
    assert_eq!(order(&t), vec![a, b, c]);
    t.ok(json!({"type": "move_document", "document_id": a, "index": 1}));
    assert_eq!(order(&t), vec![b, a, c]);
    assert_eq!(t.s.active, Some(c));
    assert!(!t.s.doc(a).unwrap().dirty(), "tab order is not an edit");
    assert_eq!(
        t.err(json!({"type": "move_document", "document_id": 77, "index": 0})),
        ErrorCode::NotFound
    );
}

fn inject_detection(t: &mut T, id: DocId, rects: &[RotRect]) {
    let frame = t.s.doc(id).unwrap().state.frame;
    let regions = rects
        .iter()
        .enumerate()
        .map(|(i, r)| Region {
            index: i as u32 + 1,
            rect: *r,
            confidence: 0.9,
        })
        .collect();
    t.s.detections.insert(id, Detection { frame, regions });
}

#[test]
fn extract_regions() {
    let (mut t, _dir, id) = opened("extract", 100, 80);
    assert_eq!(
        t.err(json!({"type": "extract_regions"})),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        t.err(json!({"type": "extract_regions", "indices": [1]})),
        ErrorCode::InvalidArgument
    );
    let r1 = RotRect {
        cx: 20.0,
        cy: 20.0,
        width: 20.0,
        height: 10.0,
        angle: 0.0,
    };
    let r2 = RotRect {
        cx: 60.0,
        cy: 50.0,
        width: 30.0,
        height: 20.0,
        angle: 5.0,
    };
    inject_detection(&mut t, id, &[r1, r2]);
    assert!(t.info()["detection"].is_array());
    let out = t.ok(json!({"type": "extract_regions", "margin": 2}));
    let docs = out["documents"].as_array().unwrap();
    assert_eq!(docs.len(), 2);
    assert_eq!(docs[0]["title"], json!("scan (1)"));
    assert_eq!(docs[1]["title"], json!("scan (2)"));
    assert_eq!(
        (docs[0]["width"].clone(), docs[0]["height"].clone()),
        (json!(24), json!(14))
    );
    assert_eq!(docs[0]["dirty"], json!(true), "derived tabs start unsaved");
    assert_eq!(t.s.active, Some(id), "active tab unchanged");
    let order: Vec<&str> = t.s.docs.iter().map(|d| d.title.as_str()).collect();
    assert_eq!(order, vec!["scan.png", "scan (1)", "scan (2)"]);
    let out = t.ok(json!({"type": "extract_regions", "indices": [2]}));
    assert_eq!(out["documents"][0]["title"], json!("scan (3)"));
    assert_eq!(
        t.err(json!({"type": "extract_regions", "indices": [7]})),
        ErrorCode::InvalidArgument
    );
    let derived = t.s.docs[1].id;
    assert_eq!(
        t.s.doc(derived).unwrap().source_path,
        t.s.doc(id).unwrap().source_path
    );
    // Explicit regions need no detection; a rotation invalidates the stored one.
    t.ok(json!({"type": "rotate", "angle": 1}));
    assert_eq!(t.info()["detection"], Value::Null);
    assert_eq!(
        t.err(json!({"type": "extract_regions"})),
        ErrorCode::InvalidArgument
    );
    let out = t.ok(json!({"type": "extract_regions", "regions": [{"cx": 5, "cy": 5, "width": 4, "height": 4, "angle": 0}]}));
    assert_eq!(out["documents"].as_array().unwrap().len(), 1);
    assert_eq!(t.err(json!({"type": "extract_regions", "regions": [{"cx": 5, "cy": 5, "width": 0, "height": 4, "angle": 0}]})), ErrorCode::InvalidArgument);
}

#[test]
fn export_rules_and_no_overwrite() {
    let (mut t, dir, _) = opened("export", 30, 20);
    let out = dir.join("out.png");
    let p = out.to_str().unwrap();
    assert_eq!(t.info()["dirty"], json!(false));
    t.ok(json!({"type": "rotate_90", "direction": "cw"}));
    let r = t.ok(json!({"type": "export", "path": p}));
    assert_eq!(r["width"], json!(20));
    assert_eq!(r["height"], json!(30));
    assert_eq!(r["format"], json!("png"));
    assert_eq!(r["bit_depth"], json!(8));
    assert_eq!(
        r["bytes"].as_u64().unwrap(),
        std::fs::metadata(&out).unwrap().len()
    );
    assert_eq!(t.info()["dirty"], json!(false), "export marks the document saved");
    let (w, h, tg, data) = parse_raw(&std::fs::read(&out).unwrap());
    assert_eq!((w, h, tg), (20, 30, tag(EncodePixel::Rgb8)));
    // After a clockwise quarter turn, output (0, 0) is source (0, 19): R = 0, G = 19.
    assert_eq!(&data[..3], &[0, 19, 100]);
    // No temporary files left behind.
    let names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(names.iter().all(|n| !n.contains("pettan-tmp")), "{names:?}");
    // Never overwrite without being asked.
    let before = std::fs::read(&out).unwrap();
    t.ok(json!({"type": "flip", "axis": "horizontal"}));
    assert_eq!(t.err(json!({"type": "export", "path": p})), ErrorCode::FileExists);
    assert_eq!(std::fs::read(&out).unwrap(), before);
    t.ok(json!({"type": "export", "path": p, "overwrite": true}));
    assert_ne!(std::fs::read(&out).unwrap(), before);
    // Layout rules: grayscale + binarize gives a bilevel image; bit_depth 8 keeps it gray.
    t.ok(json!({"type": "set_adjustments", "values": {"binarize": {"enabled": true}}}));
    let bw = dir.join("bw.tif");
    assert_eq!(
        t.ok(json!({"type": "export", "path": bw.to_str().unwrap()}))["bit_depth"],
        json!(1)
    );
    assert_eq!(
        parse_raw(&std::fs::read(&bw).unwrap()).2,
        tag(EncodePixel::Bilevel)
    );
    let g8 = dir.join("g8.png");
    t.ok(json!({"type": "export", "path": g8.to_str().unwrap(), "bit_depth": 8}));
    assert_eq!(parse_raw(&std::fs::read(&g8).unwrap()).2, tag(EncodePixel::Gray8));
    let g16 = dir.join("g16.png");
    assert_eq!(
        t.ok(json!({"type": "export", "path": g16.to_str().unwrap(), "bit_depth": 16}))["bit_depth"],
        json!(16)
    );
    assert_eq!(
        parse_raw(&std::fs::read(&g16).unwrap()).2,
        tag(EncodePixel::Gray16)
    );
    let j = dir.join("x.jpg");
    t.ok(json!({"type": "export", "path": j.to_str().unwrap()}));
    assert_eq!(parse_raw(&std::fs::read(&j).unwrap()).2, tag(EncodePixel::Gray8));
    // Failures.
    assert_eq!(
        t.err(json!({"type": "export", "path": "out.png"})),
        ErrorCode::InvalidArgument
    );
    let odd = dir.join("out.bmp");
    assert_eq!(
        t.err(json!({"type": "export", "path": odd.to_str().unwrap()})),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        t.err(json!({"type": "export", "path": odd.to_str().unwrap(), "format": "gif"})),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        t.err(json!({"type": "export", "path": j.to_str().unwrap(), "bit_depth": 16, "overwrite": true})),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        t.err(json!({"type": "export", "path": p, "overwrite": true, "quality": 0})),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        t.err(json!({"type": "export", "path": p, "overwrite": true, "background": "white"})),
        ErrorCode::InvalidArgument
    );
}

/// Issue #13: a missing folder is named in the error, is not created, and the temporary file's
/// name never reaches the user.
#[test]
fn export_to_missing_folder_names_the_folder() {
    let (mut t, dir, _) = opened("export-nodir", 10, 10);
    let missing = dir.join("no-such-dir");
    let target = missing.join("a.png");
    let e = t
        .run(json!({"type": "export", "path": target.to_str().unwrap()}))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Io, "{e}");
    assert_eq!(
        e.message,
        format!(
            "書き出し先のフォルダーがありません: {}。フォルダーを作るか、パスを確かめてください",
            missing.display()
        )
    );
    assert!(!missing.exists(), "folders are never created");
    // Same with overwrite: true (the check comes before anything is written).
    let e = t
        .run(json!({"type": "export", "path": target.to_str().unwrap(), "overwrite": true}))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Io);
    // A file where the folder should be.
    let file = dir.join("plain-file");
    std::fs::write(&file, b"x").unwrap();
    let e = t
        .run(json!({"type": "export", "path": file.join("a.png").to_str().unwrap()}))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Io);
    assert!(e.message.contains(&file.display().to_string()), "{e}");
    assert!(!e.message.contains("pettan-tmp"), "{e}");
    let names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(names.iter().all(|n| !n.contains("pettan-tmp")), "{names:?}");
}

/// Codec errors on the temporary file name the user's target instead (spec 02 §7 step 4).
#[test]
fn export_errors_name_the_target_not_the_temporary_file() {
    let dir = tmpdir("export-target-name");
    let target = dir.join("a.png");
    let tmp = dir.join(".a.png.pettan-tmp");
    let e = for_target(
        Error::io(format!(
            "ファイルを作成できません: {}: アクセスが拒否されました。",
            tmp.display()
        )),
        &tmp,
        &target,
    );
    assert_eq!(e.code, ErrorCode::Io);
    assert_eq!(
        e.message,
        format!(
            "ファイルを作成できません: {}: アクセスが拒否されました。",
            target.display()
        )
    );
    // A missing file while writing is an I/O failure, not a missing document.
    let e = for_target(
        io_error(&tmp, &std::io::Error::from(std::io::ErrorKind::NotFound)),
        &tmp,
        &target,
    );
    assert_eq!(e.code, ErrorCode::Io);
    assert!(e.message.contains(&target.display().to_string()) && !e.message.contains("pettan-tmp"));
}

#[test]
fn export_quick_never_overwrites() {
    let (mut t, dir, _) = opened("quick", 10, 10);
    let r1 = t.ok(json!({"type": "export_quick"}));
    let r2 = t.ok(json!({"type": "export_quick", "format": "png"}));
    let r3 = t.ok(json!({"type": "export_quick"}));
    assert_eq!(r1["path"], json!(dir.join("scan_1.jpg").display().to_string()));
    assert_eq!(r2["path"], json!(dir.join("scan_1.png").display().to_string()));
    assert_eq!(r3["path"], json!(dir.join("scan_2.jpg").display().to_string()));
    assert_eq!(
        t.err(json!({"type": "export_quick", "format": "bmp"})),
        ErrorCode::InvalidArgument
    );
    // A pasted document has no source path.
    let img = Arc::new(Image::from_rgba8(2, 2, vec![255; 16]).unwrap());
    t.s.apply(
        Command::NewDocumentFromImage {
            image: img,
            dpi: (96.0, 96.0),
        },
        Origin::Ui,
    )
    .unwrap();
    assert_eq!(t.err(json!({"type": "export_quick"})), ErrorCode::InvalidArgument);
}

#[test]
fn preview_size_scale_and_region() {
    let (mut t, _dir, id) = opened("preview", 400, 200);
    let out = t.run(json!({"type": "get_preview", "max_size": 100})).unwrap();
    let j = &out.json;
    assert_eq!((j["width"].clone(), j["height"].clone()), (json!(100), json!(50)));
    assert_eq!(j["scale"], json!(4.0));
    assert_eq!(
        j["region"],
        json!({"x": 0.0, "y": 0.0, "width": 400.0, "height": 200.0})
    );
    assert_eq!(
        (j["canvas_width"].clone(), j["document_id"].clone()),
        (json!(400), json!(id))
    );
    assert_eq!(j["mime_type"], json!("image/jpeg"));
    let img = out.image.unwrap();
    assert_eq!(img.mime_type, "image/jpeg");
    let (w, h, tg, _) = parse_raw(&img.bytes);
    assert_eq!((w, h, tg), (100, 50, tag(EncodePixel::Rgb8)));
    // Small regions are never upscaled; regions are clipped to the canvas.
    let j = t.ok(json!({"type": "get_preview", "region": {"x": 350, "y": -10, "width": 100, "height": 50}}));
    assert_eq!(
        j["region"],
        json!({"x": 350.0, "y": 0.0, "width": 50.0, "height": 40.0})
    );
    assert_eq!(
        (j["width"].clone(), j["height"].clone(), j["scale"].clone()),
        (json!(50), json!(40), json!(1.0))
    );
    // max_size is clamped to 64..=4096.
    assert_eq!(
        t.ok(json!({"type": "get_preview", "max_size": 1}))["width"],
        json!(64)
    );
    // Failures.
    assert_eq!(
        t.err(json!({"type": "get_preview", "region": {"x": 500, "y": 0, "width": 10, "height": 10}})),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        t.err(json!({"type": "get_preview", "overlay": "regions"})),
        ErrorCode::InvalidArgument
    );
    inject_detection(
        &mut t,
        id,
        &[RotRect {
            cx: 100.0,
            cy: 100.0,
            width: 80.0,
            height: 60.0,
            angle: 0.0,
        }],
    );
    assert!(t
        .run(json!({"type": "get_preview", "overlay": "regions"}))
        .is_ok());
}

#[test]
fn preview_grid_matches_canvas_coordinates() {
    // 1000 × 500 canvas at max_size 500: scale 0.5, grid every 100 canvas px = 50 preview px.
    let dir = tmpdir("grid");
    let mut t = T::new();
    t.open(&write_image(&dir, "g.png", 1000, 500));
    let out = t
        .run(json!({"type": "get_preview", "max_size": 500, "overlay": "grid"}))
        .unwrap();
    let (w, _, _, data) = parse_raw(&out.image.unwrap().bytes);
    let px = |x: u32, y: u32| {
        let i = ((y * w + x) * 3) as usize;
        [data[i], data[i + 1], data[i + 2]]
    };
    // Canvas x = 300 → preview column 150 carries the cyan line (B high), at a row away from labels.
    let on = px(150, 120);
    let off = px(175, 120);
    assert!(on[2] > off[2] + 40 && on[0] < off[0], "line {on:?} vs {off:?}");
    // The label "300" starts 3 px right of the line, 3 px from the top: white glyph pixels there.
    let label_white = (153..175)
        .flat_map(|x| (3..17).map(move |y| (x, y)))
        .any(|(x, y)| px(x, y) == [255, 255, 255]);
    assert!(label_white);
    // Horizontal line at canvas y = 200 → preview row 100, with its label at the left.
    let on = px(120, 100);
    assert!(on[2] > px(120, 110)[2] + 40);
}

#[test]
fn unsupported_commands() {
    let (mut t, _dir, _) = opened("unsupported", 10, 10);
    assert_eq!(
        t.err(json!({"type": "set_zoom", "mode": "fit"})),
        ErrorCode::Unsupported
    );
    assert_eq!(
        t.err(json!({"type": "set_tool", "tool": "crop"})),
        ErrorCode::Unsupported
    );
    assert_eq!(
        t.s.apply(
            Command::from_json(json!({"type": "get_preview"})).unwrap(),
            Origin::Mcp
        )
        .unwrap_err()
        .code,
        ErrorCode::Internal
    );
}

#[test]
fn internal_commands() {
    let mut t = T::new();
    let img = || Arc::new(Image::from_rgba8(3, 2, vec![255; 24]).unwrap());
    let a =
        t.s.apply(
            Command::NewDocumentFromImage {
                image: img(),
                dpi: (72.0, 72.0),
            },
            Origin::Ui,
        )
        .unwrap();
    assert_eq!(a.json["document"]["title"], json!("無題 1"));
    assert_eq!(a.json["document"]["dirty"], json!(true));
    t.s.apply(
        Command::NewDocumentFromImage {
            image: img(),
            dpi: (72.0, 72.0),
        },
        Origin::Ui,
    )
    .unwrap();
    assert_eq!(t.info()["title"], json!("無題 2"));
    let r =
        t.s.apply(
            Command::AddLayerFromImage {
                document_id: None,
                image: img(),
                name: "貼り付け".into(),
            },
            Origin::Ui,
        )
        .unwrap();
    assert_eq!(r.json["layer"]["name"], json!("貼り付け"));
    assert_eq!(t.info()["can_undo"], json!(true));
}

#[test]
fn gestures_group_and_end_on_other_origin() {
    let (mut t, _dir, _) = opened("gesture", 20, 20);
    t.run_as(json!({"type": "begin_gesture"}), Origin::Ui).unwrap();
    for _ in 0..3 {
        t.run_as(json!({"type": "rotate", "angle": 1, "mode": "keep"}), Origin::Ui)
            .unwrap();
        t.advance(2000);
    }
    t.run_as(json!({"type": "rotate", "angle": 1, "mode": "keep"}), Origin::Mcp)
        .unwrap();
    t.run_as(json!({"type": "rotate", "angle": 1, "mode": "keep"}), Origin::Ui)
        .unwrap();
    t.run_as(json!({"type": "end_gesture"}), Origin::Ui).unwrap();
    let doc = t.s.doc(1).unwrap();
    // Gesture (3 rotations) + MCP rotation + a new step after the gesture ended.
    let mut steps = 0;
    let mut h = doc.history.clone();
    let mut st = doc.state.clone();
    while let Ok((s, _)) = h.undo(&st) {
        st = s;
        steps += 1;
    }
    assert_eq!(steps, 3);
}

#[cfg(feature = "image-codec")]
#[test]
fn png_roundtrip_with_image_codec() {
    use crate::codec::ImageCrateCodec;
    let dir = tmpdir("roundtrip");
    let src = dir.join("src.png");
    let mut data = Vec::new();
    for y in 0..17u32 {
        for x in 0..23u32 {
            data.extend_from_slice(&[(x * 11) as u8, (y * 13) as u8, ((x + y) * 5) as u8, 255]);
        }
    }
    let buf = EncodeBuffer {
        width: 23,
        height: 17,
        pixel: EncodePixel::Rgba8,
        data: data.clone(),
    };
    let opts = EncodeOptions {
        format: FileFormat::Png,
        quality: 92,
        dpi: (96.0, 96.0),
        icc: None,
        metadata_from: None,
    };
    ImageCrateCodec.encode_file(&buf, &opts, &src).unwrap();
    let mut s = Session::new();
    let codec = ImageCrateCodec;
    let run = |s: &mut Session, v: Value| {
        s.execute_blocking(Command::from_json(v).unwrap(), Origin::Mcp, &codec)
            .unwrap()
    };
    run(
        &mut s,
        json!({"type": "open_image", "path": src.to_str().unwrap()}),
    );
    let out = dir.join("out.png");
    let r = run(&mut s, json!({"type": "export", "path": out.to_str().unwrap()}));
    assert_eq!(r.json["bit_depth"], json!(8));
    let back = ImageCrateCodec.decode_file(&out).unwrap();
    let rgb: Vec<u8> = data.chunks(4).flat_map(|p| p[..3].to_vec()).collect();
    let got: Vec<u8> = (0..17)
        .flat_map(|y| (0..23).flat_map(move |x| (0..3).map(move |c| (x, y, c))))
        .map(|(x, y, c)| back.image.sample(x, y, c) as u8)
        .collect();
    assert_eq!(got, rgb);
}

/// Writes a synthetic scan in the raw test format.
fn write_synth(dir: &Path, name: &str, img: &Image) -> PathBuf {
    let p = dir.join(name);
    let buf = EncodeBuffer {
        width: img.width,
        height: img.height,
        pixel: EncodePixel::Rgba8,
        data: img.data().to_vec(),
    };
    std::fs::write(&p, raw_bytes(&buf)).unwrap();
    p
}

fn two_photos() -> Image {
    use crate::synth::{synth_scan, Bg, ItemKind, SynthItem};
    let items = [
        SynthItem {
            rect: RotRect {
                cx: 300.0,
                cy: 300.0,
                width: 400.0,
                height: 300.0,
                angle: 4.0,
            },
            kind: ItemKind::Photo,
        },
        SynthItem {
            rect: RotRect {
                cx: 850.0,
                cy: 330.0,
                width: 350.0,
                height: 420.0,
                angle: -6.0,
            },
            kind: ItemKind::Photo,
        },
    ];
    synth_scan(1200, 700, Bg::Light, &items, 0.0, false, 21)
}

#[test]
fn detection_jobs_through_the_session() {
    let dir = tmpdir("detect");
    let mut t = T::new();
    let id = t.open(&write_synth(&dir, "scan.png", &two_photos()));
    let r = t.ok(json!({"type": "detect_regions"}));
    assert_eq!(r["regions"].as_array().unwrap().len(), 2);
    assert_eq!(r["regions"][0]["index"], json!(1));
    assert_eq!(t.info()["detection"].as_array().unwrap().len(), 2);
    assert!(t
        .run(json!({"type": "get_preview", "overlay": "regions"}))
        .is_ok());
    let out = t.ok(json!({"type": "auto_extract"}));
    assert_eq!(out["documents"].as_array().unwrap().len(), 2);
    assert_eq!(out["documents"][0]["title"], json!("scan (1)"));
    assert_eq!(t.s.active, Some(id));
    let sk = t.ok(json!({"type": "estimate_skew", "method": "edges"}));
    assert_eq!(sk["method"], json!("edges"));
    assert_eq!(
        sk["correction_angle"].as_f64().unwrap(),
        -sk["skew_angle"].as_f64().unwrap()
    );
    // Failures.
    assert_eq!(
        t.err(json!({"type": "detect_regions", "min_area_ratio": 2})),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        t.err(json!({"type": "detect_regions", "max_regions": 0})),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        t.err(json!({"type": "auto_adjust", "kind": "levels", "layer_id": 9})),
        ErrorCode::NotFound
    );
}

#[test]
fn detection_conflicts_when_the_frame_changes() {
    let dir = tmpdir("conflict");
    let mut t = T::new();
    t.open(&write_synth(&dir, "scan.png", &two_photos()));
    let job =
        t.s.start_job(
            Command::from_json(json!({"type": "detect_regions"})).unwrap(),
            Origin::Mcp,
        )
        .unwrap();
    let out = job.run(&RawCodec, &AtomicBool::new(false)).unwrap();
    t.ok(json!({"type": "rotate", "angle": 1}));
    assert_eq!(t.s.finish_job(out).unwrap_err().code, ErrorCode::Conflict);
    assert_eq!(t.info()["detection"], Value::Null, "nothing stored");
    // Adjustment changes do not conflict, and closing the tab makes it not_found.
    let job =
        t.s.start_job(
            Command::from_json(json!({"type": "detect_regions"})).unwrap(),
            Origin::Mcp,
        )
        .unwrap();
    let out = job.run(&RawCodec, &AtomicBool::new(false)).unwrap();
    t.ok(json!({"type": "set_adjustments", "values": {"contrast": 10}}));
    assert!(t.s.finish_job(out).is_ok());
    let job =
        t.s.start_job(
            Command::from_json(json!({"type": "detect_regions"})).unwrap(),
            Origin::Mcp,
        )
        .unwrap();
    let out = job.run(&RawCodec, &AtomicBool::new(false)).unwrap();
    t.ok(json!({"type": "close_document", "discard": true}));
    assert_eq!(t.s.finish_job(out).unwrap_err().code, ErrorCode::NotFound);
}

#[test]
fn auto_straighten_trim_and_adjust() {
    use crate::synth::{synth_scan, Bg, ItemKind, SynthItem};
    let dir = tmpdir("auto");
    let mut t = T::new();
    let it = SynthItem {
        rect: RotRect {
            cx: 500.0,
            cy: 350.0,
            width: 600.0,
            height: 400.0,
            angle: 3.0,
        },
        kind: ItemKind::Photo,
    };
    t.open(&write_synth(
        &dir,
        "tilt.png",
        &synth_scan(1000, 700, Bg::Light, &[it], 0.0, false, 22),
    ));
    let r = t.ok(json!({"type": "auto_straighten"}));
    assert_eq!(r["applied"], json!(true));
    assert!((r["correction_angle"].as_f64().unwrap() + 3.0).abs() < 0.1, "{r}");
    assert_eq!(t.ok(json!({"type": "undo"})), json!({"label": "自動水平補正"}));
    let flat = SynthItem {
        rect: RotRect {
            cx: 400.0,
            cy: 300.0,
            width: 300.0,
            height: 200.0,
            angle: 0.0,
        },
        kind: ItemKind::Photo,
    };
    t.open(&write_synth(
        &dir,
        "flat.png",
        &synth_scan(800, 600, Bg::Light, &[flat], 0.0, false, 23),
    ));
    let r = t.ok(json!({"type": "auto_trim"}));
    let (w, h) = (r["width"].as_f64().unwrap(), r["height"].as_f64().unwrap());
    assert!((w - 300.0).abs() <= 4.0 && (h - 200.0).abs() <= 4.0, "{r}");
    let r = t.ok(json!({"type": "auto_adjust", "kind": "threshold"}));
    assert_eq!(r["adjustments"]["binarize"]["enabled"], json!(true));
    assert_eq!(t.ok(json!({"type": "undo"})), json!({"label": "自動調整"}));
}
