//! Mouse cursors (spec 05 §7.10). Which cursor to show is decided by
//! `App::cursor_kind`; this maps it to a stock cursor, or creates the rotate and
//! grabbing-hand cursors from `ui::cursor_image` (monochrome, `CreateCursor`) on first use.
//! Creating them at run time needs no resource file, so the cursors also exist in builds
//! made without `rc.exe`.

use crate::ui::cursor_image::{self, CursorImage};
use crate::ui::tools::cursor::CursorKind;
use std::collections::HashMap;
use windows::core::PCWSTR;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetSystemMetricsForDpi;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateCursor, DestroyCursor, LoadCursorW, SetCursor, HCURSOR, IDC_ARROW, IDC_CROSS, IDC_HAND,
    IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, SM_CXCURSOR,
};

/// Cursors created by the app, per kind and pixel size (the size follows the DPI).
#[derive(Default)]
pub struct Cursors {
    created: HashMap<(CursorKind, usize), HCURSOR>,
}

fn stock(id: PCWSTR) -> HCURSOR {
    // SAFETY: loading a shared system cursor; shared cursors are never destroyed.
    unsafe { LoadCursorW(None, id) }
        .or_else(|_| unsafe { LoadCursorW(None, IDC_ARROW) })
        .unwrap_or_default()
}

/// The system cursor size at `dpi`, rounded down to whole 16-pixel rows of the planes.
fn cursor_size(dpi: u32) -> usize {
    // SAFETY: plain query.
    let px = unsafe { GetSystemMetricsForDpi(SM_CXCURSOR, dpi) };
    ((px.max(32) as usize) / 16) * 16
}

impl Cursors {
    pub fn get(&mut self, kind: CursorKind, dpi: u32) -> HCURSOR {
        let id = match kind {
            CursorKind::Arrow => IDC_ARROW,
            CursorKind::Move => IDC_SIZEALL,
            CursorKind::SizeNs => IDC_SIZENS,
            CursorKind::SizeWe => IDC_SIZEWE,
            CursorKind::SizeNwse => IDC_SIZENWSE,
            CursorKind::SizeNesw => IDC_SIZENESW,
            CursorKind::Hand => IDC_HAND,
            CursorKind::Cross => IDC_CROSS,
            CursorKind::Rotate => return self.custom(kind, dpi, cursor_image::rotate_cursor, IDC_SIZEALL),
            CursorKind::Grabbing => return self.custom(kind, dpi, cursor_image::grabbing_cursor, IDC_HAND),
        };
        stock(id)
    }

    /// A cursor drawn by the app; `fallback` if it cannot be created.
    fn custom(
        &mut self,
        kind: CursorKind,
        dpi: u32,
        draw: fn(usize) -> CursorImage,
        fallback: PCWSTR,
    ) -> HCURSOR {
        let size = cursor_size(dpi);
        if let Some(&h) = self.created.get(&(kind, size)) {
            return h;
        }
        let img = draw(size);
        let (and, xor) = img.planes();
        // SAFETY: both planes hold `size` rows of `img.stride()` bytes, as CreateCursor
        // reads for a `size` × `size` cursor; the system copies them.
        let created = unsafe {
            let instance = GetModuleHandleW(None).ok();
            CreateCursor(
                instance.map(Into::into),
                img.hotspot.0 as i32,
                img.hotspot.1 as i32,
                size as i32,
                size as i32,
                and.as_ptr().cast(),
                xor.as_ptr().cast(),
            )
        };
        match created {
            Ok(h) => {
                self.created.insert((kind, size), h);
                h
            }
            Err(_) => stock(fallback),
        }
    }

    /// Shows `kind` now.
    pub fn show(&mut self, kind: CursorKind, dpi: u32) {
        let h = self.get(kind, dpi);
        // SAFETY: a valid cursor handle (or none, which hides nothing worse than a blank).
        unsafe {
            SetCursor(Some(h));
        }
    }
}

impl Drop for Cursors {
    fn drop(&mut self) {
        for (_, h) in self.created.drain() {
            // SAFETY: created by CreateCursor above and no longer shown (the window is gone).
            let _ = unsafe { DestroyCursor(h) };
        }
    }
}
