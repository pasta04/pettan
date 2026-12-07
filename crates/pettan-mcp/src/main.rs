//! stdio <-> named pipe bridge (spec 04 §2). Filled in by task T4-4.

fn main() {
    if cfg!(windows) {
        eprintln!("pettan-mcp: not implemented yet");
    } else {
        eprintln!("pettan-mcp: Windows only");
    }
    std::process::exit(1);
}
