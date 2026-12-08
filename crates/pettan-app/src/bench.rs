//! `--bench-startup` output (spec 05 §12). Pure.

use serde_json::json;
use std::sync::OnceLock;

/// Entering `main` (process loader and CRT start-up before it). Set by main.rs.
pub static MAIN_MS: OnceLock<f64> = OnceLock::new();
/// After the single-instance mutex and the first pipe instance (spec 05 §2 steps 1-2).
pub static INSTANCE_MS: OnceLock<f64> = OnceLock::new();

/// Milliseconds since process creation.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StartupTimes {
    pub main_ms: Option<f64>,
    pub instance_ms: Option<f64>,
    pub window_shown_ms: Option<f64>,
    pub first_frame_ms: Option<f64>,
    /// Only when files were given on the command line: the first frame with image content
    /// (the reduced preview, spec 05 §9.4)...
    pub first_image_ms: Option<f64>,
    /// ...and the first frame with the final render of the fully decoded image.
    pub full_image_ms: Option<f64>,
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
            ("window_shown_ms", self.window_shown_ms),
            ("first_frame_ms", self.first_frame_ms),
            ("first_image_ms", self.first_image_ms),
            ("full_image_ms", self.full_image_ms),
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
            main_ms: None,
            instance_ms: None,
            window_shown_ms: Some(21.44),
            first_frame_ms: Some(38.86),
            first_image_ms: None,
            full_image_ms: None,
            exe_bytes: Some(2310144),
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
    }
}
