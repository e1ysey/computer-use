//! ComputerUseDaemon — the core process (port of src/daemon/server.js +
//! session.js + observation.js).
//!
//! Transports:
//!   • Local IPC          — newline-delimited JSON-RPC 2.0 (unix socket on
//!                          POSIX, named pipe on Windows) for CLI / MCP / SDK
//!   • Loopback HTTP      — SSE event hub + REST API for the dashboard
use std::collections::HashMap;
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{json, Map, Value};
use computer_use_core::transport::{Listener, Stream};
use computer_use_core::audit::AuditLog;
use computer_use_core::backends::{create_backend, Backend, Shot, WindowState};
use computer_use_core::content::{content_text, find_nodes, page_url, pick_clickable};
use computer_use_core::util::match_pattern;
use computer_use_core::config::{load_config, Config};
use computer_use_core::error::{ErrorCode, ComputerUseError, ComputerUseResult};
use computer_use_core::frames::{FrameMeta, FrameStore};
use computer_use_core::paths;
use computer_use_core::policy::{evaluate_policy, PolicyDecision};
use computer_use_core::protocol::normalize_actions;
use computer_use_core::settle::{sleep_ms, wait_for_settle, SettleOpts};
use computer_use_core::util::{base64, iso_now, now_ms, random_token, safe_unlink, write_json_file};
use computer_use_core::{PROTOCOL, SERVER_NAME, VERSION};

use crate::dashboard::render_dashboard;
use crate::http::{self, HttpRequest, HttpResponse};
use crate::logger::Logger;

const STATUS_STATES: [&str; 4] = ["idle", "watching", "acting", "paused"];
const MAX_BODY_BYTES: usize = 1 << 20;
/// How long a state read cached in passing may be reused (burst coalescing).
const STATE_CACHE_TTL_MS: i64 = 1500;
/// How long the post-action prefetch stays valid — the agent thinks ~10 s between turns.
const STATE_PREFETCH_TTL_MS: i64 = 30000;

struct CachedState {
    ver: u64,
    at: i64,
    ttl: i64,
    state: WindowState,
}

/// Flow-runner state shared across (possibly nested) step lists.
struct FlowCtx {
    window_id: i64,
    data: Map<String, Value>,
    last_text: Option<String>,
    base_hash: Option<String>,
    last_state: Option<WindowState>,
    state_fresh: bool,
    executed: u32,
    stop_on_error: bool,
}

/// Conditions for the if / until control-flow steps.
enum FlowCond {
    Text(String),
    Gone(String),
    Exists(String),
    Changed,
}

const MAX_FLOW_DEPTH: usize = 5;
const MAX_FLOW_EXECUTED: u32 = 500;

fn parse_flow_cond(v: &Value) -> Option<FlowCond> {
    match v {
        Value::String(s) => Some(FlowCond::Text(s.clone())),
        Value::Object(m) => {
            if let Some(Value::String(s)) = m.get("text") {
                return Some(FlowCond::Text(s.clone()));
            }
            if let Some(Value::String(s)) = m.get("gone") {
                return Some(FlowCond::Gone(s.clone()));
            }
            if let Some(Value::String(s)) = m.get("exists") {
                return Some(FlowCond::Exists(s.clone()));
            }
            if m.get("changed").and_then(|c| c.as_bool()) == Some(true) {
                return Some(FlowCond::Changed);
            }
            None
        }
        _ => None,
    }
}

/// Coerce a `window_id` parameter: an integer, an integral float, or a numeric
/// string ("1001"). Missing/null → None; anything else is an `invalid_params`
/// error (a silently ignored id used to fall back to the focused window).
fn param_window_id(params: &Value) -> ComputerUseResult<Option<i64>> {
    match params.get("window_id") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            if let Some(i) = v.as_i64() {
                return Ok(Some(i));
            }
            if let Some(s) = v.as_str() {
                if let Ok(i) = s.trim().parse::<i64>() {
                    return Ok(Some(i));
                }
            }
            if let Some(f) = v.as_f64() {
                if f.is_finite() && f.fract() == 0.0 && f.abs() < 9e15 {
                    return Ok(Some(f as i64));
                }
            }
            Err(ComputerUseError::new(ErrorCode::InvalidParams, "window_id must be an integer").with_rpc_code(-32602))
        }
    }
}

fn flow_cond_label(c: &FlowCond) -> String {
    match c {
        FlowCond::Changed => "changed".to_string(),
        FlowCond::Exists(v) => format!("exists \"{}\"", v),
        FlowCond::Text(v) => format!("text \"{}\"", v),
        FlowCond::Gone(v) => format!("gone \"{}\"", v),
    }
}

pub struct SessionState {
    pub seq: u64,
    pub status: String,
    pub status_label: Option<String>,
    pub cancel_requested: bool,
    pub last_frame: Option<Value>,
    pub observing: bool,
    observe_stop: Option<Arc<AtomicBool>>,
}

/// Fixed pool of parked worker threads. Waking a parked thread costs ~8 µs
/// (p99 ~13 µs) versus 35–280 µs for spawning a fresh one under load, so
/// blocking requests (`act`) are handed to the pool instead of `thread::spawn`.
pub struct JobPool {
    tx: mpsc::Sender<Box<dyn FnOnce() + Send + 'static>>,
}

impl JobPool {
    pub fn new(workers: usize) -> JobPool {
        let (tx, rx) = mpsc::channel::<Box<dyn FnOnce() + Send + 'static>>();
        let rx = Arc::new(Mutex::new(rx));
        for i in 0..workers {
            let rx = rx.clone();
            let _ = thread::Builder::new().name(format!("computer-use-work-{}", i)).spawn(move || loop {
                let job = {
                    let guard = rx.lock().unwrap();
                    guard.recv()
                };
                match job {
                    Ok(j) => j(),
                    Err(_) => break,
                }
            });
        }
        JobPool { tx }
    }

    pub fn submit<F: FnOnce() + Send + 'static>(&self, f: F) {
        let _ = self.tx.send(Box::new(f));
    }
}

pub struct Conn {
    /// Shared socket writer: responses and pushed events both go through this.
    pub writer: Arc<Mutex<Option<Stream>>>,
    pub sub_id: Arc<Mutex<Option<u64>>>,
}

/// Write one pre-serialized JSON line to a subscriber socket.
fn send_line(writer: &Arc<Mutex<Option<Stream>>>, line: &str) -> bool {
    match writer.lock().unwrap().as_mut() {
        Some(w) => w.write_all(line.as_bytes()).is_ok(),
        None => false,
    }
}

pub struct Daemon {
    pub config: Config,
    pub log: Arc<Logger>,
    pub backend: Box<dyn Backend>,
    pub session: Mutex<SessionState>,
    pub subscribers: Mutex<Vec<(u64, Arc<Mutex<Option<Stream>>>)>>,
    pub sse_clients: Mutex<Vec<(u64, mpsc::Sender<String>)>>,
    pub frames: Mutex<FrameStore>,
    pub audit: Mutex<AuditLog>,
    pub http_port: AtomicU16,
    pub http_token: String,
    pub started_at: Mutex<i64>,
    pub closing: AtomicBool,
    next_sub_id: AtomicU64,
    pub sock_path: PathBuf,
    pool: JobPool,
    state_cache: Mutex<HashMap<i64, CachedState>>,
    state_version: AtomicU64,
}

fn frame_meta_value(meta: &FrameMeta) -> Value {
    serde_json::to_value(meta).unwrap_or(Value::Null)
}

impl Daemon {
    pub fn create(log: Arc<Logger>) -> ComputerUseResult<Arc<Daemon>> {
        let mut config = load_config();
        if let Ok(b) = std::env::var("COMPUTER_USE_BACKEND") {
            if !b.is_empty() {
                config.backend = b;
            }
        }
        paths::ensure_runtime_layout()
            .map_err(|e| ComputerUseError::new(ErrorCode::Internal, format!("cannot create runtime dirs: {}", e)))?;
        let mut frames = FrameStore::new(paths::frames_dir(), 200);
        frames.clear(); // frames are session-scoped: drop anything left by a previous run
        let audit = AuditLog::new(paths::audit_path(), 5 * 1024 * 1024);
        let runtime = paths::runtime_dir();
        let backend = create_backend(&config, &runtime)?;
        let daemon = Arc::new(Daemon {
            config,
            log,
            backend,
            session: Mutex::new(SessionState {
                seq: 1,
                status: "idle".into(),
                status_label: None,
                cancel_requested: false,
                last_frame: None,
                observing: false,
                observe_stop: None,
            }),
            subscribers: Mutex::new(Vec::new()),
            sse_clients: Mutex::new(Vec::new()),
            frames: Mutex::new(frames),
            audit: Mutex::new(audit),
            http_port: AtomicU16::new(0),
            http_token: random_token(24),
            started_at: Mutex::new(now_ms()),
            closing: AtomicBool::new(false),
            next_sub_id: AtomicU64::new(1),
            sock_path: paths::socket_path(),
            pool: JobPool::new(4),
            state_cache: Mutex::new(HashMap::new()),
            state_version: AtomicU64::new(0),
        });
        daemon.start()?;
        Ok(daemon)
    }

    fn start(self: &Arc<Self>) -> ComputerUseResult<()> {
        // ---- loopback HTTP (SSE + dashboard)
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .map_err(|e| ComputerUseError::new(ErrorCode::Internal, format!("cannot bind http port: {}", e)))?;
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
        self.http_port.store(port, Ordering::SeqCst);
        {
            let d = self.clone();
            thread::spawn(move || {
                http::serve(listener, Arc::new(move |req| d.handle_http(req)));
            });
        }
        // ---- local IPC JSON-RPC (unix socket on POSIX, named pipe on Windows)
        #[cfg(not(windows))]
        {
            let _ = std::fs::remove_file(&self.sock_path);
        }
        let sock_listener = Listener::bind(&self.sock_path)
            .map_err(|e| ComputerUseError::new(ErrorCode::Internal, format!("cannot bind socket {}: {}", self.sock_path.display(), e)))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.sock_path, std::fs::Permissions::from_mode(0o600));
        }
        {
            let d = self.clone();
            thread::spawn(move || loop {
                match sock_listener.accept() {
                    Ok(s) => {
                        let dd = d.clone();
                        thread::spawn(move || dd.handle_socket_conn(s));
                    }
                    Err(_) => sleep_ms(5),
                }
            });
        }
        *self.started_at.lock().unwrap() = now_ms();
        self.write_info();
        self.log.info_f(
            "daemon started",
            json!({
                "version": VERSION,
                "backend": self.backend.id(),
                "native": self.backend.native(),
                "pid": std::process::id(),
                "socket": self.sock_path.to_string_lossy(),
                "httpPort": self.http_port.load(Ordering::SeqCst),
                "runtimeDir": paths::runtime_dir().to_string_lossy(),
            }),
        );
        Ok(())
    }

    pub fn stop(&self) {
        if self.closing.swap(true, Ordering::SeqCst) {
            return;
        }
        if self.session.lock().unwrap().observing {
            self.stop_observe("shutdown");
        }
        {
            let mut clients = self.sse_clients.lock().unwrap();
            let ev = format!("data: {}\n\n", json!({ "type": "daemon.stopping", "ts": now_ms() }));
            clients.retain(|(_, tx)| tx.send(ev.clone()).is_ok());
        }
        self.backend.close();
        safe_unlink(&self.sock_path);
        safe_unlink(&paths::daemon_info_path());
        // Session is over: captured images are session-scoped, never kept on disk.
        self.frames.lock().unwrap().clear();
        self.log.info("daemon stopped");
    }

    fn write_info(&self) {
        let display = std::env::var("DISPLAY").ok().or_else(|| std::env::var("WAYLAND_DISPLAY").ok());
        write_json_file(
            &paths::daemon_info_path(),
            &json!({
                "version": VERSION,
                "protocol": PROTOCOL,
                "pid": std::process::id(),
                "socket": self.sock_path.to_string_lossy(),
                "httpPort": self.http_port.load(Ordering::SeqCst),
                "httpToken": self.http_token,
                "backend": self.backend.id(),
                "native": self.backend.native(),
                "display": display,
                "startedAt": iso_now(),
            }),
        );
    }

    // ------------------------------------------------------------------ session helpers

    fn next_seq(&self) -> u64 {
        let mut s = self.session.lock().unwrap();
        let seq = s.seq;
        s.seq += 1;
        seq
    }

    fn snapshot(&self) -> Value {
        let s = self.session.lock().unwrap();
        json!({
            "status": s.status,
            "statusLabel": s.status_label,
            "seq": s.seq,
            "lastFrame": s.last_frame,
            "observers": self.sse_clients.lock().unwrap().len(),
            "subscribers": self.subscribers.lock().unwrap().len(),
            "observing": s.observing,
        })
    }

    fn set_status(&self, state: &str, label: Option<String>) {
        {
            let mut s = self.session.lock().unwrap();
            s.status = state.to_string();
            s.status_label = label.clone();
        }
        self.emit("status", &json!({ "state": state, "label": label }).as_object().cloned().unwrap());
    }

    fn cancel(&self, reason: &str) {
        self.session.lock().unwrap().cancel_requested = true;
        self.emit("human.input", &json!({ "kind": "cancel", "reason": reason }).as_object().cloned().unwrap());
    }

    fn emit(&self, ty: &str, payload: &Map<String, Value>) {
        let mut ev = Map::new();
        ev.insert("type".into(), json!(ty));
        for (k, v) in payload {
            ev.insert(k.clone(), v.clone());
        }
        if !ev.contains_key("ts") {
            ev.insert("ts".into(), json!(now_ms()));
        }
        let ev = Value::Object(ev);
        let line = format!("{}\n", json!({ "jsonrpc": "2.0", "method": "event", "params": ev }));
        {
            let mut subs = self.subscribers.lock().unwrap();
            subs.retain(|(_, w)| send_line(w, &line));
        }
        let sse = format!("data: {}\n\n", ev);
        {
            let mut clients = self.sse_clients.lock().unwrap();
            clients.retain(|(_, tx)| tx.send(sse.clone()).is_ok());
        }
    }

    // ------------------------------------------------------------------ HTTP

    fn check_token(&self, token: &str) -> bool {
        if token.is_empty() || token.len() != self.http_token.len() {
            return false;
        }
        let a = token.as_bytes();
        let b = self.http_token.as_bytes();
        let mut diff = 0u8;
        for i in 0..a.len() {
            diff |= a[i] ^ b[i];
        }
        diff == 0
    }

    fn handle_http(&self, req: &HttpRequest) -> HttpResponse {
        let auth = req.header("authorization").map(|h| {
            let t = h.trim_start();
            // Work on bytes: slicing a &str at byte 6 panics when a multibyte
            // char straddles the boundary (the header is untrusted input).
            let tb = t.as_bytes();
            if tb.len() >= 6 && tb[..6].eq_ignore_ascii_case(b"bearer") && tb[6].is_ascii_whitespace() {
                String::from_utf8_lossy(&tb[6..]).trim_start().to_string()
            } else {
                t.to_string()
            }
        });
        let token = req.query_param("token").map(|s| s.to_string()).or(auth).unwrap_or_default();
        if !self.check_token(&token) {
            return HttpResponse::json(401, &json!({ "error": "unauthorized" }));
        }
        let method = req.method.as_str();
        let path = req.path.as_str();

        if method == "GET" && path == "/" {
            return HttpResponse::Ready {
                status: 200,
                headers: vec![("content-type".into(), "text/html; charset=utf-8".into()), ("cache-control".into(), "no-store".into())],
                body: render_dashboard(&token).into_bytes(),
            };
        }

        if method == "GET" && path == "/events" {
            let (tx, rx) = mpsc::channel::<String>();
            {
                let id = self.next_sub_id.fetch_add(1, Ordering::SeqCst);
                self.sse_clients.lock().unwrap().push((id, tx.clone()));
            }
            let s = self.session.lock().unwrap();
            let ev = json!({ "type": "status", "state": s.status, "label": s.status_label, "ts": now_ms() });
            drop(s);
            let initial = vec![": computer-use events\n\n".to_string(), format!("data: {}\n\n", ev)];
            return HttpResponse::Sse {
                headers: vec![
                    ("content-type".into(), "text/event-stream".into()),
                    ("cache-control".into(), "no-cache, no-transform".into()),
                    ("connection".into(), "keep-alive".into()),
                    ("x-accel-buffering".into(), "no".into()),
                ],
                initial,
                rx,
            };
        }

        if method == "GET" && path == "/api/state" {
            let windows: Vec<Value> = match self.backend.list_windows() {
                Ok(ws) => ws.iter().map(|w| w.to_json()).collect(),
                Err(_) => vec![],
            };
            let mut body = Map::new();
            body.insert("version".into(), json!(VERSION));
            body.insert("backend".into(), json!(self.backend.id()));
            if let Some(Value::Object(snap)) = Some(self.snapshot()) {
                for (k, v) in snap {
                    body.insert(k, v);
                }
            }
            body.insert("windows".into(), Value::Array(windows));
            body.insert("uptime_ms".into(), json!(now_ms() - *self.started_at.lock().unwrap()));
            return HttpResponse::json(200, &Value::Object(body));
        }

        if method == "GET" && path == "/api/frame/latest" {
            let lf = self.session.lock().unwrap().last_frame.clone();
            let seq = match lf.as_ref().and_then(|f| f.get("seq")).and_then(|v| v.as_u64()) {
                Some(s) => s,
                None => return HttpResponse::json(404, &json!({ "error": "no frame yet" })),
            };
            match self.frames.lock().unwrap().read(seq) {
                None => return HttpResponse::json(404, &json!({ "error": "frame expired" })),
                Some((bytes, _, mime)) => {
                    return HttpResponse::Ready {
                        status: 200,
                        headers: vec![("content-type".into(), mime), ("cache-control".into(), "no-store".into())],
                        body: bytes,
                    }
                }
            }
        }

        if method == "POST" && path == "/cancel" {
            self.cancel("http");
            self.set_status("idle", None);
            return HttpResponse::json(200, &json!({ "ok": true }));
        }

        if method == "POST" && path == "/status" {
            let body = match parse_body(&req.body) {
                Ok(b) => b,
                Err(e) => return HttpResponse::json(400, &json!({ "ok": false, "error": e.message })),
            };
            let state = body.get("state").and_then(|v| v.as_str()).unwrap_or("");
            if !STATUS_STATES.contains(&state) {
                return HttpResponse::json(400, &json!({ "ok": false, "error": "state must be idle|watching|acting|paused" }));
            }
            let label = body.get("label").and_then(|v| v.as_str()).map(|s| s.to_string());
            self.set_status(state, label);
            return HttpResponse::json(200, &json!({ "ok": true }));
        }

        HttpResponse::json(404, &json!({ "error": "not found" }))
    }

    // ------------------------------------------------------------------ Unix socket JSON-RPC

    fn handle_socket_conn(self: Arc<Self>, stream: Stream) {
        let writer = Arc::new(Mutex::new(stream.try_clone().ok()));
        let sub_id: Arc<Mutex<Option<u64>>> = Arc::new(Mutex::new(None));
        let conn = Arc::new(Conn { writer: writer.clone(), sub_id: sub_id.clone() });
        let mut reader = stream;
        let mut buf: Vec<u8> = Vec::new();
        let mut tmp = [0u8; 8192];
        'conn: loop {
            while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
                let line_bytes: Vec<u8> = buf.drain(..=pos).collect();
                let line = String::from_utf8_lossy(&line_bytes[..line_bytes.len().saturating_sub(1)])
                    .trim()
                    .to_string();
                if line.is_empty() {
                    continue;
                }
                // Blocking work — an `act` batch with wait/settle or a long batch —
                // goes to the worker pool so a cancel or ping arriving on the same
                // connection is still serviced immediately, like the JS async
                // handler. Everything else (ping, windows.list, window.state, short
                // act batches, …) is answered inline on this thread: one wakeup,
                // no scheduling hop.
                let probe = serde_json::from_str::<Value>(&line).ok();
                // Reset the cancel flag at *receipt* of an act batch, exactly like
                // the JS handler does synchronously before yielding: a cancel sent
                // after this line applies to this batch, one sent before does not.
                if matches!(
                    probe.as_ref().and_then(|v| v.get("method")).and_then(|m| m.as_str()),
                    Some("act") | Some("flow.run")
                ) {
                    self.session.lock().unwrap().cancel_requested = false;
                }
                let needs_pool = match &probe {
                    // A flow can block for minutes (wait/until/sleep): run it on the pool
                    // so this connection keeps reading (input.cancel, ping) while it runs.
                    Some(v) if v.get("method").and_then(|m| m.as_str()) == Some("flow.run") => true,
                    Some(v) if v.get("method").and_then(|m| m.as_str()) == Some("act") => {
                        match v.get("params").and_then(|p| p.get("actions")).and_then(|a| a.as_array()) {
                            Some(arr) => {
                                arr.len() > 8
                                    || arr.iter().any(|a| {
                                        matches!(a.get("type").and_then(|t| t.as_str()), Some("wait") | Some("settle"))
                                    })
                            }
                            None => false,
                        }
                    }
                    _ => false,
                };
                if needs_pool {
                    let d = self.clone();
                    let c = conn.clone();
                    self.pool.submit(move || {
                        d.handle_line(&line, Some(&c));
                    });
                } else {
                    self.handle_line(&line, Some(&conn));
                }
            }
            match reader.read_timeout(&mut tmp, Duration::from_millis(200)) {
                Ok(0) => break 'conn,
                Ok(n) => buf.extend_from_slice(&tmp[..n]),
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut
                        || e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break 'conn,
            }
        }
        {
            let mut w = writer.lock().unwrap();
            *w = None; // peer is gone: stop pushing events
        }
        let removed = *sub_id.lock().unwrap();
        if let Some(id) = removed {
            self.subscribers.lock().unwrap().retain(|(i, _)| *i != id);
        }
    }

    fn send_json(&self, conn: &Option<&Arc<Conn>>, obj: &Value) {
        if let Some(c) = conn {
            send_line(&c.writer, &format!("{}\n", obj));
        }
    }

    fn handle_line(self: &Arc<Self>, line: &str, conn: Option<&Arc<Conn>>) {
        let msg: Value = match serde_json::from_str(line) {
            Ok(m) => m,
            Err(_) => {
                self.send_json(&conn, &json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "Parse error" } }));
                return;
            }
        };
        let valid = msg.is_object()
            && msg.get("jsonrpc").and_then(|v| v.as_str()) == Some("2.0")
            && msg.get("method").and_then(|v| v.as_str()).is_some();
        if !valid {
            let id = msg.get("id").cloned().unwrap_or(Value::Null);
            self.send_json(&conn, &json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32600, "message": "Invalid Request" } }));
            return;
        }
        let id = msg.get("id").cloned();
        let is_notification = id.is_none() || id == Some(Value::Null);
        let method = msg.get("method").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let params = match msg.get("params") {
            Some(p) if !p.is_null() => p.clone(),
            _ => json!({}),
        };
        match self.handle_rpc(&method, &params, conn) {
            Ok(result) => {
                if !is_notification {
                    self.send_json(&conn, &json!({ "jsonrpc": "2.0", "id": id.unwrap_or(Value::Null), "result": result }));
                }
            }
            Err(err) => {
                if !is_notification {
                    self.send_json(&conn, &json!({ "jsonrpc": "2.0", "id": id.unwrap_or(Value::Null), "error": err.to_rpc() }));
                }
            }
        }
    }

    // ------------------------------------------------------------------ RPC methods

    fn handle_rpc(self: &Arc<Self>, method: &str, params: &Value, conn: Option<&Arc<Conn>>) -> ComputerUseResult<Value> {
        match method {
            "system.hello" => {
                let display = std::env::var("DISPLAY").ok().or_else(|| std::env::var("WAYLAND_DISPLAY").ok());
                Ok(json!({
                    "name": SERVER_NAME,
                    "version": VERSION,
                    "protocol": PROTOCOL,
                    "pid": std::process::id(),
                    "uptime_ms": now_ms() - *self.started_at.lock().unwrap(),
                    "backend": self.backend.info(),
                    "runtime_dir": paths::runtime_dir().to_string_lossy(),
                    "state_dir": paths::state_dir().to_string_lossy(),
                    "config_path": paths::config_path().to_string_lossy(),
                    "http_port": self.http_port.load(Ordering::SeqCst),
                    "display": display,
                    "session": self.snapshot(),
                }))
            }
            "system.ping" => Ok(json!({ "pong": true, "ts": now_ms() })),
            "system.shutdown" => {
                let d = self.clone();
                thread::spawn(move || {
                    sleep_ms(30);
                    d.log.info_f("shutting down", json!({ "signal": "rpc" }));
                    d.stop();
                    std::process::exit(0);
                });
                Ok(json!({ "ok": true }))
            }
            "backend.info" => Ok(self.backend.info()),
            "windows.list" => {
                let windows: Vec<Value> = self.backend.list_windows()?.iter().map(|w| w.to_json()).collect();
                let count = windows.len();
                Ok(json!({ "windows": windows, "count": count }))
            }
            "window.state" => self.rpc_window_state(params),
            "screenshot" => self.rpc_screenshot(params),
            "apps.list" => Ok(json!({ "apps": self.backend.list_apps()? })),
            "apps.launch" => {
                let app = params.get("app").and_then(|v| v.as_str()).unwrap_or("");
                if app.is_empty() {
                    return Err(ComputerUseError::new(ErrorCode::InvalidParams, "apps.launch: app is required").with_rpc_code(-32602));
                }
                let action = json!({ "type": "launch_app", "app": app });
                if let PolicyDecision::Denied(reason) = evaluate_policy(&self.config.policy, &action, None) {
                    return Err(ComputerUseError::new(ErrorCode::PolicyDenied, reason));
                }
                if self.config.policy.dry_run {
                    return Ok(json!({ "ok": true, "dry_run": true }));
                }
                let t0 = now_ms();
                match self.backend.launch_app(app) {
                    Ok(_) => {
                        self.audit.lock().unwrap().append(&json!({
                            "kind": "action", "type": "launch_app", "ok": true, "ms": now_ms() - t0,
                            "window_id": Value::Null, "action": action
                        }));
                        Ok(json!({ "ok": true }))
                    }
                    Err(err) => {
                        self.audit.lock().unwrap().append(&json!({
                            "kind": "action", "type": "launch_app", "ok": false, "ms": now_ms() - t0,
                            "window_id": Value::Null, "error": err.message, "action": action
                        }));
                        Err(err)
                    }
                }
            }
            "act" => self.rpc_act(params),
            "observe.start" => self.rpc_observe_start(params),
            "observe.stop" => {
                if self.session.lock().unwrap().observing {
                    self.stop_observe("rpc");
                }
                Ok(json!({ "ok": true }))
            }
            "observe.latest" => Ok(json!({ "frame": self.session.lock().unwrap().last_frame })),
            "frame.get" => self.rpc_frame_get(params),
            "events.subscribe" => {
                if let Some(c) = conn {
                    // Idempotent per connection (the Node daemon keeps a Set): a second
                    // subscribe must not register a duplicate subscriber and double events.
                    let mut sid = c.sub_id.lock().unwrap();
                    let already = match *sid {
                        Some(id) => self.subscribers.lock().unwrap().iter().any(|(i, _)| *i == id),
                        None => false,
                    };
                    if !already {
                        let id = self.next_sub_id.fetch_add(1, Ordering::SeqCst);
                        self.subscribers.lock().unwrap().push((id, c.writer.clone()));
                        *sid = Some(id);
                    }
                }
                Ok(json!({ "ok": true }))
            }
            "input.cancel" => {
                self.cancel("rpc");
                self.set_status("idle", None);
                Ok(json!({ "ok": true }))
            }
            "status.set" => {
                let state = params.get("state").and_then(|v| v.as_str()).unwrap_or("");
                if !STATUS_STATES.contains(&state) {
                    return Err(
                        ComputerUseError::new(ErrorCode::InvalidParams, "status.set: state must be idle|watching|acting|paused").with_rpc_code(-32602)
                    );
                }
                let label = params.get("label").and_then(|v| v.as_str()).map(|s| s.to_string());
                self.set_status(state, label);
                Ok(json!({ "ok": true }))
            }
            "page.read" => self.rpc_page_read(params),
            "page.find" => self.rpc_page_find(params),
            "flow.run" => self.rpc_flow(params),
            "policy.get" => Ok(json!({ "policy": serde_json::to_value(&self.config.policy).unwrap_or(Value::Null) })),
            "audit.tail" => {
                let n = params.get("n").and_then(|v| v.as_u64()).unwrap_or(20) as usize;
                Ok(json!({ "lines": self.audit.lock().unwrap().tail(n) }))
            }
            other => Err(ComputerUseError::new(ErrorCode::MethodNotFound, format!("method not found: {}", other)).with_rpc_code(-32601)),
        }
    }

    fn save_shot(&self, shot: &Shot, inline: bool) -> ComputerUseResult<Value> {
        let seq = self.next_seq();
        let meta = self.frames.lock().unwrap().save(seq, &shot.bytes, now_ms())?;
        let mut v = frame_meta_value(&meta);
        if inline {
            if let Some(o) = v.as_object_mut() {
                o.insert("data_b64".into(), json!(base64(&shot.bytes)));
            }
        }
        Ok(v)
    }

    fn rpc_window_state(&self, params: &Value) -> ComputerUseResult<Value> {
        let include = params.get("include_screenshot").map(|v| v.as_bool() != Some(false)).unwrap_or(true);
        let window_id = param_window_id(params)?;
        let query = params.get("query").and_then(|v| v.as_str()).map(|s| s.to_string());
        let follow = params.get("follow_focused_modal").and_then(|v| v.as_bool()).unwrap_or(false);
        let st = self.backend.get_window_state(window_id, include, query.as_deref(), follow)?;
        let inline = params.get("inline").and_then(|v| v.as_bool()) == Some(true);
        let mut shots = Vec::with_capacity(st.screenshots.len());
        for s in &st.screenshots {
            shots.push(self.save_shot(s, inline)?);
        }
        let mut out = Map::new();
        out.insert("window".into(), st.window.to_json());
        out.insert("ax".into(), serde_json::to_value(&st.ax).unwrap_or(Value::Null));
        out.insert("ax_tree_source".into(), json!(st.ax_tree_source));
        out.insert("screenshots".into(), Value::Array(shots));
        if let Some(fm) = &st.focused_modal {
            out.insert("focused_modal".into(), fm.to_json());
        }
        Ok(Value::Object(out))
    }

    fn rpc_screenshot(&self, params: &Value) -> ComputerUseResult<Value> {
        let window_id = param_window_id(params)?;
        let shot = self.backend.get_screenshot(window_id)?;
        let inline = params.get("inline").and_then(|v| v.as_bool()) == Some(true);
        self.save_shot(&shot, inline)
    }

    fn rpc_frame_get(&self, params: &Value) -> ComputerUseResult<Value> {
        let seq = match params.get("seq") {
            Some(v) => match v.as_i64() {
                Some(i) if i >= 0 => i as u64,
                _ => match v.as_f64() {
                    Some(f) if f.is_finite() && f.fract() == 0.0 && f >= 0.0 => f as u64,
                    _ => return Err(ComputerUseError::new(ErrorCode::InvalidParams, "frame.get: seq must be a non-negative integer").with_rpc_code(-32602)),
                },
            },
            None => return Err(ComputerUseError::new(ErrorCode::InvalidParams, "frame.get: seq must be a non-negative integer").with_rpc_code(-32602)),
        };
        let f = self.frames.lock().unwrap().read(seq);
        match f {
            Some((bytes, path, mime)) => Ok(json!({
                "seq": seq,
                "path": path,
                "mime": mime,
                "bytes": bytes.len(),
                "data_b64": base64(&bytes),
            })),
            None => Err(ComputerUseError::new(ErrorCode::InvalidParams, format!("frame {} not found (expired or unknown)", seq)).with_rpc_code(-32602)),
        }
    }

    // ------------------------------------------------------------------ observation loop

    fn stop_observe(&self, reason: &str) {
        let was_running;
        {
            let mut s = self.session.lock().unwrap();
            was_running = s.observing;
            if let Some(flag) = s.observe_stop.take() {
                flag.store(true, Ordering::SeqCst);
            }
            s.observing = false;
        }
        if was_running {
            self.emit("obs.stopped", &json!({ "reason": reason }).as_object().cloned().unwrap());
        }
    }

    /// Stop the observation loop only if `stop` is still the installed one: a loop
    /// that was replaced must not stop its replacement.
    fn stop_observe_if_current(&self, stop: &Arc<AtomicBool>, reason: &str) {
        let was_running;
        {
            let mut s = self.session.lock().unwrap();
            match &s.observe_stop {
                Some(cur) if Arc::ptr_eq(cur, stop) => {}
                _ => return,
            }
            was_running = s.observing;
            s.observe_stop = None;
            stop.store(true, Ordering::SeqCst);
            s.observing = false;
        }
        if was_running {
            self.emit("obs.stopped", &json!({ "reason": reason }).as_object().cloned().unwrap());
        }
    }

    fn rpc_observe_start(self: &Arc<Self>, params: &Value) -> ComputerUseResult<Value> {
        if self.session.lock().unwrap().observing {
            self.stop_observe("replaced");
        }
        let fps_raw = params.get("fps").and_then(|v| v.as_f64()).unwrap_or(self.config.observe.fps);
        let fps = if fps_raw.is_finite() { fps_raw.max(0.2).min(10.0) } else { 2.0 };
        let interval_ms = ((1000.0 / fps).round() as u64).max(100);
        let window_id = param_window_id(params)?;
        let stop = Arc::new(AtomicBool::new(false));
        {
            let mut s = self.session.lock().unwrap();
            s.observing = true;
            s.observe_stop = Some(stop.clone());
        }
        let d = self.clone();
        thread::spawn(move || {
            let mut errors: u32 = 0;
            let mut last_sha: Option<String> = None;
            let mut next_tick = now_ms();
            loop {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                // tick
                let mut tick_err: Option<ComputerUseError> = None;
                match d.backend.get_screenshot(window_id) {
                    Ok(shot) => {
                        if stop.load(Ordering::SeqCst) {
                            break; // replaced while the capture was in flight: publish nothing
                        }
                        let seq = d.next_seq();
                        match d.frames.lock().unwrap().save(seq, &shot.bytes, now_ms()) {
                            Ok(meta) => {
                                let changed = last_sha.as_deref() != Some(meta.sha1.as_str());
                                if changed {
                                    last_sha = Some(meta.sha1.clone());
                                }
                                let mut payload = match frame_meta_value(&meta) {
                                    Value::Object(o) => o,
                                    _ => Map::new(),
                                };
                                payload.insert("changed".into(), json!(changed));
                                payload.insert("interval_ms".into(), json!(interval_ms));
                                payload.insert("seq".into(), json!(seq));
                                let payload = Value::Object(payload);
                                d.session.lock().unwrap().last_frame = Some(payload.clone());
                                d.emit("obs.frame", payload.as_object().unwrap());
                                errors = 0;
                            }
                            Err(e) => tick_err = Some(e),
                        }
                    }
                    Err(e) => tick_err = Some(e),
                }
                if let Some(e) = tick_err {
                    errors += 1;
                    d.log.warn_f("observation tick failed", json!({ "error": e.message, "consecutive": errors }));
                    let payload = json!({ "message": e.message, "consecutive": errors, "ts": now_ms() });
                    d.emit("obs.error", payload.as_object().unwrap());
                    if errors >= 5 {
                        d.stop_observe_if_current(&stop, "errors");
                        break;
                    }
                }
                next_tick += interval_ms as i64;
                let mut now = now_ms();
                if next_tick < now {
                    next_tick = now; // fell behind: don't burst
                }
                while now < next_tick {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let left = next_tick - now;
                    sleep_ms(left.min(25).max(1) as u64);
                    now = now_ms();
                }
            }
        });
        let started = json!({ "sub_id": 1, "fps": fps, "interval_ms": interval_ms, "window_id": window_id });
        self.emit("obs.started", started.as_object().unwrap());
        Ok(json!({ "sub_id": 1, "fps": fps, "interval_ms": interval_ms, "window_id": window_id }))
    }

    // ------------------------------------------------------------------ act

    fn sleep_cancellable(&self, ms: u64) -> ComputerUseResult<()> {
        let end = now_ms() + ms as i64;
        while now_ms() < end {
            if self.session.lock().unwrap().cancel_requested {
                return Err(ComputerUseError::new(ErrorCode::Cancelled, "cancelled by user"));
            }
            let left = (end - now_ms()).min(25).max(1) as u64;
            sleep_ms(left);
        }
        if self.session.lock().unwrap().cancel_requested {
            return Err(ComputerUseError::new(ErrorCode::Cancelled, "cancelled by user"));
        }
        Ok(())
    }

    fn rpc_act(self: &Arc<Self>, params: &Value) -> ComputerUseResult<Value> {
        let actions_val = params.get("actions").cloned().unwrap_or(Value::Null);
        let actions = normalize_actions(&actions_val, self.config.limits.max_actions_per_call)?;
        let stop_on_error = params.get("stop_on_error").map(|v| v.as_bool() != Some(false)).unwrap_or(true);
        let t0 = now_ms();
        self.state_version.fetch_add(1, Ordering::SeqCst); // any action invalidates cached observations
        let mut results: Vec<Value> = Vec::new();
        let mut all_ok = true;
        let prev_status = {
            let s = self.session.lock().unwrap();
            if s.status == "acting" {
                "idle".to_string()
            } else {
                s.status.clone()
            }
        };
        self.set_status("acting", None);

        for (i, a) in actions.iter().enumerate() {
            let ty = a.get("type").and_then(|v| v.as_str()).unwrap_or("");
            if self.session.lock().unwrap().cancel_requested {
                results.push(json!({ "index": i, "type": ty, "ok": false, "ms": 0, "error": { "code": "cancelled", "message": "cancelled by user" } }));
                all_ok = false;
                break;
            }
            let a0 = now_ms();
            let mut output = Value::Object(Map::new());
            let outcome: ComputerUseResult<()> = (|| {
                if self.config.policy.deny_actions.iter().any(|d| d == ty) {
                    return Err(ComputerUseError::new(
                        ErrorCode::PolicyDenied,
                        format!("action type \"{}\" is denied by policy.denyActions", ty),
                    ));
                }
                if ty == "wait" {
                    let ms = a.get("ms").and_then(|v| v.as_u64()).unwrap_or(0);
                    self.sleep_cancellable(ms)?;
                    output = json!({ "waited_ms": ms });
                } else if ty == "settle" {
                    match self.policy_decision(a) {
                        PolicyDecision::Allowed => {}
                        PolicyDecision::Denied(reason) => return Err(ComputerUseError::new(ErrorCode::PolicyDenied, reason)),
                    }
                    let opts = SettleOpts {
                        max_ms: a.get("max_ms").and_then(|v| v.as_u64()).unwrap_or(4000),
                        quiet_ms: a.get("quiet_ms").and_then(|v| v.as_u64()).unwrap_or(250),
                        poll_ms: a.get("poll_ms").and_then(|v| v.as_u64()).unwrap_or(120),
                    };
                    let wid = a.get("window_id").and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())));
                    let res = wait_for_settle(self.backend.as_ref(), wid, opts)?;
                    output = serde_json::to_value(&res).unwrap_or(Value::Null);
                } else {
                    match self.policy_decision(a) {
                        PolicyDecision::Allowed => {}
                        PolicyDecision::Denied(reason) => return Err(ComputerUseError::new(ErrorCode::PolicyDenied, reason)),
                    }
                    if self.config.policy.dry_run {
                        output = json!({ "dry_run": true });
                    } else {
                        output = self.backend.act(a)?;
                        if output.is_null() {
                            output = Value::Object(Map::new());
                        }
                    }
                }
                Ok(())
            })();
            let ms = now_ms() - a0;
            let window_id = a.get("window_id").cloned().unwrap_or(Value::Null);
            match outcome {
                Ok(()) => {
                    let mut r = Map::new();
                    r.insert("index".into(), json!(i));
                    r.insert("type".into(), json!(ty));
                    r.insert("ok".into(), json!(true));
                    r.insert("ms".into(), json!(ms));
                    let non_empty = output.as_object().map(|o| !o.is_empty()).unwrap_or(false);
                    if non_empty {
                        r.insert("output".into(), output.clone());
                    }
                    results.push(Value::Object(r));
                    self.audit.lock().unwrap().append(&json!({
                        "kind": "action", "type": ty, "ok": true, "ms": ms, "window_id": window_id, "action": a
                    }));
                }
                Err(err) => {
                    all_ok = false;
                    results.push(json!({
                        "index": i, "type": ty, "ok": false, "ms": ms,
                        "error": { "code": err.code, "message": err.message }
                    }));
                    self.audit.lock().unwrap().append(&json!({
                        "kind": "action", "type": ty, "ok": false, "ms": ms, "window_id": window_id,
                        "error": err.message, "action": a
                    }));
                    if stop_on_error {
                        break;
                    }
                }
            }
        }
        self.set_status(&prev_status, None);
        let total = now_ms() - t0;
        self.emit("act.done", &json!({ "ok": all_ok, "executed": results.len(), "ms": total }).as_object().cloned().unwrap());
        // Warm the observation cache for the window(s) the batch touched so the
        // agent's next read is instant (the helper round-trip happens while it thinks).
        let mut touched: Vec<i64> = Vec::new();
        for a in &actions {
            if let Some(w) = a.get("window_id").and_then(|v| v.as_i64()) {
                if !touched.contains(&w) {
                    touched.push(w);
                }
            }
        }
        if touched.is_empty() {
            if let Ok(ws) = self.backend.list_windows() {
                if let Some(f) = ws.iter().find(|w| w.focused) {
                    touched.push(f.id);
                }
            }
        }
        for w in touched {
            self.prefetch_state(w);
        }
        Ok(json!({ "ok": all_ok, "results": results, "ms": total }))
    }


    // ------------------------------------------------------------------ reader + flows
    //
    // page.read / page.find / flow.run — the Rust twins of the Node methods:
    // text-first, one-call browsing (see docs/PROTOCOL.md).

    fn resolve_target_window(&self, params: &Value) -> ComputerUseResult<i64> {
        if let Some(wid) = param_window_id(params)? {
            return Ok(wid);
        }
        let wins = self.backend.list_windows()?;
        // `window` is a string (app/title pattern) or {"app": "..."} — anything else is a caller mistake.
        let pat: Option<String> = match params.get("window") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.clone()),
            Some(Value::Object(o)) => o.get("app").and_then(|v| v.as_str()).map(|s| s.to_string()),
            Some(_) => {
                return Err(
                    ComputerUseError::new(ErrorCode::InvalidParams, "window: give a string or {\"app\": \"...\"}").with_rpc_code(-32602)
                );
            }
        };
        if let Some(pat) = pat {
            if !pat.is_empty() {
                for w in &wins {
                    if w.window_type != "desktop" && (match_pattern(&w.app, &pat) || match_pattern(&w.title, &pat)) {
                        return Ok(w.id);
                    }
                }
                let known: Vec<String> = wins.iter().map(|w| format!("{}:{}", w.id, w.app)).collect();
                let known = if known.is_empty() { "none".to_string() } else { known.join(", ") };
                return Err(ComputerUseError::new(
                    ErrorCode::WindowNotFound,
                    format!("no window matching \"{}\" (windows: {})", pat, known),
                ));
            }
        }
        let pick = wins
            .iter()
            .find(|w| w.focused)
            .or_else(|| wins.iter().find(|w| w.window_type == "normal"))
            .or_else(|| wins.first())
            .cloned();
        match pick {
            Some(w) => Ok(w.id),
            None => Err(ComputerUseError::new(ErrorCode::WindowNotFound, "no windows on the desktop")),
        }
    }

    /// Text-read state: served from the post-action prefetch when it is still valid.
    fn text_state(&self, window_id: i64) -> ComputerUseResult<WindowState> {
        let ver = self.state_version.load(Ordering::SeqCst);
        {
            let cache = self.state_cache.lock().unwrap();
            if let Some(c) = cache.get(&window_id) {
                if c.ver == ver && now_ms() - c.at <= c.ttl {
                    return Ok(c.state.clone());
                }
            }
        }
        let st = self.backend.get_window_state(Some(window_id), false, None, false)?;
        if self.state_version.load(Ordering::SeqCst) == ver {
            self.state_cache.lock().unwrap().insert(
                window_id,
                CachedState { ver, at: now_ms(), ttl: STATE_CACHE_TTL_MS, state: st.clone() },
            );
        }
        Ok(st)
    }

    /// Background prefetch of a window's accessibility state (best effort, version-guarded).
    fn prefetch_state(self: &Arc<Self>, window_id: i64) {
        if self.closing.load(Ordering::SeqCst) {
            return;
        }
        let ver = self.state_version.load(Ordering::SeqCst);
        let me = self.clone();
        thread::spawn(move || {
            if let Ok(st) = me.backend.get_window_state(Some(window_id), false, None, false) {
                if me.state_version.load(Ordering::SeqCst) == ver {
                    me.state_cache.lock().unwrap().insert(
                        window_id,
                        CachedState { ver, at: now_ms(), ttl: STATE_PREFETCH_TTL_MS, state: st },
                    );
                }
            }
        });
    }

    fn rpc_page_read(&self, params: &Value) -> ComputerUseResult<Value> {
        let window_id = self.resolve_target_window(params)?;
        let st = self.text_state(window_id)?;
        let ct = content_text(
            &st.ax_tree,
            clamp_int(params.get("max_lines"), 1, 2000, 300) as usize,
            clamp_int(params.get("max_chars"), 200, 200000, 24000) as usize,
        );
        Ok(json!({
            "window_id": st.window.id,
            "title": st.window.title,
            "app": st.window.app,
            "url": page_url(&st.ax_tree),
            "lines": ct.lines,
            "chars": ct.chars,
            "truncated": ct.truncated,
            "text": ct.text,
        }))
    }

    fn rpc_page_find(&self, params: &Value) -> ComputerUseResult<Value> {
        let query = params.get("query").and_then(|v| v.as_str()).unwrap_or("").to_string();
        if query.trim().is_empty() {
            return Err(ComputerUseError::new(ErrorCode::InvalidParams, "page.find: query is required").with_rpc_code(-32602));
        }
        let window_id = self.resolve_target_window(params)?;
        let st = self.text_state(window_id)?;
        let matches = find_nodes(&st.ax_tree, &query, clamp_int(params.get("max"), 1, 100, 20) as usize);
        Ok(json!({
            "window_id": st.window.id,
            "title": st.window.title,
            "query": query,
            "count": matches.len(),
            "matches": matches,
        }))
    }

    // ---- flow runner: steps + control flow (if / until / repeat) -------------

    /// Policy decision for one action. The target window is resolved before the gate —
    /// the backend's cache first, then a lookup that refreshes the window list — so
    /// `denyWindows`/`allowWindows` cannot be skipped by a stale cache.
    fn policy_decision(&self, action: &Value) -> PolicyDecision {
        let win = match action.get("window_id").and_then(|v| v.as_i64()) {
            Some(id) => match self.backend.cached_window(id) {
                Some(w) => Some(w),
                None => self
                    .backend
                    .list_windows()
                    .ok()
                    .and_then(|ws| ws.into_iter().find(|w| w.id == id)),
            },
            None => None,
        };
        if win.is_none() && action.get("window_id").is_some() && !self.config.policy.allow_windows.is_empty() {
            let id = action.get("window_id").and_then(|v| v.as_i64()).unwrap_or(0);
            return PolicyDecision::Denied(format!("window {} could not be resolved and policy.allowWindows is set", id));
        }
        evaluate_policy(&self.config.policy, action, win.as_ref())
    }

    fn flow_act(&self, ctx: &mut FlowCtx, action: &Value) -> ComputerUseResult<Value> {
        if let PolicyDecision::Denied(reason) = self.policy_decision(action) {
            return Err(ComputerUseError::new(ErrorCode::PolicyDenied, reason));
        }
        if self.config.policy.dry_run {
            return Ok(json!({ "dry_run": true }));
        }
        self.state_version.fetch_add(1, Ordering::SeqCst); // an action invalidates cached reads
        ctx.state_fresh = false;
        self.backend.act(action)
    }

    fn flow_get_state(&self, ctx: &mut FlowCtx) -> ComputerUseResult<WindowState> {
        let st = self.backend.get_window_state(Some(ctx.window_id), false, None, false)?;
        ctx.last_state = Some(st.clone());
        ctx.state_fresh = true;
        Ok(st)
    }

    fn flow_state(&self, ctx: &mut FlowCtx) -> ComputerUseResult<WindowState> {
        if ctx.state_fresh {
            if let Some(st) = &ctx.last_state {
                return Ok(st.clone());
            }
        }
        self.flow_get_state(ctx)
    }

    fn flow_cond_holds(&self, ctx: &mut FlowCtx, cond: &FlowCond) -> ComputerUseResult<bool> {
        let st = self.flow_state(ctx)?;
        Ok(match cond {
            FlowCond::Changed => {
                // `base_hash` is the last state the flow observed; it only advances on a
                // real change, so it must not be touched by flow_get_state.
                if ctx.base_hash.as_deref() == Some(st.ax.hash.as_str()) {
                    false
                } else {
                    ctx.base_hash = Some(st.ax.hash.clone());
                    true
                }
            }
            FlowCond::Exists(label) => pick_clickable(&find_nodes(&st.ax_tree, label, 40)).is_some(),
            FlowCond::Text(t) => content_text(&st.ax_tree, 2000, 200000).text.to_lowercase().contains(&t.to_lowercase()),
            FlowCond::Gone(t) => !content_text(&st.ax_tree, 2000, 200000).text.to_lowercase().contains(&t.to_lowercase()),
        })
    }

    /// Run a nested step list into its own sink. Returns the number of sub-steps executed,
    /// or a labelled error describing the failing child step.
    fn flow_sub(self: &Arc<Self>, ctx: &mut FlowCtx, list: &[Value], depth: usize, label: &str) -> ComputerUseResult<usize> {
        if depth > MAX_FLOW_DEPTH {
            return Err(ComputerUseError::new(
                ErrorCode::InvalidParams,
                format!("{}: nested too deep (max {})", label, MAX_FLOW_DEPTH),
            ));
        }
        let mut sink: Vec<Value> = Vec::new();
        let ok = self.flow_run_steps(ctx, list, depth, &mut sink);
        if !ok {
            if let Some(f) = sink.iter().find(|s| s.get("ok").and_then(|v| v.as_bool()) == Some(false)) {
                let ecode = f.get("error").and_then(|e| e.get("code")).and_then(|v| v.as_str()).unwrap_or("action_failed").to_string();
                let emsg = f.get("error").and_then(|e| e.get("message")).and_then(|v| v.as_str()).unwrap_or("step failed").to_string();
                let eidx = f.get("index").and_then(|v| v.as_i64()).unwrap_or(0);
                let eop = f.get("op").and_then(|v| v.as_str()).unwrap_or("?").to_string();
                let mut err = ComputerUseError::new(ErrorCode::ActionFailed, format!("{} step {} ({}): {}", label, eidx, eop, emsg));
                err.code = ecode;
                return Err(err);
            }
            return Err(ComputerUseError::new(ErrorCode::ActionFailed, format!("{}: step failed", label)));
        }
        Ok(sink.len())
    }

    fn flow_run_steps(self: &Arc<Self>, ctx: &mut FlowCtx, list: &[Value], depth: usize, sink: &mut Vec<Value>) -> bool {
        let mut all_ok = true;
        for (i, step) in list.iter().enumerate() {
            if ctx.executed >= MAX_FLOW_EXECUTED {
                sink.push(json!({
                    "index": i, "op": Value::Null, "ok": false, "ms": 0,
                    "error": { "code": "invalid_params", "message": format!("flow: step budget exceeded ({} executed steps)", MAX_FLOW_EXECUTED) }
                }));
                return false;
            }
            if self.session.lock().unwrap().cancel_requested {
                sink.push(json!({
                    "index": i, "op": Value::Null, "ok": false, "ms": 0,
                    "error": { "code": "cancelled", "message": "cancelled by user" }
                }));
                return false;
            }
            let entry = self.flow_one_step(ctx, step, i, depth);
            let ok = entry.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
            sink.push(entry);
            if !ok {
                all_ok = false;
                if ctx.stop_on_error {
                    break;
                }
            }
        }
        all_ok
    }

    fn flow_one_step(self: &Arc<Self>, ctx: &mut FlowCtx, step: &Value, i: usize, depth: usize) -> Value {
        const MUTATING: [&str; 6] = ["goto", "key", "type", "click_text", "click", "scroll"];
        let parsed = match normalize_flow_step(step) {
            Some(p) => p,
            None => {
                return json!({
                    "index": i, "op": Value::Null, "ok": false, "ms": 0,
                    "error": { "code": "invalid_params", "message": "flow: step must be {\"op\": value} or {\"op\": \"name\", ...params}" }
                });
            }
        };
        let (op, arg) = parsed;
        let s0 = now_ms();
        ctx.executed += 1;
        match self.flow_step_body(ctx, &op, &arg, depth) {
            Ok(step_out) => {
                let ms = now_ms() - s0;
                if MUTATING.contains(&op.as_str()) {
                    self.audit.lock().unwrap().append(&json!({ "kind": "flow", "op": op, "ok": true, "ms": ms, "window_id": ctx.window_id }));
                }
                let mut entry = Map::new();
                entry.insert("index".into(), json!(i));
                entry.insert("op".into(), Value::String(op));
                entry.insert("ok".into(), json!(true));
                entry.insert("ms".into(), json!(ms));
                if let Some(so) = step_out {
                    if so.as_object().map(|o| !o.is_empty()).unwrap_or(false) {
                        entry.insert("output".into(), so);
                    }
                }
                Value::Object(entry)
            }
            Err(err) => {
                let ms = now_ms() - s0;
                if MUTATING.contains(&op.as_str()) {
                    self.audit.lock().unwrap().append(&json!({ "kind": "flow", "op": op, "ok": false, "ms": ms, "window_id": ctx.window_id, "error": err.message }));
                }
                json!({
                    "index": i, "op": op, "ok": false, "ms": ms,
                    "error": { "code": err.code, "message": err.message }
                })
            }
        }
    }

    fn flow_step_body(self: &Arc<Self>, ctx: &mut FlowCtx, op: &str, arg: &Value, depth: usize) -> ComputerUseResult<Option<Value>> {
        let a: Option<&Map<String, Value>> = arg.as_object();
        let window_id = ctx.window_id;
        match op {
            "goto" => {
                let url = match arg {
                    Value::String(s) => s.clone(),
                    _ => a.and_then(|m| m.get("url")).and_then(|v| v.as_str()).unwrap_or("").to_string(),
                };
                if url.is_empty() {
                    return Err(ComputerUseError::new(ErrorCode::InvalidParams, "goto: url is required"));
                }
                self.flow_act(ctx, &json!({ "type": "press_key", "key": if cfg!(target_os = "macos") { "cmd+l" } else { "ctrl+l" }, "window_id": window_id }))?;
                sleep_ms(120);
                if is_printable_ascii(&url) {
                    self.flow_act(ctx, &json!({ "type": "type_characters", "text": url, "window_id": window_id }))?;
                } else {
                    self.flow_act(ctx, &json!({ "type": "type_text", "text": url, "window_id": window_id }))?;
                }
                self.flow_act(ctx, &json!({ "type": "press_key", "key": "Return", "window_id": window_id }))?;
                Ok(Some(json!({ "url": url })))
            }
            "key" => {
                let key = match arg {
                    Value::String(s) => s.clone(),
                    _ => a.and_then(|m| m.get("key")).and_then(|v| v.as_str()).unwrap_or("").to_string(),
                };
                if key.is_empty() {
                    return Err(ComputerUseError::new(ErrorCode::InvalidParams, "key: key is required"));
                }
                self.flow_act(ctx, &json!({ "type": "press_key", "key": key, "window_id": window_id }))?;
                Ok(Some(json!({ "key": key })))
            }
            "type" => {
                let text = match arg {
                    Value::String(s) => s.clone(),
                    _ => a.and_then(|m| m.get("text")).and_then(|v| v.as_str()).unwrap_or("").to_string(),
                };
                if text.is_empty() {
                    return Err(ComputerUseError::new(ErrorCode::InvalidParams, "type: text is required"));
                }
                if is_printable_ascii(&text) {
                    self.flow_act(ctx, &json!({ "type": "type_characters", "text": text, "window_id": window_id }))?;
                } else {
                    self.flow_act(ctx, &json!({ "type": "type_text", "text": text, "window_id": window_id }))?;
                }
                Ok(Some(json!({ "typed": text.chars().count() })))
            }
            "click_text" => {
                let needle = match arg {
                    Value::String(s) => s.clone(),
                    _ => {
                        let t = a.and_then(|m| m.get("text")).and_then(|v| v.as_str()).unwrap_or("");
                        if t.is_empty() {
                            a.and_then(|m| m.get("match")).and_then(|v| v.as_str()).unwrap_or("").to_string()
                        } else {
                            t.to_string()
                        }
                    }
                };
                if needle.is_empty() {
                    return Err(ComputerUseError::new(ErrorCode::InvalidParams, "click_text: text is required"));
                }
                let st = self.backend.get_window_state(Some(window_id), false, None, false)?;
                let hits = find_nodes(&st.ax_tree, &needle, 40);
                let target = match pick_clickable(&hits) {
                    Some(t) => t,
                    None => {
                        return Err(ComputerUseError::new(
                            ErrorCode::ActionFailed,
                            format!("click_text: no clickable element matches \"{}\"", needle),
                        ));
                    }
                };
                let eid = target.get("element_id").and_then(|v| v.as_str()).map(|s| s.to_string());
                let eid = match eid {
                    Some(e) => e,
                    None => {
                        return Err(ComputerUseError::new(
                            ErrorCode::ActionFailed,
                            format!("click_text: \"{}\" has no element id", target.get("name").and_then(|v| v.as_str()).unwrap_or("")),
                        ));
                    }
                };
                self.flow_act(ctx, &json!({ "type": "click", "window_id": window_id, "element_id": eid, "button": "left", "count": 1 }))?;
                Ok(Some(json!({
                    "clicked": target.get("name").cloned().unwrap_or(Value::Null),
                    "role": target.get("role").cloned().unwrap_or(Value::Null),
                    "element_id": eid,
                })))
            }
            "click" => {
                let x = a.and_then(|m| m.get("x")).and_then(value_f64);
                let y = a.and_then(|m| m.get("y")).and_then(value_f64);
                let (x, y) = match (x, y) {
                    (Some(x), Some(y)) if x.is_finite() && y.is_finite() => (x, y),
                    _ => return Err(ComputerUseError::new(ErrorCode::InvalidParams, "click: x and y are required")),
                };
                self.flow_act(ctx, &json!({ "type": "click", "window_id": window_id, "x": x, "y": y, "button": "left", "count": 1 }))?;
                Ok(Some(json!({ "x": x, "y": y })))
            }
            "scroll" => {
                let dir = match arg {
                    Value::String(s) => s.clone(),
                    _ => a.and_then(|m| m.get("direction")).and_then(|v| v.as_str()).unwrap_or("").to_string(),
                };
                if !["up", "down", "left", "right"].contains(&dir.as_str()) {
                    return Err(ComputerUseError::new(ErrorCode::InvalidParams, "scroll: direction must be up|down|left|right"));
                }
                let pixels = clamp_int(a.and_then(|m| m.get("pixels")), 1, 20000, 240);
                let mut act = Map::new();
                act.insert("type".into(), json!("scroll"));
                act.insert("direction".into(), Value::String(dir.clone()));
                act.insert("pixels".into(), json!(pixels));
                act.insert("window_id".into(), json!(window_id));
                if let Some(m) = a {
                    if let (Some(x), Some(y)) = (m.get("x"), m.get("y")) {
                        act.insert("x".into(), x.clone());
                        act.insert("y".into(), y.clone());
                    }
                    if let Some(eid) = m.get("element_id").and_then(|v| v.as_str()) {
                        act.insert("element_id".into(), json!(eid));
                    }
                }
                self.flow_act(ctx, &Value::Object(act))?;
                Ok(Some(json!({ "direction": dir, "pixels": pixels })))
            }
            "wait" => {
                let w: Map<String, Value> = match arg {
                    Value::String(s) => {
                        let mut m = Map::new();
                        m.insert("text".into(), Value::String(s.clone()));
                        m
                    }
                    Value::Number(n) => {
                        let mut m = Map::new();
                        m.insert("ms".into(), Value::Number(n.clone()));
                        m
                    }
                    _ => a.cloned().unwrap_or_default(),
                };
                let has_text = w.get("text").map(|v| !v.is_null()).unwrap_or(false);
                let gone = w.get("gone").and_then(|v| v.as_str()).map(|s| s.to_string());
                let changed = w.get("changed").map(|v| v.as_bool() == Some(true)).unwrap_or(false);
                if !has_text && gone.is_none() && !changed {
                    if let Some(ms) = w.get("ms") {
                        let ms = (value_f64(ms).unwrap_or(0.0).clamp(0.0, 60000.0)) as u64;
                        self.sleep_cancellable(ms)?;
                        ctx.state_fresh = false;
                        return Ok(Some(json!({ "slept_ms": ms })));
                    }
                    return Err(ComputerUseError::new(
                        ErrorCode::InvalidParams,
                        "wait: give {\"text\": \"...\"}, {\"gone\": \"...\"} or {\"changed\": true}",
                    ));
                }
                let timeout = clamp_int(w.get("timeout_ms"), 1, 60000, 8000) as i64;
                let poll = clamp_int(w.get("poll_ms"), 20, 5000, 100) as u64;
                let needle = w.get("text").map(|v| value_str(v).to_lowercase());
                let gone_needle = gone.as_ref().map(|s| s.to_lowercase());
                let t1 = now_ms();
                let mut matched = false;
                loop {
                    let st = self.backend.get_window_state(Some(window_id), false, None, false)?;
                    if changed {
                        if ctx.base_hash.as_deref() != Some(st.ax.hash.as_str()) {
                            ctx.base_hash = Some(st.ax.hash.clone());
                            ctx.last_state = Some(st);
                            ctx.state_fresh = true;
                            matched = true;
                            break;
                        }
                    } else {
                        let ct = content_text(&st.ax_tree, 2000, 200000);
                        let low = ct.text.to_lowercase();
                        let hit = match &gone_needle {
                            Some(g) => !low.contains(g),
                            None => low.contains(needle.as_deref().unwrap_or("")),
                        };
                        if hit {
                            ctx.base_hash = Some(st.ax.hash.clone());
                            ctx.last_state = Some(st);
                            ctx.state_fresh = true;
                            matched = true;
                            break;
                        }
                    }
                    let left = timeout - (now_ms() - t1);
                    if left <= 0 {
                        break;
                    }
                    self.sleep_cancellable((poll as i64).min(left.max(1)) as u64)?;
                }
                if !matched {
                    let what = if changed {
                        "window did not change".to_string()
                    } else if let Some(g) = &gone {
                        format!("text \"{}\" still present", g)
                    } else {
                        format!("text \"{}\" not found", w.get("text").map(value_str).unwrap_or_default())
                    };
                    return Err(ComputerUseError::new(ErrorCode::Timeout, format!("wait: {} within {} ms", what, timeout)));
                }
                Ok(Some(if changed {
                    json!({ "changed": true })
                } else if let Some(g) = &gone {
                    json!({ "gone": g })
                } else {
                    json!({ "text": w.get("text").cloned().unwrap_or(Value::Null) })
                }))
            }
            "read" => {
                let st = self.flow_state(ctx)?;
                let ml = a.and_then(|m| m.get("max_lines").or_else(|| m.get("max")));
                let ct = content_text(
                    &st.ax_tree,
                    clamp_int(ml, 1, 2000, 300) as usize,
                    clamp_int(a.and_then(|m| m.get("max_chars")), 200, 200000, 24000) as usize,
                );
                ctx.last_text = Some(ct.text.clone());
                ctx.data.insert("text".into(), Value::String(ct.text.clone()));
                ctx.data.insert("title".into(), Value::String(st.window.title.clone()));
                if !st.window.app.is_empty() {
                    ctx.data.insert("app".into(), Value::String(st.window.app.clone()));
                }
                if let Some(u) = page_url(&st.ax_tree) {
                    ctx.data.insert("url".into(), Value::String(u));
                }
                Ok(Some(json!({ "lines": ct.lines, "chars": ct.chars, "truncated": ct.truncated })))
            }
            "extract" => {
                let regex = a.and_then(|m| m.get("regex")).and_then(|v| v.as_str()).unwrap_or("");
                if regex.is_empty() {
                    return Err(ComputerUseError::new(ErrorCode::InvalidParams, "extract: regex is required"));
                }
                if ctx.last_text.is_none() || !ctx.state_fresh {
                    // No read yet, or the UI changed since the last one: read the live tree.
                    let st = self.flow_state(ctx)?;
                    ctx.last_text = Some(content_text(&st.ax_tree, 2000, 200000).text);
                }
                let flags = a.and_then(|m| m.get("flags")).and_then(|v| v.as_str()).unwrap_or("");
                let flags: String = flags.chars().filter(|c| *c != 'g').collect();
                // no flags → case-sensitive, like JS `new RegExp(regex, "")`
                let mut prefix = String::new();
                for f in flags.chars() {
                    match f {
                        'i' => prefix.push_str("(?i)"),
                        'm' => prefix.push_str("(?m)"),
                        's' => prefix.push_str("(?s)"),
                        _ => {}
                    }
                }
                let re = match regex::Regex::new(&format!("{}{}", prefix, regex)) {
                    Ok(r) => r,
                    Err(e) => return Err(ComputerUseError::new(ErrorCode::InvalidParams, format!("extract: bad regex: {}", e))),
                };
                // A negative group never matches (JS: m[-1] is undefined) — unlike clamping to 0.
                let group = match a.and_then(|m| m.get("group")).and_then(|v| v.as_i64()).unwrap_or(0) {
                    g if g < 0 => usize::MAX,
                    g => g as usize,
                };
                let limit = clamp_int(a.and_then(|m| m.get("max")), 1, 200, 10) as usize;
                let text = ctx.last_text.clone().unwrap_or_default();
                let mut matches: Vec<Value> = Vec::new();
                for caps in re.captures_iter(&text) {
                    if let Some(m) = caps.get(group) {
                        matches.push(Value::String(m.as_str().trim().to_string()));
                    }
                    if matches.len() >= limit {
                        break;
                    }
                }
                ctx.data.insert("matches".into(), Value::Array(matches.clone()));
                Ok(Some(json!({ "count": matches.len() })))
            }
            "screenshot" => {
                let shot = self.backend.get_screenshot(Some(window_id))?;
                let seq = self.next_seq();
                let meta = self.frames.lock().unwrap().save(seq, &shot.bytes, now_ms())?;
                let entry = json!({
                    "seq": seq, "path": meta.path, "mime": meta.mime,
                    "width": meta.width, "height": meta.height, "bytes": meta.bytes
                });
                let mut list = ctx.data.get("screenshots").and_then(|v| v.as_array()).cloned().unwrap_or_default();
                list.push(entry);
                ctx.data.insert("screenshots".into(), Value::Array(list));
                Ok(Some(json!({ "seq": seq, "path": meta.path })))
            }
            "sleep" => {
                let ms = match arg {
                    Value::Number(n) => n.as_f64().unwrap_or(0.0),
                    _ => a.and_then(|m| m.get("ms")).and_then(|v| v.as_f64()).unwrap_or(0.0),
                };
                let ms = (ms.clamp(0.0, 60000.0)) as u64;
                self.sleep_cancellable(ms)?;
                ctx.state_fresh = false;
                Ok(Some(json!({ "slept_ms": ms })))
            }
            "if" => {
                let cond_val = match a.and_then(|m| m.get("if")) {
                    Some(v) => v.clone(),
                    None => arg.clone(),
                };
                let cond = match parse_flow_cond(&cond_val) {
                    Some(c) => c,
                    None => {
                        return Err(ComputerUseError::new(
                            ErrorCode::InvalidParams,
                            "if: condition must be a string or {\"text\"|\"gone\"|\"exists\": \"...\"} / {\"changed\": true}",
                        ));
                    }
                };
                let then_list = a.and_then(|m| m.get("then"));
                let else_list = a.and_then(|m| m.get("else"));
                if then_list.is_none() && else_list.is_none() {
                    return Err(ComputerUseError::new(ErrorCode::InvalidParams, "if: give then: [...] and/or else: [...]"));
                }
                if let Some(t) = then_list {
                    if !t.is_array() {
                        return Err(ComputerUseError::new(ErrorCode::InvalidParams, "if: then must be an array of steps"));
                    }
                }
                if let Some(e) = else_list {
                    if !e.is_array() {
                        return Err(ComputerUseError::new(ErrorCode::InvalidParams, "if: else must be an array of steps"));
                    }
                }
                let holds = self.flow_cond_holds(ctx, &cond)?;
                let branch = if holds { "then" } else { "else" };
                let list: Vec<Value> = if holds {
                    then_list.and_then(|v| v.as_array()).cloned().unwrap_or_default()
                } else {
                    else_list.and_then(|v| v.as_array()).cloned().unwrap_or_default()
                };
                let label = format!("if/{}", branch);
                let n = self.flow_sub(ctx, &list, depth + 1, &label)?;
                Ok(Some(json!({ "branch": branch, "cond": flow_cond_label(&cond), "steps": n })))
            }
            "until" => {
                let cond_val = a.and_then(|m| m.get("until")).cloned().unwrap_or(Value::Null);
                let cond = match parse_flow_cond(&cond_val) {
                    Some(c) => c,
                    None => {
                        return Err(ComputerUseError::new(
                            ErrorCode::InvalidParams,
                            "until: condition must be a string or {\"text\"|\"gone\"|\"exists\": \"...\"} / {\"changed\": true}",
                        ));
                    }
                };
                let list: Vec<Value> = a.and_then(|m| m.get("steps")).and_then(|v| v.as_array()).cloned().unwrap_or_default();
                if list.is_empty() {
                    return Err(ComputerUseError::new(ErrorCode::InvalidParams, "until: steps must be a non-empty array"));
                }
                let timeout = clamp_int(a.and_then(|m| m.get("timeout_ms")), 1, 60000, 8000) as i64;
                let poll = clamp_int(a.and_then(|m| m.get("poll_ms")), 20, 5000, 100) as u64;
                let max = clamp_int(a.and_then(|m| m.get("max")), 1, 200, 100) as i64;
                let t1 = now_ms();
                let mut iterations: i64 = 0;
                let mut matched = false;
                loop {
                    if self.flow_cond_holds(ctx, &cond)? {
                        matched = true;
                        break;
                    }
                    if iterations >= max || now_ms() - t1 >= timeout {
                        break;
                    }
                    let label = format!("until iteration {}", iterations + 1);
                    self.flow_sub(ctx, &list, depth + 1, &label)?;
                    iterations += 1;
                    let left = timeout - (now_ms() - t1);
                    self.sleep_cancellable((poll as i64).min(left.max(1)) as u64)?;
                }
                if !matched {
                    return Err(ComputerUseError::new(
                        ErrorCode::Timeout,
                        format!("until: {} not met within {} ms ({} iteration(s))", flow_cond_label(&cond), timeout, iterations),
                    ));
                }
                Ok(Some(json!({ "iterations": iterations, "matched": true })))
            }
            "repeat" => {
                let n = match a.and_then(|m| m.get("repeat")).and_then(|v| v.as_i64()) {
                    Some(n) if (1..=200).contains(&n) => n,
                    _ => return Err(ComputerUseError::new(ErrorCode::InvalidParams, "repeat: count must be an integer 1..200")),
                };
                let list: Vec<Value> = a.and_then(|m| m.get("steps")).and_then(|v| v.as_array()).cloned().unwrap_or_default();
                if list.is_empty() {
                    return Err(ComputerUseError::new(ErrorCode::InvalidParams, "repeat: steps must be a non-empty array"));
                }
                for k in 0..n {
                    let label = format!("repeat iteration {}", k + 1);
                    self.flow_sub(ctx, &list, depth + 1, &label)?;
                }
                Ok(Some(json!({ "repeated": n })))
            }
            other => Err(ComputerUseError::new(
                ErrorCode::InvalidParams,
                format!(
                    "flow: unknown step \"{}\" (goto|wait|read|extract|click_text|click|scroll|key|type|screenshot|sleep|if|until|repeat)",
                    other
                ),
            )),
        }
    }

    fn rpc_flow(self: &Arc<Self>, params: &Value) -> ComputerUseResult<Value> {
        let steps: Vec<Value> = match params.get("steps").and_then(|v| v.as_array()) {
            Some(a) if !a.is_empty() => a.clone(),
            _ => {
                return Err(ComputerUseError::new(ErrorCode::InvalidParams, "flow.run: steps must be a non-empty array").with_rpc_code(-32602));
            }
        };
        if steps.len() > 80 {
            return Err(ComputerUseError::new(ErrorCode::InvalidParams, "flow.run: too many steps (max 80)").with_rpc_code(-32602));
        }
        let window_id = self.resolve_target_window(params)?;
        let stop_on_error = params.get("stop_on_error").map(|v| v.as_bool() != Some(false)).unwrap_or(true);
        let t0 = now_ms();
        let mut ctx = FlowCtx {
            window_id,
            data: Map::new(),
            last_text: None,
            base_hash: None,
            last_state: None,
            state_fresh: false,
            executed: 0,
            stop_on_error,
        };
        // baseline hash for {wait:{changed:true}}
        if let Ok(st) = self.backend.get_window_state(Some(window_id), false, None, false) {
            ctx.base_hash = Some(st.ax.hash.clone());
            ctx.last_state = Some(st);
            ctx.state_fresh = true;
        }
        let mut results: Vec<Value> = Vec::new();
        let prev_status = {
            let s = self.session.lock().unwrap();
            if s.status == "acting" {
                "idle".to_string()
            } else {
                s.status.clone()
            }
        };
        self.set_status("acting", None);
        let ok = self.flow_run_steps(&mut ctx, &steps, 0, &mut results);
        self.set_status(&prev_status, None);
        self.prefetch_state(window_id); // warm the observation cache for whatever the agent reads next
        Ok(json!({
            "ok": ok,
            "ms": now_ms() - t0,
            "window_id": window_id,
            "steps": results,
            "data": Value::Object(ctx.data),
        }))
    }

}

fn clamp_int(v: Option<&Value>, lo: i64, hi: i64, dflt: i64) -> i64 {
    let n = match v {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok(),
        Some(Value::Bool(b)) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    };
    match n {
        Some(x) if x.is_finite() => x.round().clamp(lo as f64, hi as f64) as i64,
        _ => dflt,
    }
}

fn value_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn value_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn is_printable_ascii(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| (c as u32) >= 0x20 && (c as u32) <= 0x7e)
}

/// A flow step is {"op": value} or {"op": "name", ...params}.
fn normalize_flow_step(step: &Value) -> Option<(String, Value)> {
    let obj = step.as_object()?;
    if let Some(op) = obj.get("op").and_then(|v| v.as_str()) {
        let mut rest = Map::new();
        for (k, v) in obj {
            if k != "op" {
                rest.insert(k.clone(), v.clone());
            }
        }
        return Some((op.to_string(), Value::Object(rest)));
    }
    if obj.len() == 1 {
        let (k, v) = obj.iter().next()?;
        return Some((k.clone(), v.clone()));
    }
    // control steps carry their own keys: if{then,else} · until{steps,…} · repeat{steps}
    const CONTROL: [(&str, &[&str]); 3] = [
        ("if", &["if", "then", "else"]),
        ("until", &["until", "steps", "timeout_ms", "poll_ms", "max"]),
        ("repeat", &["repeat", "steps"]),
    ];
    for (op, allowed) in CONTROL {
        if obj.contains_key(op) && obj.keys().all(|k| allowed.contains(&k.as_str())) {
            return Some((op.to_string(), step.clone()));
        }
    }
    None
}

fn parse_body(body: &[u8]) -> ComputerUseResult<Value> {
    if body.is_empty() {
        return Ok(json!({}));
    }
    if body.len() > MAX_BODY_BYTES {
        return Err(ComputerUseError::new(ErrorCode::InvalidRequest, "request body too large"));
    }
    serde_json::from_slice::<Value>(body)
        .map_err(|_| ComputerUseError::new(ErrorCode::ParseError, "invalid JSON body").with_rpc_code(-32700))
}
