//! The main window, its message loop and the UI-thread state (spec 05 §2 steps 3–8, §3,
//! §6.2, §7, §12). Only Win32 plumbing lives here: what to draw and how to react is decided
//! by `App` and `ui`.

use crate::app::{App, QuitPlan, Request};
use crate::args::Args;
use crate::bench::{self, ShowMessage, StartupTimes};
use crate::ipc::{self, control::StateHub, UiMessage, UiPort};
use crate::jobs::{JobEvent, WorkerPool};
use crate::renderer::{RenderResult, RenderThread};
use crate::script::{Script, ScriptStatus};
use crate::ui::input::{AfterExport, Effect, Input, Key, Modifiers, MouseButton, SaveRequest};
use crate::ui::tools::cursor::CursorKind;
use crate::ui::{self, theme, Scale};
use crate::win::cursor::Cursors;
use crate::win::d2d::{self, Device, DeviceKind, Graphics, HardwareResult, WindowTarget};
use crate::win::wic::WicCodec;
use crate::win::{clipboard, dialog, menu, pipe, sys};
use pettan_core::command::{Command, NewLayerKind};
use pettan_core::geom::{Point, Size};
use pettan_core::history::Origin;
use pettan_core::model::DocId;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::time::Instant;
use windows::core::{Error, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, EndPaint, InvalidateRect, ScreenToClient, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, GetDpiForSystem, GetDpiForWindow, GetSystemMetricsForDpi,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CLASS_NAME: &str = "PettanMainWindow";

/// UI-thread wake-ups (spec 05 §3). The data travels over channels; these only say "look".
pub const WM_APP_REQUEST: u32 = WM_APP + 1;
pub const WM_APP_JOB_DONE: u32 = WM_APP + 2;
pub const WM_APP_RENDER_DONE: u32 = WM_APP + 3;
pub const WM_APP_AFTER_FIRST_FRAME: u32 = WM_APP + 4;
pub const WM_APP_GPU_DEVICE: u32 = WM_APP + 5;

const TOAST_TIMER: usize = 1;
/// A throttled control-API `state` notification is due (spec 04 §5.2).
const STATE_TIMER: usize = 2;
const WORKER_THREADS: usize = 2;
/// Times the hardware device is created per process: once after the first frame and again
/// after device losses. Past that the window stays on WARP (spec 05 §6.2).
const MAX_GPU_ATTEMPTS: u32 = 3;
const STYLE: WINDOW_STYLE = WS_OVERLAPPEDWINDOW;
/// `WM_MOUSELEAVE` (defined in the Controls feature, which is not worth pulling in).
const WM_MOUSELEAVE: u32 = 0x02a3;
/// The application icon: `1 ICON` in build.rs (spec 07 §1).
const ICON_ID: u16 = 1;
/// One wheel notch (`WHEEL_DELTA`).
const WHEEL_DELTA_F: f64 = 120.0;

/// `--bench-startup` bookkeeping (spec 05 §12).
struct Bench {
    path: PathBuf,
    times: StartupTimes,
    /// Files were given: wait for them before recording `first_image_ms` / `full_image_ms`.
    wait_images: bool,
    /// The hardware device was used for a frame, or will not be (spec 05 §12 `gpu_frame_ms`).
    gpu_settled: bool,
    /// The opens finished; the next frame that shows the final render result is `t4`.
    images_done: bool,
    written: bool,
}

/// The hardware device made on another thread after the first frame (spec 05 §2 step 7).
enum Gpu {
    /// Not started (before the first frame, or after a device loss).
    Idle,
    /// Being created; `WM_APP_GPU_DEVICE` says the result is in the channel.
    Pending(Receiver<HardwareResult>),
    /// In use, or given up on (the window stays on WARP).
    Done,
}

/// `--script` / `--ui-snapshot` bookkeeping (spec 05 §12).
struct TestRun {
    script: Option<(Script, PathBuf)>,
    script_done: bool,
    snapshot: Option<PathBuf>,
}

/// Everything the UI thread owns. Lives in [`SHELL`] for the duration of [`run`].
struct Shell {
    hwnd: HWND,
    app: App,
    jobs: Receiver<JobEvent>,
    renders: Receiver<RenderResult>,
    requests: Receiver<UiMessage>,
    /// The first pipe instance until the server starts after the first frame (spec 05 §2).
    listener: Option<pipe::Listener>,
    ui_port: UiPort,
    pipe_server: Option<pipe::Server>,
    hub: StateHub,
    graphics: Option<Graphics>,
    /// The device `target` draws with: WARP for the first frame, then the hardware one.
    device: Option<Device>,
    target: Option<WindowTarget>,
    gpu: Gpu,
    gpu_attempts: u32,
    /// Step 7 waits for the first image of the files being opened (spec 05 §2).
    gpu_after_image: bool,
    scale: Scale,
    client: (u32, u32),
    first_frame: bool,
    /// Open modal dialogs (spec 05 §4.1); `WM_APP_*` queues are left alone while > 0.
    modal_depth: u32,
    toast_timer_serial: u64,
    /// `WM_MOUSELEAVE` has been requested for the current hover.
    tracking_mouse: bool,
    /// Pattern of the open dialog's image filter, enumerated on first use (spec 05 §7.6).
    image_filter: Option<String>,
    bench: Option<Bench>,
    test: Option<TestRun>,
    exit_code: i32,
    fatal: Option<String>,
    /// Ask about unsaved tabs before closing (not in test runs, spec 05 §7.6, §12).
    confirm_close: bool,
    /// Close without asking: the export chosen before quitting finished, or a fatal error.
    force_close: bool,
    /// The high half of a UTF-16 surrogate pair from `WM_CHAR`.
    high_surrogate: Option<u16>,
    /// Mouse cursors and the one last set (spec 05 §7.10).
    cursors: Cursors,
    cursor_shown: Option<CursorKind>,
}

/// With `--bench-startup`, "1" opens the command line's files after ShowWindow, the order
/// before issue #5 (spec 05 §12).
const OPEN_AFTER_SHOW_ENV: &str = "PETTAN_BENCH_OPEN_AFTER_SHOW";

thread_local! {
    static SHELL: RefCell<Option<Shell>> = const { RefCell::new(None) };
    /// Outer size forced by `--window-size`; may exceed the screen (spec 05 §2.1).
    static FORCED_OUTER: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
    /// `--bench-startup`: the messages handled while `ShowWindow` runs (spec 05 §12
    /// `show_messages`), and how deeply they are nested.
    static SHOW_TRACE: RefCell<Option<Vec<ShowMessage>>> = const { RefCell::new(None) };
    static TRACE_DEPTH: Cell<u32> = const { Cell::new(0) };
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

/// The application icon at `size` × `size` px (LoadImageW picks and scales the closest image
/// of the ICO). `None` only leaves Windows' default icon, so failures are not reported.
fn load_icon(instance: HINSTANCE, size: i32) -> Option<HICON> {
    // SAFETY: MAKEINTRESOURCE(ICON_ID): an integer resource id passed in the name pointer.
    let icon = unsafe {
        LoadImageW(
            Some(instance),
            PCWSTR(ICON_ID as usize as *const u16),
            IMAGE_ICON,
            size,
            size,
            LR_DEFAULTCOLOR,
        )
    };
    icon.ok().map(|h| HICON(h.0))
}

/// Window icons (title bar, taskbar, Alt+Tab) sized for `dpi`. The class icons are made for
/// the system DPI; a window on a monitor with another DPI (per-monitor v2) gets its own so
/// they are not scaled blurry (spec 05 §2 step 3).
fn set_window_icons(hwnd: HWND, dpi: u32) {
    // SAFETY: the module handle of our own exe; WM_SETICON takes an icon we own and returns
    // the previous window icon (only ever one set here), which is then ours to destroy.
    unsafe {
        let Ok(instance) = GetModuleHandleW(None) else {
            return;
        };
        for (which, metric) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
            let Some(icon) = load_icon(instance.into(), GetSystemMetricsForDpi(metric, dpi)) else {
                continue;
            };
            let old = SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(which as usize)),
                Some(LPARAM(icon.0 as isize)),
            );
            if old.0 != 0 {
                let _ = DestroyIcon(HICON(old.0 as *mut _));
            }
        }
    }
}

fn sibling_path(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Loads `--script` before anything is shown, so a broken script fails fast (exit code 2,
/// spec 05 §12).
fn load_script(path: &Path) -> std::result::Result<Script, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("スクリプトを読み込めません: {}: {e}\n", path.display()))?;
    Script::parse(&text)
}

/// Steps 3–5 and the message loop. Returns the process exit code. `listener` is the pipe
/// created in step 2 (absent if that failed; the app then runs without IPC).
pub fn run(args: Args, listener: Option<pipe::Listener>) -> Result<i32> {
    let script = match &args.script {
        Some(path) => match load_script(path) {
            Ok(s) => Some((s, path.clone())),
            Err(message) => {
                let _ = std::fs::write(sibling_path(path, ".err"), message);
                return Ok(2);
            }
        },
        None => None,
    };

    // SAFETY: window class registration and creation with valid, 'static-lived strings;
    // the class name HSTRING is kept alive for the whole function.
    let hwnd = unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = HSTRING::from(CLASS_NAME);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            // Double clicks reset sliders, rename layers, crop and extract regions
            // (spec 05 §7.4, §7.9, §8.2).
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
            lpfnWndProc: Some(wnd_proc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            // Title bar, taskbar and Alt+Tab. Sized for the system DPI; set_window_icons
            // covers windows on monitors with another DPI.
            hIcon: load_icon(instance.into(), GetSystemMetrics(SM_CXICON)).unwrap_or_default(),
            hIconSm: load_icon(instance.into(), GetSystemMetrics(SM_CXSMICON)).unwrap_or_default(),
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
        let dpi = GetDpiForWindow(hwnd);
        if dpi != GetDpiForSystem() {
            set_window_icons(hwnd, dpi);
        }
        if let Some((cw, ch)) = args.window_size {
            let (ow, oh) = outer_size(cw as i32, ch as i32, dpi);
            // Allow a window larger than the screen (CI runners have small screens).
            FORCED_OUTER.with(|f| f.set(Some((ow, oh))));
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
    let window_created_ms = sys::ms_since_process_start();

    // The pool and the render thread spawn their threads on first use (step 4), not here.
    let notify_hwnd = hwnd.0 as usize;
    let (pool, jobs) = WorkerPool::new(
        WORKER_THREADS,
        Arc::new(WicCodec),
        Arc::new(WicCodec),
        Arc::new(|| {
            // `--bench-startup` points of the first worker (spec 05 §12).
            let _ = bench::WORKER_START_MS.set(sys::ms_since_process_start());
            sys::com_init_mta();
            let _ = bench::WORKER_COM_MS.set(sys::ms_since_process_start());
        }),
        Arc::new(move || post(HWND(notify_hwnd as *mut _), WM_APP_JOB_DONE)),
    );
    let (renderer, renders) = RenderThread::new(Arc::new(move || {
        post(HWND(notify_hwnd as *mut _), WM_APP_RENDER_DONE)
    }));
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
        gpu_settled: false,
        images_done: false,
        written: false,
    });
    let test = (script.is_some() || args.ui_snapshot.is_some()).then(|| TestRun {
        script,
        script_done: false,
        snapshot: args.ui_snapshot.clone(),
    });
    let mut app = App::new(Box::new(pool));
    app.set_renderer(Box::new(renderer));
    let shell = Shell {
        hwnd,
        app,
        jobs,
        renders,
        requests,
        listener,
        ui_port,
        pipe_server: None,
        hub: StateHub::default(),
        graphics: None,
        device: None,
        target: None,
        gpu: Gpu::Idle,
        gpu_attempts: 0,
        gpu_after_image: false,
        scale: window_scale(hwnd),
        client: client_size(hwnd),
        first_frame: false,
        modal_depth: 0,
        toast_timer_serial: 0,
        tracking_mouse: false,
        image_filter: None,
        bench,
        test,
        exit_code: 0,
        fatal: None,
        confirm_close: !args.is_test_run(),
        force_close: false,
        high_surrogate: None,
        cursors: Cursors::default(),
        cursor_shown: None,
    };
    SHELL.with(|cell| *cell.borrow_mut() = Some(shell));
    with_shell(|s| s.on_size());
    // Step 4 comes before ShowWindow: the workers decode while ShowWindow activates the
    // window (focus and IME, about 30 ms on the machine of issue #5), which made the preview
    // about 30 ms earlier there for 0-1.4 ms of `window_shown_ms`. The client size, which picks
    // the preview's reduction, is known once the window exists. With `--bench-startup`,
    // PETTAN_BENCH_OPEN_AFTER_SHOW=1 keeps the old order for comparison (spec 05 §12).
    let open_after_show =
        args.bench_startup.is_some() && std::env::var_os(OPEN_AFTER_SHOW_ENV).is_some_and(|v| v == "1");
    if !open_after_show {
        with_shell(|s| s.open_startup_files(&args.files));
    }

    let app_ready_ms = sys::ms_since_process_start();
    if args.bench_startup.is_some() {
        SHOW_TRACE.with(|t| *t.borrow_mut() = Some(Vec::new()));
    }
    // Step 3: show. ShowWindow sends WM_SIZE synchronously; the shell is not borrowed here.
    // SAFETY: valid window.
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
    }
    let window_shown_ms = sys::ms_since_process_start();
    let show_messages = SHOW_TRACE.with(|t| t.borrow_mut().take()).unwrap_or_default();
    with_shell(|s| {
        if let Some(b) = &mut s.bench {
            b.times.main_ms = bench::MAIN_MS.get().copied();
            b.times.instance_ms = bench::INSTANCE_MS.get().copied();
            b.times.window_created_ms = Some(window_created_ms);
            b.times.app_ready_ms = Some(app_ready_ms);
            b.times.window_shown_ms = Some(window_shown_ms);
            b.times.show_messages = show_messages;
            b.times.open_after_show = open_after_show;
        }
        if open_after_show {
            s.open_startup_files(&args.files);
        }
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

fn invalidate(hwnd: HWND) {
    // SAFETY: valid window; InvalidateRect only queues WM_PAINT.
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

impl Shell {
    /// Step 4: decode the files from the command line on the workers.
    fn open_startup_files(&mut self, files: &[PathBuf]) {
        for path in files {
            let cmd = Command::OpenImage {
                path: path.display().to_string(),
            };
            self.app.dispatch(Request::new(cmd, Origin::Open));
        }
        self.check_images_done();
        self.flush();
    }

    /// Common tail of every handler: test-run progress, state notifications, repaint and
    /// the toast timer.
    fn flush(&mut self) {
        self.advance_test_run();
        // Every change passes through a handler that ends here, so this is where control
        // connections hear about it (spec 05 §4 `after_change`, 04 §5.2).
        if let Some(wait) = ipc::publish_state(&self.app, &mut self.hub, Instant::now()) {
            let ms = wait.as_millis().clamp(1, u32::MAX as u128) as u32;
            // SAFETY: valid window; re-arming the same timer id restarts it.
            unsafe {
                SetTimer(Some(self.hwnd), STATE_TIMER, ms, None);
            }
        }
        if let Some(bytes) = self.app.take_clipboard() {
            // A copy finished on a worker (spec 05 §7.6).
            if let Err(message) = bytes
                .map_err(|e| e.message)
                .and_then(|b| clipboard::write_dibv5(self.hwnd, &b))
            {
                self.app.show_toast(message, true);
            }
        }
        if self.app.take_quit_request() {
            self.force_close = true;
            post(self.hwnd, WM_CLOSE);
        }
        if self.app.take_redraw() {
            invalidate(self.hwnd);
        }
        // WM_SETCURSOR only comes with mouse moves outside a capture; keys (Space) and
        // drags change the cursor too.
        self.show_cursor(false);
        let serial = self.app.toast_serial();
        if self.app.has_toast() && serial != self.toast_timer_serial {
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

    /// Sets the cursor for the pointer's place and the current drag (spec 05 §7.10).
    /// Unless `force` (WM_SETCURSOR), only when it changed and the pointer is ours.
    fn show_cursor(&mut self, force: bool) {
        let kind = self.app.cursor_kind();
        if !force && (self.cursor_shown == Some(kind) || self.app.ui.cursor.is_none()) {
            return;
        }
        self.cursor_shown = Some(kind);
        let dpi = (self.scale.0 * 96.0).round() as u32;
        self.cursors.show(kind, dpi);
    }

    fn on_size(&mut self) {
        self.client = client_size(self.hwnd);
        if let Some(t) = &self.target {
            if t.resize(self.client.0, self.client.1).is_err() {
                self.target = None;
            }
        }
        let (w, h) = self.client;
        self.app.set_client(Size::new(w as f64, h as f64), self.scale);
        self.app.take_redraw();
        invalidate(self.hwnd);
    }

    /// Step 6 and every later frame.
    fn paint(&mut self) {
        if let Err(message) = self.draw_frame() {
            self.fail(message);
        }
    }

    fn draw_frame(&mut self) -> std::result::Result<(), String> {
        // This frame shows the current state; no further repaint is owed.
        self.app.take_redraw();
        let layout = self.app.layout();
        let model = self.app.frame_model();
        let has_image = self.app.canvas_has_image();
        let image_final = self.app.canvas_final();
        let no_document = self.app.session.active.is_none();
        let scale = self.scale;
        if self.graphics.is_none() {
            let (g, times) =
                Graphics::new().map_err(|e| format!("Direct2D を初期化できませんでした: {}", e.message()))?;
            if let Some(b) = &mut self.bench {
                b.times.d2d_factory_ms = Some(times.d2d_factory_ms);
                b.times.dwrite_ms = Some(times.dwrite_ms);
            }
            self.graphics = Some(g);
        }
        if self.target.is_none() {
            self.create_target()?;
        }
        let g = self.graphics.as_mut().expect("just created");
        let target = self.target.as_mut().expect("just created");
        let kind = target.kind;
        let image = self.app.shown_image().cloned();
        let underlay = self.app.underlay_image().cloned();
        let images = d2d::CanvasImages {
            shown: image.as_deref(),
            underlay: underlay.as_deref(),
        };
        let mut painted = None;
        let paint_ms = sys::ms_since_process_start();
        let started = Instant::now();
        let drawn = target
            .draw(g, images, |p| {
                painted = Some(ui::paint_frame(p, &layout, scale, &model));
            })
            .map_err(|e| format!("描画に失敗しました: {}", e.message()))?;
        if !drawn {
            self.device_lost();
            return Ok(());
        }
        if let Some(p) = painted {
            self.app.painted(p);
        }

        if !self.first_frame {
            self.first_frame = true;
            if let Some(b) = &mut self.bench {
                b.times.first_draw_ms = Some(started.elapsed().as_secs_f64() * 1000.0);
                b.times.first_frame_ms = Some(sys::ms_since_process_start());
            }
            post(self.hwnd, WM_APP_AFTER_FIRST_FRAME);
        }
        if let Some(b) = &mut self.bench {
            if kind == DeviceKind::Hardware && b.times.gpu_frame_ms.is_none() {
                b.times.gpu_frame_ms = Some(sys::ms_since_process_start());
                b.gpu_settled = true;
            }
            if b.wait_images {
                let now = sys::ms_since_process_start();
                // Step 8: the first frame with image content (the preview, spec 05 §9.4), or,
                // when every open failed, the first frame after they ended.
                if b.times.first_image_ms.is_none() && (has_image || (b.images_done && no_document)) {
                    b.times.first_image_ms = Some(now);
                    b.times.image_paint_ms = Some(paint_ms);
                    let t = target.frame_times();
                    b.times.image_upload_ms = Some(t.upload_ms);
                    b.times.image_draw_ms = Some(t.draw_ms);
                    b.times.image_present_ms = Some(t.present_ms);
                }
                // Step 9: the first frame with the final render of the full image.
                if b.times.full_image_ms.is_none() && b.images_done && image_final {
                    b.times.full_image_ms = Some(now);
                }
            }
        }
        self.finish_bench_if_done();
        self.start_gpu_after_image();
        Ok(())
    }

    /// A target for the current device: WARP unless the hardware device has arrived (spec
    /// 05 §6.2). A device whose target cannot be made (e.g. removed while the window was
    /// resized) is treated as lost.
    fn create_target(&mut self) -> std::result::Result<(), String> {
        let (w, h) = self.client;
        if let Some(device) = &self.device {
            match WindowTarget::new(device, self.hwnd, w, h) {
                Ok(t) => {
                    self.target = Some(t);
                    return Ok(());
                }
                Err(_) => self.device_lost(),
            }
        }
        let g = self.graphics.as_ref().ok_or("Direct2D が初期化されていません")?;
        let started = Instant::now();
        // WARP needs no GPU driver; the hardware device is only the fallback here.
        let device = Device::new(g, DeviceKind::Warp)
            .or_else(|_| Device::new(g, DeviceKind::Hardware))
            .map_err(|e| format!("Direct3D のデバイスを作れませんでした: {}", e.message()))?;
        let device_ms = started.elapsed().as_secs_f64() * 1000.0;
        let started = Instant::now();
        let target = WindowTarget::new(&device, self.hwnd, w, h)
            .map_err(|e| format!("描画先を作れませんでした: {}", e.message()))?;
        let target_ms = started.elapsed().as_secs_f64() * 1000.0;
        if let Some(b) = &mut self.bench {
            if !self.first_frame {
                b.times.device_ms = Some(device_ms);
                b.times.target_ms = Some(target_ms);
            }
        }
        self.device = Some(device);
        self.target = Some(target);
        Ok(())
    }

    /// `D2DERR_RECREATE_TARGET` or a removed device: the next frame starts again on WARP,
    /// and a lost hardware device is created again on another thread (spec 05 §6.2).
    fn device_lost(&mut self) {
        let was_hardware = self
            .device
            .as_ref()
            .is_some_and(|d| d.kind == DeviceKind::Hardware);
        // The target first: it must release its swap chain before the device goes.
        self.target = None;
        self.device = None;
        if was_hardware && matches!(self.gpu, Gpu::Done) {
            self.gpu = Gpu::Idle;
            self.start_gpu();
        }
        invalidate(self.hwnd);
    }

    /// Step 7: start creating the hardware device on another thread.
    fn start_gpu(&mut self) {
        if !matches!(self.gpu, Gpu::Idle) {
            return;
        }
        let Some(g) = &self.graphics else { return };
        if self.gpu_attempts >= MAX_GPU_ATTEMPTS {
            self.gpu = Gpu::Done;
            self.settle_gpu_bench();
            return;
        }
        self.gpu_attempts += 1;
        let notify = self.hwnd.0 as usize;
        match d2d::spawn_hardware_device(g, move || post(HWND(notify as *mut _), WM_APP_GPU_DEVICE)) {
            Ok(rx) => self.gpu = Gpu::Pending(rx),
            Err(_) => {
                self.gpu = Gpu::Done;
                self.settle_gpu_bench();
            }
        }
    }

    /// `WM_APP_GPU_DEVICE`: switch the window to the hardware device, or stay on WARP if it
    /// could not be created.
    fn gpu_device_ready(&mut self) {
        let Gpu::Pending(rx) = &self.gpu else { return };
        let result = match rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(String::new()),
        };
        self.gpu = Gpu::Done;
        match result {
            Ok((device, ms)) => {
                if let Some(b) = &mut self.bench {
                    b.times.gpu_device_ms.get_or_insert(ms);
                }
                // The WARP target first: one swap chain per window.
                self.target = None;
                self.device = Some(device);
                invalidate(self.hwnd);
            }
            Err(_) => self.settle_gpu_bench(),
        }
    }

    fn settle_gpu_bench(&mut self) {
        if let Some(b) = &mut self.bench {
            b.gpu_settled = true;
        }
        self.finish_bench_if_done();
    }

    fn check_images_done(&mut self) {
        let pending = !self.app.pending_opens().is_empty();
        if let Some(b) = &mut self.bench {
            if b.wait_images && !pending && !b.images_done {
                b.images_done = true;
                invalidate(self.hwnd);
            }
        }
    }

    fn finish_bench_if_done(&mut self) {
        let Some(b) = &mut self.bench else { return };
        let done = b.times.first_frame_ms.is_some()
            && b.gpu_settled
            && (!b.wait_images || (b.times.first_image_ms.is_some() && b.times.full_image_ms.is_some()));
        if !done || b.written {
            return;
        }
        b.written = true;
        b.times.take_worker_marks();
        b.times.client_size = Some(self.client);
        b.times.exe_bytes = std::env::current_exe()
            .and_then(std::fs::metadata)
            .map(|m| m.len())
            .ok();
        if std::fs::write(&b.path, b.times.to_json()).is_err() {
            self.exit_code = 1;
        }
        post(self.hwnd, WM_CLOSE);
    }

    /// `--script`, then `--ui-snapshot` once jobs and renders have settled (spec 05 §12).
    fn advance_test_run(&mut self) {
        // Not before the first frame: ShowWindow sends WM_SIZE (and so a flush) before the
        // command-line files are dispatched, and the script must start after those opens.
        if self.modal_depth > 0 || !self.first_frame {
            return;
        }
        let Some(t) = &mut self.test else { return };
        if !t.script_done {
            match &mut t.script {
                None => t.script_done = true,
                Some((script, path)) => match script.step(&mut self.app) {
                    ScriptStatus::Running => return,
                    ScriptStatus::Done => t.script_done = true,
                    ScriptStatus::Failed(message) => {
                        let _ = std::fs::write(sibling_path(path, ".err"), message);
                        self.test = None;
                        self.exit_code = 2;
                        post(self.hwnd, WM_CLOSE);
                        return;
                    }
                },
            }
        }
        let settled = self.first_frame && self.app.jobs_running() == 0 && self.app.render_settled();
        if !settled {
            return;
        }
        let Some(path) = t.snapshot.take() else { return };
        self.test = None;
        let result = self.snapshot(&path);
        if let Err(message) = result {
            let _ = std::fs::write(sibling_path(&path, ".err"), format!("{message}\n"));
            self.exit_code = 1;
        }
        post(self.hwnd, WM_CLOSE);
    }

    /// Draws the whole window into a WIC bitmap of the client size and saves it as PNG.
    fn snapshot(&mut self, path: &Path) -> std::result::Result<(), String> {
        let layout = self.app.layout();
        let model = self.app.frame_model();
        let scale = self.scale;
        let image = self.app.shown_image().cloned();
        let underlay = self.app.underlay_image().cloned();
        let g = self.graphics.as_mut().ok_or("Direct2D が初期化されていません")?;
        let (w, h) = self.client;
        d2d::snapshot_png(
            g,
            w,
            h,
            d2d::CanvasImages {
                shown: image.as_deref(),
                underlay: underlay.as_deref(),
            },
            |p| {
                ui::paint_frame(p, &layout, scale, &model);
            },
            path,
        )
    }

    fn fail(&mut self, message: String) {
        self.fatal.get_or_insert(message);
        self.exit_code = 1;
        self.force_close = true;
        post(self.hwnd, WM_CLOSE);
    }

    fn drain_jobs(&mut self) {
        if self.modal_depth > 0 {
            return;
        }
        while let Ok(ev) = self.jobs.try_recv() {
            self.app.job_event(ev);
        }
        if let Some(b) = &mut self.bench {
            if b.times.preview_ms.is_none() && self.app.preview_shown() {
                b.times.preview_ms = Some(sys::ms_since_process_start());
            }
        }
        self.check_images_done();
    }

    /// Step 7: while a file from the command line is being opened, the hardware device is
    /// made only after a frame that shows its first image, or after the open failed (the
    /// error toast is drawn too) (spec 05 §2). Called after each frame.
    fn start_gpu_after_image(&mut self) {
        if self.gpu_after_image && !self.app.waiting_for_first_image() {
            self.gpu_after_image = false;
            self.start_gpu();
        }
    }

    /// Allowed while a dialog is open (spec 05 §4.1): it only touches what is displayed.
    fn drain_renders(&mut self) {
        while let Ok(r) = self.renders.try_recv() {
            self.app.render_done(r);
        }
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

    fn mouse_move(&mut self, pos: Point) -> Option<Effect> {
        if !self.tracking_mouse {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            // SAFETY: valid struct for the duration of the call.
            self.tracking_mouse = unsafe { TrackMouseEvent(&mut tme) }.is_ok();
        }
        self.app.input(Input::MouseMove {
            pos,
            mods: modifiers(),
        })
    }

    /// `WM_CHAR`: typed text for the field being edited, joining surrogate pairs.
    fn char_input(&mut self, unit: u16) {
        let c = match unit {
            0xd800..=0xdbff => {
                self.high_surrogate = Some(unit);
                return;
            }
            0xdc00..=0xdfff => {
                let Some(high) = self.high_surrogate.take() else {
                    return;
                };
                char::decode_utf16([high, unit]).next().and_then(|r| r.ok())
            }
            _ => char::from_u32(unit as u32),
        };
        self.high_surrogate = None;
        if let Some(c) = c.filter(|c| !c.is_control()) {
            self.app.input(Input::Char(c));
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
    if let Some((fw, fh)) = FORCED_OUTER.with(Cell::get) {
        info.ptMaxTrackSize.x = info.ptMaxTrackSize.x.max(fw);
        info.ptMaxTrackSize.y = info.ptMaxTrackSize.y.max(fh);
    }
}

fn key_down(vk: u16) -> bool {
    // SAFETY: plain keyboard-state query.
    unsafe { GetKeyState(vk as i32) < 0 }
}

fn modifiers() -> Modifiers {
    Modifiers {
        ctrl: key_down(VK_CONTROL.0),
        shift: key_down(VK_SHIFT.0),
        alt: key_down(VK_MENU.0),
    }
}

/// Client coordinates from a mouse message's `lParam` (signed 16-bit halves).
fn lparam_point(lparam: LPARAM) -> Point {
    let x = (lparam.0 & 0xffff) as u16 as i16;
    let y = ((lparam.0 >> 16) & 0xffff) as u16 as i16;
    Point::new(x as f64, y as f64)
}

/// Wheel messages carry screen coordinates.
fn wheel_point(hwnd: HWND, lparam: LPARAM) -> Point {
    let p = lparam_point(lparam);
    let mut pt = POINT {
        x: p.x as i32,
        y: p.y as i32,
    };
    // SAFETY: valid window and out-pointer.
    let _ = unsafe { ScreenToClient(hwnd, &mut pt) };
    Point::new(pt.x as f64, pt.y as f64)
}

fn wheel_notches(wparam: WPARAM) -> f64 {
    ((wparam.0 >> 16) & 0xffff) as u16 as i16 as f64 / WHEEL_DELTA_F
}

fn map_key(vk: u16) -> Key {
    match vk {
        0x30..=0x39 | 0x41..=0x5a => Key::Char(vk as u8 as char),
        v if (VK_NUMPAD0.0..=VK_NUMPAD9.0).contains(&v) => {
            Key::Char((b'0' + (v - VK_NUMPAD0.0) as u8) as char)
        }
        v if v == VK_TAB.0 => Key::Tab,
        v if v == VK_SPACE.0 => Key::Space,
        v if v == VK_OEM_PLUS.0 || v == VK_ADD.0 => Key::Plus,
        v if v == VK_OEM_MINUS.0 || v == VK_SUBTRACT.0 => Key::Minus,
        v if v == VK_RETURN.0 => Key::Enter,
        v if v == VK_ESCAPE.0 => Key::Escape,
        v if v == VK_BACK.0 => Key::Backspace,
        v if v == VK_DELETE.0 => Key::Delete,
        v if v == VK_LEFT.0 => Key::Left,
        v if v == VK_RIGHT.0 => Key::Right,
        v if v == VK_UP.0 => Key::Up,
        v if v == VK_DOWN.0 => Key::Down,
        v if v == VK_HOME.0 => Key::Home,
        v if v == VK_END.0 => Key::End,
        // "\" is OEM_5 on US keyboards; Japanese ones also have it on OEM_102 (ろ).
        v if v == VK_OEM_5.0 || v == VK_OEM_102.0 => Key::Backslash,
        _ => Key::Other,
    }
}

fn button_down(hwnd: HWND, lparam: LPARAM, button: MouseButton) -> Option<Effect> {
    // SAFETY: valid window; the capture keeps drags going outside the window.
    unsafe { SetCapture(hwnd) };
    with_shell(|s| {
        s.app.input(Input::MouseDown {
            pos: lparam_point(lparam),
            button,
            mods: modifiers(),
        })
    })
    .flatten()
}

/// With CS_DBLCLKS, WM_LBUTTONDBLCLK replaces the second WM_LBUTTONDOWN: a press, then the
/// double click. An effect of the double click (a panel button pressed again) wins.
fn double_click(hwnd: HWND, lparam: LPARAM) -> Option<Effect> {
    let first = button_down(hwnd, lparam, MouseButton::Left);
    let pos = lparam_point(lparam);
    let second = with_shell(|s| s.app.input(Input::DoubleClick { pos })).flatten();
    second.or(first)
}

fn button_up(lparam: LPARAM, button: MouseButton) -> Option<Effect> {
    let r = with_shell(|s| {
        s.app.input(Input::MouseUp {
            pos: lparam_point(lparam),
            button,
        })
    })
    .flatten();
    // SAFETY: releasing a capture this thread holds (or none).
    let _ = unsafe { ReleaseCapture() };
    r
}

/// Runs `f` (a dialog or a popup menu with its own message loop) with the `WM_APP_*`
/// queues left alone, then catches up on what arrived meanwhile (spec 05 §4.1).
fn modal<R>(hwnd: HWND, f: impl FnOnce() -> R) -> R {
    with_shell(|s| s.modal_depth += 1);
    let r = f();
    with_shell(|s| {
        s.modal_depth -= 1;
        s.flush();
    });
    post(hwnd, WM_APP_REQUEST);
    post(hwnd, WM_APP_JOB_DONE);
    r
}

/// Carries out an effect outside the borrow of the shell (spec 05 §4.1). A menu choice
/// can lead to another effect, which runs next.
fn run_effect(hwnd: HWND, effect: Effect) {
    let mut next = Some(effect);
    while let Some(effect) = next.take() {
        next = match effect {
            Effect::OpenDialog => {
                open_dialog(hwnd, false);
                None
            }
            Effect::AddLayerDialog => {
                open_dialog(hwnd, true);
                None
            }
            Effect::SaveDialog(req) => {
                save_dialog(hwnd, &req);
                None
            }
            Effect::ConfirmClose(ids) => {
                confirm_close_tabs(hwnd, ids);
                None
            }
            Effect::Menu { entries, at } => {
                let chosen = modal(hwnd, || menu::popup(hwnd, &entries, (at.x as i32, at.y as i32)));
                chosen.and_then(|a| {
                    with_shell(|s| {
                        let e = s.app.run_action(a);
                        s.flush();
                        e
                    })
                    .flatten()
                })
            }
            Effect::Paste { as_layer } => {
                let data = clipboard::read(hwnd);
                with_shell(|s| {
                    match data {
                        Ok(d) => s.app.paste(d, as_layer),
                        Err(message) => s.app.show_toast(message, true),
                    }
                    s.flush();
                });
                None
            }
            Effect::About => {
                modal(hwnd, || dialog::about(hwnd));
                None
            }
        };
    }
}

/// The open dialog: new tabs, or with `as_layers` image layers of the active tab.
fn open_dialog(hwnd: HWND, as_layers: bool) {
    let filter = with_shell(|s| {
        s.image_filter
            .get_or_insert_with(|| crate::wic::image_filter_pattern(&crate::win::wic::decoder_extensions()))
            .clone()
    });
    let Some(filter) = filter else { return };
    let result = modal(hwnd, || dialog::open_files(hwnd, &filter));
    with_shell(|s| {
        match result {
            Ok(files) => {
                let target = if as_layers { s.app.session.active } else { None };
                for path in files {
                    let path = path.display().to_string();
                    let cmd = match target {
                        Some(doc) => Command::AddLayer {
                            document_id: Some(doc),
                            kind: NewLayerKind::Image,
                            path: Some(path),
                            name: None,
                            index: None,
                        },
                        None => Command::OpenImage { path },
                    };
                    s.app.dispatch(Request::new(cmd, Origin::Ui));
                }
            }
            Err(message) => s.app.show_toast(message, true),
        }
        s.flush();
    });
}

/// The save dialog, then `export` to the chosen file (spec 05 §7.6).
fn save_dialog(hwnd: HWND, req: &SaveRequest) {
    let result = modal(hwnd, || dialog::save_file(hwnd, req));
    with_shell(|s| {
        match result {
            Ok(Some((path, format))) => s.app.export_to(req, path.display().to_string(), format),
            Ok(None) => {}
            Err(message) => s.app.show_toast(message, true),
        }
        s.flush();
    });
}

/// Asks about each unsaved tab in turn: export (then close), discard, or stop (spec 05 §7.6).
fn confirm_close_tabs(hwnd: HWND, ids: Vec<DocId>) {
    for id in ids {
        let Some(Some((title, dirty))) =
            with_shell(|s| s.app.session.doc(id).map(|d| (d.title.clone(), d.dirty())))
        else {
            continue;
        };
        if !dirty {
            with_shell(|s| {
                s.app.close_tabs(vec![id]);
                s.flush();
            });
            continue;
        }
        match modal(hwnd, || dialog::confirm_close(hwnd, &title)) {
            dialog::CloseChoice::Export => {
                let req = with_shell(|s| s.app.save_request(id, AfterExport::CloseTab)).flatten();
                if let Some(req) = req {
                    save_dialog(hwnd, &req);
                }
            }
            dialog::CloseChoice::Discard => {
                with_shell(|s| {
                    s.app.discard_and_close(id);
                    s.flush();
                });
            }
            dialog::CloseChoice::Cancel => return,
        }
    }
}

/// `WM_CLOSE`: asks about unsaved tabs first (spec 05 §7.6), then destroys the window.
fn close_window(hwnd: HWND) {
    let plan = with_shell(|s| {
        if !s.confirm_close || s.force_close {
            QuitPlan::Close
        } else {
            s.app.commit_edit();
            s.app.quit_plan()
        }
    })
    .unwrap_or(QuitPlan::Close);
    let destroy = match plan {
        QuitPlan::Close => true,
        QuitPlan::ConfirmMany(n) => modal(hwnd, || dialog::confirm_quit(hwnd, n)),
        QuitPlan::ConfirmOne(id) => {
            let title = with_shell(|s| s.app.session.doc(id).map(|d| d.title.clone()))
                .flatten()
                .unwrap_or_default();
            match modal(hwnd, || dialog::confirm_close(hwnd, &title)) {
                dialog::CloseChoice::Export => {
                    // The window closes when this export succeeds (App::take_quit_request).
                    if let Some(req) = with_shell(|s| s.app.save_request(id, AfterExport::Quit)).flatten() {
                        save_dialog(hwnd, &req);
                    }
                    false
                }
                dialog::CloseChoice::Discard => true,
                dialog::CloseChoice::Cancel => false,
            }
        }
    };
    if destroy {
        // SAFETY: our own window; WM_DESTROY ends the message loop.
        let _ = unsafe { DestroyWindow(hwnd) };
    }
}

extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // `--bench-startup` traces the messages ShowWindow sends (spec 05 §12 `show_messages`).
    if !SHOW_TRACE.with(|t| t.borrow().is_some()) {
        return handle_message(hwnd, msg, wparam, lparam);
    }
    let depth = TRACE_DEPTH.with(|d| d.replace(d.get() + 1));
    let index = SHOW_TRACE.with(|t| {
        let mut t = t.borrow_mut();
        let list = t.as_mut()?;
        list.push(ShowMessage { msg, depth, ms: 0.0 });
        Some(list.len() - 1)
    });
    let started = Instant::now();
    let result = handle_message(hwnd, msg, wparam, lparam);
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    TRACE_DEPTH.with(|d| d.set(depth));
    SHOW_TRACE.with(|t| {
        if let (Some(list), Some(i)) = (t.borrow_mut().as_mut(), index) {
            list[i].ms = ms;
        }
    });
    result
}

fn handle_message(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // The client area's cursor depends on the tool and the place (spec 05 §7.10); the
    // borders keep the system's sizing cursors.
    if msg == WM_SETCURSOR
        && (lparam.0 & 0xffff) as u32 == HTCLIENT
        && with_shell(|s| s.show_cursor(true)).is_some()
    {
        return LRESULT(1);
    }
    let mut effect = None;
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
            set_window_icons(hwnd, dpi);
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
        WM_MOUSEMOVE => {
            effect = with_shell(|s| s.mouse_move(lparam_point(lparam))).flatten();
            true
        }
        WM_MOUSELEAVE => {
            // SAFETY: plain query.
            let captured = unsafe { GetCapture() } == hwnd;
            with_shell(|s| {
                s.tracking_mouse = false;
                if !captured {
                    s.app.input(Input::MouseLeave);
                }
            });
            true
        }
        WM_CAPTURECHANGED => {
            with_shell(|s| s.app.input(Input::CaptureLost));
            true
        }
        WM_LBUTTONDOWN => {
            effect = button_down(hwnd, lparam, MouseButton::Left);
            true
        }
        WM_LBUTTONDBLCLK => {
            effect = double_click(hwnd, lparam);
            true
        }
        WM_MBUTTONDOWN => {
            effect = button_down(hwnd, lparam, MouseButton::Middle);
            true
        }
        WM_RBUTTONDOWN => {
            effect = button_down(hwnd, lparam, MouseButton::Right);
            true
        }
        WM_LBUTTONUP => {
            effect = button_up(lparam, MouseButton::Left);
            true
        }
        WM_MBUTTONUP => {
            effect = button_up(lparam, MouseButton::Middle);
            true
        }
        WM_RBUTTONUP => {
            effect = button_up(lparam, MouseButton::Right);
            true
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            let ev = Input::Wheel {
                pos: wheel_point(hwnd, lparam),
                notches: wheel_notches(wparam),
                horizontal: msg == WM_MOUSEHWHEEL,
                mods: modifiers(),
            };
            effect = with_shell(|s| s.app.input(ev)).flatten();
            true
        }
        WM_KEYDOWN => {
            let ev = Input::KeyDown {
                key: map_key(wparam.0 as u16),
                mods: modifiers(),
            };
            effect = with_shell(|s| s.app.input(ev)).flatten();
            true
        }
        WM_CHAR => {
            with_shell(|s| s.char_input(wparam.0 as u16));
            true
        }
        WM_CLOSE => {
            close_window(hwnd);
            true
        }
        WM_KEYUP => {
            let ev = Input::KeyUp {
                key: map_key(wparam.0 as u16),
            };
            with_shell(|s| s.app.input(ev));
            true
        }
        WM_APP_JOB_DONE => with_shell(|s| s.drain_jobs()).is_some(),
        WM_APP_REQUEST => with_shell(|s| s.drain_requests()).is_some(),
        WM_APP_RENDER_DONE => with_shell(|s| s.drain_renders()).is_some(),
        WM_APP_GPU_DEVICE => with_shell(|s| s.gpu_device_ready()).is_some(),
        WM_APP_AFTER_FIRST_FRAME => {
            // Step 7.
            sys::com_init_sta();
            with_shell(|s| {
                s.start_pipe_server();
                if s.app.waiting_for_first_image() {
                    s.gpu_after_image = true;
                } else {
                    s.start_gpu();
                }
                // Starts `--script`, which waits for the first frame (see advance_test_run).
                s.flush();
            });
            // SAFETY: valid window.
            unsafe { DragAcceptFiles(hwnd, true) };
            true
        }
        WM_DROPFILES => {
            let files = dropped_files(HDROP(wparam.0 as *mut _));
            let shift = key_down(VK_SHIFT.0);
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
        if let Some(e) = effect {
            run_effect(hwnd, e);
        }
        LRESULT(0)
    } else {
        // SAFETY: default handling with the original arguments.
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }
}
