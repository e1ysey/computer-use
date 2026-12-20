//! Computer Use client — line-delimited JSON-RPC over the daemon's unix socket.
//!
//! This mirrors `src/sdk/client.mjs`: same socket paths, same wire format, same
//! typed helpers, plus `ensure_daemon()` which spawns the `computer-used` binary
//! when no daemon is reachable.

use serde_json::{json, Map, Value};
use std::collections::VecDeque;
use std::env;
use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use computer_use_core::transport::Stream;

pub const VERSION: &str = "0.1.0";
pub const PROTOCOL: &str = "computer-use/1";
pub const NAME: &str = "computer-use";
pub const SERVER_NAME: &str = "computer-used";

pub const DEFAULT_TIMEOUT_MS: u64 = 60_000;
pub const WINDOW_STATE_TIMEOUT_MS: u64 = 120_000;
pub const ACT_TIMEOUT_MS: u64 = 300_000;
pub const SPAWN_TIMEOUT_MS: u64 = 20_000;

/// Error code strings shared with the daemon (`src/shared/errors.js`).
pub mod codes {
    pub const PARSE_ERROR: &str = "parse_error";
    pub const INVALID_REQUEST: &str = "invalid_request";
    pub const METHOD_NOT_FOUND: &str = "method_not_found";
    pub const INVALID_PARAMS: &str = "invalid_params";
    pub const INTERNAL: &str = "internal_error";
    pub const BACKEND_UNAVAILABLE: &str = "backend_unavailable";
    pub const WINDOW_NOT_FOUND: &str = "window_not_found";
    pub const ACTION_FAILED: &str = "action_failed";
    pub const UNSUPPORTED: &str = "unsupported";
    pub const POLICY_DENIED: &str = "policy_denied";
    pub const CANCELLED: &str = "cancelled";
    pub const TIMEOUT: &str = "timeout";
    pub const DAEMON_UNAVAILABLE: &str = "daemon_unavailable";
}

pub fn rpc_code_for(code: &str) -> i64 {
    match code {
        codes::PARSE_ERROR => -32700,
        codes::INVALID_REQUEST => -32600,
        codes::METHOD_NOT_FOUND => -32601,
        codes::INVALID_PARAMS => -32602,
        codes::INTERNAL => -32603,
        _ => -32000,
    }
}

// ------------------------------------------------------------------ paths
// Mirrors src/shared/paths.js.

fn nonempty_env(key: &str) -> Option<std::ffi::OsString> {
    env::var_os(key).and_then(|v| if v.is_empty() { None } else { Some(v) })
}

fn uid() -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        return std::fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(0);
    }
    #[cfg(not(unix))]
    {
        0
    }
}

pub fn home_dir() -> PathBuf {
    #[cfg(windows)]
    if let Some(v) = nonempty_env("USERPROFILE") {
        return PathBuf::from(v);
    }
    nonempty_env("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

pub fn runtime_dir() -> PathBuf {
    if let Some(v) = nonempty_env("COMPUTER_USE_RUNTIME_DIR") {
        return PathBuf::from(v);
    }
    if let Some(v) = nonempty_env("XDG_RUNTIME_DIR") {
        return PathBuf::from(v).join("computer-use");
    }
    env::temp_dir().join(format!("computer-use-{}", uid()))
}

pub fn state_dir() -> PathBuf {
    if let Some(v) = nonempty_env("COMPUTER_USE_STATE_DIR") {
        return PathBuf::from(v);
    }
    let base = nonempty_env("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".local").join("state"));
    base.join("computer-use")
}

pub fn config_dir() -> PathBuf {
    if let Some(v) = nonempty_env("COMPUTER_USE_CONFIG_DIR") {
        return PathBuf::from(v);
    }
    let base = nonempty_env("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".config"));
    base.join("computer-use")
}

pub fn socket_path() -> PathBuf {
    #[cfg(windows)]
    {
        return PathBuf::from(computer_use_core::paths::win_pipe_name());
    }
    #[cfg(not(windows))]
    {
        runtime_dir().join("computer-used.sock")
    }
}

pub fn daemon_info_path() -> PathBuf {
    runtime_dir().join("daemon.json")
}

pub fn frames_dir() -> PathBuf {
    runtime_dir().join("frames")
}

pub fn logs_dir() -> PathBuf {
    state_dir().join("logs")
}

pub fn audit_path() -> PathBuf {
    state_dir().join("audit.jsonl")
}

pub fn config_path() -> PathBuf {
    if let Some(v) = nonempty_env("COMPUTER_USE_CONFIG") {
        return PathBuf::from(v);
    }
    config_dir().join("config.json")
}

/// Read `daemon.json` if it exists and parses as JSON (mirrors `readDaemonInfo`).
pub fn read_daemon_info() -> Option<Value> {
    let text = std::fs::read_to_string(daemon_info_path()).ok()?;
    serde_json::from_str(&text).ok()
}

// ------------------------------------------------------------------ errors

#[derive(Debug, Clone, PartialEq)]
pub struct ClientError {
    pub code: String,
    pub rpc_code: i64,
    pub message: String,
    pub data: Option<Value>,
}

impl ClientError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            code: code.to_string(),
            rpc_code: rpc_code_for(code),
            message,
            data: None,
        }
    }

    pub fn with_data(code: &str, message: impl Into<String>, data: Option<Value>) -> Self {
        let mut e = Self::new(code, message);
        e.data = data;
        e
    }

    pub fn daemon_unavailable(message: impl Into<String>) -> Self {
        Self::new(codes::DAEMON_UNAVAILABLE, message)
    }

    pub fn timeout(message: impl Into<String>) -> Self {
        Self::new(codes::TIMEOUT, message)
    }

    /// Convert a JSON-RPC error object into a ClientError the same way the JS
    /// client does: the logical code/message come from `error.data` when
    /// present, falling back to the JSON-RPC error fields.
    pub fn from_rpc_error(err: &Value) -> Self {
        let data = err.get("data").cloned();
        let data_obj = data.as_ref().and_then(|v| v.as_object());
        let code = data_obj
            .and_then(|o| o.get("code"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| codes::INTERNAL.to_string());
        let data_message = data_obj
            .and_then(|o| o.get("message"))
            .and_then(|v| v.as_str());
        let top_message = err
            .get("message")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty());
        let message = top_message
            .or(data_message)
            .unwrap_or("request failed")
            .to_string();
        let rpc_code = err
            .get("code")
            .and_then(|v| v.as_i64())
            .unwrap_or_else(|| rpc_code_for(&code));
        Self {
            code,
            rpc_code,
            message,
            data,
        }
    }
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl Error for ClientError {}

// ------------------------------------------------------------------ client

enum LineRead {
    Line(String),
    Timeout,
    Eof,
}

pub struct Client {
    writer: Option<Stream>,
    reader: Stream,
    buf: Vec<u8>,
    eof: bool,
    next_id: i64,
    timeout_ms: u64,
    events: VecDeque<Value>,
    closed: bool,
}

impl Client {
    /// Connect to a daemon socket (unix socket on POSIX, named pipe on Windows).
    pub fn connect(socket_path: &Path) -> Result<Client, ClientError> {
        let err_msg = format!("daemon not reachable at {}", socket_path.display());
        let stream = Stream::connect(socket_path)
            .map_err(|_| ClientError::daemon_unavailable(err_msg.clone()))?;
        let reader = stream
            .try_clone()
            .map_err(|_| ClientError::daemon_unavailable(err_msg))?;
        Ok(Client {
            writer: Some(stream),
            reader,
            buf: Vec::new(),
            eof: false,
            next_id: 1,
            timeout_ms: DEFAULT_TIMEOUT_MS,
            events: VecDeque::new(),
            closed: false,
        })
    }

    pub fn set_timeout_ms(&mut self, timeout_ms: u64) {
        self.timeout_ms = timeout_ms;
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Read one newline-terminated line, preserving any partial bytes in
    /// `self.buf` if the read deadline expires.
    fn read_line_until(&mut self, deadline: Option<Instant>) -> LineRead {
        loop {
            if let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
                let line_bytes: Vec<u8> = self.buf.drain(..=pos).collect();
                let end = line_bytes.len().saturating_sub(1);
                let s = String::from_utf8_lossy(&line_bytes[..end])
                    .trim()
                    .to_string();
                return LineRead::Line(s);
            }
            if self.eof {
                return LineRead::Eof;
            }
            let wait = match deadline {
                Some(d) => {
                    let now = Instant::now();
                    if now >= d {
                        return LineRead::Timeout;
                    }
                    d.saturating_duration_since(now)
                }
                None => Duration::from_millis(250),
            };
            // Avoid zero-duration read timeouts (some platforms treat 0 as no timeout).
            let wait = if wait.is_zero() {
                Duration::from_millis(1)
            } else {
                wait
            };
            let mut tmp = [0u8; 8192];
            match self.reader.read_timeout(&mut tmp, wait) {
                Ok(0) => {
                    self.eof = true;
                    return LineRead::Eof;
                }
                Ok(n) => {
                    self.buf.extend_from_slice(&tmp[..n]);
                }
                Err(ref e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    if let Some(d) = deadline {
                        if Instant::now() >= d {
                            return LineRead::Timeout;
                        }
                    }
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => {
                    self.eof = true;
                    return LineRead::Eof;
                }
            }
        }
    }

    pub fn call(&mut self, method: &str, params: Value) -> Result<Value, ClientError> {
        self.call_timeout(method, params, None)
    }

    pub fn call_timeout(
        &mut self,
        method: &str,
        params: Value,
        timeout_ms: Option<u64>,
    ) -> Result<Value, ClientError> {
        if self.closed || self.writer.is_none() {
            return Err(ClientError::daemon_unavailable("not connected"));
        }
        let id = self.next_id;
        self.next_id += 1;
        let ms = timeout_ms.unwrap_or(self.timeout_ms);
        let request = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let mut line = serde_json::to_vec(&request)
            .map_err(|e| ClientError::new(codes::INTERNAL, format!("failed to encode request: {}", e)))?;
        line.push(b'\n');
        {
            let writer = match self.writer.as_mut() {
                Some(w) => w,
                None => return Err(ClientError::daemon_unavailable("not connected")),
            };
            if let Err(err) = writer.write_all(&line).and_then(|_| writer.flush()) {
                return Err(ClientError::daemon_unavailable(format!(
                    "failed to send request: {}",
                    err
                )));
            }
        }
        let deadline = Instant::now() + Duration::from_millis(ms);
        loop {
            match self.read_line_until(Some(deadline)) {
                LineRead::Line(line) => {
                    if line.is_empty() {
                        continue;
                    }
                    let msg: Value = match serde_json::from_str(&line) {
                        Ok(v) => v,
                        Err(_) => continue,
                    };
                    let is_response = msg.get("id").and_then(|v| v.as_i64()) == Some(id);
                    if is_response {
                        if let Some(err) = msg.get("error") {
                            if !err.is_null() {
                                return Err(ClientError::from_rpc_error(err));
                            }
                        }
                        return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
                    } else if msg.get("method").and_then(|v| v.as_str()) == Some("event") {
                        if let Some(params) = msg.get("params") {
                            self.events.push_back(params.clone());
                        }
                    }
                }
                LineRead::Timeout => {
                    return Err(ClientError::timeout(format!(
                        "request timed out after {}ms: {}",
                        ms, method
                    )));
                }
                LineRead::Eof => {
                    return Err(ClientError::daemon_unavailable("daemon connection closed"));
                }
            }
        }
    }

    /// Wait for the next daemon `event` notification (`{"type":"obs.frame",...}`).
    /// Returns `Ok(None)` if `timeout_ms` elapses without an event.
    pub fn poll_event(&mut self, timeout_ms: u64) -> Result<Option<Value>, ClientError> {
        if let Some(ev) = self.events.pop_front() {
            return Ok(Some(ev));
        }
        if self.closed {
            return Err(ClientError::daemon_unavailable("daemon connection closed"));
        }
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        loop {
            match self.read_line_until(Some(deadline)) {
                LineRead::Line(line) => {
                    if line.is_empty() {
                        continue;
                    }
                    let msg: Value = match serde_json::from_str(&line) {
                        Ok(v) => v,
                        Err(_) => continue,
                    };
                    if msg.get("method").and_then(|v| v.as_str()) == Some("event") {
                        if let Some(params) = msg.get("params") {
                            return Ok(Some(params.clone()));
                        }
                    }
                }
                LineRead::Timeout => return Ok(None),
                LineRead::Eof => {
                    return Err(ClientError::daemon_unavailable("daemon connection closed"));
                }
            }
        }
    }

    pub fn close(&mut self) {
        self.closed = true;
        if let Some(mut stream) = self.writer.take() {
            stream.shutdown();
        }
        self.reader.shutdown();
    }

    // ---------------------------------------------------------- typed helpers

    pub fn hello(&mut self) -> Result<Value, ClientError> {
        self.call("system.hello", json!({}))
    }

    pub fn ping(&mut self) -> Result<Value, ClientError> {
        self.call("system.ping", json!({}))
    }

    pub fn backend_info(&mut self) -> Result<Value, ClientError> {
        self.call("backend.info", json!({}))
    }

    pub fn list_windows(&mut self) -> Result<Value, ClientError> {
        self.call("windows.list", json!({}))
    }

    pub fn window_state(&mut self, params: Value) -> Result<Value, ClientError> {
        self.call_timeout("window.state", params, Some(WINDOW_STATE_TIMEOUT_MS))
    }

    pub fn screenshot(&mut self, params: Value) -> Result<Value, ClientError> {
        self.call("screenshot", params)
    }

    pub fn frame_get(&mut self, seq: i64) -> Result<Value, ClientError> {
        self.call("frame.get", json!({ "seq": seq }))
    }

    pub fn act(&mut self, actions: Value) -> Result<Value, ClientError> {
        self.act_with_options(actions, true, None)
    }

    pub fn act_with_options(
        &mut self,
        actions: Value,
        stop_on_error: bool,
        timeout_ms: Option<u64>,
    ) -> Result<Value, ClientError> {
        let timeout = timeout_ms.unwrap_or(ACT_TIMEOUT_MS);
        self.call_timeout(
            "act",
            json!({ "actions": actions, "stop_on_error": stop_on_error }),
            Some(timeout),
        )
    }

    /// Convenience helper for the settle action (mirrors the shape used by the
    /// CLI/MCP tools).
    pub fn settle(
        &mut self,
        window_id: Option<Value>,
        max_ms: Option<Value>,
        quiet_ms: Option<Value>,
    ) -> Result<Value, ClientError> {
        let mut action = Map::new();
        action.insert("type".to_string(), json!("settle"));
        if let Some(w) = window_id {
            action.insert("window_id".to_string(), w);
        }
        if let Some(v) = max_ms {
            action.insert("max_ms".to_string(), v);
        }
        if let Some(v) = quiet_ms {
            action.insert("quiet_ms".to_string(), v);
        }
        self.act(Value::Object(action))
    }

    pub fn apps_list(&mut self) -> Result<Value, ClientError> {
        self.call("apps.list", json!({}))
    }

    pub fn apps(&mut self) -> Result<Value, ClientError> {
        self.apps_list()
    }

    pub fn apps_launch(&mut self, app: &str) -> Result<Value, ClientError> {
        self.call("apps.launch", json!({ "app": app }))
    }

    pub fn launch_app(&mut self, app: &str) -> Result<Value, ClientError> {
        self.apps_launch(app)
    }

    pub fn observe_start(&mut self, params: Value) -> Result<Value, ClientError> {
        self.call("observe.start", params)
    }

    pub fn observe_stop(&mut self) -> Result<Value, ClientError> {
        self.call("observe.stop", json!({}))
    }

    pub fn observe_latest(&mut self) -> Result<Value, ClientError> {
        self.call("observe.latest", json!({}))
    }

    pub fn status_set(&mut self, state: &str, label: Option<&str>) -> Result<Value, ClientError> {
        let mut params = Map::new();
        params.insert("state".to_string(), json!(state));
        if let Some(label) = label {
            if !label.is_empty() {
                params.insert("label".to_string(), json!(label));
            }
        }
        self.call("status.set", Value::Object(params))
    }

    pub fn set_status(&mut self, state: &str, label: Option<&str>) -> Result<Value, ClientError> {
        self.status_set(state, label)
    }

    pub fn cancel(&mut self) -> Result<Value, ClientError> {
        self.call("input.cancel", json!({}))
    }

    pub fn policy_get(&mut self) -> Result<Value, ClientError> {
        self.call("policy.get", json!({}))
    }

    pub fn audit_tail(&mut self, n: i64) -> Result<Value, ClientError> {
        self.call("audit.tail", json!({ "n": n }))
    }

    pub fn audit_tail_default(&mut self) -> Result<Value, ClientError> {
        self.audit_tail(20)
    }

    /// Readable page text of a window (AX tree, no screenshot) — `page.read`.
    pub fn page_read(&mut self, params: Value) -> Result<Value, ClientError> {
        self.call_timeout("page.read", params, Some(120_000))
    }

    /// Text-addressable element lookup — `page.find`.
    pub fn page_find(&mut self, params: Value) -> Result<Value, ClientError> {
        self.call_timeout("page.find", params, Some(120_000))
    }

    /// Run a flow (compound daemon-side recipe) — `flow.run`.
    pub fn flow(&mut self, params: Value) -> Result<Value, ClientError> {
        self.call_timeout("flow.run", params, Some(300_000))
    }

    pub fn subscribe_events(&mut self) -> Result<Value, ClientError> {
        self.call("events.subscribe", json!({}))
    }

    pub fn shutdown(&mut self) -> Result<Value, ClientError> {
        self.call("system.shutdown", json!({}))
    }
}

// ------------------------------------------------------------------ ensureDaemon

#[cfg(unix)]
extern "C" {
    fn setsid() -> i32;
}

fn daemon_bin() -> PathBuf {
    if let Some(v) = nonempty_env("COMPUTER_USE_DAEMON_BIN") {
        return PathBuf::from(v);
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = if cfg!(windows) {
                dir.join("computer-used.exe")
            } else {
                dir.join("computer-used")
            };
            if sibling.exists() {
                return sibling;
            }
        }
    }
    PathBuf::from(if cfg!(windows) { "computer-used.exe" } else { "computer-used" })
}

fn spawn_daemon() -> Result<(), ClientError> {
    let bin = daemon_bin();
    let mut cmd = Command::new(&bin);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Detach into a new session (like Node's spawn(..., {detached:true})).
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(|| {
                setsid();
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW);
    }
    let child = cmd
        .spawn()
        .map_err(|err| ClientError::daemon_unavailable(format!("failed to spawn daemon: {}", err)))?;
    drop(child);
    Ok(())
}

fn try_connect_hello(sock: &Path) -> Result<Client, ClientError> {
    let mut client = Client::connect(sock)?;
    match client.hello() {
        Ok(_) => Ok(client),
        Err(err) => {
            client.close();
            Err(err)
        }
    }
}

/// Connect to a running daemon, optionally starting one first.
/// Returns `(client, spawned)`.
pub fn ensure_daemon_ex(
    socket: Option<&Path>,
    spawn_if_missing: bool,
    timeout_ms: u64,
) -> Result<(Client, bool), ClientError> {
    let sock_buf = socket
        .map(|p| p.to_path_buf())
        .unwrap_or_else(socket_path);
    let sock = sock_buf.as_path();
    match try_connect_hello(sock) {
        Ok(client) => return Ok((client, false)),
        Err(err) => {
            if !spawn_if_missing {
                return Err(err);
            }
        }
    }
    spawn_daemon()?;
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut last_err: Option<ClientError> = None;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(120));
        match try_connect_hello(sock) {
            Ok(client) => return Ok((client, true)),
            Err(err) => last_err = Some(err),
        }
    }
    let state_base = nonempty_env("XDG_STATE_HOME")
        .map(|v| v.to_string_lossy().into_owned())
        .unwrap_or_else(|| "~/.local/state".to_string());
    let mut message = format!(
        "daemon did not come up within {}ms (socket {}); check the log: {}/computer-use/logs/daemon.log",
        timeout_ms,
        sock.display(),
        state_base
    );
    if let Some(err) = &last_err {
        message.push_str(&format!(" ({})", err.message));
    }
    Err(ClientError::daemon_unavailable(message))
}

pub fn ensure_daemon(
    socket: Option<&Path>,
    spawn_if_missing: bool,
    timeout_ms: u64,
) -> Result<Client, ClientError> {
    ensure_daemon_ex(socket, spawn_if_missing, timeout_ms).map(|(client, _)| client)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rpc_error_surfaces_data_code_and_message() {
        let err = json!({
            "code": -32602,
            "message": "bad params",
            "data": { "code": "invalid_params", "message": "bad params" }
        });
        let ce = ClientError::from_rpc_error(&err);
        assert_eq!(ce.code, "invalid_params");
        assert_eq!(ce.rpc_code, -32602);
        assert_eq!(ce.message, "bad params");
        assert_eq!(ce.data, Some(json!({ "code": "invalid_params", "message": "bad params" })));
        assert_eq!(format!("{}", ce), "bad params");
    }

    #[test]
    fn rpc_error_defaults_when_data_absent() {
        let err = json!({ "code": -32601, "message": "Method not found" });
        let ce = ClientError::from_rpc_error(&err);
        assert_eq!(ce.code, "internal_error");
        assert_eq!(ce.rpc_code, -32601);
        assert_eq!(ce.message, "Method not found");
        assert!(ce.data.is_none());
    }

    #[test]
    fn rpc_error_falls_back_to_data_message_and_code_mapping() {
        let err = json!({
            "message": "",
            "data": { "code": "window_not_found", "message": "window 9 not found" }
        });
        let ce = ClientError::from_rpc_error(&err);
        assert_eq!(ce.code, "window_not_found");
        assert_eq!(ce.rpc_code, -32000);
        assert_eq!(ce.message, "window 9 not found");
    }

    #[test]
    fn error_codes_map_to_rpc_codes() {
        assert_eq!(rpc_code_for(codes::PARSE_ERROR), -32700);
        assert_eq!(rpc_code_for(codes::INVALID_REQUEST), -32600);
        assert_eq!(rpc_code_for(codes::METHOD_NOT_FOUND), -32601);
        assert_eq!(rpc_code_for(codes::INVALID_PARAMS), -32602);
        assert_eq!(rpc_code_for(codes::INTERNAL), -32603);
        assert_eq!(rpc_code_for(codes::TIMEOUT), -32000);
    }

    #[test]
    fn socket_path_ends_with_daemon_socket_name() {
        #[cfg(not(windows))]
        assert!(socket_path().ends_with("computer-used.sock"));
        #[cfg(windows)]
        assert!(socket_path().to_string_lossy().starts_with(r"\\.\pipe\computer-use-"));
        assert!(daemon_info_path().ends_with("daemon.json"));
    }
}
