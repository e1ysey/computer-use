//! HelperBackend — generic stdio newline-JSON helper driver (port of
//! src/daemon/backends/helper-backend.js + helper-protocol.js).
//!
//! Wire protocol: request `{"id":N,"command":"...","input":{}}` →
//! response `{"id":N,"ok":true,"output":...}` | `{"id":N,"ok":false,"error":"..."}`.
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Map, Value};

use crate::ax::condense_ax_tree;
use crate::backends::{normalize_window, Backend, Shot, Window, WindowState};
use crate::error::{ErrorCode, ComputerUseError, ComputerUseResult};
use crate::image_meta::image_info;

type PendingMap = Arc<Mutex<HashMap<u64, SyncSender<Result<Value, ComputerUseError>>>>>;

struct Running {
    child: Child,
    stdin: ChildStdin,
    alive: Arc<AtomicBool>,
    /// Requests in flight on *this* child. A replacement child gets its own map,
    /// so a dying reader can only fail the requests it actually owned.
    pending: PendingMap,
}

#[derive(Clone)]
enum Variant {
    Generic,
    VendorLinux { bin_path: String },
}

pub struct HelperBackend {
    id: String,
    native: bool,
    argv: Vec<String>,
    timeout_ms: u64,
    tmp_dir: PathBuf,
    ax_max_nodes: usize,
    ax_max_chars: usize,
    extra_env: Vec<(String, String)>,
    variant: Variant,
    require_display: bool,
    windows: Mutex<HashMap<i64, Window>>,
    running: Mutex<Option<Running>>,
    next_id: AtomicU64,
}

impl HelperBackend {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        argv: Vec<String>,
        id: &str,
        native: bool,
        timeout_ms: u64,
        tmp_dir: PathBuf,
        ax_max_nodes: usize,
        ax_max_chars: usize,
    ) -> HelperBackend {
        HelperBackend {
            id: id.to_string(),
            native,
            argv,
            timeout_ms,
            tmp_dir,
            ax_max_nodes,
            ax_max_chars,
            extra_env: Vec::new(),
            variant: Variant::Generic,
            require_display: false,
            windows: Mutex::new(HashMap::new()),
            running: Mutex::new(None),
            next_id: AtomicU64::new(1),
        }
    }

    /// Locate the Linux helper binary from env (`COMPUTER_USE_LINUX_BIN`) or the package root.
    pub fn find_vendor_binary(bin_path: Option<&str>, pkg_root: &Path) -> Option<String> {
        let mut cands: Vec<String> = Vec::new();
        if let Some(b) = bin_path {
            if !b.is_empty() {
                cands.push(b.to_string());
            }
        }
        for k in ["COMPUTER_USE_LINUX_BIN"] {
            if let Ok(v) = std::env::var(k) {
                if !v.is_empty() {
                    cands.push(v);
                }
            }
        }
        cands.push(pkg_root.join("helpers").join("linux").join("computer-use-helper-linux").to_string_lossy().to_string());
        for c in cands {
            if is_executable(Path::new(&c)) {
                return Some(c);
            }
        }
        None
    }

    pub fn vendor_linux(
        bin_path: Option<&str>,
        pkg_root: &Path,
        timeout_ms: u64,
        tmp_dir: PathBuf,
        ax_max_nodes: usize,
        ax_max_chars: usize,
    ) -> ComputerUseResult<HelperBackend> {
        let bin = Self::find_vendor_binary(bin_path, pkg_root).ok_or_else(|| {
            ComputerUseError::new(
                ErrorCode::BackendUnavailable,
                "Linux helper binary not found (set COMPUTER_USE_LINUX_BIN or config.vendorLinuxBin)",
            )
        })?;
        let mut b = HelperBackend::new(vec![bin.clone(), "server".to_string()], "vendor-linux", true, timeout_ms, tmp_dir, ax_max_nodes, ax_max_chars);
        b.variant = Variant::VendorLinux { bin_path: bin };
        b.require_display = true;
        // No overlay: the helper otherwise maps a fullscreen "Computer Use fake cursor"
        // window (a second pointer drawn over the desktop) for background pointer input.
        b.extra_env.push(("CUS_LINUX_WINDOW_CURSOR".to_string(), "disabled".to_string()));
        Ok(b)
    }

    fn ensure_child(&self) -> ComputerUseResult<()> {
        let mut guard = self.running.lock().unwrap();
        if let Some(r) = guard.as_ref() {
            if r.alive.load(Ordering::SeqCst) {
                return Ok(());
            }
        }
        if self.argv.is_empty() {
            return Err(ComputerUseError::new(ErrorCode::BackendUnavailable, "HelperBackend requires argv"));
        }
        let mut cmd = Command::new(&self.argv[0]);
        cmd.args(&self.argv[1..]);
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        cmd.env("TMPDIR", &self.tmp_dir);
        #[cfg(windows)]
        {
            // The PowerShell helper writes screenshots to $env:TEMP — keep them in our tmp dir.
            cmd.env("TEMP", &self.tmp_dir);
            cmd.env("TMP", &self.tmp_dir);
        }
        for (k, v) in &self.extra_env {
            cmd.env(k, v);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| ComputerUseError::new(ErrorCode::BackendUnavailable, format!("failed to start helper {}: {}", self.argv[0], e)))?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let alive = Arc::new(AtomicBool::new(true));
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let pending_reader = pending.clone();
        let alive_reader = alive.clone();
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                let line = match line {
                    Ok(l) => l,
                    Err(_) => break,
                };
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                let msg: Value = match serde_json::from_str(line) {
                    Ok(m) => m,
                    Err(_) => continue,
                };
                let id = match msg.get("id").and_then(|v| v.as_u64()) {
                    Some(i) => i,
                    None => continue,
                };
                let tx = pending_reader.lock().unwrap().remove(&id);
                if let Some(tx) = tx {
                    if msg.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
                        let _ = tx.send(Ok(msg.get("output").cloned().unwrap_or(Value::Null)));
                    } else {
                        let emsg = match msg.get("error") {
                            Some(Value::String(s)) => s.clone(),
                            Some(other) => other.to_string(),
                            None => "helper error".to_string(),
                        };
                        let _ = tx.send(Err(ComputerUseError::new(ErrorCode::ActionFailed, emsg)));
                    }
                }
            }
            alive_reader.store(false, Ordering::SeqCst);
            let mut p = pending_reader.lock().unwrap();
            for (_, tx) in p.drain() {
                let _ = tx.send(Err(ComputerUseError::new(ErrorCode::BackendUnavailable, "helper unavailable: helper exited")));
            }
        });
        *guard = Some(Running { child, stdin, alive, pending });
        Ok(())
    }

    pub fn request(&self, command: &str, input: &Value, timeout_ms: Option<u64>) -> ComputerUseResult<Value> {
        self.ensure_child()?;
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let ms = timeout_ms.unwrap_or(self.timeout_ms);
        let (tx, rx) = sync_channel::<Result<Value, ComputerUseError>>(1);
        let pending: PendingMap;
        {
            let mut guard = self.running.lock().unwrap();
            let running = guard.as_mut().unwrap();
            pending = running.pending.clone();
            pending.lock().unwrap().insert(id, tx);
            let line = format!("{}\n", json!({ "id": id, "command": command, "input": input }));
            if let Err(e) = running.stdin.write_all(line.as_bytes()).and_then(|_| running.stdin.flush()) {
                pending.lock().unwrap().remove(&id);
                return Err(ComputerUseError::new(ErrorCode::BackendUnavailable, format!("failed to write to helper: {}", e)));
            }
        }
        match rx.recv_timeout(Duration::from_millis(ms)) {
            Ok(res) => res,
            Err(_) => {
                pending.lock().unwrap().remove(&id);
                if let Some(r) = self.running.lock().unwrap().as_mut() {
                    let _ = r.child.kill();
                    let _ = r.child.wait(); // reap it: a timed-out helper must not stay a zombie
                    r.alive.store(false, Ordering::SeqCst);
                }
                Err(ComputerUseError::new(ErrorCode::Timeout, format!("helper timed out after {}ms on \"{}\"", ms, command)))
            }
        }
    }

    fn resolve_window(&self, window_id: i64) -> ComputerUseResult<Window> {
        if let Some(w) = self.windows.lock().unwrap().get(&window_id) {
            return Ok(w.clone());
        }
        self.list_windows()?;
        let map = self.windows.lock().unwrap();
        match map.get(&window_id) {
            Some(w) => Ok(w.clone()),
            None => {
                let known: Vec<String> = map.keys().map(|k| k.to_string()).collect();
                let known = if known.is_empty() { "none".to_string() } else { known.join(", ") };
                Err(
                    ComputerUseError::new(ErrorCode::WindowNotFound, format!("window {} not found (known: {})", window_id, known))
                        .with_data(json!({ "window_id": window_id })),
                )
            }
        }
    }

    fn read_shot_file(&self, filepath: &str) -> ComputerUseResult<Shot> {
        // The helper writes screenshots into our private tmp dir; accept only paths that
        // really resolve inside it (no `..`, no symlink escape) and delete only those.
        let root = std::fs::canonicalize(&self.tmp_dir)
            .map_err(|e| ComputerUseError::new(ErrorCode::ActionFailed, format!("screenshot tmp dir unavailable: {}", e)))?;
        let real = std::fs::canonicalize(filepath)
            .map_err(|e| ComputerUseError::new(ErrorCode::ActionFailed, format!("failed to read screenshot {}: {}", filepath, e)))?;
        if !real.starts_with(&root) {
            return Err(ComputerUseError::new(
                ErrorCode::ActionFailed,
                format!("helper wrote a screenshot outside its temp dir: {}", filepath),
            ));
        }
        let bytes = std::fs::read(&real)
            .map_err(|e| ComputerUseError::new(ErrorCode::ActionFailed, format!("failed to read screenshot {}: {}", filepath, e)))?;
        let _ = std::fs::remove_file(&real);
        match image_info(&bytes) {
            Some(info) => Ok(Shot { bytes, mime: info.mime.to_string(), width: info.width, height: info.height }),
            None => Ok(Shot { bytes, mime: "image/jpeg".to_string(), width: None, height: None }),
        }
    }
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        match std::fs::metadata(p) {
            Ok(m) => m.is_file() && (m.permissions().mode() & 0o111) != 0,
            Err(_) => false,
        }
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

fn lookup_in_path(cmd: &str) -> bool {
    if Path::new(cmd).is_file() {
        return true;
    }
    // A path separator means "this exact path only".
    if cmd.contains('/') || cmd.contains('\\') {
        return false;
    }
    #[cfg(windows)]
    let exts: Vec<String> = std::env::var("PATHEXT")
        .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string())
        .split(';')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect();
    if let Some(path) = std::env::var_os("PATH") {
        // split_paths understands `;` on Windows and `:` elsewhere.
        for dir in std::env::split_paths(&path) {
            if dir.join(cmd).is_file() {
                return true;
            }
            #[cfg(windows)]
            for ext in &exts {
                if dir.join(format!("{}{}", cmd, ext)).is_file() {
                    return true;
                }
            }
        }
    }
    false
}

// ------------------------------------------------------------------ action mapping

/// (command, input) for a canonical action under the helper protocol.
pub fn helper_request_for_action(action: &Value, win: Option<&Window>) -> ComputerUseResult<(String, Value)> {
    let a = action.as_object().cloned().unwrap_or_default();
    let ty = a.get("type").and_then(|v| v.as_str()).unwrap_or("");
    let mut input = Map::new();
    if let Some(w) = win {
        input.insert("window".into(), w.to_json());
    }
    let get = |k: &str| a.get(k).cloned();
    let has = |k: &str| a.get(k).map(|v| !v.is_null()).unwrap_or(false);
    let command = match ty {
        "click" => {
            if has("x") {
                input.insert("x".into(), get("x").unwrap());
                input.insert("y".into(), get("y").unwrap());
            }
            if has("element_id") {
                input.insert("element_id".into(), get("element_id").unwrap());
            }
            input.insert("mouse_button".into(), a.get("button").cloned().unwrap_or(json!("left")));
            input.insert("click_count".into(), a.get("count").cloned().unwrap_or(json!(1)));
            if has("key") {
                input.insert("key".into(), get("key").unwrap());
            }
            if has("duration_ms") {
                input.insert("duration".into(), get("duration_ms").unwrap());
            }
            "click"
        }
        "move" => {
            input.insert("x".into(), get("x").unwrap_or(Value::Null));
            input.insert("y".into(), get("y").unwrap_or(Value::Null));
            if let Some(k) = a.get("key").filter(|v| v.as_str().map(|s| !s.is_empty()).unwrap_or(false)) {
                input.insert("key".into(), k.clone());
            }
            "move"
        }
        "move_relative" => {
            input.insert("dx".into(), get("dx").unwrap_or(json!(0)));
            input.insert("dy".into(), get("dy").unwrap_or(json!(0)));
            if let Some(k) = a.get("key").filter(|v| v.as_str().map(|s| !s.is_empty()).unwrap_or(false)) {
                input.insert("key".into(), k.clone());
            }
            "move_relative"
        }
        "drag" => {
            input.insert("path".into(), get("path").unwrap_or(Value::Null));
            if let Some(k) = a.get("key").filter(|v| v.as_str().map(|s| !s.is_empty()).unwrap_or(false)) {
                input.insert("key".into(), k.clone());
            }
            "drag"
        }
        "scroll" => {
            input.insert("direction".into(), get("direction").unwrap_or(Value::Null));
            input.insert("pixels".into(), get("pixels").unwrap_or(json!(240)));
            if has("x") {
                input.insert("x".into(), get("x").unwrap());
                input.insert("y".into(), get("y").unwrap());
            }
            if let Some(e) = a.get("element_id").filter(|v| v.as_str().map(|s| !s.is_empty()).unwrap_or(false)) {
                input.insert("element_id".into(), e.clone());
            }
            if let Some(k) = a.get("key").filter(|v| v.as_str().map(|s| !s.is_empty()).unwrap_or(false)) {
                input.insert("key".into(), k.clone());
            }
            "scroll"
        }
        "press_key" => {
            input.insert("key".into(), get("key").unwrap_or(Value::Null));
            if has("duration_ms") {
                input.insert("duration".into(), get("duration_ms").unwrap());
            }
            "press_key"
        }
        "key_down" => {
            input.insert("key".into(), get("key").unwrap_or(Value::Null));
            "key_down"
        }
        "key_up" => {
            input.insert("key".into(), get("key").unwrap_or(Value::Null));
            "key_up"
        }
        "type_text" => {
            input.insert("text".into(), get("text").unwrap_or(Value::Null));
            if let Some(e) = a.get("element_id").filter(|v| v.as_str().map(|s| !s.is_empty()).unwrap_or(false)) {
                input.insert("element_id".into(), e.clone());
            }
            "type_text"
        }
        "type_characters" => {
            input.insert("text".into(), get("text").unwrap_or(Value::Null));
            "type_characters"
        }
        "clipboard_read" => "clipboard_read",
        "clipboard_write" => {
            input.insert("handle".into(), get("handle").unwrap_or(Value::Null));
            "clipboard_write"
        }
        "clipboard_release" => {
            input.remove("window");
            input.insert("handle".into(), get("handle").unwrap_or(Value::Null));
            "clipboard_release"
        }
        "activate_window" => "activate_window",
        "launch_app" => {
            input.remove("window");
            input.insert("app".into(), get("app").unwrap_or(Value::Null));
            "launch_app"
        }
        "perform_secondary_action" => {
            input.insert("element_id".into(), get("element_id").unwrap_or(Value::Null));
            input.insert("action".into(), get("action").unwrap_or(Value::Null));
            if let Some(t) = get("text") {
                if !t.is_null() {
                    input.insert("text".into(), t);
                }
            }
            "perform_secondary_action"
        }
        other => {
            return Err(ComputerUseError::new(ErrorCode::Unsupported, format!("helper backend does not support action \"{}\"", other)));
        }
    };
    Ok((command.to_string(), ints_for_json(&Value::Object(input))))
}

/// serde_json renders whole-number f64 values as `120.0`, while the helper's
/// schema uses integer fields (i16 coordinates, u32 pixels, u64 durations) and
/// rejects floats. JS sends `120`, so normalise integral floats to integers
/// before serialising (covers flow-built actions that use f64 internally).
fn ints_for_json(v: &Value) -> Value {
    match v {
        Value::Number(n) => {
            if n.is_f64() {
                if let Some(f) = n.as_f64() {
                    if f.fract() == 0.0 && f >= -9.0e15 && f <= 9.0e15 {
                        return json!(f as i64);
                    }
                }
            }
            v.clone()
        }
        Value::Array(a) => Value::Array(a.iter().map(ints_for_json).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), ints_for_json(v))).collect()),
        _ => v.clone(),
    }
}

/// Convert a helper command output into the Computer Use action result.
pub fn helper_result_for_action(action: &Value, output: &Value) -> Value {
    let ty = action.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if ty == "clipboard_read" {
        // Helpers return an opaque snapshot handle (Linux) or the text itself (macOS/Windows);
        // an object {handle} is tolerated too, like the Node backend.
        let handle = match &output {
            Value::String(s) => s.clone(),
            Value::Object(o) => match o.get("handle").and_then(|v| v.as_str()) {
                Some(h) => h.to_string(),
                None => output.to_string(),
            },
            Value::Null => "null".to_string(),
            other => other.to_string(),
        };
        return json!({ "handle": handle });
    }
    if ty == "type_characters" {
        if let Some(n) = output.as_f64() {
            return json!({ "sent": n });
        }
    }
    json!({})
}

impl Backend for HelperBackend {
    fn id(&self) -> &str {
        &self.id
    }
    fn native(&self) -> bool {
        self.native
    }
    fn info(&self) -> Value {
        let display = std::env::var("DISPLAY").ok().or_else(|| std::env::var("WAYLAND_DISPLAY").ok());
        match &self.variant {
            Variant::Generic => json!({
                "id": self.id, "native": self.native, "capabilities": self.capabilities(),
                "argv": self.argv, "display": display
            }),
            Variant::VendorLinux { bin_path } => json!({
                "id": self.id, "native": self.native, "capabilities": self.capabilities(),
                "argv": self.argv, "display": std::env::var("DISPLAY").ok(),
                "binary": bin_path
            }),
        }
    }

    fn init(&self) -> ComputerUseResult<()> {
        if self.require_display {
            match std::env::var("DISPLAY") {
                Ok(v) if !v.is_empty() => {}
                _ => {
                    return Err(ComputerUseError::new(
                        ErrorCode::BackendUnavailable,
                        "DISPLAY is not set; the Linux helper needs an X11 display",
                    ))
                }
            }
        }
        crate::util::ensure_dir(&self.tmp_dir)
            .map_err(|e| ComputerUseError::new(ErrorCode::BackendUnavailable, format!("cannot create tmp dir: {}", e)))?;
        // Probe once so init() fails fast when the helper cannot start.
        self.list_windows()?;
        Ok(())
    }

    fn list_windows(&self) -> ComputerUseResult<Vec<Window>> {
        let raw = self.request("list_windows", &json!({}), Some(15000))?;
        let mut wins: Vec<Window> = Vec::new();
        if let Some(arr) = raw.as_array() {
            for w in arr {
                if let Some(n) = normalize_window(w) {
                    wins.push(n);
                }
            }
        }
        let mut map = self.windows.lock().unwrap();
        map.clear();
        for w in &wins {
            map.insert(w.id, w.clone());
        }
        Ok(wins)
    }

    fn get_window_state(
        &self,
        window_id: Option<i64>,
        include_screenshot: bool,
        query: Option<&str>,
        follow_focused_modal: bool,
    ) -> ComputerUseResult<WindowState> {
        let win = match window_id {
            None => {
                let wins = self.list_windows()?;
                let picked = wins
                    .iter()
                    .find(|w| w.focused)
                    .or_else(|| wins.iter().find(|w| w.window_type == "normal"))
                    .or_else(|| wins.first())
                    .cloned();
                match picked {
                    Some(w) => w,
                    None => return Err(ComputerUseError::new(ErrorCode::WindowNotFound, "no windows on the desktop")),
                }
            }
            Some(id) => self.resolve_window(id)?,
        };
        let mut input = Map::new();
        input.insert("window".into(), win.to_json());
        input.insert("include_screenshot".into(), json!(include_screenshot));
        if let Some(q) = query.filter(|q| !q.is_empty()) {
            input.insert("query".into(), json!(q));
        }
        if follow_focused_modal {
            input.insert("follow_focused_modal".into(), json!(true));
        }
        let out = self.request("get_window_state", &Value::Object(input), Some(60000))?;
        let mut shots: Vec<Shot> = Vec::new();
        if let Some(arr) = out.get("screenshots").and_then(|v| v.as_array()) {
            for s in arr {
                if let Some(fp) = s.get("filepath").and_then(|v| v.as_str()) {
                    shots.push(self.read_shot_file(fp)?);
                }
            }
        }
        let tree = out.get("ax_tree").cloned().unwrap_or(Value::Null);
        let ax = condense_ax_tree(Some(&tree), self.ax_max_nodes, self.ax_max_chars, query);
        let window = out.get("window").and_then(normalize_window).unwrap_or(win);
        let focused_modal = out.get("focused_modal").and_then(normalize_window);
        Ok(WindowState {
            window,
            ax,
            ax_tree_source: out.get("ax_tree_source").and_then(|v| v.as_str()).unwrap_or("ax").to_string(),
            ax_tree: tree,
            screenshots: shots,
            focused_modal,
        })
    }

    fn get_screenshot(&self, window_id: Option<i64>) -> ComputerUseResult<Shot> {
        let mut input = Map::new();
        if let Some(id) = window_id {
            let win = self.resolve_window(id)?;
            input.insert("window".into(), win.to_json());
        }
        let out = match self.request("get_screenshot", &Value::Object(input), Some(30000)) {
            Ok(out) => out,
            Err(err) => {
                // Some X servers (notably XWayland) reject XGetImage on the root
                // window with BadMatch. get_window_state grabs the window drawable
                // instead, so fall back to it to keep screenshots working on
                // Wayland sessions.
                if let Ok(st) = self.get_window_state(window_id, true, None, false) {
                    if let Some(shot) = st.screenshots.into_iter().next() {
                        return Ok(shot);
                    }
                }
                return Err(err);
            }
        };
        let first = if let Some(arr) = out.as_array() { arr.first().cloned().unwrap_or(Value::Null) } else { out };
        match first.get("filepath").and_then(|v| v.as_str()) {
            Some(fp) => self.read_shot_file(fp),
            None => Err(ComputerUseError::new(ErrorCode::ActionFailed, "helper returned no screenshot")),
        }
    }

    fn list_apps(&self) -> ComputerUseResult<Vec<Value>> {
        let raw = self.request("list_apps", &json!({}), Some(15000))?;
        let mut out = Vec::new();
        if let Some(arr) = raw.as_array() {
            for a in arr {
                let id = a.get("id").or_else(|| a.get("app")).map(|v| v.as_str().unwrap_or("").to_string()).unwrap_or_default();
                let name = a.get("name").or_else(|| a.get("id")).map(|v| v.as_str().unwrap_or("").to_string()).unwrap_or_default();
                let norm: Vec<Window> = a
                    .get("windows")
                    .and_then(|v| v.as_array())
                    .map(|ws| ws.iter().filter_map(normalize_window).collect())
                    .unwrap_or_default();
                {
                    // Like Node's listApps: windows seen here populate the window cache,
                    // so the policy gate can resolve them.
                    let mut map = self.windows.lock().unwrap();
                    for w in &norm {
                        map.insert(w.id, w.clone());
                    }
                }
                let wins: Vec<Value> = norm.iter().map(|w| w.to_json()).collect();
                out.push(json!({ "id": id, "name": name, "windows": wins }));
            }
        }
        Ok(out)
    }

    fn launch_app(&self, app: &str) -> ComputerUseResult<Value> {
        self.request("launch_app", &json!({ "app": app }), None)?;
        Ok(json!({}))
    }

    fn act(&self, action: &Value) -> ComputerUseResult<Value> {
        let win = match action.get("window_id").and_then(|v| v.as_i64()) {
            Some(id) => Some(self.resolve_window(id)?),
            None => None,
        };
        let (command, input) = helper_request_for_action(action, win.as_ref())?;
        let output = self.request(&command, &input, None)?;
        Ok(helper_result_for_action(action, &output))
    }

    fn cached_window(&self, id: i64) -> Option<Window> {
        self.windows.lock().unwrap().get(&id).cloned()
    }

    fn close(&self) {
        if let Some(mut r) = self.running.lock().unwrap().take() {
            let _ = r.stdin.flush();
            let _ = r.child.kill();
            let _ = r.child.wait();
            r.alive.store(false, Ordering::SeqCst);
            r.pending.lock().unwrap().clear();
        }
    }
}

/// argv for the generic helper backend from `COMPUTER_USE_HELPER_CMD` or config.helperCmd.
pub fn helper_argv_from(helper_cmd: Option<&Value>) -> Option<Vec<String>> {
    let raw: Value = match std::env::var("COMPUTER_USE_HELPER_CMD") {
        Ok(v) if !v.is_empty() => Value::String(v),
        _ => match helper_cmd {
            Some(v) => v.clone(),
            None => return None,
        },
    };
    match raw {
        Value::Array(a) => {
            let v: Vec<String> = a.iter().map(|x| x.as_str().map(|s| s.to_string()).unwrap_or_else(|| x.to_string())).collect();
            if v.is_empty() {
                None
            } else {
                Some(v)
            }
        }
        Value::String(s) => {
            let parts: Vec<String> = s.split_whitespace().map(|p| p.to_string()).collect();
            if parts.is_empty() {
                None
            } else {
                Some(parts)
            }
        }
        _ => None,
    }
}

pub fn helper_executable_exists(argv: &[String]) -> bool {
    argv.first().map(|c| lookup_in_path(c)).unwrap_or(false)
}
