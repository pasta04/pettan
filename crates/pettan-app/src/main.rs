//! pettan.exe. See `docs/spec/05-app-shell.md`.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod win;

#[cfg(windows)]
fn main() {
    if let Err(e) = win::run() {
        win::fatal(&format!("pettan を起動できませんでした: {e}"));
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("pettan {}: Windows only", pettan_core::VERSION);
    std::process::exit(1);
}
