//! The Windows clipboard (spec 05 §7.6). Pixel formats are converted in `crate::clipboard`.

use crate::app::ClipboardData;
use std::path::PathBuf;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::{CF_DIB, CF_DIBV5, CF_HDROP};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};

/// Opens the clipboard, retrying briefly while another program holds it.
fn open(hwnd: HWND) -> Result<(), String> {
    for _ in 0..10 {
        // SAFETY: plain call; closed by the caller.
        if unsafe { OpenClipboard(Some(hwnd)) }.is_ok() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    Err("クリップボードを開けませんでした。ほかのアプリが使用中です。少し待ってからやり直してください".into())
}

/// Copies the bytes of a clipboard memory handle.
///
/// # Safety
/// `h` must be a global memory handle owned by the open clipboard.
unsafe fn global_bytes(h: HANDLE) -> Option<Vec<u8>> {
    let g = HGLOBAL(h.0);
    // SAFETY: per the contract; the lock is released before returning.
    unsafe {
        let size = GlobalSize(g);
        let p = GlobalLock(g) as *const u8;
        if p.is_null() {
            return None;
        }
        let v = std::slice::from_raw_parts(p, size).to_vec();
        let _ = GlobalUnlock(g);
        Some(v)
    }
}

/// Reads `CF_DIBV5`, else `CF_DIB`, else `CF_HDROP` (spec 05 §7.6).
pub fn read(hwnd: HWND) -> Result<ClipboardData, String> {
    open(hwnd)?;
    // SAFETY: the clipboard is open until CloseClipboard below; handles from it are only
    // read while it is open. The drop handle belongs to the clipboard (no DragFinish).
    let data = unsafe {
        let get = |f: u32| -> Option<Vec<u8>> {
            IsClipboardFormatAvailable(f).ok()?;
            let h = GetClipboardData(f).ok()?;
            global_bytes(h)
        };
        if let Some(b) = get(CF_DIBV5.0 as u32).or_else(|| get(CF_DIB.0 as u32)) {
            ClipboardData::Dib(b)
        } else if let Ok(h) = GetClipboardData(CF_HDROP.0 as u32) {
            let hdrop = HDROP(h.0);
            let count = DragQueryFileW(hdrop, u32::MAX, None);
            let mut files = Vec::new();
            for i in 0..count {
                let len = DragQueryFileW(hdrop, i, None) as usize;
                let mut buf = vec![0u16; len + 1];
                let n = DragQueryFileW(hdrop, i, Some(&mut buf)) as usize;
                files.push(PathBuf::from(String::from_utf16_lossy(&buf[..n.min(len)])));
            }
            if files.is_empty() {
                ClipboardData::Empty
            } else {
                ClipboardData::Files(files)
            }
        } else {
            ClipboardData::Empty
        }
    };
    // SAFETY: opened above.
    let _ = unsafe { CloseClipboard() };
    Ok(data)
}

/// Puts `CF_DIBV5` bytes on the clipboard, replacing what was there.
pub fn write_dibv5(hwnd: HWND, bytes: &[u8]) -> Result<(), String> {
    let fail = |e: windows::core::Error| format!("クリップボードに書き込めませんでした: {}", e.message());
    // SAFETY: the memory block is filled while locked; ownership passes to the clipboard on
    // success and is freed here otherwise.
    unsafe {
        let g = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).map_err(fail)?;
        let p = GlobalLock(g) as *mut u8;
        if p.is_null() {
            let _ = GlobalFree(Some(g));
            return Err("クリップボード用のメモリを確保できませんでした".into());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        let _ = GlobalUnlock(g);
        if let Err(e) = open(hwnd) {
            let _ = GlobalFree(Some(g));
            return Err(e);
        }
        let r = EmptyClipboard().and_then(|_| SetClipboardData(CF_DIBV5.0 as u32, Some(HANDLE(g.0))));
        let _ = CloseClipboard();
        if let Err(e) = r {
            let _ = GlobalFree(Some(g));
            return Err(fail(e));
        }
    }
    Ok(())
}
