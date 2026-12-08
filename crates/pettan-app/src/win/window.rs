//! The main window, its message loop and the UI-thread state (spec 05 §2 steps 3–8, §3,
//! §6.2, §7). Only Win32 plumbing lives here: what to draw and how to react is decided by
//! `App` and `ui`.

use crate::app::{App, Request};
use crate::args::Args;
use crate::bench::StartupTimes;
use crate::ipc::{self, control::StateHub, UiMessage, UiPort};
use crate::jobs::{JobDone, WorkerPool};
use crate::ui::{self, theme, Layout, Scale};
use crate::win::d2d::{Graphics, WindowTarget};
use crate::win::pipe;
use crate::win::sys;
use crate::win::wic::WicCodec;
use pettan_core::command::{Command, NewLayerKind};
use pettan_core::geom::Size;
use pettan_core::history::Origin;
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;
use windows::core::{Error, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::{BeginPaint, CreateSolidBrush, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_SHIFT};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CLASS_NAME: &str = "PettanMainWindow";

/// UI-thread wake-ups (spec 05 §3). The data travels over channels; these only say "look".
pub const WM_APP_REQUEST: u32 = WM_APP + 1;
pub const WM_APP_JOB_DONE: u32 = WM_APP + 2;
pub const WM_APP_RENDER_DONE: u32 = WM_APP + 3;
pub const WM_APP_AFTER_FIRST_FRAME: u32 = WM_APP + 4;

const TOAST_TIMER: usize = 1;
/// A throttled control-API `state` notification is due (spec 04 §5.2).
const STATE_TIMER: usize = 2;
const WORKER_THREADS: usize = 2;
const STYLE: WINDOW_STYLE = WS_OVERLAPPEDWINDOW;

/// `--bench-startup` bookkeeping (spec 05 §12).
struct Bench {
    path: PathBuf,
    times: StartupTimes,
    /// Files were given: wait for them before recording `first_image_ms`.
    wait_images: bool,
    /// The opens finished; the next frame shows them.
    images_done: bool,
    written: bool,
}

/// Everything the UI thread owns. Lives in [`SHELL`] for the duration of [`run`].
struct Shell {
    hwnd: HWND,
    app: App,
    jobs: Receiver<JobDone>,
    requests: Receiver<UiMessage>,
    /// The first pipe instance until the server starts after the first frame (spec 05 §2).
    listener: Option<pipe::Listener>,
    ui_port: UiPort,
    pipe_server: Option<pipe::Server>,
    hub: StateHub,
    graphics: Option<Graphics>,
    target: Option<WindowTarget>,
    scale: Scale,
    client: (u32, u32),
    first_frame: bool,
    /// Open modal dialogs (spec 05 §4.1); `WM_APP_*` queues are left alone while > 0.
    modal_depth: u32,
    toast_timer_serial: u64,
    bench: Option<Bench>,
    exit_code: i32,
    fatal: Option<String>,
}

thread_local! {
    static SHELL: RefCell<Option<Shell>> = const { RefCell::new(None) };
}

/// Runs `f` on the shell unless it is already borrowed further up the stack (a message
/// sent synchronously while handling another); then the message gets default handling.
fn with_shell<R>(f: impl FnOnce(&mut Shell) -> R) -> Option<R> {
    SHELL.with(|cell| {
        let mut guard = cell.try_borrow_mut().ok()?;
        guard.as_mut().map(f)
    })
}

fn colorref(c: ui::Color) -> COLORREF {
    COLORREF((c.b as u32) << 16 | (c.g as u32) << 8 | c.r as u32)
}

fn client_size(hwnd: HWND) -> (u32, u32) {
    let mut rc = RECT::default();
    // SAFETY: valid window and out-pointer.
    let _ = unsafe { GetClientRect(hwnd, &mut rc) };
    (
        (rc.right - rc.left).max(0) as u32,
        (rc.bottom - rc.top).max(0) as u32,
    )
}

fn window_scale(hwnd: HWND) -> Scale {
    // SAFETY: plain query on a valid window.
    Scale::from_dpi(unsafe { GetDpiForWindow(hwnd) })
}

/// Outer window size for a client area of `w`×`h` pixels at `dpi`.
fn outer_size(w: i32, h: i32, dpi: u32) -> (i32, i32) {
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: w,
        bottom: h,
    };
    // SAFETY: valid out-pointer.
    let _ = unsafe { AdjustWindowRectExForDpi(&mut rc, STYLE, false, WINDOW_EX_STYLE::default(), dpi) };
    (rc.right - rc.left, rc.bottom - rc.top)
}

/// 80% of the primary monitor's work area, centred (spec 05 §2).
fn initial_rect() -> (i32, i32, i32, i32) {
    let mut wa = RECT::default();
    // SAFETY: SPI_GETWORKAREA writes one RECT.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut wa as *mut RECT as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    if !ok {
        return (CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT);
    }
    let (ww, wh) = (wa.right - wa.left, wa.bottom - wa.top);
    let (w, h) = (ww * 4 / 5, wh * 4 / 5);
    (wa.left + (ww - w) / 2, wa.top + (wh - h) / 2, w, h)
}

/// Steps 3–5 and the message loop. Returns the process exit code. `listener` is the pipe
/// created in step 2 (absent if that failed; the app then runs without IPC).
pub fn run(args: Args, listener: Option<pipe::Listener>) -> Result<i32> {
    // SAFETY: window class registration and creation with valid, 'static-lived strings;
    // the class name HSTRING is kept alive for the whole function.
    let hwnd = unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = HSTRING::from(CLASS_NAME);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            // Painted before the first frame, so the window never flashes white (spec 05 §2).
            hbrBackground: CreateSolidBrush(colorref(theme::BACKGROUND)),
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return Err(Error::from_thread());
        }
        let (x, y, w, h) = initial_rect();
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            &class,
            &HSTRING::from("pettan"),
            STYLE,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        if let Some((cw, ch)) = args.window_size {
            let (ow, oh) = outer_size(cw as i32, ch as i32, GetDpiForWindow(hwnd));
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                ow,
                oh,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        let dark: i32 = 1;
        // Failure only means a light title bar on old Windows builds.
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const i32 as *const _,
            std::mem::size_of::<i32>() as u32,
        );
        hwnd
    };

    // The pool spawns its threads on the first job (step 4), not here.
    let notify_hwnd = hwnd.0 as usize;
    let (pool, jobs) = WorkerPool::new(
        WORKER_THREADS,
        Arc::new(WicCodec),
        Arc::new(sys::com_init_mta),
        Arc::new(move || post(HWND(notify_hwnd as *mut _), WM_APP_JOB_DONE)),
    );
    // Pipe connections queue messages here and wake the UI thread (spec 05 §3, §10).
    let (requests_tx, requests): (Sender<UiMessage>, Receiver<UiMessage>) = mpsc::channel();
    let ui_port: UiPort = Arc::new(move |m| {
        if requests_tx.send(m).is_ok() {
            post(HWND(notify_hwnd as *mut _), WM_APP_REQUEST);
        }
    });
    let bench = args.bench_startup.clone().map(|path| Bench {
        path,
        times: StartupTimes::default(),
        wait_images: !args.files.is_empty(),
        images_done: false,
        written: false,
    });
    let shell = Shell {
        hwnd,
        app: App::new(Box::new(pool)),
        jobs,
        requests,
        listener,
        ui_port,
        pipe_server: None,
        hub: StateHub::default(),
        graphics: None,
        target: None,
        scale: window_scale(hwnd),
        client: client_size(hwnd),
        first_frame: false,
        modal_depth: 0,
        toast_timer_serial: 0,
        bench,
        exit_code: 0,
        fatal: None,
    };
    SHELL.with(|cell| *cell.borrow_mut() = Some(shell));

    // Step 3: show. ShowWindow sends WM_SIZE synchronously; the shell is not borrowed here.
    // SAFETY: valid window.
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
    }
    with_shell(|s| {
        if let Some(b) = &mut s.bench {
            b.times.window_shown_ms = Some(sys::ms_since_process_start());
        }
        // Step 4: decode the files from the command line on the workers.
        for path in &args.files {
            let cmd = Command::OpenImage {
                path: path.display().to_string(),
            };
            s.app.dispatch(Request::new(cmd, Origin::Open));
        }
        s.check_images_done();
        s.flush();
    });

    // Step 5.
    let mut msg = MSG::default();
    // SAFETY: standard message loop.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    let shell = SHELL.with(|cell| cell.borrow_mut().take());
    let (code, fatal) = shell.map(|s| (s.exit_code, s.fatal)).unwrap_or((0, None));
    if let Some(message) = fatal {
        if !args.is_test_run() {
            sys::error_box(&message);
        }
        return Ok(code.max(1));
    }
    Ok(code)
}

fn post(hwnd: HWND, msg: u32) {
    // SAFETY: PostMessageW is safe to call from any thread with any window handle.
    let _ = unsafe { PostMessageW(Some(hwnd), msg, WPARAM(0), LPARAM(0)) };
}

impl Shell {
    fn layout(&self) -> Layout {
        let (w, h) = self.client;
        Layout::compute(Size::new(w as f64, h as f64), self.scale)
    }

    /// Common tail of every handler: repaint, toast timer, state notifications.
    fn flush(&mut self) {
        // Every change passes through a handler that ends here, so this is where control
        // connections hear about it (spec 05 §4 `after_change`, 04 §5.2).
        if let Some(wait) = ipc::publish_state(&self.app, &mut self.hub, Instant::now()) {
            let ms = wait.as_millis().clamp(1, u32::MAX as u128) as u32;
            // SAFETY: valid window; re-arming the same timer id restarts it.
            unsafe {
                SetTimer(Some(self.hwnd), STATE_TIMER, ms, None);
            }
        }
        if self.app.take_redraw() {
            // SAFETY: valid window; InvalidateRect only queues WM_PAINT.
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
        let serial = self.app.toast_serial();
        if self.app.frame_model().toast.is_some() && serial != self.toast_timer_serial {
            self.toast_timer_serial = serial;
            // SAFETY: valid window; re-arming the same timer id restarts it.
            unsafe {
                SetTimer(
                    Some(self.hwnd),
                    TOAST_TIMER,
                    theme::TOAST_SECONDS as u32 * 1000,
                    None,
                );
            }
        }
    }

    fn on_size(&mut self) {
        self.client = client_size(self.hwnd);
        if let Some(t) = &self.target {
            if t.resize(self.client.0, self.client.1).is_err() {
                self.target = None;
            }
        }
        let canvas = self.layout().canvas;
        self.app
            .set_viewport(Size::new(canvas.width, canvas.height), self.scale);
        self.app.take_redraw();
        // SAFETY: valid window.
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    /// Step 6 and every later frame.
    fn paint(&mut self) {
        if let Err(message) = self.draw_frame() {
            self.fail(message);
        }
    }

    fn draw_frame(&mut self) -> std::result::Result<(), String> {
        self.client = client_size(self.hwnd);
        // This frame shows the current state; no further repaint is owed.
        self.app.take_redraw();
        let layout = self.layout();
        let model = self.app.frame_model();
        let scale = self.scale;
        if self.graphics.is_none() {
            let g =
                Graphics::new().map_err(|e| format!("Direct2D を初期化できませんでした: {}", e.message()))?;
            self.graphics = Some(g);
        }
        let g = self.graphics.as_mut().expect("just created");
        if self.target.is_none() {
            let t = WindowTarget::new(g, self.hwnd, self.client.0, self.client.1)
                .map_err(|e| format!("描画先を作れませんでした: {}", e.message()))?;
            self.target = Some(t);
        }
        let target = self.target.as_ref().expect("just created");
        let drawn = target
            .draw(g, |p| ui::paint_frame(p, &layout, scale, &model))
            .map_err(|e| format!("描画に失敗しました: {}", e.message()))?;
        if !drawn {
            // Device lost: recreate on the next frame (spec 05 §6.2).
            self.target = None;
            // SAFETY: valid window.
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
            return Ok(());
        }

        if !self.first_frame {
            self.first_frame = true;
            if let Some(b) = &mut self.bench {
                b.times.first_frame_ms = Some(sys::ms_since_process_start());
            }
            post(self.hwnd, WM_APP_AFTER_FIRST_FRAME);
        }
        if let Some(b) = &mut self.bench {
            if b.images_done && b.times.first_image_ms.is_none() {
                // Provisional until the render thread (T4-3): decode + tab + frame.
                b.times.first_image_ms = Some(sys::ms_since_process_start());
            }
        }
        self.finish_bench_if_done();
        Ok(())
    }

    fn check_images_done(&mut self) {
        let pending = !self.app.pending_opens().is_empty();
        if let Some(b) = &mut self.bench {
            if b.wait_images && !pending && !b.images_done {
                b.images_done = true;
                // SAFETY: valid window.
                unsafe {
                    let _ = InvalidateRect(Some(self.hwnd), None, false);
                }
            }
        }
    }

    fn finish_bench_if_done(&mut self) {
        let Some(b) = &mut self.bench else { return };
        let done = b.times.first_frame_ms.is_some() && (!b.wait_images || b.times.first_image_ms.is_some());
        if !done || b.written {
            return;
        }
        b.written = true;
        b.times.exe_bytes = std::env::current_exe()
            .and_then(std::fs::metadata)
            .map(|m| m.len())
            .ok();
        if std::fs::write(&b.path, b.times.to_json()).is_err() {
            self.exit_code = 1;
        }
        post(self.hwnd, WM_CLOSE);
    }

    fn fail(&mut self, message: String) {
        self.fatal.get_or_insert(message);
        self.exit_code = 1;
        post(self.hwnd, WM_CLOSE);
    }

    fn drain_jobs(&mut self) {
        if self.modal_depth > 0 {
            return;
        }
        while let Ok(done) = self.jobs.try_recv() {
            self.app.finish(done);
        }
        self.check_images_done();
    }

    fn drain_requests(&mut self) {
        if self.modal_depth > 0 {
            return;
        }
        while let Ok(msg) = self.requests.try_recv() {
            if ipc::handle_ui_message(&mut self.app, &mut self.hub, msg, Instant::now()) {
                activate(self.hwnd);
            }
        }
    }

    /// Step 7: serve the pipe from here on.
    fn start_pipe_server(&mut self) {
        if let Some(listener) = self.listener.take() {
            // Without the server the app still works; only IPC is missing.
            self.pipe_server = pipe::Server::start(listener, Arc::clone(&self.ui_port)).ok();
        }
    }

    /// `WM_DROPFILES`: each file in a new tab; with Shift, as layers of the active tab
    /// (spec 05 §7.5).
    fn drop_files(&mut self, files: Vec<PathBuf>, as_layers: bool) {
        let as_layers = as_layers && self.app.session.active.is_some();
        for path in files {
            let path = path.display().to_string();
            let cmd = if as_layers {
                Command::AddLayer {
                    document_id: None,
                    kind: NewLayerKind::Image,
                    path: Some(path),
                    name: None,
                    index: None,
                }
            } else {
                Command::OpenImage { path }
            };
            self.app.dispatch(Request::new(cmd, Origin::Ui));
        }
    }
}

/// `activate: true` of the `open` role (spec 04 §1.4): restore if minimised, then front.
fn activate(hwnd: HWND) {
    // SAFETY: plain window-manager calls on our own window.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

fn dropped_files(hdrop: HDROP) -> Vec<PathBuf> {
    // SAFETY: buffers are sized from the lengths DragQueryFileW reports; the drop handle
    // is released once.
    unsafe {
        let count = DragQueryFileW(hdrop, u32::MAX, None);
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count {
            let len = DragQueryFileW(hdrop, i, None) as usize;
            let mut buf = vec![0u16; len + 1];
            let n = DragQueryFileW(hdrop, i, Some(&mut buf)) as usize;
            out.push(PathBuf::from(String::from_utf16_lossy(&buf[..n.min(len)])));
        }
        DragFinish(hdrop);
        out
    }
}

/// `WM_GETMINMAXINFO`: 800 × 500 DIP client area at the window's DPI (spec 05 §7.1).
fn min_track_size(hwnd: HWND, info: &mut MINMAXINFO) {
    // SAFETY: plain query on a valid window.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let s = Scale::from_dpi(dpi);
    let (w, h) = outer_size(
        s.px(theme::MIN_WINDOW_WIDTH) as i32,
        s.px(theme::MIN_WINDOW_HEIGHT) as i32,
        dpi,
    );
    info.ptMinTrackSize.x = w;
    info.ptMinTrackSize.y = h;
}

extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let handled = match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: BeginPaint/EndPaint are paired on the same window.
            unsafe {
                BeginPaint(hwnd, &mut ps);
                with_shell(|s| s.paint());
                let _ = EndPaint(hwnd, &ps);
            }
            true
        }
        WM_SIZE => with_shell(|s| s.on_size()).is_some(),
        WM_DPICHANGED => {
            // Scale first: SetWindowPos below sends WM_SIZE, which lays out with it.
            let dpi = (wparam.0 & 0xffff) as u32;
            with_shell(|s| s.scale = Scale::from_dpi(dpi));
            // SAFETY: for WM_DPICHANGED, lparam points to the suggested window RECT.
            unsafe {
                let r = *(lparam.0 as *const RECT);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            true
        }
        WM_GETMINMAXINFO => {
            // SAFETY: for WM_GETMINMAXINFO, lparam points to a MINMAXINFO.
            unsafe { min_track_size(hwnd, &mut *(lparam.0 as *mut MINMAXINFO)) };
            true
        }
        WM_APP_JOB_DONE => with_shell(|s| s.drain_jobs()).is_some(),
        WM_APP_REQUEST => with_shell(|s| s.drain_requests()).is_some(),
        WM_APP_RENDER_DONE => true, // The render thread comes with T4-3.
        WM_APP_AFTER_FIRST_FRAME => {
            // Step 7.
            sys::com_init_sta();
            with_shell(|s| s.start_pipe_server());
            // SAFETY: valid window.
            unsafe { DragAcceptFiles(hwnd, true) };
            true
        }
        WM_DROPFILES => {
            let files = dropped_files(HDROP(wparam.0 as *mut _));
            // SAFETY: plain keyboard-state query.
            let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
            with_shell(|s| s.drop_files(files, shift));
            true
        }
        WM_TIMER if wparam.0 == TOAST_TIMER => {
            // SAFETY: valid window and timer id.
            unsafe {
                let _ = KillTimer(Some(hwnd), TOAST_TIMER);
            }
            with_shell(|s| s.app.dismiss_toast(s.toast_timer_serial));
            true
        }
        WM_TIMER if wparam.0 == STATE_TIMER => {
            // SAFETY: valid window and timer id.
            unsafe {
                let _ = KillTimer(Some(hwnd), STATE_TIMER);
            }
            // `flush` below sends the latest state.
            true
        }
        WM_DESTROY => {
            // Clients get EOF before the process ends (spec 04 §1.5).
            with_shell(|s| {
                if let Some(mut server) = s.pipe_server.take() {
                    server.shutdown();
                }
            });
            // SAFETY: ends the message loop of this thread.
            unsafe { PostQuitMessage(0) };
            true
        }
        _ => false,
    };
    if handled {
        with_shell(|s| s.flush());
        LRESULT(0)
    } else {
        // SAFETY: default handling with the original arguments.
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }
}
