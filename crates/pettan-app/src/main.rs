//! pettan.exe: the startup sequence of spec 05 §2. Nothing else may run before the first
//! frame; steps 3–8 continue in `win::window::run`.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    use pettan_app::win::{pipe, sys, window};
    use pettan_app::{args, instance};

    // Step 1: command line.
    let cwd = std::env::current_dir().unwrap_or_default();
    let args = match args::parse(std::env::args_os().skip(1), &cwd) {
        Ok(a) => a,
        Err(e) => {
            sys::error_box(&format!("コマンドラインが正しくありません: {e}"));
            std::process::exit(2);
        }
    };
    if let Some(script) = &args.script {
        // `--script` and `--ui-snapshot` arrive with T4-3 (spec 05 §12). Fail fast, without a
        // dialog, so a test run never hangs.
        let mut err = script.clone().into_os_string();
        err.push(".err");
        let _ = std::fs::write(err, "--script はまだ実装されていません(T4-3)\n");
        std::process::exit(2);
    }
    if args.ui_snapshot.is_some() {
        std::process::exit(2);
    }

    // Step 2: single instance (spec 04 §1.1, 05 §12).
    let env_pipe = std::env::var("PETTAN_PIPE").ok();
    let test_pid = args.is_test_run().then(std::process::id);
    let name = instance::instance_name(&sys::user_name(), env_pipe.as_deref(), test_pid);
    let instance = match sys::acquire_instance(&instance::mutex_name(&name)) {
        // The first pipe instance is made here, before the window: if another logon session
        // of this user already serves the name, this process is a second instance too
        // (spec 04 §1.1, 05 §2 step 2).
        Ok(sys::Instance::Primary(handle)) => match pipe::Listener::create(&name) {
            Ok(listener) => Some((handle, Some(listener))),
            Err(pipe::CreateError::Exists) => None,
            // IPC is unavailable, but the editor itself still works.
            Err(pipe::CreateError::Failed(_)) => Some((handle, None)),
        },
        Ok(sys::Instance::Secondary) => None,
        Err(e) => {
            sys::error_box(&format!("pettan を起動できませんでした: {}", e.message()));
            std::process::exit(1);
        }
    };
    match instance {
        Some((_mutex, listener)) => {
            // Steps 3–8.
            let code = match window::run(args, listener) {
                Ok(code) => code,
                Err(e) => {
                    sys::error_box(&format!("pettan を起動できませんでした: {}", e.message()));
                    1
                }
            };
            std::process::exit(code);
        }
        None => {
            // Spec 05 §2.2: hand the files to the running instance; no window, no D2D.
            let paths: Vec<String> = args
                .files
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            match pipe::forward_open(&name, &paths) {
                Ok(()) => std::process::exit(0),
                Err(message) => {
                    sys::error_box(&message);
                    std::process::exit(1);
                }
            }
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("pettan {}: Windows only", pettan_core::VERSION);
    std::process::exit(1);
}
