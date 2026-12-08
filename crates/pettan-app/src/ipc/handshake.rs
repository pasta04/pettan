//! The first line of a pipe connection (spec 04 §1.4). Pure.

use serde::Deserialize;
use serde_json::{json, Value};

/// Pipe protocol number (`"pettan": 1`).
pub const PROTOCOL: u64 = 1;

/// What the client asked to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hello {
    Mcp,
    Control,
    Open { paths: Vec<String>, activate: bool },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    #[allow(dead_code)]
    pettan: u64,
    role: String,
    #[allow(dead_code)]
    client: Option<String>,
    paths: Option<Vec<String>>,
    activate: Option<bool>,
}

/// Parses the handshake. `Err` carries the refusal line to send before closing.
pub fn parse(line: &[u8]) -> Result<Hello, String> {
    let v: Value =
        serde_json::from_slice(line).map_err(|_| refuse("ハンドシェイクが JSON ではありません"))?;
    // The version is checked before anything else, so a newer client gets the message that
    // explains the real problem (spec 04 §1.4).
    if v.get("pettan").and_then(Value::as_u64) != Some(PROTOCOL) {
        return Err(refuse("unsupported protocol version"));
    }
    let raw: Raw = serde_json::from_value(v)
        .map_err(|e| refuse(&format!("ハンドシェイクの形式が正しくありません: {e}")))?;
    let fields_for_open = raw.paths.is_some() || raw.activate.is_some();
    match raw.role.as_str() {
        "mcp" | "control" if fields_for_open => Err(refuse(
            "paths と activate は role が \"open\" のときだけ指定できます",
        )),
        "mcp" => Ok(Hello::Mcp),
        "control" => Ok(Hello::Control),
        "open" => Ok(Hello::Open {
            paths: raw.paths.unwrap_or_default(),
            activate: raw.activate.unwrap_or(false),
        }),
        other => Err(refuse(&format!(
            "不明な role です: {other}(mcp、control、open のどれかを指定してください)"
        ))),
    }
}

pub fn accept() -> String {
    json!({"pettan": PROTOCOL, "ok": true, "version": pettan_core::VERSION}).to_string()
}

pub fn refuse(message: &str) -> String {
    json!({"pettan": PROTOCOL, "ok": false, "error": message}).to_string()
}

/// The line a second `pettan.exe` sends (spec 05 §2.2).
pub fn open_request(paths: &[String]) -> String {
    json!({"pettan": PROTOCOL, "role": "open", "paths": paths, "activate": true}).to_string()
}

/// Whether a handshake reply accepted the connection.
pub fn reply_ok(line: &[u8]) -> bool {
    serde_json::from_slice::<Value>(line)
        .map(|v| v.get("ok") == Some(&Value::Bool(true)))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error_of(line: &str) -> String {
        let r = parse(line.as_bytes()).unwrap_err();
        let v: Value = serde_json::from_str(&r).unwrap();
        assert_eq!(v["ok"], false);
        assert_eq!(v["pettan"], 1);
        v["error"].as_str().unwrap().to_string()
    }

    #[test]
    fn roles() {
        assert_eq!(parse(br#"{"pettan": 1, "role": "mcp"}"#), Ok(Hello::Mcp));
        assert_eq!(
            parse(br#"{"pettan": 1, "role": "control", "client": "streamdeck/0.1.0"}"#),
            Ok(Hello::Control)
        );
        assert_eq!(
            parse(br#"{"pettan": 1, "role": "open", "paths": ["C:\\scan\\a.jpg"], "activate": true}"#),
            Ok(Hello::Open {
                paths: vec!["C:\\scan\\a.jpg".into()],
                activate: true
            })
        );
        assert_eq!(
            parse(br#"{"pettan":1,"role":"open"}"#),
            Ok(Hello::Open {
                paths: vec![],
                activate: false
            })
        );
        let line = open_request(&["C:\\a b\\c.png".into()]);
        assert_eq!(
            parse(line.as_bytes()),
            Ok(Hello::Open {
                paths: vec!["C:\\a b\\c.png".into()],
                activate: true
            })
        );
    }

    #[test]
    fn refusals() {
        assert_eq!(
            error_of(r#"{"pettan": 2, "role": "mcp"}"#),
            "unsupported protocol version"
        );
        assert_eq!(error_of(r#"{"role": "mcp"}"#), "unsupported protocol version");
        assert_eq!(
            error_of(r#"{"pettan": 2, "role": "mcp", "future": true}"#),
            "unsupported protocol version"
        );
        assert!(error_of("hello").contains("JSON"));
        assert!(error_of(r#"{"pettan": 1, "role": "admin"}"#).contains("admin"));
        assert!(error_of(r#"{"pettan": 1, "role": "mcp", "bogus": 1}"#).contains("bogus"));
        assert!(error_of(r#"{"pettan": 1, "role": "mcp", "paths": []}"#).contains("open"));
        assert!(error_of(r#"{"pettan": 1, "role": "open", "paths": "a"}"#).contains("形式"));
    }

    #[test]
    fn replies() {
        let ok = accept();
        assert!(reply_ok(ok.as_bytes()));
        let v: Value = serde_json::from_str(&ok).unwrap();
        assert_eq!(v["version"], pettan_core::VERSION);
        assert!(!reply_ok(refuse("x").as_bytes()));
        assert!(!reply_ok(b"garbage"));
    }
}
