//! `D` with and without detection results (spec 05 §7.5, §7.9).

use super::*;
use crate::ui::actions::Action;

fn press_d(h: &mut Harness) {
    h.app.input(Input::KeyDown {
        key: Key::Char('D'),
        mods: Modifiers::default(),
    });
}

/// A light 400 × 300 scan with one dark 200 × 120 document in the middle.
fn scan(h: &Harness, name: &str) -> String {
    let (w, h_px) = (400u32, 300u32);
    let mut data = Vec::with_capacity((w * h_px * 3) as usize);
    for y in 0..h_px {
        for x in 0..w {
            let inside = (100..300).contains(&x) && (90..210).contains(&y);
            data.extend_from_slice(&[if inside { 60 } else { 235 }; 3]);
        }
    }
    let path = h.dir.join(name);
    let buf = EncodeBuffer {
        width: w,
        height: h_px,
        pixel: EncodePixel::Rgb8,
        data,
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
fn d_detects_first_when_there_are_no_results() {
    let mut h = Harness::new("regions-d");
    let path = scan(&h, "scan.png");
    let r = h.send(json!({"type": "open_image", "path": path}), Origin::Ui);
    h.run_jobs();
    let id = take_one(&r).unwrap().json["document"]["id"].as_u64().unwrap() as DocId;
    assert!(!h.app.view.show_regions);
    assert!(h.app.session.valid_detection(id).is_none());

    // No results yet: D runs detection as a job, and a second D while it runs adds nothing.
    press_d(&mut h);
    assert_eq!(h.app.jobs_running(), 1);
    press_d(&mut h);
    assert_eq!(h.app.jobs_running(), 1);
    h.run_jobs();
    assert!(h.app.view.show_regions, "the found regions are shown");
    let regions = h.app.session.valid_detection(id).expect("detected");
    assert_eq!(regions.len(), 1);
    let r = regions[0].rect;
    assert!(
        (r.cx - 200.0).abs() <= 1.0 && (r.cy - 150.0).abs() <= 1.0,
        "{r:?}"
    );
    assert_eq!(
        h.app.session.docs.len(),
        1,
        "detection only: nothing is extracted"
    );
    assert!(h.app.frame_model().toast.is_none());

    // With results, D only toggles them (no new job).
    press_d(&mut h);
    assert!(!h.app.view.show_regions);
    press_d(&mut h);
    assert!(h.app.view.show_regions);
    assert_eq!(h.app.jobs_running(), 0);
    // The menu item takes the same path.
    h.app.run_action(Action::ToggleRegions);
    assert!(!h.app.view.show_regions);

    // A frame change makes the results stale: D detects again.
    h.send(json!({"type": "rotate_90", "direction": "cw"}), Origin::Ui);
    assert!(h.app.session.valid_detection(id).is_none());
    h.app.run_action(Action::ToggleRegions);
    assert_eq!(h.app.jobs_running(), 1);
    h.run_jobs();
    assert!(h.app.view.show_regions);
    assert_eq!(h.app.session.valid_detection(id).map(<[_]>::len), Some(1));
}

#[test]
fn d_on_a_blank_scan_says_nothing_was_found() {
    let mut h = Harness::new("regions-blank");
    let id = h.open("blank.png", 300, 200);
    press_d(&mut h);
    h.run_jobs();
    assert_eq!(h.app.session.valid_detection(id).map(<[_]>::len), Some(0));
    let t = h
        .app
        .frame_model()
        .toast
        .expect("a toast explains why nothing is shown");
    assert_eq!(t.message, "原稿が見つかりませんでした(検出結果 0 件)");
    assert!(!t.error);

    // MCP callers get the empty list in the reply, without a toast on screen.
    let serial = h.app.toast_serial();
    h.app.dismiss_toast(serial);
    let r = h.send(json!({"type": "detect_regions"}), Origin::Mcp);
    h.run_jobs();
    assert_eq!(take_one(&r).unwrap().json["regions"], json!([]));
    assert!(h.app.frame_model().toast.is_none());
}

#[test]
fn d_without_a_tab_only_toggles() {
    let mut h = Harness::new("regions-none");
    press_d(&mut h);
    assert_eq!(h.app.jobs_running(), 0);
    assert!(h.app.view.show_regions);
}
