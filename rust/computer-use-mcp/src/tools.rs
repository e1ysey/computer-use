//! MCP tool definitions + handlers for Computer Use.
//!
//! Port of `src/mcp/tools.js`. Tool definitions (names, titles, descriptions,
//! inputSchema, annotations) are embedded verbatim from tools.js and the
//! `ACTION_JSON_SCHEMA` from protocol.js.

use serde_json::{json, Map, Value};
use computer_use_client::{Client, ClientError, VERSION};
use std::sync::OnceLock;

pub const COMPUTER_USE_PROMPT: &str = include_str!("computer_use_prompt.txt");

static PUBLIC_TOOL_DEFS: OnceLock<Value> = OnceLock::new();

/// The 7 public tool definitions (without handlers), in the exact order and
/// shape of `PUBLIC_TOOL_DEFS` from tools.js.
pub fn public_tool_defs() -> &'static Value {
    PUBLIC_TOOL_DEFS
        .get_or_init(|| serde_json::from_str(include_str!("tool_defs.json")).expect("tool_defs.json"))
}

pub const TOOL_NAMES: [&str; 7] = [
    "computer_windows",
    "computer_observe",
    "computer_act",
    "computer_screenshot",
    "computer_wait",
    "computer_cancel",
    "computer_flow",
];

pub const READ_ONLY_TOOLS: [&str; 4] = [
    "computer_windows",
    "computer_observe",
    "computer_screenshot",
    "computer_wait",
];

pub fn is_known_tool(name: &str) -> bool {
    TOOL_NAMES.contains(&name)
}

pub fn is_read_only_tool(name: &str) -> bool {
    READ_ONLY_TOOLS.contains(&name)
}

pub enum HandlerError {
    Client(ClientError),
    Message(String),
}

impl From<ClientError> for HandlerError {
    fn from(err: ClientError) -> Self {
        HandlerError::Client(err)
    }
}

impl HandlerError {
    /// Text format used by tools/call error results:
    /// `Error[ (code)]: message`.
    pub fn format_for_tool(&self) -> String {
        match self {
            HandlerError::Client(err) => {
                let code = if err.code.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", err.code)
                };
                format!("Error{}: {}", code, err.message)
            }
            HandlerError::Message(msg) => format!("Error: {}", msg),
        }
    }
}

// ------------------------------------------------------------------ value helpers

pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0 && !f.is_nan()).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

pub fn field_truthy(obj: &Value, key: &str) -> bool {
    obj.get(key).map(truthy).unwrap_or(false)
}

pub fn js_number_str(n: f64) -> String {
    if n.is_nan() {
        return "NaN".to_string();
    }
    if n.is_infinite() {
        return if n > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    if n == 0.0 {
        return "0".to_string();
    }
    if n.fract() == 0.0 && n.abs() < 1e21 {
        return format!("{:.0}", n);
    }
    format!("{}", n)
}

pub fn js_to_string(v: &Value) -> String {
    match v {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(u) = n.as_u64() {
                u.to_string()
            } else if let Some(f) = n.as_f64() {
                js_number_str(f)
            } else {
                n.to_string()
            }
        }
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::Null => String::new(),
                other => js_to_string(other),
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_string(),
    }
}

/// Template interpolations like `${obj.key}` ("undefined" when absent).
pub fn field_string(obj: &Value, key: &str) -> String {
    match obj.get(key) {
        None => "undefined".to_string(),
        Some(Value::Null) => "null".to_string(),
        Some(v) => js_to_string(v),
    }
}

/// `${obj.key ?? fallback}`.
pub fn field_or(obj: &Value, key: &str, fallback: &str) -> String {
    match obj.get(key) {
        None | Some(Value::Null) => fallback.to_string(),
        Some(v) => js_to_string(v),
    }
}

/// JSON.stringify(undefined) === undefined (template renders "undefined").
pub fn js_json_value_opt(v: Option<&Value>) -> String {
    match v {
        None => "undefined".to_string(),
        Some(v) => serde_json::to_string(v).unwrap_or_else(|_| "undefined".to_string()),
    }
}

pub fn js_json_string(s: &str) -> String {
    serde_json::to_string(&Value::String(s.to_string())).unwrap_or_else(|_| format!("\"{}\"", s))
}

pub fn parse_js_number(s: &str) -> f64 {
    let t = s.trim();
    if t.is_empty() {
        return 0.0;
    }
    let lower = t.to_ascii_lowercase();
    if lower == "infinity" || lower == "+infinity" {
        return f64::INFINITY;
    }
    if lower == "-infinity" {
        return f64::NEG_INFINITY;
    }
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return u64::from_str_radix(hex, 16)
            .map(|v| v as f64)
            .unwrap_or(f64::NAN);
    }
    t.parse::<f64>().unwrap_or(f64::NAN)
}

pub fn js_to_number(v: &Value) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => parse_js_number(s),
        Value::Bool(b) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        Value::Null => 0.0,
        Value::Array(items) => match items.len() {
            0 => 0.0,
            1 => js_to_number(&items[0]),
            _ => f64::NAN,
        },
        Value::Object(_) => f64::NAN,
    }
}

pub fn number_to_json(n: f64) -> Value {
    if !n.is_finite() {
        return Value::Null;
    }
    if n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_992.0 {
        return Value::Number(serde_json::Number::from(n as i64));
    }
    serde_json::Number::from_f64(n)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

pub fn format_bytes(v: Option<&Value>) -> String {
    let n = match v.and_then(|x| x.as_f64()) {
        Some(n) if n.is_finite() => n,
        _ => return "-".to_string(),
    };
    if n < 1024.0 {
        return format!("{} B", js_number_str(n));
    }
    if n < 1024.0 * 1024.0 {
        return format!("{:.1} KB", n / 1024.0);
    }
    if n < 1024.0 * 1024.0 * 1024.0 {
        return format!("{:.1} MB", n / 1024.0 / 1024.0);
    }
    format!("{:.2} GB", n / 1024.0 / 1024.0 / 1024.0)
}

fn truncate_str(s: &str, max: usize) -> String {
    let count = s.chars().count();
    if count <= max {
        return s.to_string();
    }
    let keep = max.saturating_sub(1);
    let mut out: String = s.chars().take(keep).collect();
    out.push('…');
    out
}

/// Mirrors `oneLine` from src/shared/util.js: collapse whitespace + truncate.
pub fn one_line(s: &str, max: usize) -> String {
    let collapsed: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_str(&collapsed, max)
}

// ------------------------------------------------------------------ blocks

fn text(s: &str) -> Value {
    json!({ "type": "text", "text": s })
}

fn image_block(data_b64: &str, mime: Option<&Value>) -> Value {
    let mut block = Map::new();
    block.insert("type".to_string(), json!("image"));
    block.insert("data".to_string(), json!(data_b64));
    if let Some(m) = mime {
        block.insert("mimeType".to_string(), m.clone());
    }
    Value::Object(block)
}

fn ok(content: Vec<Value>) -> Value {
    json!({ "content": content })
}

fn error_result(message: &str) -> Value {
    json!({
        "content": [text(message)],
        "isError": true
    })
}

// ------------------------------------------------------------------ window formatting

fn window_line(w: &Value) -> String {
    let mut flags: Vec<String> = Vec::new();
    if field_truthy(w, "focused") {
        flags.push("focused".to_string());
    }
    if field_truthy(w, "modal") {
        flags.push("modal".to_string());
    }
    if let Some(wt) = w.get("window_type") {
        if truthy(wt) && wt.as_str() != Some("normal") {
            flags.push(js_to_string(wt));
        }
    }
    let suffix = if flags.is_empty() {
        String::new()
    } else {
        format!(" [{}]", flags.join(","))
    };
    format!(
        "- id={} app={} title={} {}×{}@{},{}{}",
        field_string(w, "id"),
        js_json_value_opt(w.get("app")),
        js_json_string(&one_line(&field_or(w, "title", ""), 90)),
        field_string(w, "width"),
        field_string(w, "height"),
        field_string(w, "x"),
        field_string(w, "y"),
        suffix
    )
}

/// Mirrors `formatWindowList` from tools.js. The `windows` slice must already
/// be the array from `windows.list` (not the wrapper object).
pub fn format_window_list(windows: &[Value]) -> String {
    if windows.is_empty() {
        return "No windows are open on the desktop.".to_string();
    }
    let focused = windows.iter().find(|w| field_truthy(w, "focused"));
    let mut lines: Vec<String> = vec![format!("{} window(s):", windows.len())];
    for w in windows {
        lines.push(window_line(w));
    }
    lines.push(String::new());
    match focused {
        Some(f) => lines.push(format!(
            "focused: id={} {} ({})",
            field_string(f, "id"),
            js_json_string(&one_line(&field_or(f, "title", ""), 90)),
            field_string(f, "app")
        )),
        None => lines.push("focused: none".to_string()),
    }
    lines.join("\n")
}

fn windows_from_res(res: &Value) -> Vec<Value> {
    res.get("windows")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
}

/// JS objects keep insertion order while serde_json maps are key-sorted.
/// Reproduce the reference (JS) field order for the settle result object so the
/// tool text is byte-identical to the Node implementation.
fn compact_output_json(v: &Value) -> String {
    const ORDER: [&str; 4] = ["settled", "waited_ms", "polls", "hash"];
    if let Some(o) = v.as_object() {
        if !o.is_empty() && o.keys().all(|k| ORDER.contains(&k.as_str())) {
            let mut s = String::from("{");
            let mut first = true;
            for k in ORDER {
                if let Some(val) = o.get(k) {
                    if !first {
                        s.push(',');
                    }
                    first = false;
                    s.push_str(&serde_json::to_string(k).unwrap_or_default());
                    s.push(':');
                    s.push_str(&serde_json::to_string(val).unwrap_or_default());
                }
            }
            s.push('}');
            return s;
        }
    }
    serde_json::to_string(v).unwrap_or_default()
}

fn settle_text(output: &Value) -> String {
    format!(
        "Settle: {} after {}ms ({} poll(s)).",
        if field_truthy(output, "settled") {
            "UI is stable"
        } else {
            "timed out before the UI stopped changing"
        },
        field_string(output, "waited_ms"),
        field_string(output, "polls")
    )
}

// ------------------------------------------------------------------ tool handlers

fn handle_windows(client: &mut Client, _args: &Value) -> Result<Value, HandlerError> {
    let res = client.list_windows()?;
    let windows = windows_from_res(&res);
    Ok(ok(vec![text(&format_window_list(&windows))]))
}

fn handle_observe(client: &mut Client, args: &Value) -> Result<Value, HandlerError> {
    let wid = args.get("window_id");
    if wid.is_none() || wid == Some(&Value::Null) {
        let res = client.list_windows()?;
        let windows = windows_from_res(&res);
        let list = format_window_list(&windows);
        return Ok(ok(vec![text(&format!(
            "{}\n\nCall computer_observe with a window_id to read that window's accessibility tree.",
            list
        ))]));
    }
    let wid_val = wid.unwrap();
    let include_ax = args
        .get("include_ax")
        .map(|v| v != &Value::Bool(false))
        .unwrap_or(true);
    let include_shot = args.get("include_screenshot") == Some(&Value::Bool(true));
    let mut params = Map::new();
    params.insert(
        "window_id".to_string(),
        number_to_json(js_to_number(wid_val)),
    );
    params.insert(
        "include_screenshot".to_string(),
        Value::Bool(include_shot || !include_ax),
    );
    if let Some(q) = args.get("query") {
        if truthy(q) {
            params.insert("query".to_string(), Value::String(js_to_string(q)));
        }
    }
    if include_shot {
        params.insert("inline".to_string(), Value::Bool(true));
    }
    let res = client.window_state(Value::Object(params))?;
    let w = res.get("window").cloned().unwrap_or(Value::Null);
    let ax = res.get("ax").cloned().unwrap_or(Value::Null);
    let header = format!(
        "window id={} {} ({}) {}×{}@{},{}{} · ax_source={} · nodes={}{}",
        field_string(&w, "id"),
        js_json_string(&one_line(&field_or(&w, "title", ""), 100)),
        field_or(&w, "app", "?"),
        field_string(&w, "width"),
        field_string(&w, "height"),
        field_string(&w, "x"),
        field_string(&w, "y"),
        if field_truthy(&w, "focused") { " focused" } else { "" },
        field_string(&res, "ax_tree_source"),
        field_string(&ax, "nodes"),
        if field_truthy(&ax, "truncated") { " (truncated)" } else { "" }
    );
    let body = if include_ax {
        let ax_text = ax
            .get("text")
            .filter(|v| truthy(v))
            .map(js_to_string)
            .unwrap_or_default();
        if ax_text.is_empty() {
            "(empty accessibility tree)".to_string()
        } else {
            ax_text
        }
    } else {
        "(accessibility tree skipped; include_ax=false)".to_string()
    };
    let mut content = vec![text(&format!("{}\n\n{}", header, body))];
    if let Some(shots) = res.get("screenshots").and_then(|v| v.as_array()) {
        for s in shots {
            if let Some(data) = s.get("data_b64").filter(|v| truthy(v)) {
                content.push(image_block(&js_to_string(data), s.get("mime")));
            }
        }
    }
    Ok(ok(content))
}

fn last_action_window_id(actions: &[Value]) -> Option<Value> {
    for a in actions.iter().rev() {
        if let Some(w) = a.get("window_id") {
            if !w.is_null() {
                let n = js_to_number(w);
                if n.is_finite() {
                    return Some(number_to_json(n));
                }
            }
        }
    }
    None
}

fn handle_act(client: &mut Client, args: &Value) -> Result<Value, HandlerError> {
    let actions: Vec<Value> = match args.get("actions") {
        Some(Value::Array(a)) => a.clone(),
        Some(other) if truthy(other) => vec![other.clone()],
        _ => Vec::new(),
    };
    if actions.is_empty() {
        return Err(HandlerError::Message(
            "computer_act: actions must be a non-empty array".to_string(),
        ));
    }
    let stop_on_error = args.get("stop_on_error") != Some(&Value::Bool(false));
    let res = client.act_with_options(Value::Array(actions.clone()), stop_on_error, None)?;
    let results = res
        .get("results")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut lines: Vec<String> = Vec::new();
    for r in &results {
        if field_truthy(r, "ok") {
            let extra = match r.get("output") {
                Some(Value::Object(map)) if !map.is_empty() => {
                    format!(" {}", compact_output_json(r.get("output").unwrap()))
                }
                _ => String::new(),
            };
            lines.push(format!(
                "ok   [{}] {} ({}ms){}",
                field_string(r, "index"),
                field_string(r, "type"),
                field_string(r, "ms"),
                extra
            ));
        } else {
            let err = r.get("error").cloned().unwrap_or(Value::Null);
            lines.push(format!(
                "FAIL [{}] {} ({}ms) — {}: {}",
                field_string(r, "index"),
                field_string(r, "type"),
                field_string(r, "ms"),
                field_string(&err, "code"),
                field_string(&err, "message")
            ));
        }
    }
    lines.push(String::new());
    let res_ok = field_truthy(&res, "ok");
    lines.push(format!(
        "{} — {} executed, {}ms total.",
        if res_ok {
            "All actions succeeded"
        } else {
            "One or more actions failed"
        },
        results.len(),
        field_string(&res, "ms")
    ));
    let mut content = vec![text(&lines.join("\n"))];

    let want_settle = args.get("settle") == Some(&Value::Bool(true));
    let want_observe = args.get("observe") == Some(&Value::Bool(true));
    if res_ok && (want_settle || want_observe) {
        let verify = (|| -> Result<(), HandlerError> {
            let mut target = last_action_window_id(&actions);
            if target.is_none() {
                let wins = client.list_windows()?;
                let windows = windows_from_res(&wins);
                target = windows
                    .iter()
                    .find(|w| field_truthy(w, "focused"))
                    .and_then(|w| w.get("id").cloned());
            }
            match target {
                None => content.push(text(
                    "Verify skipped: no target window (name a window_id in an action).",
                )),
                Some(target_id) => {
                    if want_settle {
                        let sr = client.act_with_options(
                            json!([{ "type": "settle", "window_id": target_id }]),
                            true,
                            None,
                        )?;
                        let one = sr
                            .get("results")
                            .and_then(|v| v.as_array())
                            .and_then(|a| a.first())
                            .cloned()
                            .unwrap_or(Value::Null);
                        if field_truthy(&one, "ok") {
                            let o = one.get("output").cloned().unwrap_or_else(|| json!({}));
                            content.push(text(&settle_text(&o)));
                        } else {
                            let msg = one
                                .get("error")
                                .and_then(|e| e.get("message"))
                                .filter(|v| !v.is_null())
                                .map(js_to_string)
                                .unwrap_or_else(|| "unknown error".to_string());
                            content.push(text(&format!("Settle failed: {}", msg)));
                        }
                    }
                    if want_observe {
                        let obs = handle_observe(
                            client,
                            &json!({ "window_id": target_id, "include_ax": true }),
                        )?;
                        if let Some(blocks) = obs.get("content").and_then(|v| v.as_array()) {
                            content.extend(blocks.iter().cloned());
                        }
                    }
                }
            }
            Ok(())
        })();
        if let Err(err) = verify {
            let (code, msg) = match &err {
                HandlerError::Client(e) => (
                    if e.code.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", e.code)
                    },
                    e.message.clone(),
                ),
                HandlerError::Message(m) => (String::new(), m.clone()),
            };
            content.push(text(&format!("Verify error{}: {}", code, msg)));
            return Ok(json!({ "content": content, "isError": true }));
        }
    }
    Ok(ok(content))
}

fn handle_screenshot(client: &mut Client, args: &Value) -> Result<Value, HandlerError> {
    let mut params = Map::new();
    if let Some(w) = args.get("window_id") {
        if !w.is_null() {
            params.insert("window_id".to_string(), number_to_json(js_to_number(w)));
        }
    }
    params.insert("inline".to_string(), Value::Bool(true));
    let res = client.screenshot(Value::Object(params))?;
    let cap = format!(
        "screenshot seq={} {}×{} {} {} (file: {})",
        field_string(&res, "seq"),
        field_or(&res, "width", "?"),
        field_or(&res, "height", "?"),
        format_bytes(res.get("bytes")),
        field_string(&res, "mime"),
        field_string(&res, "path")
    );
    let mut content = vec![text(&cap)];
    let include_inline = args.get("inline") != Some(&Value::Bool(false));
    if include_inline {
        if let Some(data) = res.get("data_b64").filter(|v| truthy(v)) {
            content.push(image_block(&js_to_string(data), res.get("mime")));
        }
    }
    Ok(ok(content))
}

fn handle_wait(client: &mut Client, args: &Value) -> Result<Value, HandlerError> {
    let ms = match args.get("ms") {
        Some(v) if v.is_number() => {
            let f = v.as_f64().unwrap_or(500.0);
            if f.is_finite() {
                f.max(0.0).min(60000.0)
            } else {
                500.0
            }
        }
        _ => 500.0,
    };
    if args.get("settle") == Some(&Value::Bool(false)) {
        let sleep_ms = ms.max(0.0) as u64;
        std::thread::sleep(std::time::Duration::from_millis(sleep_ms));
        return Ok(ok(vec![text(&format!("Waited {}ms.", js_number_str(ms)))]));
    }
    let mut action = Map::new();
    action.insert("type".to_string(), json!("settle"));
    if let Some(w) = args.get("window_id") {
        if !w.is_null() {
            action.insert("window_id".to_string(), number_to_json(js_to_number(w)));
        }
    }
    if let Some(v) = args.get("max_ms") {
        if truthy(v) {
            action.insert("max_ms".to_string(), number_to_json(js_to_number(v)));
        }
    }
    if let Some(v) = args.get("quiet_ms") {
        if truthy(v) {
            action.insert("quiet_ms".to_string(), number_to_json(js_to_number(v)));
        }
    }
    let res = client.act_with_options(json!([Value::Object(action)]), true, None)?;
    let r = res
        .get("results")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .cloned()
        .unwrap_or(Value::Null);
    if !field_truthy(&r, "ok") {
        let msg = r
            .get("error")
            .and_then(|e| e.get("message"))
            .filter(|v| !v.is_null())
            .map(js_to_string)
            .unwrap_or_else(|| "settle failed".to_string());
        return Err(HandlerError::Message(msg));
    }
    let o = r.get("output").cloned().unwrap_or_else(|| json!({}));
    Ok(ok(vec![text(&settle_text(&o))]))
}

fn handle_flow(client: &mut Client, args: &Value) -> Result<Value, HandlerError> {
    let steps = match args.get("steps") {
        Some(Value::Array(a)) if !a.is_empty() => a.clone(),
        _ => {
            return Err(HandlerError::Message(
                "computer_flow: steps must be a non-empty array".to_string(),
            ))
        }
    };
    let mut params = Map::new();
    params.insert("steps".to_string(), Value::Array(steps));
    if let Some(w) = args.get("window_id") {
        if !w.is_null() {
            params.insert("window_id".to_string(), number_to_json(js_to_number(w)));
        }
    }
    if let Some(w) = args.get("window") {
        let empty_string = w.as_str() == Some("");
        if !w.is_null() && !empty_string {
            let win = match w.as_str() {
                Some(s) => json!({ "app": s }),
                None => w.clone(),
            };
            params.insert("window".to_string(), win);
        }
    }
    if args.get("stop_on_error") == Some(&Value::Bool(false)) {
        params.insert("stop_on_error".to_string(), Value::Bool(false));
    }
    let res = client.flow(Value::Object(params))?;
    let okb = res.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
    let steps_arr = res
        .get("steps")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut lines: Vec<String> = Vec::new();
    lines.push(format!(
        "flow {} — {} step(s), {}ms, window {}",
        if okb { "ok" } else { "FAILED" },
        steps_arr.len(),
        field_string(&res, "ms"),
        field_string(&res, "window_id")
    ));
    for s in &steps_arr {
        let s_ok = s.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
        let extra = if s_ok {
            match s.get("output") {
                Some(v @ Value::Object(m)) if !m.is_empty() => {
                    format!(" {}", compact_output_json(v))
                }
                _ => String::new(),
            }
        } else {
            let err = s.get("error").cloned().unwrap_or(Value::Null);
            format!(" — {}: {}", field_string(&err, "code"), field_string(&err, "message"))
        };
        lines.push(format!(
            "{} [{}] {} ({}ms){}",
            if s_ok { "ok  " } else { "FAIL" },
            field_string(s, "index"),
            s.get("op").and_then(|v| v.as_str()).unwrap_or("?"),
            field_string(s, "ms"),
            extra
        ));
    }
    let data = res.get("data").cloned().unwrap_or_else(|| json!({}));
    if let Some(t) = data.get("text") {
        if !t.is_null() {
            lines.push(String::new());
            lines.push("--- text ---".to_string());
            lines.push(js_to_string(t));
        }
    }
    if let Some(Value::Array(m)) = data.get("matches") {
        lines.push(String::new());
        lines.push(format!(
            "matches: {}",
            serde_json::to_string(&Value::Array(m.clone())).unwrap_or_default()
        ));
    }
    if let Some(Value::Array(shots)) = data.get("screenshots") {
        let paths: Vec<String> = shots.iter().map(|s| field_string(s, "path")).collect();
        lines.push(String::new());
        lines.push(format!("screenshots: {}", paths.join(", ")));
    }
    Ok(ok(vec![text(&lines.join("\n"))]))
}

fn handle_cancel(client: &mut Client, _args: &Value) -> Result<Value, HandlerError> {
    client.cancel()?;
    Ok(ok(vec![text(
        "Cancel signalled: the current action batch will stop, remaining actions are skipped.",
    )]))
}

pub fn call_handler(
    name: &str,
    client: &mut Client,
    args: &Value,
) -> Result<Value, HandlerError> {
    match name {
        "computer_windows" => handle_windows(client, args),
        "computer_observe" => handle_observe(client, args),
        "computer_act" => handle_act(client, args),
        "computer_screenshot" => handle_screenshot(client, args),
        "computer_wait" => handle_wait(client, args),
        "computer_cancel" => handle_cancel(client, args),
        "computer_flow" => handle_flow(client, args),
        other => Err(HandlerError::Message(format!("Unknown tool: {}", other))),
    }
}

// ------------------------------------------------------------------ static text

pub const INSTRUCTIONS: &str = "Computer Use gives you eyes and hands on the user's desktop: computer_windows, computer_observe (accessibility tree + optional screenshot), computer_act (click/type/key/scroll/drag/...), computer_screenshot, computer_wait (settle), computer_cancel and computer_flow (one-call recipes: goto/wait/read/extract/click_text that return page text instead of screenshots). Always observe before acting and verify after acting. Read the computer-use prompt (prompts/get name=\"computer-use\") for the full playbook.";

pub fn protocol_reference() -> String {
    format!(
        "Computer Use tool set (v{})

computer_windows {{}}                       list windows
computer_observe {{window_id?, include_ax?, include_screenshot?, query?}}
computer_act {{actions:[...], stop_on_error?}}
computer_screenshot {{window_id?, inline?}}
computer_wait {{window_id?, settle?, max_ms?, quiet_ms?, ms?}}
computer_cancel {{}}
computer_flow {{steps:[...], window_id?, window?, stop_on_error?}}

Flow step types (computer_flow.steps[i]):
  {{\"goto\":url}} {{\"wait\":{{text|gone|changed|ms}}}} {{\"read\":{{max_lines?}}}} {{\"extract\":{{regex,flags?,group?,max?}}}}
  {{\"click_text\":text}} {{\"click\":{{x,y}}}} {{\"scroll\":\"down\"}} {{\"key\":chord}} {{\"type\":text}} {{\"screenshot\":true}} {{\"sleep\":ms}}
  {{\"if\":{{exists|text|gone|changed}},then,else}} {{\"until\":cond,steps,timeout_ms,poll_ms}} {{\"repeat\":N,steps}}
  — or {{\"op\":\"name\", ...params}}

Action types (computer_act.actions[i].type):
  click, move, move_relative, drag, scroll, press_key, key_down, key_up,
  type_text, type_characters, activate_window, launch_app, clipboard_read,
  clipboard_write, clipboard_release, perform_secondary_action, wait, settle

Coordinate rule: desktop pixels, unless window_id is present -> window-relative.
Element rule: element_id comes from the line's \"id=...\" in computer_observe.
",
        VERSION
    )
}

pub fn error_result_for(err: &HandlerError) -> Value {
    error_result(&err.format_for_tool())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_tool_defs_has_seven_tools_in_order() {
        let defs = public_tool_defs();
        let arr = defs.as_array().expect("array");
        assert_eq!(arr.len(), 7);
        let names: Vec<&str> = arr
            .iter()
            .map(|t| t.get("name").and_then(|v| v.as_str()).unwrap())
            .collect();
        assert_eq!(names, TOOL_NAMES.to_vec());
        for t in arr {
            assert!(t.get("title").and_then(|v| v.as_str()).is_some());
            assert!(t.get("description").and_then(|v| v.as_str()).is_some());
            assert!(t.get("inputSchema").is_some());
            assert!(t.get("annotations").is_some());
            assert!(t.get("handler").is_none());
        }
    }

    #[test]
    fn schemas_match_expected_shapes() {
        let defs = public_tool_defs();
        let arr = defs.as_array().unwrap();
        let observe = arr.iter().find(|t| t["name"] == "computer_observe").unwrap();
        assert_eq!(observe["annotations"]["readOnlyHint"], json!(true));
        assert_eq!(observe["inputSchema"]["properties"]["window_id"]["type"], json!("integer"));
        assert_eq!(observe["inputSchema"]["additionalProperties"], json!(false));
        let act = arr.iter().find(|t| t["name"] == "computer_act").unwrap();
        assert_eq!(act["inputSchema"]["required"][0], json!("actions"));
        let enum_vals = act["inputSchema"]["properties"]["actions"]["items"]["properties"]["type"]["enum"]
            .as_array()
            .unwrap();
        assert!(enum_vals.contains(&json!("click")));
        assert!(enum_vals.contains(&json!("settle")));
        let cancel = arr.iter().find(|t| t["name"] == "computer_cancel").unwrap();
        assert_eq!(cancel["annotations"]["readOnlyHint"], json!(false));
    }

    #[test]
    fn prompt_and_protocol_reference_text() {
        assert!(COMPUTER_USE_PROMPT.contains("computer_observe"));
        assert!(COMPUTER_USE_PROMPT.contains("element_id"));
        assert!(COMPUTER_USE_PROMPT.starts_with("# Computer use with Computer Use"));
        let ref_text = protocol_reference();
        assert!(ref_text.contains("v0.1.0"));
        assert!(ref_text.contains("computer_act"));
        assert!(ref_text.contains("Computer Use tool set"));
    }

    #[test]
    fn window_list_formatting_matches_js_shape() {
        assert_eq!(
            format_window_list(&[]),
            "No windows are open on the desktop."
        );
        let wins = vec![
            json!({"id": 1001, "app": "demo", "title": "Quarterly  Report\n", "width": 800, "height": 600, "x": 10, "y": 20, "focused": true, "window_type": "normal"}),
            json!({"id": 1002, "app": "term", "title": "term", "width": 640, "height": 480, "x": 0, "y": 0, "focused": false, "modal": true, "window_type": "dialog"}),
        ];
        let out = format_window_list(&wins);
        assert!(out.starts_with("2 window(s):\n"));
        assert!(out.contains("- id=1001 app=\"demo\" title=\"Quarterly Report\" 800×600@10,20 [focused]"));
        assert!(out.contains("- id=1002 app=\"term\" title=\"term\" 640×480@0,0 [modal,dialog]"));
        assert!(out.contains("focused: id=1001 \"Quarterly Report\" (demo)"));
    }
}
