//! Line framing of the pipe protocol (spec 04 §1.3). Pure: works on any `Read` / `Write`.

use std::io::{self, Read, Write};
use std::sync::mpsc::Receiver;

/// Longest accepted line, without the terminator (spec 04 §1.3).
pub const MAX_LINE: usize = 64 * 1024 * 1024;

const CHUNK: usize = 64 * 1024;

/// Splits a byte stream into lines. `\n` and `\r\n` both end a line; the terminator is not
/// part of the returned line.
pub struct LineReader<R> {
    inner: R,
    buf: Vec<u8>,
    /// Bytes of `buf` already searched for `\n`.
    scanned: usize,
    max: usize,
    eof: bool,
}

impl<R: Read> LineReader<R> {
    pub fn new(inner: R) -> LineReader<R> {
        LineReader::with_limit(inner, MAX_LINE)
    }

    /// For tests of the limit.
    pub fn with_limit(inner: R, max: usize) -> LineReader<R> {
        LineReader {
            inner,
            buf: Vec::new(),
            scanned: 0,
            max,
            eof: false,
        }
    }

    /// The next line, or `None` at the end of the stream. A last line without a terminator
    /// still counts. A line longer than the limit is an `InvalidData` error: the caller drops
    /// the connection (spec 04 §1.3).
    pub fn next_line(&mut self) -> io::Result<Option<Vec<u8>>> {
        loop {
            if let Some(pos) = self.buf[self.scanned..].iter().position(|&b| b == b'\n') {
                let end = self.scanned + pos;
                let mut line: Vec<u8> = self.buf.drain(..=end).collect();
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                self.scanned = 0;
                if line.len() > self.max {
                    return Err(too_long());
                }
                return Ok(Some(line));
            }
            self.scanned = self.buf.len();
            // A trailing `\r` may still be followed by `\n`: allow one byte over the limit.
            if self.buf.len() > self.max + 1 {
                return Err(too_long());
            }
            if self.eof {
                if self.buf.is_empty() {
                    return Ok(None);
                }
                self.scanned = 0;
                let line = std::mem::take(&mut self.buf);
                if line.len() > self.max {
                    return Err(too_long());
                }
                return Ok(Some(line));
            }
            let start = self.buf.len();
            self.buf.resize(start + CHUNK, 0);
            match self.inner.read(&mut self.buf[start..]) {
                Ok(n) => {
                    self.buf.truncate(start + n);
                    if n == 0 {
                        self.eof = true;
                    }
                }
                Err(e) => {
                    self.buf.truncate(start);
                    if e.kind() != io::ErrorKind::Interrupted {
                        return Err(e);
                    }
                }
            }
        }
    }
}

fn too_long() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "1 行が 64 MiB を超えました")
}

/// The writer thread of a connection (spec 04 §1.2, §1.5): writes each line with its `\n`
/// until every sender is gone or the peer stops reading.
pub fn write_lines<W: Write>(lines: Receiver<String>, mut out: W) -> io::Result<()> {
    for line in lines {
        let mut bytes = line.into_bytes();
        bytes.push(b'\n');
        out.write_all(&bytes)?;
        out.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hands out at most `step` bytes per read, to exercise lines split across reads.
    struct Trickle<'a> {
        data: &'a [u8],
        step: usize,
    }

    impl Read for Trickle<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.step.min(buf.len()).min(self.data.len());
            buf[..n].copy_from_slice(&self.data[..n]);
            self.data = &self.data[n..];
            Ok(n)
        }
    }

    fn lines(data: &[u8], step: usize) -> Vec<String> {
        let mut r = LineReader::new(Trickle { data, step });
        let mut out = Vec::new();
        while let Some(l) = r.next_line().unwrap() {
            out.push(String::from_utf8(l).unwrap());
        }
        out
    }

    #[test]
    fn splits_lines() {
        let data = b"{\"a\":1}\r\n\n{\"b\":2}\n{\"c\":3}";
        for step in [1, 2, 5, 1000] {
            assert_eq!(
                lines(data, step),
                ["{\"a\":1}", "", "{\"b\":2}", "{\"c\":3}"],
                "step {step}"
            );
        }
        assert!(lines(b"", 10).is_empty());
    }

    #[test]
    fn rejects_long_lines() {
        let mut r = LineReader::with_limit(&b"abcd\nabcdef\n"[..], 4);
        assert_eq!(r.next_line().unwrap().unwrap(), b"abcd");
        assert_eq!(r.next_line().unwrap_err().kind(), io::ErrorKind::InvalidData);
        // Exactly at the limit is fine, with `\r\n` or without a terminator.
        let mut r = LineReader::with_limit(&b"abcd\r\nabcd"[..], 4);
        assert_eq!(r.next_line().unwrap().unwrap(), b"abcd");
        assert_eq!(r.next_line().unwrap().unwrap(), b"abcd");
        assert!(r.next_line().unwrap().is_none());
        let mut r = LineReader::with_limit(&b"abcdefgh"[..], 4);
        assert!(r.next_line().is_err());
    }

    #[test]
    fn writes_lines() {
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send("a".to_string()).unwrap();
        tx.send("{\"b\":1}".to_string()).unwrap();
        drop(tx);
        let mut out = Vec::new();
        write_lines(rx, &mut out).unwrap();
        assert_eq!(out, b"a\n{\"b\":1}\n");
    }
}
