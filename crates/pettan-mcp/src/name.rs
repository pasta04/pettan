//! Pipe naming rule shared by pettan.exe, pettan-mcp.exe and the Stream Deck plugin (spec 04 §1.1).

/// `{name}` part of `\\.\pipe\{name}`.
///
/// `env` is the value of `PETTAN_PIPE`; it wins when it is valid (`[a-z0-9_-]`, 1..=64 chars).
pub fn pipe_name(user: &str, env: Option<&str>) -> String {
    if let Some(v) = env {
        let valid = !v.is_empty()
            && v.len() <= 64
            && v.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
        if valid {
            return v.to_string();
        }
    }
    let mut name = String::from("pettan-");
    for c in user.chars().flat_map(char::to_lowercase) {
        name.push(if c.is_ascii_lowercase() || c.is_ascii_digit() {
            c
        } else {
            '_'
        });
    }
    name
}

/// Full path for `CreateFileW`.
pub fn pipe_path(name: &str) -> String {
    format!(r"\\.\pipe\{name}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_name_is_lowercased_and_sanitized() {
        assert_eq!(pipe_name("Taro", None), "pettan-taro");
        assert_eq!(pipe_name("Yamada Taro.2", None), "pettan-yamada_taro_2");
        // Non-ASCII letters are not in [a-z0-9]: each becomes '_'.
        assert_eq!(pipe_name("山田", None), "pettan-__");
        assert_eq!(pipe_path("pettan-taro"), r"\\.\pipe\pettan-taro");
    }

    #[test]
    fn env_override_only_when_valid() {
        assert_eq!(pipe_name("Taro", Some("pettan-test_1")), "pettan-test_1");
        assert_eq!(pipe_name("Taro", Some("Upper")), "pettan-taro");
        assert_eq!(pipe_name("Taro", Some("")), "pettan-taro");
        assert_eq!(pipe_name("Taro", Some("a b")), "pettan-taro");
        assert_eq!(pipe_name("Taro", Some(&"x".repeat(64))), "x".repeat(64));
        assert_eq!(pipe_name("Taro", Some(&"x".repeat(65))), "pettan-taro");
    }
}
