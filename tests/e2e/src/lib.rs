//! Helpers for the end-to-end tests in `tests/` (spec 08 §3.1): start `pettan.exe` under a
//! test-specific pipe name, talk MCP through `pettan-mcp.exe`, talk to the pipe directly as a
//! control client, and stop the app afterwards. Windows only (spec 07 §1).
#![cfg(windows)]

use serde_json::{json, Value};
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// A test that takes longer than this is stuck: the app is terminated so blocking reads end.
const WATCHDOG: Duration = Duration::from_secs(120);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

fn workspace() -> PathBuf {
    // tests/e2e → the workspace root.
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest.parent().and_then(Path::parent).unwrap().to_path_buf()
}

/// `PETTAN_BIN_DIR`, else `target/release` (spec 07 §5).
pub fn bin_dir() -> PathBuf {
    std::env::var_os("PETTAN_BIN_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace().join("target/release"))
}

pub fn exe(name: &str) -> PathBuf {
    let p = bin_dir().join(name);
    assert!(
        p.exists(),
        "{} がありません。cargo build --release -p pettan-app -p pettan-mcp を先に実行するか、PETTAN_BIN_DIR を設定してください",
        p.display()
    );
    p
}

/// A generated test image (spec 07 §5).
pub fn asset(name: &str) -> PathBuf {
    let p = workspace().join("target/assets").join(name);
    assert!(
        p.exists(),
        "{} がありません。cargo build --release -p pettan-headless の後に scripts/make-assets.ps1 を実行してください",
        p.display()
    );
    p
}

/// A pipe name of its own for each test (`PETTAN_PIPE`, spec 04 §1.1).
pub fn pipe_name(test: &str) -> String {
    format!("pettan-e2e-{}-{}", std::process::id(), test.replace('_', "-"))
}

pub fn tmpdir(test: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("pettan-e2e-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Terminates a process by id (spec 08 §3.1). Only pettan.exe found through our own pipe
/// is ever passed here.
pub fn terminate(pid: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
    // SAFETY: plain calls on a handle we open and close here.
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
            let _ = TerminateProcess(h, 1);
            let _ = CloseHandle(h);
        }
    }
}

fn server_pid(file: &File) -> u32 {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Pipes::GetNamedPipeServerProcessId;
    let mut pid = 0u32;
    // SAFETY: the handle is a live pipe handle owned by `file`.
    unsafe { GetNamedPipeServerProcessId(HANDLE(file.as_raw_handle()), &mut pid) }
        .expect("GetNamedPipeServerProcessId");
    pid
}

/// Terminates `pid` if the test is still running after [`WATCHDOG`].
struct Watchdog(Option<mpsc::Sender<()>>);

impl Watchdog {
    fn new(pid: u32) -> Watchdog {
        let (tx, rx) = mpsc::channel::<()>();
        std::thread::spawn(move || {
            if rx.recv_timeout(WATCHDOG) == Err(mpsc::RecvTimeoutError::Timeout) {
                eprintln!(
                    "e2e: {} 秒を超えたため pettan.exe を終了します",
                    WATCHDOG.as_secs()
                );
                terminate(pid);
            }
        });
        Watchdog(Some(tx))
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        if let Some(tx) = self.0.take() {
            let _ = tx.send(());
        }
    }
}

/// A raw pipe connection (synchronous handle: the tests read and write in turn).
pub struct PipeClient {
    writer: File,
    reader: BufReader<File>,
    pub pid: u32,
}

impl PipeClient {
    /// Connects, retrying while the pipe does not exist or is busy, and sends `hello`.
    /// Returns the client and the handshake reply.
    pub fn connect(name: &str, hello: &Value) -> (PipeClient, Value) {
        let path = format!(r"\\.\pipe\{name}");
        let deadline = Instant::now() + CONNECT_TIMEOUT;
        let file = loop {
            match std::fs::OpenOptions::new().read(true).write(true).open(&path) {
                Ok(f) => break f,
                // ERROR_FILE_NOT_FOUND (2) and ERROR_PIPE_BUSY (231): not ready yet.
                Err(e) if matches!(e.raw_os_error(), Some(2) | Some(231)) && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) => panic!("{path} に接続できません: {e}"),
            }
        };
        let pid = server_pid(&file);
        let reader = BufReader::new(file.try_clone().unwrap());
        let mut c = PipeClient {
            writer: file,
            reader,
            pid,
        };
        c.send(hello);
        let reply = c.read().expect("handshake reply");
        (c, reply)
    }

    pub fn send(&mut self, v: &Value) {
        let mut line = v.to_string().into_bytes();
        line.push(b'\n');
        self.writer.write_all(&line).unwrap();
    }

    /// The next line, or `None` when the server closed the connection.
    pub fn read(&mut self) -> Option<Value> {
        let mut line = String::new();
        if self.reader.read_line(&mut line).unwrap_or(0) == 0 {
            return None;
        }
        Some(serde_json::from_str(&line).unwrap_or_else(|e| panic!("{line:?}: {e}")))
    }
}

/// A control connection (spec 04 §5).
pub struct Control {
    pipe: PipeClient,
    next_id: u64,
    /// `state` notifications received while waiting for responses.
    pub states: Vec<Value>,
}

impl Control {
    pub fn connect(name: &str) -> Control {
        let (pipe, reply) =
            PipeClient::connect(name, &json!({"pettan": 1, "role": "control", "client": "e2e"}));
        assert_eq!(reply["ok"], true, "{reply}");
        Control {
            pipe,
            next_id: 0,
            states: Vec::new(),
        }
    }

    pub fn pid(&self) -> u32 {
        self.pipe.pid
    }

    /// Sends a request and returns its response, keeping notifications that arrive first.
    pub fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.pipe
            .send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let v = self.pipe.read().expect("pettan closed the control connection");
            if v["id"] == id {
                return v;
            }
            assert_eq!(v["method"], "state", "unexpected message {v}");
            self.states.push(v["params"].clone());
        }
    }

    pub fn execute(&mut self, command: Value) -> Value {
        self.request("execute", json!({"command": command}))
    }

    /// Waits for a `state` notification satisfying `pred` (the watchdog bounds the wait).
    pub fn wait_state(&mut self, pred: impl Fn(&Value) -> bool) -> Value {
        if let Some(s) = self.states.iter().find(|s| pred(s)) {
            return s.clone();
        }
        loop {
            let v = self.pipe.read().expect("pettan closed the control connection");
            assert_eq!(v["method"], "state", "unexpected message {v}");
            let s = v["params"].clone();
            self.states.push(s.clone());
            if pred(&s) {
                return s;
            }
        }
    }
}

/// A running pettan.exe on its own pipe; terminated on drop.
pub struct App {
    pub name: String,
    pub pid: u32,
    _watchdog: Watchdog,
}

impl App {
    /// Starts pettan.exe and waits until its pipe answers.
    pub fn start(test: &str) -> App {
        let name = pipe_name(test);
        let mut child = Command::new(exe("pettan.exe"))
            .env("PETTAN_PIPE", &name)
            .spawn()
            .expect("start pettan.exe");
        let app = App::attach(&name);
        assert_eq!(app.pid, child.id(), "another process answered on {name}");
        // The process is stopped through the pipe's pid; nothing waits on this handle.
        let _ = child.try_wait();
        app
    }

    /// Finds the pettan.exe serving `name` (also one started by the bridge).
    pub fn attach(name: &str) -> App {
        let c = Control::connect(name);
        App {
            name: name.to_string(),
            pid: c.pid(),
            _watchdog: Watchdog::new(c.pid()),
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        terminate(self.pid);
    }
}

/// `pettan-mcp.exe` as a child process speaking MCP over stdio.
pub struct Bridge {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl Bridge {
    /// Starts the bridge and completes `initialize`.
    pub fn start(name: &str) -> Bridge {
        let mut child = Command::new(exe("pettan-mcp.exe"))
            .env("PETTAN_PIPE", name)
            .env("PETTAN_EXE", exe("pettan.exe"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("start pettan-mcp.exe");
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut b = Bridge {
            child,
            stdin,
            stdout,
            next_id: 0,
        };
        let init = b.request(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "e2e", "version": "0"}}),
        );
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18", "{init}");
        b.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        b
    }

    fn send(&mut self, msg: &Value) {
        let s = self.stdin.as_mut().unwrap();
        writeln!(s, "{msg}").unwrap();
        s.flush().unwrap();
    }

    pub fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        let v: Value = serde_json::from_str(&line)
            .unwrap_or_else(|e| panic!("pettan-mcp からの応答が不正です {line:?}: {e}"));
        assert_eq!(v["id"], id, "{v}");
        v
    }

    /// Calls a tool and returns its result object.
    pub fn tool(&mut self, name: &str, args: Value) -> Value {
        let v = self.request("tools/call", json!({"name": name, "arguments": args}));
        v["result"].clone()
    }

    /// Calls a tool that must succeed and returns its `structuredContent`.
    pub fn ok(&mut self, name: &str, args: Value) -> Value {
        let r = self.tool(name, args.clone());
        assert_eq!(r["isError"], false, "{name} {args}: {r}");
        r["structuredContent"].clone()
    }

    /// Calls a tool that must fail and returns the error code.
    pub fn err(&mut self, name: &str, args: Value) -> String {
        let r = self.tool(name, args.clone());
        assert_eq!(r["isError"], true, "{name} {args}: {r}");
        r["structuredContent"]["error"]["code"]
            .as_str()
            .unwrap()
            .to_string()
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        // stdin EOF ends the bridge (spec 04 §2 step 5).
        drop(self.stdin.take());
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
    }
}

/// Waits up to `timeout` for `f` to return `Some`.
pub fn eventually<T>(timeout: Duration, mut f: impl FnMut() -> Option<T>) -> Option<T> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(v) = f() {
            return Some(v);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
