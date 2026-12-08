//! pettan.exe: the startup sequence of spec 05 §2. Nothing else may run before the first
//! frame; steps 3–8 continue in `win::window::run`.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    use pettan_app::win::{sys, window};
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
    match sys::acquire_instance(&instance::mutex_name(&name)) {
        Ok(sys::Instance::Primary(_handle)) => {
            // Steps 3–8.
            let code = match window::run(args) {
                Ok(code) => code,
                Err(e) => {
                    sys::error_box(&format!("pettan を起動できませんでした: {}", e.message()));
                    1
                }
            };
            std::process::exit(code);
        }
        Ok(sys::Instance::Secondary) => {
            // Spec 05 §2.2. Forwarding the files over the pipe comes with T4-4; for now
            // bring the running window forward.
            sys::activate_window_of_class(window::CLASS_NAME);
            std::process::exit(0);
        }
        Err(e) => {
            sys::error_box(&format!("pettan を起動できませんでした: {}", e.message()));
            std::process::exit(1);
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("pettan {}: Windows only", pettan_core::VERSION);
    std::process::exit(1);
}
