//! stdio <-> named pipe bridge (spec 04 §2).
//!
//! The naming rule and line relay are OS-independent and tested on Linux; the Win32 part is in `win`.

#![cfg_attr(not(windows), allow(dead_code))]

mod deferred;
mod name;
mod relay;
#[cfg(windows)]
mod win;

fn main() {
    #[cfg(windows)]
    {
        std::process::exit(win::run());
    }
    #[cfg(not(windows))]
    {
        eprintln!("pettan-mcp: Windows 専用です");
        std::process::exit(1);
    }
}
