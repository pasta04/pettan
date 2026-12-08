//! Win32 side of the bridge: connect (launching pettan.exe if needed), verify the owner,
//! handshake, then relay lines in both directions (spec 04 §2).

use std::ffi::c_void;
use std::io::{self, BufReader, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::core::{HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING,
    ERROR_PIPE_BUSY, ERROR_PIPE_NOT_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE,
};
use windows::Win32::Security::{EqualSid, GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, OPEN_EXISTING,
};
use windows::Win32::System::Pipes::{GetNamedPipeServerProcessId, WaitNamedPipeW};
use windows::Win32::System::Threading::{
    CreateEventW, CreateProcessW, GetCurrentProcess, OpenProcess, OpenProcessToken,
    CREATE_BREAKAWAY_FROM_JOB, DETACHED_PROCESS, PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
    STARTUPINFOW,
};
use windows::Win32::System::WindowsProgramming::GetUserNameW;
use windows::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};

use crate::deferred::{initialize_ok, Deferred, Step, INITIALIZED};
use crate::name::{pipe_name, pipe_path};
use crate::relay::{handshake_ok, pump, read_line, HANDSHAKE};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const RETRY_INTERVAL: Duration = Duration::from_millis(100);

pub fn run() -> i32 {
    let mut stdin = io::stdin().lock();
    let mut deferred = Deferred::new();
    let mut line = Vec::new();

    // Answer the client ourselves until a tool is called (spec 04 §2 step 1, issue #21).
    let pipe = loop {
        match read_line(&mut stdin, &mut line) {
            Ok(true) => {}
            // The client went away without calling a tool: pettan was never needed.
            Ok(false) => return 0,
            Err(e) => {
                eprintln!("pettan-mcp: 標準入力を読めませんでした: {e}");
                return 1;
            }
        }
        let reply = match deferred.on_line(&line) {
            Step::Nothing => continue,
            Step::Reply(r) => r,
            Step::Connect => match connect().and_then(|p| replay(&p, &deferred).map(|()| p)) {
                Ok(p) => break p,
                Err(msg) => {
                    eprintln!("pettan-mcp: {msg}");
                    deferred.unreachable(&line, &msg)
                }
            },
        };
        let mut out = io::stdout().lock();
        if writeln!(out, "{reply}").and_then(|()| out.flush()).is_err() {
            return 0;
        }
    };
    let pipe = Arc::new(pipe);
    // The call that needed pettan.
    if let Err(e) = (&*pipe).write_all(&line) {
        eprintln!("pettan-mcp: パイプへの書き込みに失敗しました: {e}");
        return 1;
    }

    // Pipe -> stdout. A broken pipe means pettan.exe went away: exit 0 (spec 04 §2 step 6).
    let reader = Arc::clone(&pipe);
    std::thread::spawn(move || {
        let out = io::stdout().lock();
        if let Err(e) = pump(BufReader::with_capacity(64 * 1024, &*reader), out) {
            eprintln!("pettan-mcp: パイプからの読み込みに失敗しました: {e}");
            std::process::exit(1);
        }
        std::process::exit(0);
    });

    // stdin -> pipe on the main thread. stdin EOF means the MCP client is done.
    match pump(&mut stdin, &*pipe) {
        Ok(()) => 0,
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => 0,
        Err(e) => {
            eprintln!("pettan-mcp: パイプへの書き込みに失敗しました: {e}");
            1
        }
    }
    // Dropping `pipe` with the process closes the handle.
}

/// Brings a new MCP connection to where the client is (spec 04 §2 step 5): its `initialize`
/// (the answer is dropped; the client already has one) and `notifications/initialized`.
fn replay(pipe: &Pipe, deferred: &Deferred) -> Result<(), String> {
    let Some(init) = deferred.replay() else {
        return Err("initialize の前にツールが呼ばれました".into());
    };
    let mut w = pipe;
    w.write_all(init.as_bytes())
        .and_then(|()| w.write_all(b"\n"))
        .map_err(|e| format!("initialize を送れませんでした: {e}"))?;
    let mut reader = BufReader::new(pipe);
    let mut reply = Vec::new();
    match read_line(&mut reader, &mut reply) {
        Ok(true) if initialize_ok(&reply) => {}
        Ok(true) => {
            return Err(format!(
                "pettan が initialize を受け付けませんでした: {}",
                String::from_utf8_lossy(&reply).trim_end()
            ))
        }
        Ok(false) => return Err("pettan が initialize の途中で接続を切りました".into()),
        Err(e) => return Err(format!("initialize の応答を読めませんでした: {e}")),
    }
    // As with the handshake: nothing more comes until asked, so no data is lost.
    debug_assert!(reader.buffer().is_empty());
    drop(reader);
    w.write_all(INITIALIZED.as_bytes())
        .and_then(|()| w.write_all(b"\n"))
        .map_err(|e| format!("initialized の通知を送れませんでした: {e}"))
}

fn connect() -> Result<Pipe, String> {
    let name = pipe_name(&user_name()?, std::env::var("PETTAN_PIPE").ok().as_deref());
    let path = wide(&pipe_path(&name));
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    let mut launched = false;
    let pipe = loop {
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
            Ok(h) => break Pipe::new(h)?,
            Err(e) if e.code() == ERROR_FILE_NOT_FOUND.to_hresult() => {
                if !launched {
                    launch_app()?;
                    launched = true;
                }
            }
            Err(e) if e.code() == ERROR_PIPE_BUSY.to_hresult() => {
                // SAFETY: as above. The result only says whether to retry now; the loop retries anyway.
                let _ = unsafe { WaitNamedPipeW(PCWSTR(path.as_ptr()), 1000) };
                continue;
            }
            Err(e) => return Err(format!("pettan に接続できません ({}): {e}", pipe_path(&name))),
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "pettan が 10 秒以内に応答しませんでした ({})。pettan.exe を起動できるか確かめてください。",
                pipe_path(&name)
            ));
        }
        std::thread::sleep(RETRY_INTERVAL);
    };

    check_owner(pipe.handle)?;

    (&pipe)
        .write_all(HANDSHAKE)
        .map_err(|e| format!("ハンドシェイクを送れませんでした: {e}"))?;
    let mut reader = BufReader::new(&pipe);
    let mut line = Vec::new();
    match read_line(&mut reader, &mut line) {
        Ok(true) if handshake_ok(&line) => {}
        Ok(true) => {
            return Err(format!(
                "pettan が接続を断りました: {}",
                String::from_utf8_lossy(&line).trim_end()
            ))
        }
        Ok(false) => return Err("pettan がハンドシェイクの途中で接続を切りました".into()),
        Err(e) => return Err(format!("ハンドシェイクの応答を読めませんでした: {e}")),
    }
    // The BufReader may only have read the handshake reply: the server sends nothing more
    // until asked, so dropping it loses no data.
    debug_assert!(reader.buffer().is_empty());
    drop(reader);
    Ok(pipe)
}

fn user_name() -> Result<String, String> {
    let mut buf = [0u16; 257];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` holds `len` u16s.
    unsafe { GetUserNameW(Some(PWSTR(buf.as_mut_ptr())), &mut len) }
        .map_err(|e| format!("ユーザー名を取得できません: {e}"))?;
    // `len` includes the terminating NUL.
    Ok(String::from_utf16_lossy(&buf[..len.saturating_sub(1) as usize]))
}

fn app_path() -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os("PETTAN_EXE") {
        return Ok(PathBuf::from(p));
    }
    let exe = std::env::current_exe().map_err(|e| format!("自分の場所が分かりません: {e}"))?;
    Ok(exe.with_file_name("pettan.exe"))
}

/// Starts pettan.exe detached, without inheriting our stdio handles (spec 04 §2).
fn launch_app() -> Result<(), String> {
    let exe = app_path()?;
    let exe_w: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut cmdline = wide(&format!("\"{}\"", exe.display()));
    let si = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut pi = PROCESS_INFORMATION::default();
    let mut flags = DETACHED_PROCESS | CREATE_BREAKAWAY_FROM_JOB;
    loop {
        // SAFETY: all pointers refer to live locals; the environment (and PETTAN_PIPE) is inherited.
        let res = unsafe {
            CreateProcessW(
                PCWSTR(exe_w.as_ptr()),
                Some(PWSTR(cmdline.as_mut_ptr())),
                None,
                None,
                false,
                flags,
                None,
                PCWSTR::null(),
                &si,
                &mut pi,
            )
        };
        match res {
            Ok(()) => break,
            // Not allowed to break away from the client's job: start inside it instead.
            Err(e)
                if e.code() == ERROR_ACCESS_DENIED.to_hresult()
                    && flags.contains(CREATE_BREAKAWAY_FROM_JOB) =>
            {
                flags = DETACHED_PROCESS;
            }
            Err(e) => return Err(format!("{} を起動できません: {e}", exe.display())),
        }
    }
    // SAFETY: handles returned by CreateProcessW are ours to close.
    unsafe {
        let _ = CloseHandle(pi.hThread);
        let _ = CloseHandle(pi.hProcess);
    }
    Ok(())
}

/// Refuses a server run by another user (spec 04 §1.1: pipe-squatting defence).
fn check_owner(pipe: HANDLE) -> Result<(), String> {
    let mut pid = 0u32;
    // SAFETY: `pipe` is a live pipe handle; `pid` is a valid out pointer.
    unsafe { GetNamedPipeServerProcessId(pipe, &mut pid) }
        .map_err(|e| format!("pettan のプロセスを確認できません: {e}"))?;
    // SAFETY: OpenProcess returns an owned handle closed by `Owned`.
    let process = Owned(
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
            .map_err(|e| format!("pettan のプロセスを確認できません: {e}"))?,
    );
    let theirs = token_user(process.0)?;
    // SAFETY: the current-process pseudo handle needs no closing.
    let ours = token_user(unsafe { GetCurrentProcess() })?;
    let user = |buf: &Vec<u64>| buf.as_ptr().cast::<TOKEN_USER>();
    // SAFETY: both buffers hold a TOKEN_USER filled by GetTokenInformation, which keeps its SID inside the buffer.
    let same = unsafe { EqualSid((*user(&theirs)).User.Sid, (*user(&ours)).User.Sid) }.is_ok();
    if same {
        Ok(())
    } else {
        Err("パイプの相手が別のユーザーのプロセスです。接続を中止しました。".into())
    }
}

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

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: we own the handle.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Overlapped pipe handle. One thread reads and another writes at the same time, which a
/// synchronous handle would serialize (spec 04 §1.2), so each direction has its own event.
struct Pipe {
    handle: HANDLE,
    read_event: Owned,
    write_event: Owned,
}

// SAFETY: the handle may be used from any thread; reads happen only on one thread and writes
// only on another, so each event is used by a single thread at a time.
unsafe impl Send for Pipe {}
// SAFETY: see above.
unsafe impl Sync for Pipe {}

impl Pipe {
    fn new(handle: HANDLE) -> Result<Self, String> {
        let handle_guard = Owned(handle);
        let event = || {
            // SAFETY: manual-reset, unnamed event; closed by `Owned`.
            unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
                .map(Owned)
                .map_err(|e| format!("イベントを作れません: {e}"))
        };
        let read_event = event()?;
        let write_event = event()?;
        std::mem::forget(handle_guard);
        Ok(Pipe {
            handle,
            read_event,
            write_event,
        })
    }

    /// Runs one overlapped operation and waits for it. `Ok(0)` when the pipe is closed.
    fn overlapped(
        &self,
        event: HANDLE,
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
        // SAFETY: `ov` stays alive until the operation completes (bWait = true).
        match unsafe { GetOverlappedResult(self.handle, &ov, &mut n, true) } {
            Ok(()) => Ok(n as usize),
            Err(e) => closed_or(e),
        }
    }
}

fn closed_or(e: windows::core::Error) -> io::Result<usize> {
    let closed: [HRESULT; 2] = [
        ERROR_BROKEN_PIPE.to_hresult(),
        ERROR_PIPE_NOT_CONNECTED.to_hresult(),
    ];
    if closed.contains(&e.code()) {
        Ok(0)
    } else {
        Err(io::Error::from_raw_os_error(e.code().0 & 0xFFFF))
    }
}

impl Read for &Pipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let len = buf.len().min(u32::MAX as usize);
        // SAFETY: `buf` outlives the operation, which `overlapped` waits for.
        self.overlapped(self.read_event.0, |ov| unsafe {
            ReadFile(self.handle, Some(&mut buf[..len]), None, Some(ov))
        })
    }
}

impl Write for &Pipe {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let len = buf.len().min(u32::MAX as usize);
        // SAFETY: `buf` outlives the operation, which `overlapped` waits for.
        let n = self.overlapped(self.write_event.0, |ov| unsafe {
            WriteFile(self.handle, Some(&buf[..len]), None, Some(ov))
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

impl Drop for Pipe {
    fn drop(&mut self) {
        // SAFETY: we own the pipe handle.
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}
