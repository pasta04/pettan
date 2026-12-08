//! Common file dialogs (spec 05 §7.6). The caller must not hold `App` while one is open:
//! dialogs run a nested message loop (spec 05 §4.1).

use std::path::PathBuf;
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
    SIGDN_FILESYSPATH,
};

/// `IFileOpenDialog` with multiple selection. `image_pattern` is the "画像ファイル" filter
/// ("*.jpg;*.png;…"); when empty only "すべてのファイル" is offered. Returns the chosen files,
/// empty when cancelled; `Err` with a message when the dialog could not be shown.
pub fn open_files(owner: HWND, image_pattern: &str) -> Result<Vec<PathBuf>, String> {
    let fail =
        |e: windows::core::Error| format!("ファイルを開くダイアログを表示できませんでした: {}", e.message());
    let images_name = HSTRING::from("画像ファイル");
    let images_spec = HSTRING::from(image_pattern);
    let all_name = HSTRING::from("すべてのファイル");
    let all_spec = HSTRING::from("*.*");
    let mut filters = Vec::new();
    if !image_pattern.is_empty() {
        filters.push(COMDLG_FILTERSPEC {
            pszName: PCWSTR(images_name.as_ptr()),
            pszSpec: PCWSTR(images_spec.as_ptr()),
        });
    }
    filters.push(COMDLG_FILTERSPEC {
        pszName: PCWSTR(all_name.as_ptr()),
        pszSpec: PCWSTR(all_spec.as_ptr()),
    });
    // SAFETY: COM calls on a dialog owned by this function; the filter strings outlive the
    // dialog; each display name is freed with CoTaskMemFree after copying.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).map_err(fail)?;
        let opts = dialog.GetOptions().map_err(fail)?;
        dialog
            .SetOptions(opts | FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM)
            .map_err(fail)?;
        dialog.SetFileTypes(&filters).map_err(fail)?;
        dialog.SetFileTypeIndex(1).map_err(fail)?;
        if let Err(e) = dialog.Show(Some(owner)) {
            if e.code() == ERROR_CANCELLED.to_hresult() {
                return Ok(Vec::new());
            }
            return Err(fail(e));
        }
        let items = dialog.GetResults().map_err(fail)?;
        let n = items.GetCount().map_err(fail)?;
        let mut out = Vec::with_capacity(n as usize);
        for i in 0..n {
            let item = items.GetItemAt(i).map_err(fail)?;
            let name = item.GetDisplayName(SIGDN_FILESYSPATH).map_err(fail)?;
            let path = name.to_string();
            CoTaskMemFree(Some(name.0 as *const _));
            if let Ok(p) = path {
                out.push(PathBuf::from(p));
            }
        }
        Ok(out)
    }
}
