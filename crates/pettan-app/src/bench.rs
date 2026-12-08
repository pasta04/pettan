//! `--bench-startup` output (spec 05 §12). Pure.

use serde_json::json;
use std::sync::OnceLock;

/// Entering `main` (process loader and CRT start-up before it). Set by main.rs.
pub static MAIN_MS: OnceLock<f64> = OnceLock::new();
/// After the single-instance mutex and the first pipe instance (spec 05 §2 steps 1-2).
pub static INSTANCE_MS: OnceLock<f64> = OnceLock::new();

/// The points up to `gpu_frame_ms` are milliseconds since process creation; the rest are
/// durations of the parts of the first `WM_PAINT` and of the hardware device creation.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StartupTimes {
    pub main_ms: Option<f64>,
    pub instance_ms: Option<f64>,
    /// After `CreateWindowExW` and the dark title bar, before `ShowWindow` (step 3 in two).
    pub window_created_ms: Option<f64>,
    pub window_shown_ms: Option<f64>,
    pub first_frame_ms: Option<f64>,
    /// The reduced preview (spec 05 §9.4) arrived on the UI thread, before it is drawn.
    pub preview_ms: Option<f64>,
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
    /// Duration of the hardware device creation on its own thread (step 7).
    pub gpu_device_ms: Option<f64>,
    pub exe_bytes: Option<u64>,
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
            ("window_shown_ms", self.window_shown_ms),
            ("first_frame_ms", self.first_frame_ms),
            ("preview_ms", self.preview_ms),
            ("first_image_ms", self.first_image_ms),
            ("full_image_ms", self.full_image_ms),
            ("gpu_frame_ms", self.gpu_frame_ms),
            ("d2d_factory_ms", self.d2d_factory_ms),
            ("dwrite_ms", self.dwrite_ms),
            ("device_ms", self.device_ms),
            ("target_ms", self.target_ms),
            ("first_draw_ms", self.first_draw_ms),
            ("gpu_device_ms", self.gpu_device_ms),
        ];
        let mut parts: Vec<String> = ms
            .iter()
            .filter_map(|(k, v)| v.map(|v| format!("\"{k}\":{}", json!(round1(v)))))
            .collect();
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
}
