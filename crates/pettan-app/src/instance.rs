//! Names of the single-instance mutex and the pipe (spec 04 §1.1, 05 §2 and §12). Pure.

/// `{name}` of spec 04 §1.1.
///
/// - `env_pipe`: value of `PETTAN_PIPE`; used verbatim when valid (`[a-z0-9_-]`, 1..=64 chars).
/// - `test_pid`: set for `--bench-startup` / `--script` / `--ui-snapshot`, which must not
///   collide with a running instance; ignored when `PETTAN_PIPE` is valid (spec 05 §12).
pub fn instance_name(user: &str, env_pipe: Option<&str>, test_pid: Option<u32>) -> String {
    if let Some(v) = env_pipe.filter(|v| valid_override(v)) {
        return v.to_string();
    }
    let mut name = String::from("pettan-");
    name.extend(user.to_lowercase().chars().map(|c| {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            c
        } else {
            '_'
        }
    }));
    if let Some(pid) = test_pid {
        name.push_str(&format!("-test-{pid}"));
    }
    name
}

fn valid_override(v: &str) -> bool {
    (1..=64).contains(&v.len())
        && v.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

pub fn mutex_name(name: &str) -> String {
    format!("Local\\{name}")
}

pub fn pipe_path(name: &str) -> String {
    format!("\\\\.\\pipe\\{name}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_user_name() {
        assert_eq!(instance_name("Taro.Yamada", None, None), "pettan-taro_yamada");
        assert_eq!(instance_name("山田", None, None), "pettan-__");
        assert_eq!(instance_name("ab", None, Some(42)), "pettan-ab-test-42");
        assert_eq!(mutex_name("pettan-ab"), "Local\\pettan-ab");
        assert_eq!(pipe_path("pettan-ab"), "\\\\.\\pipe\\pettan-ab");
    }

    #[test]
    fn env_override() {
        assert_eq!(instance_name("u", Some("e2e-1_x"), Some(7)), "e2e-1_x");
        // Invalid values are ignored.
        assert_eq!(instance_name("u", Some("Bad Name"), None), "pettan-u");
        assert_eq!(instance_name("u", Some(""), None), "pettan-u");
        assert_eq!(instance_name("u", Some(&"a".repeat(65)), None), "pettan-u");
    }
}
