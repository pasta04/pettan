//! Common file dialogs, the unsaved-changes `TaskDialog` and the version box (spec 05 §7.6). The caller must not hold `App` while one is open:
//! dialogs run a nested message loop (spec 05 §4.1).

use crate::ui::actions::ExportFormat;
use crate::ui::input::SaveRequest;
use std::path::PathBuf;
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Controls::{
    TaskDialogIndirect, TASKDIALOGCONFIG, TASKDIALOGCONFIG_0, TASKDIALOG_BUTTON,
    TDF_ALLOW_DIALOG_CANCELLATION, TDF_POSITION_RELATIVE_TO_WINDOW, TD_WARNING_ICON,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FileOpenDialog, FileSaveDialog, IFileOpenDialog, IFileSaveDialog, IShellItem,
    SHCreateItemFromParsingName, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
    FOS_OVERWRITEPROMPT, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK};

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

/// What the user chose in the unsaved-changes dialog (spec 05 §7.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseChoice {
    Export,
    Discard,
    Cancel,
}

const ID_FIRST: i32 = 100;

/// A `TaskDialog` with custom buttons; returns the index of the pressed one, `None` when
/// dismissed (Esc or the close box).
fn task_dialog(owner: HWND, instruction: &str, buttons: &[&str]) -> Option<usize> {
    let title = HSTRING::from("pettan");
    let main = HSTRING::from(instruction);
    let texts: Vec<HSTRING> = buttons.iter().map(|b| HSTRING::from(*b)).collect();
    let specs: Vec<TASKDIALOG_BUTTON> = texts
        .iter()
        .enumerate()
        .map(|(i, t)| TASKDIALOG_BUTTON {
            nButtonID: ID_FIRST + i as i32,
            pszButtonText: PCWSTR(t.as_ptr()),
        })
        .collect();
    let config = TASKDIALOGCONFIG {
        cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
        hwndParent: owner,
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION | TDF_POSITION_RELATIVE_TO_WINDOW,
        pszWindowTitle: PCWSTR(title.as_ptr()),
        Anonymous1: TASKDIALOGCONFIG_0 {
            pszMainIcon: TD_WARNING_ICON,
        },
        pszMainInstruction: PCWSTR(main.as_ptr()),
        cButtons: specs.len() as u32,
        pButtons: specs.as_ptr(),
        nDefaultButton: ID_FIRST,
        ..Default::default()
    };
    let mut pressed = 0i32;
    // SAFETY: every string and the button array outlive the call; `pressed` is a live local.
    unsafe { TaskDialogIndirect(&config, Some(&mut pressed), None, None) }.ok()?;
    let i = pressed - ID_FIRST;
    (0..buttons.len() as i32).contains(&i).then_some(i as usize)
}

/// "\"{title}\" への変更を書き出しますか?" [書き出す] [破棄] [キャンセル] (spec 05 §7.6).
pub fn confirm_close(owner: HWND, title: &str) -> CloseChoice {
    let text = format!("\"{title}\" への変更を書き出しますか?");
    match task_dialog(owner, &text, &["書き出す", "破棄", "キャンセル"]) {
        Some(0) => CloseChoice::Export,
        Some(1) => CloseChoice::Discard,
        _ => CloseChoice::Cancel,
    }
}

/// "未保存のタブが n 個あります。破棄して終了しますか?" [終了] [キャンセル]. True to quit.
pub fn confirm_quit(owner: HWND, unsaved: usize) -> bool {
    let text = format!("未保存のタブが {unsaved} 個あります。破棄して終了しますか?");
    task_dialog(owner, &text, &["終了", "キャンセル"]) == Some(0)
}

/// `IFileSaveDialog` for an export (spec 05 §7.6). Returns the chosen path and format,
/// `None` when cancelled. The dialog itself asks before overwriting.
pub fn save_file(owner: HWND, req: &SaveRequest) -> Result<Option<(PathBuf, ExportFormat)>, String> {
    let fail = |e: windows::core::Error| format!("保存のダイアログを表示できませんでした: {}", e.message());
    let names: Vec<(HSTRING, HSTRING)> = [
        ("JPEG", "*.jpg;*.jpeg"),
        ("PNG", "*.png"),
        ("TIFF", "*.tif;*.tiff"),
    ]
    .iter()
    .map(|(n, s)| (HSTRING::from(*n), HSTRING::from(*s)))
    .collect();
    let filters: Vec<COMDLG_FILTERSPEC> = names
        .iter()
        .map(|(n, s)| COMDLG_FILTERSPEC {
            pszName: PCWSTR(n.as_ptr()),
            pszSpec: PCWSTR(s.as_ptr()),
        })
        .collect();
    // SAFETY: COM calls on a dialog owned by this function; the filter strings outlive it;
    // the display name is freed with CoTaskMemFree after copying.
    unsafe {
        let dialog: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).map_err(fail)?;
        let opts = dialog.GetOptions().map_err(fail)?;
        dialog
            .SetOptions(opts | FOS_OVERWRITEPROMPT | FOS_FORCEFILESYSTEM)
            .map_err(fail)?;
        dialog.SetFileTypes(&filters).map_err(fail)?;
        dialog
            .SetFileTypeIndex(req.format.index() as u32 + 1)
            .map_err(fail)?;
        dialog
            .SetDefaultExtension(&HSTRING::from(req.format.extension()))
            .map_err(fail)?;
        dialog
            .SetFileName(&HSTRING::from(req.file_name.as_str()))
            .map_err(fail)?;
        if let Some(folder) = &req.folder {
            // A missing folder only means the dialog starts elsewhere.
            if let Ok(item) =
                SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(folder.as_str()), None)
            {
                let _ = dialog.SetFolder(&item);
            }
        }
        if let Err(e) = dialog.Show(Some(owner)) {
            if e.code() == ERROR_CANCELLED.to_hresult() {
                return Ok(None);
            }
            return Err(fail(e));
        }
        let item = dialog.GetResult().map_err(fail)?;
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).map_err(fail)?;
        let path = name.to_string();
        CoTaskMemFree(Some(name.0 as *const _));
        let path = PathBuf::from(path.map_err(|_| "保存先のパスを読めませんでした".to_string())?);
        let index = dialog.GetFileTypeIndex().map_err(fail)?;
        let by_type = ExportFormat::from_index(index.saturating_sub(1) as usize);
        let format = format_for(&path, by_type);
        Ok(Some((path, format)))
    }
}

/// The format of a typed extension when it is one of ours, else the chosen file type.
fn format_for(path: &std::path::Path, by_type: ExportFormat) -> ExportFormat {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" => ExportFormat::Jpeg,
        "png" => ExportFormat::Png,
        "tif" | "tiff" => ExportFormat::Tiff,
        _ => by_type,
    }
}

/// The version information.
pub fn about(owner: HWND) {
    let text = format!(
        "pettan {}\nMCP サーバーを内蔵した画像編集ソフト",
        env!("CARGO_PKG_VERSION")
    );
    // SAFETY: strings outlive the call.
    unsafe {
        MessageBoxW(
            Some(owner),
            &HSTRING::from(text),
            &HSTRING::from("バージョン情報"),
            MB_ICONINFORMATION | MB_OK,
        );
    }
}
