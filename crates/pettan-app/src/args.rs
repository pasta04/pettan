//! Command line (spec 05 §2.1). Pure: parsing does not touch the OS beyond the given cwd.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Args {
    pub files: Vec<PathBuf>,
    pub bench_startup: Option<PathBuf>,
    pub script: Option<PathBuf>,
    pub ui_snapshot: Option<PathBuf>,
    /// Client area in physical pixels.
    pub window_size: Option<(u32, u32)>,
}

impl Args {
    /// Test entry points get their own mutex and pipe name (spec 05 §12).
    pub fn is_test_run(&self) -> bool {
        self.bench_startup.is_some() || self.script.is_some() || self.ui_snapshot.is_some()
    }
}

fn absolute(p: PathBuf, cwd: &Path) -> PathBuf {
    if p.is_absolute() {
        p
    } else {
        cwd.join(p)
    }
}

fn parse_size(v: &str) -> Option<(u32, u32)> {
    let (w, h) = v.split_once(['x', 'X'])?;
    let (w, h) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
    // Arbitrary sanity bound: no monitor is larger, and it keeps the window math in i32.
    let ok = |n: u32| (1..=16384).contains(&n);
    (ok(w) && ok(h)).then_some((w, h))
}

/// Parses everything after the program name. Relative paths are made absolute against `cwd`.
pub fn parse<I: IntoIterator<Item = OsString>>(items: I, cwd: &Path) -> Result<Args, String> {
    let mut a = Args::default();
    let mut only_files = false;
    for item in items {
        let s = item.to_string_lossy().into_owned();
        if only_files || !s.starts_with("--") {
            a.files.push(absolute(PathBuf::from(item), cwd));
            continue;
        }
        if s == "--" {
            only_files = true;
            continue;
        }
        let (name, value) = match s.split_once('=') {
            Some((n, v)) => (n, Some(v)),
            None => (s.as_str(), None),
        };
        let value = value
            .filter(|v| !v.is_empty())
            .ok_or_else(|| format!("{name} には値が必要です({name}=…)"))?;
        match name {
            "--bench-startup" => a.bench_startup = Some(absolute(value.into(), cwd)),
            "--script" => a.script = Some(absolute(value.into(), cwd)),
            "--ui-snapshot" => a.ui_snapshot = Some(absolute(value.into(), cwd)),
            "--window-size" => {
                a.window_size = Some(parse_size(value).ok_or_else(|| {
                    format!("--window-size は 幅x高さ(例: 1400x900)で指定してください: {value}")
                })?)
            }
            _ => return Err(format!("知らないオプションです: {name}")),
        }
    }
    Ok(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An absolute path on the host OS (tests also run on the Windows CI).
    fn abs(rel: &str) -> PathBuf {
        let root = if cfg!(windows) { "C:\\" } else { "/" };
        Path::new(root).join(rel)
    }

    fn p(args: &[&str]) -> Result<Args, String> {
        parse(args.iter().map(OsString::from), &abs("work"))
    }

    #[test]
    fn files_are_made_absolute() {
        let b = abs("abs").join("b.png");
        let a = p(&["a.jpg", b.to_str().unwrap()]).unwrap();
        assert_eq!(a.files, vec![abs("work").join("a.jpg"), b]);
        assert!(!a.is_test_run());
    }

    #[test]
    fn options() {
        let a = p(&["--bench-startup=out.json", "--window-size=1400x900", "x.tif"]).unwrap();
        assert_eq!(a.bench_startup, Some(abs("work").join("out.json")));
        assert_eq!(a.window_size, Some((1400, 900)));
        assert_eq!(a.files, vec![abs("work").join("x.tif")]);
        assert!(a.is_test_run());
        let a = p(&["--script=s.jsonl", "--ui-snapshot=o.png"]).unwrap();
        assert_eq!(a.script, Some(abs("work").join("s.jsonl")));
        assert_eq!(a.ui_snapshot, Some(abs("work").join("o.png")));
    }

    #[test]
    fn errors() {
        assert!(p(&["--bogus=1"]).is_err());
        assert!(p(&["--bench-startup"]).is_err());
        assert!(p(&["--bench-startup="]).is_err());
        assert!(p(&["--window-size=0x10"]).is_err());
        assert!(p(&["--window-size=wide"]).is_err());
    }

    #[test]
    fn double_dash_ends_options() {
        let a = p(&["--", "--weird-name.png"]).unwrap();
        assert_eq!(a.files, vec![abs("work").join("--weird-name.png")]);
    }
}
