//! Thin Win32 / COM wrappers. The only place in this crate with `unsafe` (spec 05 §1).

pub mod clipboard;
pub mod cursor;
pub mod d2d;
pub mod dialog;
pub mod menu;
pub mod pipe;
pub mod sys;
pub mod wic;
pub mod window;
