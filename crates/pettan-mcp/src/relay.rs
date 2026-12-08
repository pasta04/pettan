//! Line framing and copying between stdio and the pipe (spec 04 §1.3, §2 step 5).

use std::io::{self, BufRead, Read, Write};

/// Longest accepted line (spec 04 §1.3).
pub const MAX_LINE: usize = 64 * 1024 * 1024;

pub const HANDSHAKE: &[u8] = b"{\"pettan\":1,\"role\":\"mcp\"}\n";

/// Reads one line including its `\n` into `buf`. Returns `Ok(false)` at EOF with nothing read.
/// A final line without `\n` gets one appended so the peer sees a complete message.
pub fn read_line<R: BufRead>(r: &mut R, buf: &mut Vec<u8>) -> io::Result<bool> {
    buf.clear();
    let n = Read::take(&mut *r, MAX_LINE as u64 + 1).read_until(b'\n', buf)?;
    if n == 0 {
        return Ok(false);
    }
    if buf.last() != Some(&b'\n') {
        if buf.len() > MAX_LINE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "1 行が 64 MiB を超えました",
            ));
        }
        buf.push(b'\n');
    }
    Ok(true)
}

/// Copies lines from `from` to `to`, flushing after each, until `from` ends.
/// Empty lines are dropped (the server ignores them anyway).
pub fn pump<R: BufRead, W: Write>(mut from: R, mut to: W) -> io::Result<()> {
    let mut buf = Vec::new();
    while read_line(&mut from, &mut buf)? {
        if buf == b"\n" || buf == b"\r\n" {
            continue;
        }
        to.write_all(&buf)?;
        to.flush()?;
    }
    Ok(())
}

/// The bridge only checks for `"ok":true` (spec 04 §2: no JSON parser in the bridge).
pub fn handshake_ok(line: &[u8]) -> bool {
    let compact: Vec<u8> = line
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    compact.windows(9).any(|w| w == b"\"ok\":true")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pump_copies_lines_and_completes_the_last_one() {
        let input = b"{\"a\":1}\r\n\n{\"b\":2}\n{\"c\":3}".to_vec();
        let mut out = Vec::new();
        pump(&input[..], &mut out).unwrap();
        assert_eq!(out, b"{\"a\":1}\r\n{\"b\":2}\n{\"c\":3}\n");
    }

    #[test]
    fn read_line_reports_eof() {
        let mut r: &[u8] = b"";
        let mut buf = Vec::new();
        assert!(!read_line(&mut r, &mut buf).unwrap());
    }

    #[test]
    fn handshake_reply_check() {
        assert!(handshake_ok(br#"{"pettan": 1, "ok": true, "version": "0.1.0"}"#));
        assert!(handshake_ok(br#"{"pettan":1,"ok":true}"#));
        assert!(!handshake_ok(
            br#"{"pettan": 1, "ok": false, "error": "unsupported protocol version"}"#
        ));
        assert!(!handshake_ok(b""));
    }
}
