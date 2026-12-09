//! `--bench-startup` output (spec 05 §12). Pure.

use serde_json::json;
use std::sync::OnceLock;

/// Entering `main` (process loader and CRT start-up before it). Set by main.rs.
pub static MAIN_MS: OnceLock<f64> = OnceLock::new();
/// After the single-instance mutex and the first pipe instance (spec 05 §2 steps 1-2).
pub static INSTANCE_MS: OnceLock<f64> = OnceLock::new();

// Points on the workers, set by the first preview decode (spec 05 §9.4, §12). Each is set
// once; later decodes leave them alone.
/// A worker thread started running (before its COM initialisation)...
pub static WORKER_START_MS: OnceLock<f64> = OnceLock::new();
/// ...and has initialised COM.
pub static WORKER_COM_MS: OnceLock<f64> = OnceLock::new();
/// The preview decode has its WIC factory (loading `windowscodecs.dll` on first use)...
pub static PREVIEW_FACTORY_MS: OnceLock<f64> = OnceLock::new();
/// ...has opened the file and read the frame's size and orientation...
pub static PREVIEW_HEADER_MS: OnceLock<f64> = OnceLock::new();
/// ...has the reduced pixels (`IWICBitmapSourceTransform::CopyPixels`)...
pub static PREVIEW_DECODED_MS: OnceLock<f64> = OnceLock::new();
/// ...and has converted and oriented them, ready to send to the UI thread.
pub static PREVIEW_DONE_MS: OnceLock<f64> = OnceLock::new();

/// A window message handled while `ShowWindow` ran (spec 05 §12 `show_messages`).
#[derive(Debug, Clone, PartialEq)]
pub struct ShowMessage {
    pub msg: u32,
    /// 0 for messages sent by `ShowWindow` itself, 1 for those sent while handling one, ...
    pub depth: u32,
    /// Time in the window procedure, including the messages nested in it.
    pub ms: f64,
}

/// Messages shorter than this are left out of `show_messages`.
pub const SHOW_MESSAGE_MIN_MS: f64 = 0.1;

/// The usual name of a window message `ShowWindow` may send, else its number in hex.
pub fn message_name(msg: u32) -> String {
    let name = match msg {
        0x0003 => "WM_MOVE",
        0x0005 => "WM_SIZE",
        0x0006 => "WM_ACTIVATE",
        0x0007 => "WM_SETFOCUS",
        0x0008 => "WM_KILLFOCUS",
        0x000F => "WM_PAINT",
        0x0014 => "WM_ERASEBKGND",
        0x0018 => "WM_SHOWWINDOW",
        0x001C => "WM_ACTIVATEAPP",
        0x0020 => "WM_SETCURSOR",
        0x0024 => "WM_GETMINMAXINFO",
        0x003D => "WM_GETOBJECT",
        0x0046 => "WM_WINDOWPOSCHANGING",
        0x0047 => "WM_WINDOWPOSCHANGED",
        0x007F => "WM_GETICON",
        0x0083 => "WM_NCCALCSIZE",
        0x0084 => "WM_NCHITTEST",
        0x0085 => "WM_NCPAINT",
        0x0086 => "WM_NCACTIVATE",
        0x0281 => "WM_IME_SETCONTEXT",
        0x0282 => "WM_IME_NOTIFY",
        0x031F => "WM_DWMNCRENDERINGCHANGED",
        0x0090 => "WM_UAHDESTROYWINDOW",
        0x0091 => "WM_UAHDRAWMENU",
        0x0093 => "WM_UAHINITMENU",
        0x0094 => "WM_UAHMEASUREMENUITEM",
        0x0095 => "WM_UAHNCPAINTMENUPOPUP",
        _ => return format!("0x{msg:04X}"),
    };
    name.to_string()
}

/// The points up to `gpu_frame_ms` are milliseconds since process creation; the rest are
/// durations of the parts of the first `WM_PAINT` and of the hardware device creation.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StartupTimes {
    pub main_ms: Option<f64>,
    pub instance_ms: Option<f64>,
    /// After `CreateWindowExW` and the dark title bar, before `ShowWindow` (step 3 in two).
    pub window_created_ms: Option<f64>,
    /// The app state is made and laid out; `ShowWindow` comes next.
    pub app_ready_ms: Option<f64>,
    pub window_shown_ms: Option<f64>,
    pub first_frame_ms: Option<f64>,
    /// The worker side of the preview: see the statics of the same names.
    pub worker_start_ms: Option<f64>,
    pub worker_com_ms: Option<f64>,
    pub preview_factory_ms: Option<f64>,
    pub preview_header_ms: Option<f64>,
    pub preview_decoded_ms: Option<f64>,
    pub preview_done_ms: Option<f64>,
    /// The reduced preview (spec 05 §9.4) arrived on the UI thread, before it is drawn.
    pub preview_ms: Option<f64>,
    /// The frame of `first_image_ms` started (its `WM_PAINT`).
    pub image_paint_ms: Option<f64>,
    /// Only when files were given on the command line: the first frame with image content
    /// (the reduced preview, spec 05 §9.4)...
    pub first_image_ms: Option<f64>,
    /// ...and the first frame with the final render of the fully decoded image.
    pub full_image_ms: Option<f64>,
    /// The first frame drawn with the hardware device (absent if it could not be created).
    pub gpu_frame_ms: Option<f64>,
    /// Durations in step 6: `D2D1CreateFactory`...
    pub d2d_factory_ms: Option<f64>,
    /// ...`DWriteCreateFactory` and the font lookup...
    pub dwrite_ms: Option<f64>,
    /// ...the WARP Direct3D 11 device and the Direct2D device on it...
    pub device_ms: Option<f64>,
    /// ...the device context, swap chain and target bitmap...
    pub target_ms: Option<f64>,
    /// ...and drawing the first frame (`BeginDraw` to `EndDraw` and `Present`).
    pub first_draw_ms: Option<f64>,
    /// Durations in the frame of `first_image_ms`: making the bitmaps of the images...
    pub image_upload_ms: Option<f64>,
    /// ...`BeginDraw` to `EndDraw`...
    pub image_draw_ms: Option<f64>,
    /// ...and `Present`.
    pub image_present_ms: Option<f64>,
    /// Duration of the hardware device creation on its own thread (step 7).
    pub gpu_device_ms: Option<f64>,
    /// The window procedure's share of `ShowWindow`, in the order the messages came.
    pub show_messages: Vec<ShowMessage>,
    /// The files were opened before ShowWindow (`PETTAN_BENCH_OPEN_BEFORE_SHOW`).
    pub open_before_show: bool,
    /// The client area (physical pixels) when the JSON was written: what each frame fills.
    pub client_size: Option<(u32, u32)>,
    pub exe_bytes: Option<u64>,
}

impl StartupTimes {
    /// Takes the worker points from the statics (set on the workers, spec 05 §12).
    pub fn take_worker_marks(&mut self) {
        let get = |m: &OnceLock<f64>| m.get().copied();
        self.worker_start_ms = get(&WORKER_START_MS);
        self.worker_com_ms = get(&WORKER_COM_MS);
        self.preview_factory_ms = get(&PREVIEW_FACTORY_MS);
        self.preview_header_ms = get(&PREVIEW_HEADER_MS);
        self.preview_decoded_ms = get(&PREVIEW_DECODED_MS);
        self.preview_done_ms = get(&PREVIEW_DONE_MS);
    }
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

impl StartupTimes {
    /// One JSON object, keys in the order of spec 05 §12; missing values are left out.
    pub fn to_json(&self) -> String {
        let ms = [
            ("main_ms", self.main_ms),
            ("instance_ms", self.instance_ms),
            ("window_created_ms", self.window_created_ms),
            ("app_ready_ms", self.app_ready_ms),
            ("window_shown_ms", self.window_shown_ms),
            ("first_frame_ms", self.first_frame_ms),
            ("worker_start_ms", self.worker_start_ms),
            ("worker_com_ms", self.worker_com_ms),
            ("preview_factory_ms", self.preview_factory_ms),
            ("preview_header_ms", self.preview_header_ms),
            ("preview_decoded_ms", self.preview_decoded_ms),
            ("preview_done_ms", self.preview_done_ms),
            ("preview_ms", self.preview_ms),
            ("image_paint_ms", self.image_paint_ms),
            ("first_image_ms", self.first_image_ms),
            ("full_image_ms", self.full_image_ms),
            ("gpu_frame_ms", self.gpu_frame_ms),
            ("d2d_factory_ms", self.d2d_factory_ms),
            ("dwrite_ms", self.dwrite_ms),
            ("device_ms", self.device_ms),
            ("target_ms", self.target_ms),
            ("first_draw_ms", self.first_draw_ms),
            ("image_upload_ms", self.image_upload_ms),
            ("image_draw_ms", self.image_draw_ms),
            ("image_present_ms", self.image_present_ms),
            ("gpu_device_ms", self.gpu_device_ms),
        ];
        let mut parts: Vec<String> = ms
            .iter()
            .filter_map(|(k, v)| v.map(|v| format!("\"{k}\":{}", json!(round1(v)))))
            .collect();
        let shown: Vec<&ShowMessage> = self
            .show_messages
            .iter()
            .filter(|m| m.ms >= SHOW_MESSAGE_MIN_MS)
            .collect();
        if !shown.is_empty() {
            let list: Vec<_> = shown
                .iter()
                .map(|m| json!({"msg": message_name(m.msg), "depth": m.depth, "ms": round1(m.ms)}))
                .collect();
            parts.push(format!("\"show_messages\":{}", json!(list)));
        }
        if self.open_before_show {
            parts.push("\"open_before_show\":true".to_string());
        }
        if let Some((w, h)) = self.client_size {
            parts.push(format!("\"client_width\":{w},\"client_height\":{h}"));
        }
        if let Some(b) = self.exe_bytes {
            parts.push(format!("\"exe_bytes\":{b}"));
        }
        format!("{{{}}}", parts.join(","))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_shape() {
        let t = StartupTimes {
            window_shown_ms: Some(21.44),
            first_frame_ms: Some(38.86),
            exe_bytes: Some(2310144),
            ..Default::default()
        };
        assert_eq!(
            t.to_json(),
            r#"{"window_shown_ms":21.4,"first_frame_ms":38.9,"exe_bytes":2310144}"#
        );
        let t = StartupTimes {
            main_ms: Some(4.06),
            instance_ms: Some(4.6),
            first_image_ms: Some(80.04),
            full_image_ms: Some(260.25),
            ..t
        };
        assert_eq!(
            t.to_json(),
            r#"{"main_ms":4.1,"instance_ms":4.6,"window_shown_ms":21.4,"first_frame_ms":38.9,"first_image_ms":80.0,"full_image_ms":260.3,"exe_bytes":2310144}"#
        );
        let t = StartupTimes {
            window_created_ms: Some(15.02),
            preview_ms: Some(70.0),
            gpu_frame_ms: Some(301.0),
            d2d_factory_ms: Some(1.23),
            dwrite_ms: Some(2.0),
            device_ms: Some(8.04),
            target_ms: Some(3.5),
            first_draw_ms: Some(4.0),
            gpu_device_ms: Some(255.55),
            ..t
        };
        assert_eq!(
            t.to_json(),
            r#"{"main_ms":4.1,"instance_ms":4.6,"window_created_ms":15.0,"window_shown_ms":21.4,"first_frame_ms":38.9,"preview_ms":70.0,"first_image_ms":80.0,"full_image_ms":260.3,"gpu_frame_ms":301.0,"d2d_factory_ms":1.2,"dwrite_ms":2.0,"device_ms":8.0,"target_ms":3.5,"first_draw_ms":4.0,"gpu_device_ms":255.6,"exe_bytes":2310144}"#
        );
    }

    #[test]
    fn json_breakdown() {
        let t = StartupTimes {
            window_created_ms: Some(15.0),
            app_ready_ms: Some(15.5),
            window_shown_ms: Some(21.4),
            worker_start_ms: Some(22.0),
            worker_com_ms: Some(23.0),
            preview_factory_ms: Some(30.0),
            preview_header_ms: Some(31.0),
            preview_decoded_ms: Some(60.0),
            preview_done_ms: Some(62.0),
            preview_ms: Some(62.5),
            image_paint_ms: Some(63.0),
            first_image_ms: Some(70.0),
            image_upload_ms: Some(1.0),
            image_draw_ms: Some(4.0),
            image_present_ms: Some(2.0),
            show_messages: vec![
                ShowMessage {
                    msg: 0x0006,
                    depth: 0,
                    ms: 3.04,
                },
                ShowMessage {
                    msg: 0x0281,
                    depth: 1,
                    ms: 2.5,
                },
                ShowMessage {
                    msg: 0x1234,
                    depth: 0,
                    ms: 0.2,
                },
                ShowMessage {
                    msg: 0x0018,
                    depth: 0,
                    ms: 0.05,
                },
            ],
            open_before_show: true,
            client_size: Some((1400, 900)),
            ..Default::default()
        };
        assert_eq!(
            t.to_json(),
            concat!(
                r#"{"window_created_ms":15.0,"app_ready_ms":15.5,"window_shown_ms":21.4,"#,
                r#""worker_start_ms":22.0,"worker_com_ms":23.0,"preview_factory_ms":30.0,"#,
                r#""preview_header_ms":31.0,"preview_decoded_ms":60.0,"preview_done_ms":62.0,"#,
                r#""preview_ms":62.5,"image_paint_ms":63.0,"first_image_ms":70.0,"#,
                r#""image_upload_ms":1.0,"image_draw_ms":4.0,"image_present_ms":2.0,"#,
                r#""show_messages":[{"depth":0,"ms":3.0,"msg":"WM_ACTIVATE"},"#,
                r#"{"depth":1,"ms":2.5,"msg":"WM_IME_SETCONTEXT"},{"depth":0,"ms":0.2,"msg":"0x1234"}],"#,
                r#""open_before_show":true,"client_width":1400,"client_height":900}"#
            )
        );
    }

    #[test]
    fn worker_marks_are_copied() {
        let _ = PREVIEW_DECODED_MS.set(42.0);
        let mut t = StartupTimes::default();
        t.take_worker_marks();
        assert_eq!(t.preview_decoded_ms, Some(42.0));
    }
}
