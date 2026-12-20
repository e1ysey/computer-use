//! computer-used — Computer Use daemon entry point (port of src/daemon/main.js).
//!
//!   computer-used              run in the foreground (logs to state dir logs/daemon.log)
//!   computer-used --detach     spawn a detached daemon and return immediately
//!   computer-used --help | --version
mod daemon;
mod dashboard;
mod http;
mod logger;

use std::fs::OpenOptions;
use std::io::{IsTerminal, Read, Write};
use std::net::TcpStream;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use logger::Logger;
use computer_use_core::paths;
use computer_use_core::util::read_json_file;
use computer_use_core::{PROTOCOL, VERSION};

static SHUTDOWN: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn on_signal(_sig: libc::c_int) {
    SHUTDOWN.store(true, Ordering::SeqCst);
}

#[cfg(unix)]
fn signal_handler() -> libc::sighandler_t {
    on_signal as *const () as libc::sighandler_t
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_help();
        return;
    }
    if args.iter().any(|a| a == "--version") {
        println!("computer-used {} (protocol {})", VERSION, PROTOCOL);
        return;
    }
    if args.iter().any(|a| a == "--detach") {
        detach();
        return;
    }
    run_foreground();
}

fn print_help() {
    println!(
        "computer-used — Computer Use daemon (v{}, {})

Usage:
  computer-used              run in the foreground
  computer-used --detach     start a detached daemon (logs -> state dir logs/daemon.log)
  computer-used --version
  computer-used --help

Environment:
  COMPUTER_USE_BACKEND         auto | mock | vendor-linux | helper
  COMPUTER_USE_LINUX_BIN         path to the Linux helper binary
  COMPUTER_USE_HELPER_CMD      command (argv) for the macOS/Windows helper
  COMPUTER_USE_RUNTIME_DIR     override the runtime dir (socket, daemon.json, frames)
  COMPUTER_USE_STATE_DIR       override the state dir (logs, audit.jsonl)
  COMPUTER_USE_CONFIG_DIR      override the config dir (config.json)
  COMPUTER_USE_LOG             debug | info | warn | error

The daemon listens on a unix socket ($XDG_RUNTIME_DIR/computer-use/computer-used.sock;
Windows: named pipe \\\\.\\pipe\\computer-use-<user>)
and a loopback HTTP port for the dashboard. Both are described in
$XDG_RUNTIME_DIR/computer-use/daemon.json.",
        VERSION, PROTOCOL
    );
}

fn detach() {
    let _ = paths::ensure_runtime_layout();
    let log_file = paths::logs_dir().join("daemon.log");
    let out = OpenOptions::new().create(true).append(true).open(&log_file).ok();
    let mut cmd = std::process::Command::new(std::env::current_exe().unwrap_or_else(|_| "computer-used".into()));
    cmd.env("COMPUTER_USE_DETACHED", "1");
    cmd.stdin(Stdio::null());
    if let Some(o) = out {
        if let Ok(e) = o.try_clone() {
            cmd.stdout(Stdio::from(o));
            cmd.stderr(Stdio::from(e));
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW);
    }
    match cmd.spawn() {
        Ok(child) => println!("computer-used detaching (pid {})", child.id()),
        Err(e) => {
            eprintln!("computer-used: cannot detach: {}", e);
            std::process::exit(1);
        }
    }
}

fn probe_existing() -> Option<(i64, u16, String)> {
    let info = read_json_file(&paths::daemon_info_path())?;
    let pid = info.get("pid").and_then(|v| v.as_i64())?;
    let port = info.get("httpPort").and_then(|v| v.as_u64())? as u16;
    let token = info.get("httpToken").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if port == 0 || token.is_empty() {
        return None;
    }
    #[cfg(unix)]
    unsafe {
        if libc::kill(pid as i32, 0) != 0 {
            return None;
        }
    }
    let addr = format!("127.0.0.1:{}", port);
    let mut stream = TcpStream::connect(addr).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(600)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(600)));
    let req = format!("GET /api/state?token={} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n", token);
    stream.write_all(req.as_bytes()).ok()?;
    let mut buf = [0u8; 64];
    let n = stream.read(&mut buf).ok()?;
    let head = String::from_utf8_lossy(&buf[..n]).to_string();
    if head.starts_with("HTTP/1.1 200") || head.starts_with("HTTP/1.0 200") {
        return Some((pid, port, info.get("backend").and_then(|v| v.as_str()).unwrap_or("").to_string()));
    }
    None
}

fn run_foreground() {
    let _ = paths::ensure_runtime_layout();
    let log_file = paths::logs_dir().join("daemon.log");
    let log = Arc::new(Logger::new("computer-used", Some(log_file)));

    if let Some((pid, port, backend)) = probe_existing() {
        log.info_f("daemon already running", serde_json::json!({ "pid": pid, "port": port, "backend": backend }));
        println!("computer-used already running (pid {})", pid);
        return;
    }

    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGINT, signal_handler());
        libc::signal(libc::SIGTERM, signal_handler());
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }

    let daemon = match daemon::Daemon::create(log.clone()) {
        Ok(d) => d,
        Err(err) => {
            log.error_f("failed to start", serde_json::json!({ "error": err.message, "code": err.code }));
            eprintln!("computer-used: {}", err.message);
            std::process::exit(1);
        }
    };
    log.info_f("ready", serde_json::json!({ "socket": paths::socket_path().to_string_lossy() }));
    if std::io::stderr().is_terminal() {
        eprintln!(
            "computer-used {} listening on {} (backend: {}, http :{})",
            VERSION,
            paths::socket_path().display(),
            daemon.backend.id(),
            daemon.http_port.load(Ordering::SeqCst)
        );
    }
    loop {
        if SHUTDOWN.load(Ordering::SeqCst) {
            log.info_f("shutting down", serde_json::json!({ "signal": "signal" }));
            daemon.stop();
            std::process::exit(0);
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}
