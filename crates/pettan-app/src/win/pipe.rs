//! The named-pipe server of pettan.exe and the client used by a second instance (spec 04 §1,
//! 05 §2.2, §10). Only the Win32 plumbing lives here; framing, handshake and the role logic
//! are in `crate::ipc`.

use crate::instance;
use crate::ipc::{self, framing::LineReader, handshake, ConnId, Connection, UiPort};
use std::collections::HashMap;
use std::ffi::c_void;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::core::{HRESULT, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND,
    ERROR_IO_PENDING, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, GENERIC_READ,
    GENERIC_WRITE, HANDLE, HLOCAL, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    EqualSid, GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
    TOKEN_USER,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_FIRST_PIPE_INSTANCE,
    FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeServerProcessId, WaitNamedPipeW,
    PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, OpenProcess, OpenProcessToken, ResetEvent, SetEvent,
    WaitForMultipleObjects, INFINITE, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED};
use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

/// In and out buffer size of each instance (spec 04 §1.1).
const BUFFER: u32 = 64 * 1024;
/// Spec 05 §2.2 step 1: the primary may not have created the pipe yet.
const SECONDARY_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const SECONDARY_RETRY: Duration = Duration::from_millis(50);
/// How long a second instance waits for the reply to its `open` request.
const SECONDARY_REPLY_TIMEOUT: Duration = Duration::from_secs(5);

/// A handle closed on drop.
struct Owned(HANDLE);

// SAFETY: kernel handles may be used and closed from any thread.
unsafe impl Send for Owned {}
// SAFETY: see above; the wrapper itself has no interior state.
unsafe impl Sync for Owned {}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: we own the handle and nothing uses it after this.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn event() -> io::Result<Owned> {
    // SAFETY: manual-reset, unnamed, initially unset event; closed by `Owned`.
    unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
        .map(Owned)
        .map_err(win_io)
}

fn win_io(e: windows::core::Error) -> io::Error {
    io::Error::from_raw_os_error(e.code().0 & 0xFFFF)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// An overlapped pipe handle, used by one reading and one writing thread at the same time
/// (spec 04 §1.2): each direction has its own event and OVERLAPPED.
pub struct Pipe {
    handle: Owned,
    read_event: Owned,
    write_event: Owned,
    /// Milliseconds a read may wait; 0 = no limit (the handshake timeout, spec 04 §1.4).
    read_timeout_ms: AtomicU32,
}

impl Pipe {
    fn new(handle: HANDLE) -> io::Result<Pipe> {
        let handle = Owned(handle);
        Ok(Pipe {
            handle,
            read_event: event()?,
            write_event: event()?,
            read_timeout_ms: AtomicU32::new(0),
        })
    }

    fn raw(&self) -> HANDLE {
        self.handle.0
    }

    fn set_read_timeout(&self, t: Option<Duration>) {
        let ms = t.map_or(0, |t| (t.as_millis() as u32).max(1));
        self.read_timeout_ms.store(ms, Ordering::Relaxed);
    }

    /// Forces the client off (it sees the end of the stream); pending reads and writes fail.
    fn disconnect(&self) {
        // SAFETY: valid pipe handle; safe to call while other threads have I/O pending.
        unsafe {
            let _ = DisconnectNamedPipe(self.raw());
        }
    }

    /// Runs one overlapped operation and waits for it. `Ok(0)` when the pipe is closed.
    fn overlapped(
        &self,
        event: HANDLE,
        timeout_ms: u32,
        start: impl FnOnce(*mut OVERLAPPED) -> windows::core::Result<()>,
    ) -> io::Result<usize> {
        let mut ov = OVERLAPPED {
            hEvent: event,
            ..Default::default()
        };
        if let Err(e) = start(&mut ov) {
            if e.code() != ERROR_IO_PENDING.to_hresult() {
                return closed_or(e);
            }
        }
        let mut n = 0u32;
        if timeout_ms != 0 {
            // SAFETY: `ov` lives until the operation is complete: on timeout it is cancelled
            // and waited for below.
            match unsafe { GetOverlappedResultEx(self.raw(), &ov, &mut n, timeout_ms, false) } {
                Ok(()) => return Ok(n as usize),
                Err(e) if e.code() == WAIT_TIMEOUT_HRESULT => {
                    // SAFETY: as above.
                    unsafe {
                        let _ = CancelIoEx(self.raw(), Some(&ov));
                        let _ = GetOverlappedResult(self.raw(), &ov, &mut n, true);
                    }
                    return Err(io::Error::from(io::ErrorKind::TimedOut));
                }
                Err(e) => return closed_or(e),
            }
        }
        // SAFETY: `ov` stays alive until the operation completes (bWait = true).
        match unsafe { GetOverlappedResult(self.raw(), &ov, &mut n, true) } {
            Ok(()) => Ok(n as usize),
            Err(e) => closed_or(e),
        }
    }
}

const WAIT_TIMEOUT_HRESULT: HRESULT = HRESULT((0x8007_0000u32 | WAIT_TIMEOUT.0) as i32);

fn closed_or(e: windows::core::Error) -> io::Result<usize> {
    let closed: [HRESULT; 2] = [
        ERROR_BROKEN_PIPE.to_hresult(),
        ERROR_PIPE_NOT_CONNECTED.to_hresult(),
    ];
    if closed.contains(&e.code()) {
        Ok(0)
    } else {
        Err(win_io(e))
    }
}

impl Read for &Pipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let len = buf.len().min(u32::MAX as usize);
        let timeout = self.read_timeout_ms.load(Ordering::Relaxed);
        // SAFETY: `buf` outlives the operation, which `overlapped` waits for.
        self.overlapped(self.read_event.0, timeout, |ov| unsafe {
            ReadFile(self.raw(), Some(&mut buf[..len]), None, Some(ov))
        })
    }
}

impl Write for &Pipe {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let len = buf.len().min(u32::MAX as usize);
        // SAFETY: `buf` outlives the operation, which `overlapped` waits for.
        let n = self.overlapped(self.write_event.0, 0, |ov| unsafe {
            WriteFile(self.raw(), Some(&buf[..len]), None, Some(ov))
        })?;
        if n == 0 && len > 0 {
            return Err(io::Error::from(io::ErrorKind::BrokenPipe));
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// ---- security (spec 04 §1.1) ----

/// TOKEN_USER of a process, in a u64 buffer so the struct is suitably aligned.
fn token_user(process: HANDLE) -> Result<Vec<u64>, String> {
    let err = |e: windows::core::Error| format!("プロセスの所有者を確認できません: {e}");
    let mut token = HANDLE::default();
    // SAFETY: `token` is a valid out pointer; it is closed by `Owned`.
    unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) }.map_err(err)?;
    let token = Owned(token);
    let mut len = 0u32;
    // SAFETY: size query with no buffer; it fails with ERROR_INSUFFICIENT_BUFFER and sets `len`.
    let _ = unsafe { GetTokenInformation(token.0, TokenUser, None, 0, &mut len) };
    let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
    // SAFETY: `buf` has at least `len` bytes.
    unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            Some(buf.as_mut_ptr().cast::<c_void>()),
            len,
            &mut len,
        )
    }
    .map_err(err)?;
    Ok(buf)
}

fn sid_of(buf: &[u64]) -> windows::Win32::Security::PSID {
    // SAFETY: `buf` holds a TOKEN_USER filled by GetTokenInformation; its SID lives inside it.
    unsafe { (*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid }
}

/// A security descriptor allocated by the system, freed with `LocalFree`.
struct SecurityDescriptor(PSECURITY_DESCRIPTOR);

impl Drop for SecurityDescriptor {
    fn drop(&mut self) {
        // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
        unsafe {
            LocalFree(Some(HLOCAL(self.0 .0)));
        }
    }
}

/// `D:P(A;;GRGW;;;{SID})` for the current user: nobody else may open the pipe.
fn current_user_only() -> Result<SecurityDescriptor, String> {
    // SAFETY: the pseudo handle needs no closing.
    let user = token_user(unsafe { GetCurrentProcess() })?;
    let mut s = PWSTR::null();
    // SAFETY: valid SID; the returned string is freed with LocalFree right after copying.
    let sid = unsafe {
        ConvertSidToStringSidW(sid_of(&user), &mut s)
            .map_err(|e| format!("ユーザーの SID を取得できません: {e}"))?;
        let text = s.to_string().unwrap_or_default();
        LocalFree(Some(HLOCAL(s.0.cast())));
        text
    };
    let sddl = HSTRING::from(format!("D:P(A;;GRGW;;;{sid})"));
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: valid string and out pointer; freed by `SecurityDescriptor`.
    unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(&sddl, SDDL_REVISION_1, &mut sd, None) }
        .map_err(|e| format!("パイプのアクセス制御を作れません: {e}"))?;
    Ok(SecurityDescriptor(sd))
}

/// Refuses a server run by another user (spec 04 §1.1: pipe-squatting defence). Returns the
/// server's process id.
fn check_owner(pipe: &Pipe) -> Result<u32, String> {
    let mut pid = 0u32;
    // SAFETY: live pipe handle and valid out pointer.
    unsafe { GetNamedPipeServerProcessId(pipe.raw(), &mut pid) }
        .map_err(|e| format!("pettan のプロセスを確認できません: {e}"))?;
    // SAFETY: OpenProcess returns an owned handle closed by `Owned`.
    let process = Owned(
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
            .map_err(|e| format!("pettan のプロセスを確認できません: {e}"))?,
    );
    let theirs = token_user(process.0)?;
    // SAFETY: the pseudo handle needs no closing.
    let ours = token_user(unsafe { GetCurrentProcess() })?;
    // SAFETY: both SIDs point into live TOKEN_USER buffers.
    if unsafe { EqualSid(sid_of(&theirs), sid_of(&ours)) }.is_ok() {
        Ok(pid)
    } else {
        Err("パイプの相手が別のユーザーのプロセスです。接続を中止しました。".into())
    }
}

// ---- server ----

/// The first pipe instance, created at startup right after the mutex (spec 05 §2 step 2)
/// and served from the first frame on (step 7).
pub struct Listener {
    path: Vec<u16>,
    sd: SecurityDescriptor,
    first: Owned,
}

// SAFETY: the security descriptor is immutable after creation and only read by the accept
// thread, which owns the listener after `Server::start`.
unsafe impl Send for Listener {}

pub enum CreateError {
    /// The pipe exists already (spec 04 §1.1): behave as a second instance (05 §2.2).
    Exists,
    Failed(String),
}

impl Listener {
    pub fn create(name: &str) -> Result<Listener, CreateError> {
        let sd = current_user_only().map_err(CreateError::Failed)?;
        let path = wide(&instance::pipe_path(name));
        match create_instance(&path, &sd, true) {
            Ok(first) => Ok(Listener { path, sd, first }),
            Err(e) if e.code() == ERROR_ACCESS_DENIED.to_hresult() => Err(CreateError::Exists),
            Err(e) => Err(CreateError::Failed(format!(
                "パイプを作れません ({}): {e}",
                instance::pipe_path(name)
            ))),
        }
    }
}

fn create_instance(path: &[u16], sd: &SecurityDescriptor, first: bool) -> windows::core::Result<Owned> {
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0 .0,
        bInheritHandle: false.into(),
    };
    let mut mode: FILE_FLAGS_AND_ATTRIBUTES = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
    if first {
        mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    // SAFETY: `path` is NUL-terminated; `sa` and the descriptor outlive the call.
    let h = unsafe {
        CreateNamedPipeW(
            PCWSTR(path.as_ptr()),
            mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            BUFFER,
            BUFFER,
            0,
            Some(&sa),
        )
    };
    if h.is_invalid() {
        // SAFETY: read right after the failing call on this thread.
        return Err(unsafe { GetLastError() }.to_hresult().into());
    }
    Ok(Owned(h))
}

struct Shared {
    stop: Owned,
    conns: Mutex<HashMap<ConnId, Weak<Pipe>>>,
    next_id: AtomicU64,
    ui: UiPort,
}

/// The running server: the accept thread and the live connections (spec 04 §1.5).
pub struct Server {
    shared: Arc<Shared>,
    accept: Option<JoinHandle<()>>,
}

impl Server {
    pub fn start(listener: Listener, ui: UiPort) -> io::Result<Server> {
        let shared = Arc::new(Shared {
            stop: event()?,
            conns: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            ui,
        });
        let s = Arc::clone(&shared);
        let accept = std::thread::Builder::new()
            .name("pettan-pipe-accept".into())
            .spawn(move || accept_loop(s, listener))?;
        Ok(Server {
            shared,
            accept: Some(accept),
        })
    }

    /// Closes every connection so clients see the end of the stream, and stops accepting
    /// (spec 04 §1.5, at exit).
    pub fn shutdown(&mut self) {
        // SAFETY: valid event handle.
        unsafe {
            let _ = SetEvent(self.shared.stop.0);
        }
        if let Some(t) = self.accept.take() {
            let _ = t.join();
        }
        let conns: Vec<Arc<Pipe>> = lock(&self.shared.conns)
            .values()
            .filter_map(Weak::upgrade)
            .collect();
        for p in conns {
            p.disconnect();
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    // A connection thread cannot panic while holding the lock (panic = abort), but be safe.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Waits for a client on `pipe`. `Ok(false)` when the server is stopping.
fn wait_connect(pipe: &Owned, connected: &Owned, stop: &Owned) -> windows::core::Result<bool> {
    let mut ov = OVERLAPPED {
        hEvent: connected.0,
        ..Default::default()
    };
    // SAFETY: `ov` outlives the operation: it completes or is cancelled and waited for
    // before this function returns.
    unsafe {
        // The event is reused for every instance; start each wait from "not signalled".
        let _ = ResetEvent(connected.0);
        match ConnectNamedPipe(pipe.0, Some(&mut ov)) {
            Ok(()) => return Ok(true),
            Err(e) if e.code() == ERROR_PIPE_CONNECTED.to_hresult() => return Ok(true),
            Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {}
            Err(e) => return Err(e),
        }
        let w = WaitForMultipleObjects(&[connected.0, stop.0], false, INFINITE);
        let mut n = 0u32;
        if w != WAIT_OBJECT_0 {
            let _ = CancelIoEx(pipe.0, Some(&ov));
            let _ = GetOverlappedResult(pipe.0, &ov, &mut n, true);
            return Ok(false);
        }
        GetOverlappedResult(pipe.0, &ov, &mut n, false).map(|()| true)
    }
}

fn accept_loop(shared: Arc<Shared>, listener: Listener) {
    let Listener { path, sd, first } = listener;
    let Ok(connected) = event() else { return };
    let mut next = Some(first);
    loop {
        let pipe = match next.take() {
            Some(p) => p,
            None => match create_instance(&path, &sd, false) {
                Ok(p) => p,
                Err(_) => {
                    // Out of resources: try again a little later rather than give up on IPC.
                    // SAFETY: valid event handle.
                    if unsafe { windows::Win32::System::Threading::WaitForSingleObject(shared.stop.0, 1000) }
                        == WAIT_OBJECT_0
                    {
                        return;
                    }
                    continue;
                }
            },
        };
        match wait_connect(&pipe, &connected, &shared.stop) {
            Ok(true) => spawn_connection(&shared, pipe),
            Ok(false) => return,
            // The client gave up between connecting and our accept: drop this instance.
            Err(_) => {}
        }
    }
}

fn spawn_connection(shared: &Arc<Shared>, handle: Owned) {
    let raw = handle.0;
    std::mem::forget(handle);
    let pipe = match Pipe::new(raw) {
        Ok(p) => Arc::new(p),
        Err(_) => return,
    };
    let id = shared.next_id.fetch_add(1, Ordering::Relaxed);
    lock(&shared.conns).insert(id, Arc::downgrade(&pipe));
    let (out, lines) = mpsc::channel::<String>();

    let writer = Arc::clone(&pipe);
    let spawned = std::thread::Builder::new()
        .name(format!("pettan-pipe-write-{id}"))
        .spawn(move || {
            // Ends when every sender (the reader and pending replies) is gone, or the client
            // stops reading. Dropping `writer` then lets the handle close.
            let _ = ipc::framing::write_lines(lines, &*writer);
        });
    if spawned.is_err() {
        lock(&shared.conns).remove(&id);
        return;
    }
    let s = Arc::clone(shared);
    let _ = std::thread::Builder::new()
        .name(format!("pettan-pipe-read-{id}"))
        .spawn(move || {
            pipe.set_read_timeout(Some(ipc::HANDSHAKE_TIMEOUT));
            let conn = Connection {
                id,
                ui: Arc::clone(&s.ui),
                out,
            };
            let _ = ipc::serve(&*pipe, &conn, || pipe.set_read_timeout(None));
            lock(&s.conns).remove(&id);
        });
}

// ---- second instance (spec 05 §2.2) ----

/// Hands `paths` to the running instance and asks it to come to the front. Returns a message
/// for the user on failure.
pub fn forward_open(name: &str, paths: &[String]) -> Result<(), String> {
    let path_text = instance::pipe_path(name);
    let path = wide(&path_text);
    let deadline = Instant::now() + SECONDARY_CONNECT_TIMEOUT;
    let handle = loop {
        // SAFETY: `path` is NUL-terminated and outlives the call.
        let res = unsafe {
            CreateFileW(
                PCWSTR(path.as_ptr()),
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                None,
            )
        };
        match res {
            Ok(h) => break h,
            Err(e) if e.code() == ERROR_PIPE_BUSY.to_hresult() => {
                // SAFETY: as above.
                let _ = unsafe { WaitNamedPipeW(PCWSTR(path.as_ptr()), 1000) };
            }
            Err(e) if e.code() == ERROR_FILE_NOT_FOUND.to_hresult() => {
                std::thread::sleep(SECONDARY_RETRY);
            }
            Err(e) => return Err(format!("起動中の pettan に接続できません ({path_text}): {e}")),
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "起動中の pettan が応答しません ({path_text})。pettan を終了してから、もう一度開いてください。"
            ));
        }
    };
    let pipe = Pipe::new(handle).map_err(|e| format!("パイプを使えません: {e}"))?;
    let pid = check_owner(&pipe)?;
    // Windows only lets a process take the foreground when allowed by the current one.
    // SAFETY: plain call; failure only means the window may stay behind.
    let _ = unsafe { AllowSetForegroundWindow(pid) };
    let mut line = handshake::open_request(paths).into_bytes();
    line.push(b'\n');
    (&pipe)
        .write_all(&line)
        .map_err(|e| format!("pettan にファイルを渡せませんでした: {e}"))?;
    pipe.set_read_timeout(Some(SECONDARY_REPLY_TIMEOUT));
    match LineReader::new(&pipe).next_line() {
        Ok(Some(reply)) if handshake::reply_ok(&reply) => Ok(()),
        Ok(Some(reply)) => Err(format!(
            "pettan がファイルを受け付けませんでした: {}",
            String::from_utf8_lossy(&reply)
        )),
        Ok(None) => Err("pettan が応答の前に接続を切りました".into()),
        Err(e) => Err(format!("pettan の応答を読めませんでした: {e}")),
    }
}
