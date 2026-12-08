//! Headless MCP server over stdio (spec 07 §4): `Session` + `McpConnection` + `ImageCrateCodec`,
//! single-threaded. Also generates test images with `--make-asset` (spec 07 §5).
//!
//! stdout carries only MCP messages; diagnostics go to stderr.

mod assets;

use pettan_core::codec::ImageCrateCodec;
use pettan_core::history::Origin;
use pettan_core::mcp::{format_call_result, McpAction, McpConnection};
use pettan_core::session::Session;
use std::io::{BufRead, Write};
use std::process::ExitCode;

const USAGE: &str = "使い方:
  pettan-headless                              標準入出力で MCP サーバーとして動く
  pettan-headless --make-asset <種類> <出力パス>  テスト用の画像を作る
      種類: photo_24mp | scan_3items | scan_text | gray16";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] => serve(),
        ["--make-asset", kind, path] => match assets::make(kind, std::path::Path::new(path)) {
            Ok(info) => {
                println!("{info}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("pettan-headless: {}", e.message);
                ExitCode::FAILURE
            }
        },
        ["--help" | "-h"] => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("pettan-headless: 引数が正しくありません\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// Reads JSON-RPC lines from stdin until EOF and answers each on stdout (spec 07 §4).
fn serve() -> ExitCode {
    let mut session = Session::new();
    let mut conn = McpConnection::new();
    let codec = ImageCrateCodec;
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match input.read_until(b'\n', &mut buf) {
            Ok(0) => return ExitCode::SUCCESS,
            Ok(_) => {}
            Err(e) => {
                eprintln!("pettan-headless: 標準入力を読めません: {e}");
                return ExitCode::FAILURE;
            }
        }
        // Invalid UTF-8 is replaced, which then fails JSON parsing with a proper error reply.
        let line = String::from_utf8_lossy(&buf);
        let reply = match conn.handle_line(&line) {
            McpAction::Reply(s) => s,
            McpAction::Call { id, command } => {
                // View commands are rejected by the session as `unsupported` (spec 07 §4).
                let result = session.execute_blocking(command, Origin::Mcp, &codec);
                format_call_result(conn.protocol_version(), id, result)
            }
            McpAction::None => continue,
        };
        if writeln!(out, "{reply}").and_then(|_| out.flush()).is_err() {
            // The client went away.
            return ExitCode::SUCCESS;
        }
    }
}
