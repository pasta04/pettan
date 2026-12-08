//! `--bench-startup` output (spec 05 §12). Pure.

use serde_json::json;

/// Milliseconds since process creation.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StartupTimes {
    pub window_shown_ms: Option<f64>,
    pub first_frame_ms: Option<f64>,
    /// Only when files were given on the command line.
    pub first_image_ms: Option<f64>,
    pub exe_bytes: Option<u64>,
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

impl StartupTimes {
    /// One JSON object, keys in the order of spec 05 §12; missing values are left out.
    pub fn to_json(&self) -> String {
        let ms = [
            ("window_shown_ms", self.window_shown_ms),
            ("first_frame_ms", self.first_frame_ms),
            ("first_image_ms", self.first_image_ms),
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
            first_image_ms: None,
            exe_bytes: Some(2310144),
        };
        assert_eq!(
            t.to_json(),
            r#"{"window_shown_ms":21.4,"first_frame_ms":38.9,"exe_bytes":2310144}"#
        );
    }
}
