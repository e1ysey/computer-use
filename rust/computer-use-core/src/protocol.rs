//! Canonical action schema + validation (port of src/shared/protocol.js).
//!
//! Every action is a JSON object with a `type` field. `normalize_action`
//! validates and returns the normalized object (defaults applied, unknown keys
//! dropped) that backends consume. Errors carry `invalid_params` (-32602).
use serde_json::{json, Map, Value};

use crate::error::{ErrorCode, ComputerUseError, ComputerUseResult};

pub const MAX_TEXT_LENGTH: usize = 100_000;
pub const MAX_KEY_LENGTH: usize = 128;

pub const ACTION_TYPES: [&str; 18] = [
    "activate_window",
    "click",
    "clipboard_read",
    "clipboard_release",
    "clipboard_write",
    "drag",
    "key_down",
    "key_up",
    "launch_app",
    "move",
    "move_relative",
    "perform_secondary_action",
    "press_key",
    "scroll",
    "settle",
    "type_characters",
    "type_text",
    "wait",
];

fn fail<T>(msg: impl Into<String>) -> ComputerUseResult<T> {
    Err(ComputerUseError::new(ErrorCode::InvalidParams, format!("invalid action: {}", msg.into())).with_rpc_code(-32602))
}

fn num(v: Option<&Value>) -> Option<f64> {
    v.and_then(|x| x.as_f64()).filter(|f| f.is_finite())
}

fn int(v: Option<&Value>) -> Option<i64> {
    v.and_then(|x| {
        if let Some(i) = x.as_i64() {
            Some(i)
        } else if let Some(f) = x.as_f64() {
            if f.is_finite() && f.fract() == 0.0 && f.abs() < 9e15 {
                Some(f as i64)
            } else {
                None
            }
        } else {
            None
        }
    })
}

fn has(a: &Map<String, Value>, k: &str) -> bool {
    matches!(a.get(k), Some(v) if !v.is_null())
}

fn opt_window_id(a: &Map<String, Value>) -> ComputerUseResult<Option<i64>> {
    match a.get("window_id") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => match int(Some(v)) {
            Some(i) => Ok(Some(i)),
            None => fail("window_id must be an integer"),
        },
    }
}

fn req_window_id(a: &Map<String, Value>, ty: &str) -> ComputerUseResult<i64> {
    match opt_window_id(a)? {
        Some(i) => Ok(i),
        None => fail(format!("{}: window_id is required", ty)),
    }
}

fn opt_key(a: &Map<String, Value>, ty: &str) -> ComputerUseResult<Option<String>> {
    let _ = ty;
    match a.get("key") {
        None => Ok(None),
        Some(Value::String(s)) if !s.is_empty() && s.len() <= MAX_KEY_LENGTH => Ok(Some(s.clone())),
        Some(_) => fail("key must be a non-empty string"),
    }
}

fn req_key(a: &Map<String, Value>, ty: &str, field: &str) -> ComputerUseResult<String> {
    match a.get(field) {
        Some(Value::String(s)) if !s.is_empty() && s.len() <= MAX_KEY_LENGTH => Ok(s.clone()),
        _ => fail(format!("{}: {} must be a non-empty string (keysym-style, e.g. \"ctrl+a\")", ty, field)),
    }
}

fn opt_xy(a: &Map<String, Value>, ty: &str, require_both: bool) -> ComputerUseResult<Option<(f64, f64)>> {
    let has_x = a.get("x").map(|v| !v.is_null()).unwrap_or(false);
    let has_y = a.get("y").map(|v| !v.is_null()).unwrap_or(false);
    if has_x != has_y {
        return fail(format!("{}: x and y must be given together", ty));
    }
    if require_both && !has_x {
        return fail(format!("{}: x and y are required", ty));
    }
    if has_x {
        match (num(a.get("x")), num(a.get("y"))) {
            (Some(x), Some(y)) => Ok(Some((x, y))),
            _ => fail(format!("{}: x and y must be numbers", ty)),
        }
    } else {
        Ok(None)
    }
}

fn opt_duration(a: &Map<String, Value>) -> ComputerUseResult<Option<i64>> {
    match a.get("duration_ms") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => match num(Some(v)) {
            Some(d) if (0.0..=60000.0).contains(&d) => Ok(Some(d.round() as i64)),
            _ => fail("duration_ms must be a number between 0 and 60000"),
        },
    }
}

fn insert_opt(out: &mut Map<String, Value>, k: &str, v: Option<Value>) {
    if let Some(v) = v {
        out.insert(k.to_string(), v);
    }
}

/// Validate + normalize a single action.
pub fn normalize_action(action: &Value) -> ComputerUseResult<Value> {
    let a = match action.as_object() {
        Some(o) => o,
        None => return fail("action must be an object"),
    };
    let ty = match a.get("type").and_then(|v| v.as_str()) {
        Some(t) => t,
        None => return fail("action.type is required (e.g. \"click\")"),
    };
    if !ACTION_TYPES.contains(&ty) {
        return fail(format!("unknown action type \"{}\" (known: {})", ty, ACTION_TYPES.join(", ")));
    }
    let win = opt_window_id(a)?;
    let mut out = Map::new();
    out.insert("type".into(), Value::String(ty.to_string()));

    match ty {
        "click" => {
            let xy = opt_xy(a, ty, false)?;
            let element_id = match a.get("element_id") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
                Some(_) => return fail("click: element_id must be a non-empty string"),
            };
            if element_id.is_some() && xy.is_some() {
                return fail("click: give either x/y or element_id, not both");
            }
            if element_id.is_some() && !has(a, "window_id") {
                return fail("click: element_id requires window_id");
            }
            if xy.is_none() && element_id.is_none() && has(a, "window_id") {
                return fail("click: a window-targeted click needs x/y or element_id");
            }
            let button = a
                .get("button")
                .or_else(|| a.get("mouse_button"))
                .and_then(|v| v.as_str())
                .unwrap_or("left")
                .to_string();
            if !["left", "right", "middle", "l", "r", "m"].contains(&button.as_str()) {
                return fail("click: button must be one of left|right|middle");
            }
            let count = match a.get("count").or_else(|| a.get("click_count")) {
                None | Some(Value::Null) => 1,
                Some(v) => match int(Some(v)) {
                    Some(c) if (1..=5).contains(&c) => c,
                    _ => return fail("click: count must be an integer 1..5"),
                },
            };
            insert_opt(&mut out, "window_id", win.map(|w| json!(w)));
            if let Some((x, y)) = xy {
                out.insert("x".into(), json!(x));
                out.insert("y".into(), json!(y));
            }
            insert_opt(&mut out, "element_id", element_id.map(Value::String));
            out.insert("button".into(), Value::String(button));
            out.insert("count".into(), json!(count));
            insert_opt(&mut out, "key", opt_key(a, ty)?.map(Value::String));
            insert_opt(&mut out, "duration_ms", opt_duration(a)?.map(|d| json!(d)));
        }
        "move" => {
            let xy = match opt_xy(a, ty, true)? {
                Some(p) => p,
                None => return fail("move: x and y are required"),
            };
            out.insert("x".into(), json!(xy.0));
            out.insert("y".into(), json!(xy.1));
            insert_opt(&mut out, "window_id", win.map(|w| json!(w)));
            insert_opt(&mut out, "key", opt_key(a, ty)?.map(Value::String));
        }
        "move_relative" => {
            let (dx, dy) = match (int(a.get("dx")), int(a.get("dy"))) {
                (Some(x), Some(y)) => (x, y),
                _ => return fail("move_relative: dx and dy must be integers"),
            };
            if dx.abs() > 32767 || dy.abs() > 32767 {
                return fail("move_relative: dx/dy out of range");
            }
            out.insert("dx".into(), json!(dx));
            out.insert("dy".into(), json!(dy));
            insert_opt(&mut out, "key", opt_key(a, ty)?.map(Value::String));
        }
        "drag" => {
            let path = match a.get("path").and_then(|v| v.as_array()) {
                Some(p) => p,
                None => return fail("drag: path must contain at least two points"),
            };
            if path.len() < 2 {
                return fail("drag: path must contain at least two points");
            }
            if path.len() > 64 {
                return fail("drag: path is too long (max 64 points)");
            }
            let mut pts = Vec::with_capacity(path.len());
            for (i, p) in path.iter().enumerate() {
                let po = p.as_object();
                let ok = po.map(|o| num(o.get("x")).is_some() && num(o.get("y")).is_some()).unwrap_or(false);
                if !ok {
                    return fail(format!("drag: path[{}] must be {{x, y}}", i));
                }
                pts.push(json!({"x": p["x"], "y": p["y"]}));
            }
            out.insert("path".into(), Value::Array(pts));
            insert_opt(&mut out, "window_id", win.map(|w| json!(w)));
            insert_opt(&mut out, "key", opt_key(a, ty)?.map(Value::String));
        }
        "scroll" => {
            let direction = a.get("direction").and_then(|v| v.as_str()).unwrap_or("");
            if !["up", "down", "left", "right", "u", "d", "l", "r"].contains(&direction) {
                return fail("scroll: direction must be up|down|left|right");
            }
            let pixels = match a.get("pixels") {
                None | Some(Value::Null) => 240.0,
                Some(v) => match num(Some(v)) {
                    Some(p) if p > 0.0 && p <= 20000.0 => p,
                    _ => return fail("scroll: pixels must be 1..20000"),
                },
            };
            let xy = opt_xy(a, ty, false)?;
            let element_id = match a.get("element_id") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => Some(s.clone()),
                Some(_) => return fail("scroll: element_id requires window_id"),
            };
            if element_id.is_some() && !has(a, "window_id") {
                return fail("scroll: element_id requires window_id");
            }
            out.insert("direction".into(), Value::String(direction.to_string()));
            out.insert("pixels".into(), json!(pixels));
            if let Some((x, y)) = xy {
                out.insert("x".into(), json!(x));
                out.insert("y".into(), json!(y));
            }
            insert_opt(&mut out, "window_id", win.map(|w| json!(w)));
            insert_opt(&mut out, "element_id", element_id.map(Value::String));
            insert_opt(&mut out, "key", opt_key(a, ty)?.map(Value::String));
        }
        "press_key" => {
            out.insert("key".into(), Value::String(req_key(a, ty, "key")?));
            insert_opt(&mut out, "window_id", win.map(|w| json!(w)));
            insert_opt(&mut out, "duration_ms", opt_duration(a)?.map(|d| json!(d)));
        }
        "key_down" | "key_up" => {
            out.insert("key".into(), Value::String(req_key(a, ty, "key")?));
            insert_opt(&mut out, "window_id", win.map(|w| json!(w)));
        }
        "type_text" => {
            let text = match a.get("text").and_then(|v| v.as_str()) {
                Some(t) if !t.is_empty() => t,
                _ => return fail("type_text: text must be a non-empty string"),
            };
            if text.chars().count() > MAX_TEXT_LENGTH {
                return fail("type_text: text too long");
            }
            if has(a, "element_id") && !has(a, "window_id") {
                return fail("type_text: element_id requires window_id");
            }
            if has(a, "element_id") && !a.get("element_id").map(|v| v.is_string()).unwrap_or(false) {
                return fail("type_text: element_id must be a string");
            }
            out.insert("text".into(), Value::String(text.to_string()));
            insert_opt(&mut out, "window_id", win.map(|w| json!(w)));
            insert_opt(&mut out, "element_id", a.get("element_id").filter(|v| !v.is_null()).cloned());
        }
        "type_characters" => {
            let text = match a.get("text").and_then(|v| v.as_str()) {
                Some(t) if !t.is_empty() => t,
                _ => return fail("type_characters: text must be a non-empty string"),
            };
            if text.chars().count() > 10000 {
                return fail("type_characters: text too long (max 10000)");
            }
            out.insert("text".into(), Value::String(text.to_string()));
            out.insert("window_id".into(), json!(req_window_id(a, ty)?));
        }
        "clipboard_read" => {
            out.insert("window_id".into(), json!(req_window_id(a, ty)?));
        }
        "clipboard_write" => {
            let handle = a.get("handle").or_else(|| a.get("clipboard_handle")).and_then(|v| v.as_str());
            let handle = match handle {
                Some(h) if !h.is_empty() => h.to_string(),
                _ => return fail("clipboard_write: handle (from clipboard_read) is required"),
            };
            out.insert("handle".into(), Value::String(handle));
            out.insert("window_id".into(), json!(req_window_id(a, ty)?));
        }
        "clipboard_release" => {
            let handle = a.get("handle").or_else(|| a.get("clipboard_handle")).and_then(|v| v.as_str());
            let handle = match handle {
                Some(h) if !h.is_empty() => h.to_string(),
                _ => return fail("clipboard_release: handle is required"),
            };
            out.insert("handle".into(), Value::String(handle));
        }
        "activate_window" => {
            out.insert("window_id".into(), json!(req_window_id(a, ty)?));
        }
        "launch_app" => {
            let app = match a.get("app").and_then(|v| v.as_str()) {
                Some(s) if !s.is_empty() => s.to_string(),
                _ => return fail("launch_app: app must be a non-empty string"),
            };
            out.insert("app".into(), Value::String(app));
        }
        "perform_secondary_action" => {
            let element_id = match a.get("element_id").and_then(|v| v.as_str()) {
                Some(s) if !s.is_empty() => s.to_string(),
                _ => return fail("perform_secondary_action: element_id is required"),
            };
            let action = match a.get("action").and_then(|v| v.as_str()) {
                Some(s) if !s.is_empty() => s.to_string(),
                _ => return fail("perform_secondary_action: action is required"),
            };
            if let Some(t) = a.get("text") {
                if !t.is_null() && !t.is_string() {
                    return fail("perform_secondary_action: text must be a string");
                }
            }
            out.insert("window_id".into(), json!(req_window_id(a, ty)?));
            out.insert("element_id".into(), Value::String(element_id));
            out.insert("action".into(), Value::String(action));
            if let Some(t) = a.get("text").and_then(|v| v.as_str()) {
                out.insert("text".into(), Value::String(t.to_string()));
            }
        }
        "wait" => {
            let ms = match a.get("ms") {
                None | Some(Value::Null) => 300.0,
                Some(v) => match num(Some(v)) {
                    Some(m) if (0.0..=60000.0).contains(&m) => m,
                    _ => return fail("wait: ms must be 0..60000"),
                },
            };
            out.insert("ms".into(), json!(ms.round() as i64));
        }
        "settle" => {
            let max_ms = match a.get("max_ms") {
                None | Some(Value::Null) => 4000.0,
                Some(v) => match num(Some(v)) {
                    Some(m) if (50.0..=60000.0).contains(&m) => m,
                    _ => return fail("settle: max_ms must be 50..60000"),
                },
            };
            let quiet_ms = match a.get("quiet_ms") {
                None | Some(Value::Null) => 250.0,
                Some(v) => match num(Some(v)) {
                    Some(m) if m >= 30.0 && m <= max_ms.min(10000.0) => m,
                    _ => return fail("settle: quiet_ms must be 30..min(max_ms, 10000)"),
                },
            };
            let poll_ms = match a.get("poll_ms") {
                None | Some(Value::Null) => 120.0,
                Some(v) => match num(Some(v)) {
                    Some(m) if (20.0..=2000.0).contains(&m) => m,
                    _ => return fail("settle: poll_ms must be 20..2000"),
                },
            };
            insert_opt(&mut out, "window_id", win.map(|w| json!(w)));
            out.insert("max_ms".into(), json!(max_ms.round() as i64));
            out.insert("quiet_ms".into(), json!(quiet_ms.round() as i64));
            out.insert("poll_ms".into(), json!(poll_ms.round() as i64));
        }
        _ => return fail(format!("unknown action type \"{}\"", ty)),
    }
    Ok(Value::Object(out))
}

/// Validate a batch of actions.
pub fn normalize_actions(actions: &Value, max: usize) -> ComputerUseResult<Vec<Value>> {
    let arr = match actions.as_array() {
        Some(a) if !a.is_empty() => a,
        _ => return fail("actions must be a non-empty array"),
    };
    if arr.len() > max {
        return fail(format!("too many actions ({} > {})", arr.len(), max));
    }
    let mut out = Vec::with_capacity(arr.len());
    for (i, a) in arr.iter().enumerate() {
        match normalize_action(a) {
            Ok(v) => out.push(v),
            Err(mut e) => {
                e.message = format!("actions[{}]: {}", i, e.message);
                return Err(e);
            }
        }
    }
    Ok(out)
}

/// The JSON schema describing one action (for MCP tool definitions).
pub fn action_json_schema() -> Value {
    json!({
        "type": "object",
        "description": "One UI action: set `type` + its fields. Coordinates are desktop px, or window-relative with window_id.",
        "properties": {
            "type": { "type": "string", "enum": ACTION_TYPES },
            "window_id": { "type": "integer", "description": "Target window id." },
            "x": { "type": "number" },
            "y": { "type": "number" },
            "dx": { "type": "integer" },
            "dy": { "type": "integer" },
            "element_id": { "type": "string", "description": "Element id from computer_observe." },
            "button": { "type": "string", "enum": ["left", "right", "middle"], "default": "left" },
            "count": { "type": "integer", "minimum": 1, "maximum": 5, "default": 1 },
            "key": { "type": "string", "description": "Key chord, e.g. \"ctrl+a\" or \"Return\"." },
            "duration_ms": { "type": "number" },
            "text": { "type": "string" },
            "direction": { "type": "string", "enum": ["up", "down", "left", "right"] },
            "pixels": { "type": "number", "default": 240 },
            "path": { "type": "array", "items": { "type": "object", "properties": { "x": { "type": "number" }, "y": { "type": "number" } }, "required": ["x", "y"] }, "minItems": 2 },
            "app": { "type": "string", "description": "App id or name." },
            "action": { "type": "string", "description": "Secondary action name." },
            "handle": { "type": "string", "description": "Clipboard handle from clipboard_read." },
            "ms": { "type": "number", "description": "wait: milliseconds." },
            "max_ms": { "type": "number" },
            "quiet_ms": { "type": "number" },
            "poll_ms": { "type": "number" }
        },
        "required": ["type"]
    })
}
