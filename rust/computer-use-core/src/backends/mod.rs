//! Backend interface + shared types (port of src/daemon/backends/base.js).
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::ax::AxSummary;
use crate::error::{ErrorCode, ComputerUseError, ComputerUseResult};

pub mod helper;
pub mod mock;

pub use helper::HelperBackend;
pub use mock::MockBackend;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Window {
    pub id: i64,
    pub app: String,
    pub title: String,
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
    pub focused: bool,
    pub modal: bool,
    pub window_type: String,
}

/// JS `Number(v)` coercion: numbers pass through, numeric strings parse,
/// anything else is not a number.
fn val_num(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64().filter(|f| f.is_finite()),
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                Some(0.0)
            } else {
                t.parse::<f64>().ok().filter(|f| f.is_finite())
            }
        }
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        Value::Null => Some(0.0),
        _ => None,
    }
}

/// JS `!!v` truthiness.
fn truthy(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
        Some(Value::String(s)) => !s.is_empty(),
        _ => false,
    }
}

/// Coerce a raw window record into the normalized shape.
pub fn normalize_window(w: &Value) -> Option<Window> {
    let o = w.as_object()?;
    let id = val_num(o.get("id").or_else(|| o.get("window_id")).or_else(|| o.get("handle")))?;
    let num = |k: &str| -> i64 {
        match val_num(o.get(k)) {
            Some(v) => v as i64,
            None => 0,
        }
    };
    let s = |k: &str| -> String {
        match o.get(k) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(n)) => n.to_string(),
            Some(Value::Bool(b)) => b.to_string(),
            _ => String::new(),
        }
    };
    let app = if o.get("app").map(|v| !v.is_null()).unwrap_or(false) {
        s("app")
    } else if o.get("app_id").map(|v| !v.is_null()).unwrap_or(false) {
        s("app_id")
    } else {
        s("class")
    };
    let title = if o.get("title").map(|v| !v.is_null()).unwrap_or(false) { s("title") } else { s("name") };
    let window_type = if o.get("window_type").map(|v| !v.is_null()).unwrap_or(false) {
        s("window_type")
    } else if o.get("type").map(|v| !v.is_null()).unwrap_or(false) {
        s("type")
    } else {
        "normal".to_string()
    };
    Some(Window {
        id: id as i64,
        app,
        title,
        x: num("x"),
        y: num("y"),
        width: num("width"),
        height: num("height"),
        focused: truthy(o.get("focused")),
        modal: truthy(o.get("modal")),
        window_type,
    })
}

impl Window {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id, "app": self.app, "title": self.title,
            "x": self.x, "y": self.y, "width": self.width, "height": self.height,
            "focused": self.focused, "modal": self.modal, "window_type": self.window_type
        })
    }
}

#[derive(Clone, Debug)]
pub struct Shot {
    pub bytes: Vec<u8>,
    pub mime: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Clone)]
pub struct WindowState {
    pub window: Window,
    pub ax: AxSummary,
    pub ax_tree_source: String,
    pub ax_tree: Value,
    pub screenshots: Vec<Shot>,
    pub focused_modal: Option<Window>,
}

pub trait Backend: Send + Sync {
    fn id(&self) -> &str;
    fn native(&self) -> bool;
    fn capabilities(&self) -> Value {
        json!({ "windows": true, "ax": true, "screenshot": true, "input": true, "apps": true, "clipboard": true })
    }
    fn info(&self) -> Value {
        json!({ "id": self.id(), "native": self.native(), "capabilities": self.capabilities() })
    }
    fn init(&self) -> ComputerUseResult<()>;
    fn list_windows(&self) -> ComputerUseResult<Vec<Window>>;
    fn get_window_state(
        &self,
        window_id: Option<i64>,
        include_screenshot: bool,
        query: Option<&str>,
        follow_focused_modal: bool,
    ) -> ComputerUseResult<WindowState>;
    fn get_screenshot(&self, window_id: Option<i64>) -> ComputerUseResult<Shot>;
    fn list_apps(&self) -> ComputerUseResult<Vec<Value>> {
        Ok(vec![])
    }
    fn launch_app(&self, _app: &str) -> ComputerUseResult<Value> {
        Err(ComputerUseError::new(ErrorCode::Unsupported, "launchApp not implemented"))
    }
    fn act(&self, _action: &Value) -> ComputerUseResult<Value> {
        Err(ComputerUseError::new(ErrorCode::Unsupported, "act not implemented"))
    }
    fn cached_window(&self, _id: i64) -> Option<Window> {
        None
    }
    fn close(&self) {}
}

/// Backend selection (port of src/daemon/backends/index.js).
///
/// Priority: COMPUTER_USE_BACKEND env → config.backend → auto.
pub fn create_backend(config: &crate::config::Config, runtime_dir: &std::path::Path) -> ComputerUseResult<Box<dyn Backend>> {
    let tmp_dir = runtime_dir.join("tmp");
    let timeout_ms = config.limits.action_timeout_ms;
    let ax_max_nodes = config.limits.ax_max_nodes;
    let ax_max_chars = config.limits.ax_max_chars;
    let pkg_root = crate::paths::package_root();
    let env_choice = std::env::var("COMPUTER_USE_BACKEND").ok().filter(|v| !v.is_empty());
    let choice = env_choice.unwrap_or_else(|| config.backend.clone()).to_lowercase();
    let choice = if choice.is_empty() { "auto".to_string() } else { choice };

    let make_mock = |_: Option<&str>| -> ComputerUseResult<Box<dyn Backend>> { Ok(Box::new(mock::MockBackend::new(ax_max_nodes, ax_max_chars))) };

    match choice.as_str() {
        "mock" => return make_mock(None),
        "vendor-linux" => {
            let b = helper::HelperBackend::vendor_linux(
                config.vendor_linux_bin.as_deref(),
                &pkg_root,
                timeout_ms,
                tmp_dir,
                ax_max_nodes,
                ax_max_chars,
            )?;
            b.init()?;
            return Ok(Box::new(b));
        }
        "helper" | "macos" | "windows" => {
            let argv = match helper::helper_argv_from(config.helper_cmd.as_ref()) {
                Some(a) => a,
                None => {
                    return Err(ComputerUseError::new(
                        ErrorCode::BackendUnavailable,
                        format!("backend \"{}\" requires config.helperCmd or COMPUTER_USE_HELPER_CMD", choice),
                    ))
                }
            };
            if !helper::helper_executable_exists(&argv) {
                return Err(ComputerUseError::new(ErrorCode::BackendUnavailable, format!("helper executable not found: {}", argv[0])));
            }
            let id = if choice == "helper" { "helper".to_string() } else { choice.clone() };
            let b = helper::HelperBackend::new(argv, &id, true, timeout_ms, tmp_dir, ax_max_nodes, ax_max_chars);
            b.init()?;
            return Ok(Box::new(b));
        }
        "auto" => {}
        other => {
            return Err(ComputerUseError::new(
                ErrorCode::InvalidParams,
                format!("unknown backend \"{}\" (use auto|mock|vendor-linux|helper)", other),
            ))
        }
    }

    // ---- auto
    let linux = cfg!(target_os = "linux");
    let has_display = std::env::var("DISPLAY").map(|v| !v.is_empty()).unwrap_or(false);
    if linux && has_display {
        if let Ok(b) = helper::HelperBackend::vendor_linux(
            config.vendor_linux_bin.as_deref(),
            &pkg_root,
            timeout_ms,
            tmp_dir.clone(),
            ax_max_nodes,
            ax_max_chars,
        ) {
            if b.init().is_ok() {
                return Ok(Box::new(b));
            }
            b.close();
        }
    }
    if let Some(argv) = helper::helper_argv_from(config.helper_cmd.as_ref()) {
        let b = helper::HelperBackend::new(argv, "helper", true, timeout_ms, tmp_dir, ax_max_nodes, ax_max_chars);
        if b.init().is_ok() {
            return Ok(Box::new(b));
        }
        b.close();
    }
    make_mock(if linux && has_display { None } else { Some("no display / no native helper on this platform") })
}
