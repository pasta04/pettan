//! pettan.exe internals (spec 05). The binary's startup sequence is in `main.rs`.
//!
//! Everything outside `win/` is OS-independent and unit-tested on Linux (spec 05 §1.1);
//! `unsafe` is confined to `win/`.

pub mod app;
pub mod args;
pub mod bench;
pub mod clipboard;
pub mod instance;
pub mod ipc;
pub mod jobs;
pub mod renderer;
pub mod script;
pub mod ui;
pub mod view;
pub mod wic;

#[cfg(windows)]
pub mod win;
