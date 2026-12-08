//! Small process-level helpers: user name, single-instance mutex, COM, timing, message box.

use windows::core::{Result, HRESULT, HSTRING, PWSTR};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, FILETIME, HANDLE, RPC_E_CHANGED_MODE};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED};
use windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, GetProcessTimes};
use windows::Win32::System::WindowsProgramming::GetUserNameW;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, IsIconic, MessageBoxW, SetForegroundWindow, ShowWindow, MB_ICONERROR, MB_OK, SW_RESTORE,
};

/// The logon name of the current user (spec 04 §1.1). Empty if it cannot be read.
pub fn user_name() -> String {
    let mut buf = [0u16; 257];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` holds `len` UTF-16 units.
    match unsafe { GetUserNameW(Some(PWSTR(buf.as_mut_ptr())), &mut len) } {
        // `len` includes the terminating NUL.
        Ok(()) => String::from_utf16_lossy(&buf[..(len as usize).saturating_sub(1)]),
        Err(_) => String::new(),
    }
}

pub enum Instance {
    /// This process owns the mutex; keep the handle until exit.
    Primary(#[allow(dead_code)] HANDLE),
    /// Another `pettan.exe` with the same name is running (spec 05 §2.2).
    Secondary,
}

/// Step 2 of spec 05 §2: the named mutex `Local\{name}`.
pub fn acquire_instance(mutex_name: &str) -> Result<Instance> {
    // SAFETY: the name outlives the call; GetLastError is read right after CreateMutexW.
    unsafe {
        let handle = CreateMutexW(None, false, &HSTRING::from(mutex_name))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            Ok(Instance::Secondary)
        } else {
            Ok(Instance::Primary(handle))
        }
    }
}

/// Brings the primary instance's window to the front. Best effort: Windows may refuse to
/// hand over the foreground. (Forwarding files over the pipe comes with T4-4, spec 05 §2.2.)
pub fn activate_window_of_class(class: &str) {
    // SAFETY: plain window-manager calls on a handle we just looked up.
    unsafe {
        if let Ok(hwnd) = FindWindowW(&HSTRING::from(class), None) {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

fn com_init(mode: windows::Win32::System::Com::COINIT) {
    // SAFETY: initialises COM for the calling thread; repeated calls are reference-counted.
    let hr: HRESULT = unsafe { CoInitializeEx(None, mode) };
    // RPC_E_CHANGED_MODE: the thread already has the other model. WIC and the dialogs work
    // in either, so carry on.
    debug_assert!(hr.is_ok() || hr == RPC_E_CHANGED_MODE, "CoInitializeEx: {hr:?}");
}

/// For worker threads (spec 05 §3).
pub fn com_init_mta() {
    com_init(COINIT_MULTITHREADED);
}

/// For the UI thread, after the first frame (spec 05 §2 step 7).
pub fn com_init_sta() {
    com_init(COINIT_APARTMENTTHREADED);
}

fn filetime_100ns(t: FILETIME) -> u64 {
    ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64
}

/// Milliseconds since this process was created (`GetProcessTimes`, spec 05 §12).
pub fn ms_since_process_start() -> f64 {
    let (mut created, mut exited, mut kernel, mut user) = Default::default();
    // SAFETY: out-pointers point to live locals; the pseudo handle needs no closing.
    unsafe {
        if GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
        .is_err()
        {
            return f64::NAN;
        }
        let now = GetSystemTimePreciseAsFileTime();
        filetime_100ns(now).saturating_sub(filetime_100ns(created)) as f64 / 10_000.0
    }
}

/// A blocking error dialog, for failures before or outside the window.
pub fn error_box(message: &str) {
    // SAFETY: strings outlive the call.
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(message),
            &HSTRING::from("pettan"),
            MB_ICONERROR | MB_OK,
        );
    }
}
