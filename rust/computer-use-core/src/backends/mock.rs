//! MockBackend — a deterministic, dependency-free virtual desktop (port of
//! src/daemon/backends/mock.js). Renders real lossless-WebP screenshots and
//! mutation-aware accessibility trees. Used by tests and `computer-use demo`.
use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{json, Value};

use crate::backends::{Backend, Shot, Window, WindowState};
use crate::error::{ErrorCode, ComputerUseError, ComputerUseResult};
use crate::ax::condense_ax_tree;
use crate::webp::encode_webp;

const DESKTOP_W: usize = 1440;
const DESKTOP_H: usize = 900;

#[derive(Clone, Debug)]
struct MockState {
    version: u64,
    search: String,
    reply: String,
    doc_text: String,
    focused_field: String,
    last_action: Option<String>,
    launched: Option<String>,
    clicks: u64,
}

struct Inner {
    state: MockState,
    windows: Vec<Window>,
    apps: Vec<Value>,
    seq: u64,
    memo: HashMap<String, Shot>,
}

pub struct MockBackend {
    inner: Mutex<Inner>,
    ax_max_nodes: usize,
    ax_max_chars: usize,
}

fn fnv1a(s: &str) -> u32 {
    let mut h: u32 = 2166136261;
    for c in s.encode_utf16() {
        h ^= c as u32;
        h = h.wrapping_mul(16777619);
    }
    h
}

fn window(id: i64, app: &str, title: &str, x: i64, y: i64, w: i64, h: i64, focused: bool, window_type: &str) -> Window {
    Window {
        id,
        app: app.to_string(),
        title: title.to_string(),
        x,
        y,
        width: w,
        height: h,
        focused,
        modal: false,
        window_type: window_type.to_string(),
    }
}

impl MockBackend {
    pub fn new(ax_max_nodes: usize, ax_max_chars: usize) -> Self {
        let state = MockState {
            version: 0,
            search: String::new(),
            reply: String::new(),
            doc_text: "Draft: Q4 revenue grew 18% quarter over quarter; churn is flat.".into(),
            focused_field: "search".into(),
            last_action: None,
            launched: None,
            clicks: 0,
        };
        let windows = vec![
            window(1003, "computer-use-demo", "Desktop", 0, 0, DESKTOP_W as i64, DESKTOP_H as i64, false, "desktop"),
            window(1001, "computer-use-demo", "Quarterly Report — Docs", 60, 48, 760, 580, true, "normal"),
            window(1002, "computer-use-demo", "Inbox (3) — Mail", 860, 90, 520, 460, false, "normal"),
        ];
        let apps = vec![
            json!({ "id": "computer-use-docs", "name": "Computer Use Docs" }),
            json!({ "id": "computer-use-mail", "name": "Computer Use Mail" }),
            json!({ "id": "computer-use-terminal", "name": "Terminal" }),
        ];
        MockBackend {
            inner: Mutex::new(Inner { state, windows, apps, seq: 0, memo: HashMap::new() }),
            ax_max_nodes,
            ax_max_chars,
        }
    }

    fn build_tree(win: &Window, s: &MockState) -> Value {
        let tag = format!("m:{}", win.id);
        let id = |suffix: &str| format!("{}:{}", tag, suffix);
        match win.id {
            1001 => json!({
                "id": id("root"), "role": "frame", "name": win.title, "states": ["enabled", "visible", "focused"],
                "children": [
                    { "id": id("menubar"), "role": "menubar", "name": "Main menu", "children": [
                        { "id": id("menu-file"), "role": "menuitem", "name": "File", "actions": ["click"] },
                        { "id": id("menu-edit"), "role": "menuitem", "name": "Edit", "actions": ["click"] },
                        { "id": id("menu-view"), "role": "menuitem", "name": "View", "actions": ["click"] },
                    ] },
                    { "id": id("heading"), "role": "heading", "name": "Quarterly Report" },
                    { "id": id("doc-text"), "role": "paragraph", "name": s.doc_text, "states": ["visible"] },
                    { "id": id("search"), "role": "textfield", "name": "Search", "value": s.search, "states": ["editable", "focusable", "sensitive"], "actions": ["click", "setValue"] },
                    { "id": id("share"), "role": "button", "name": "Share", "states": ["enabled", "sensitive"], "actions": ["click"] },
                    { "id": id("export"), "role": "button", "name": "Export PDF", "states": ["enabled", "sensitive"], "actions": ["click"] },
                    { "id": id("sections"), "role": "list", "name": "Sections", "children": [
                        { "id": id("sec-1"), "role": "listitem", "name": "Summary", "states": ["selectable"] },
                        { "id": id("sec-2"), "role": "listitem", "name": "Revenue", "states": ["selectable"] },
                        { "id": id("sec-3"), "role": "listitem", "name": "Risks", "states": ["selectable"] },
                    ] },
                    { "id": id("track"), "role": "checkbox", "name": "Track changes", "states": ["checkable", "checked"], "actions": ["click"] },
                ]
            }),
            1002 => json!({
                "id": id("root"), "role": "frame", "name": win.title, "states": ["enabled", "visible"],
                "children": [
                    { "id": id("heading"), "role": "heading", "name": "Inbox" },
                    { "id": id("messages"), "role": "list", "name": "Messages", "children": [
                        { "id": id("msg-1"), "role": "listitem", "name": "Ana — Q4 numbers", "states": ["selected"], "actions": ["click"] },
                        { "id": id("msg-2"), "role": "listitem", "name": "Ops — Deployment notice", "actions": ["click"] },
                        { "id": id("msg-3"), "role": "listitem", "name": "Finance — Invoice #20481", "actions": ["click"] },
                    ] },
                    { "id": id("reply"), "role": "textfield", "name": "Reply", "value": s.reply, "states": ["editable", "focusable"], "actions": ["click", "setValue"] },
                    { "id": id("send"), "role": "button", "name": "Send", "states": ["enabled"], "actions": ["click"] },
                    { "id": id("archive"), "role": "button", "name": "Archive", "states": ["enabled"], "actions": ["click"] },
                ]
            }),
            _ => json!({
                "id": id("root"), "role": "frame", "name": win.title, "states": ["visible"],
                "children": [
                    { "id": id("note"), "role": "paragraph", "name": format!("Computer Use mock desktop {}×{}. Status: {}", DESKTOP_W, DESKTOP_H, s.last_action.clone().unwrap_or_else(|| "idle".to_string())) },
                ]
            }),
        }
    }

    fn focused_window(windows: &[Window]) -> Option<Window> {
        windows
            .iter()
            .find(|w| w.focused)
            .or_else(|| windows.iter().find(|w| w.window_type == "normal"))
            .or_else(|| windows.first())
            .cloned()
    }
}

// ------------------------------------------------------------------ canvas helpers

struct Canvas {
    w: usize,
    h: usize,
    buf: Vec<u8>,
}

impl Canvas {
    fn new(w: usize, h: usize) -> Self {
        Canvas { w, h, buf: vec![0u8; w * h * 3] }
    }

    fn rect(&mut self, x0: f64, y0: f64, w: f64, h: f64, c: [u8; 3]) {
        let xs = x0.round().max(0.0) as usize;
        let xe = (x0 + w).round().min(self.w as f64) as usize;
        let ys = y0.round().max(0.0) as usize;
        let ye = (y0 + h).round().min(self.h as f64) as usize;
        if xe <= xs || ys >= ye {
            return;
        }
        let row_len = (xe - xs) * 3;
        let mut row = vec![0u8; row_len];
        for px in row.chunks_exact_mut(3) {
            px[0] = c[0];
            px[1] = c[1];
            px[2] = c[2];
        }
        for y in ys..ye {
            let start = (y * self.w + xs) * 3;
            self.buf[start..start + row_len].copy_from_slice(&row);
        }
    }

    fn circle(&mut self, cx: f64, cy: f64, r: f64, c: [u8; 3]) {
        let y0 = (cy - r).round() as i64;
        let y1 = (cy + r) as i64;
        let x0 = (cx - r).round() as i64;
        let x1 = (cx + r) as i64;
        for y in y0..=y1 {
            for x in x0..=x1 {
                if x < 0 || y < 0 || x >= self.w as i64 || y >= self.h as i64 {
                    continue;
                }
                let dx = x as f64 - cx;
                let dy = y as f64 - cy;
                if dx * dx + dy * dy <= r * r {
                    let i = ((y as usize) * self.w + x as usize) * 3;
                    self.buf[i] = c[0];
                    self.buf[i + 1] = c[1];
                    self.buf[i + 2] = c[2];
                }
            }
        }
    }

    fn vgradient(&mut self, x0: f64, y0: f64, w: f64, h: f64, top: [f64; 3], bottom: [f64; 3]) {
        let xs = x0.max(0.0) as usize;
        let xe = (x0 + w).min(self.w as f64) as usize;
        let ys = y0.max(0.0) as usize;
        let ye = (y0 + h).min(self.h as f64) as usize;
        if xe <= xs || ys >= ye {
            return;
        }
        let span = (h - 1.0).max(1.0);
        let row_len = (xe - xs) * 3;
        let mut row = vec![0u8; row_len];
        for y in ys..ye {
            let t = (y as f64 - y0) / span;
            let c = [
                (top[0] + (bottom[0] - top[0]) * t).round() as i64 as u8,
                (top[1] + (bottom[1] - top[1]) * t).round() as i64 as u8,
                (top[2] + (bottom[2] - top[2]) * t).round() as i64 as u8,
            ];
            for px in row.chunks_exact_mut(3) {
                px[0] = c[0];
                px[1] = c[1];
                px[2] = c[2];
            }
            let start = (y * self.w + xs) * 3;
            self.buf[start..start + row_len].copy_from_slice(&row);
        }
    }
}

fn to_shot(w: usize, h: usize, buf: &[u8]) -> Shot {
    match encode_webp(w, h, buf) {
        Ok(bytes) => Shot { bytes, mime: "image/webp".into(), width: Some(w as u32), height: Some(h as u32) },
        Err(_) => Shot { bytes: Vec::new(), mime: "image/webp".into(), width: Some(w as u32), height: Some(h as u32) },
    }
}

fn paint_window(win: &Window, version: u64) -> Shot {
    let w = win.width.clamp(64, 2000).max(64) as usize;
    let h = win.height.clamp(64, 2000).max(64) as usize;
    let mut img = Canvas::new(w, h);
    img.vgradient(0.0, 0.0, w as f64, h as f64, [18.0, 20.0, 27.0], [28.0, 31.0, 41.0]);
    img.rect(0.0, 0.0, w as f64, 36.0, [33, 37, 48]);
    for i in 0..3 {
        let c = match i {
            0 => [255, 95, 86],
            1 => [255, 189, 46],
            _ => [39, 201, 63],
        };
        img.circle(18.0 + i as f64 * 20.0, 18.0, 6.0, c);
    }
    let seed = fnv1a(&format!("{}{}", win.title, version));
    let mut y = 64.0f64;
    let mut i = 0u32;
    while y < h as f64 - 70.0 && i < 26 {
        let lw = (w as f64 * (0.35 + (((seed >> (i % 24)) & 7) as f64) * 0.07)).floor().max(120.0);
        img.rect(40.0, y, lw.min(w as f64 - 80.0), 10.0, [92, 100, 122]);
        y += 24.0;
        i += 1;
    }
    img.rect(w as f64 - 150.0, 50.0, 110.0, 30.0, [25, 195, 125]);
    img.rect(40.0, h as f64 - 56.0, 360.0f64.min(w as f64 - 80.0), 30.0, [44, 50, 66]);
    img.rect(40.0, h as f64 - 56.0, 360.0f64.min(w as f64 - 80.0), 30.0, [70, 80, 104]);
    img.rect(42.0, h as f64 - 54.0, 356.0f64.min(w as f64 - 84.0), 26.0, [24, 27, 36]);
    to_shot(w, h, &img.buf)
}

fn paint_desktop(windows: &[Window], version: u64) -> Shot {
    let w = DESKTOP_W;
    let h = DESKTOP_H;
    let mut img = Canvas::new(w, h);
    img.vgradient(0.0, 0.0, w as f64, h as f64, [12.0, 14.0, 20.0], [26.0, 30.0, 42.0]);
    for win in windows {
        if win.window_type == "desktop" {
            continue;
        }
        let (wx, wy, ww, wh) = (win.x as f64, win.y as f64, win.width as f64, win.height as f64);
        img.rect(wx - 1.0, wy - 1.0, ww + 2.0, wh + 2.0, [64, 74, 96]);
        img.rect(wx, wy, ww, wh, [22, 25, 33]);
        img.rect(wx, wy, ww, 34.0, [38, 43, 56]);
        for i in 0..3 {
            img.circle(wx + 16.0 + i as f64 * 18.0, wy + 17.0, 5.0, [70, 80, 98]);
        }
        let seed = fnv1a(&format!("{}{}", win.title, version));
        let mut y = wy + 58.0;
        let mut i = 0u32;
        while y < wy + wh - 30.0 && i < 18 {
            let lw = (ww * (0.35 + (((seed >> (i % 20)) & 7) as f64) * 0.06)).floor();
            img.rect(wx + 28.0, y, lw.min(ww - 56.0), 9.0, [80, 88, 110]);
            y += 22.0;
            i += 1;
        }
        if win.focused {
            img.rect(wx - 1.0, wy - 1.0, ww + 2.0, 3.0, [25, 195, 125]);
        }
    }
    to_shot(w, h, &img.buf)
}

impl Backend for MockBackend {
    fn id(&self) -> &str {
        "mock"
    }
    fn native(&self) -> bool {
        false
    }
    fn init(&self) -> ComputerUseResult<()> {
        Ok(())
    }

    fn list_windows(&self) -> ComputerUseResult<Vec<Window>> {
        Ok(self.inner.lock().unwrap().windows.clone())
    }

    fn cached_window(&self, id: i64) -> Option<Window> {
        self.inner.lock().unwrap().windows.iter().find(|w| w.id == id).cloned()
    }

    fn get_window_state(
        &self,
        window_id: Option<i64>,
        include_screenshot: bool,
        query: Option<&str>,
        _follow_focused_modal: bool,
    ) -> ComputerUseResult<WindowState> {
        let mut inner = self.inner.lock().unwrap();
        let win = match window_id {
            Some(id) => inner
                .windows
                .iter()
                .find(|w| w.id == id)
                .cloned()
                .ok_or_else(|| ComputerUseError::new(ErrorCode::WindowNotFound, format!("window {} not found", id)).with_data(json!({ "window_id": id })))?,
            None => Self::focused_window(&inner.windows)
                .ok_or_else(|| ComputerUseError::new(ErrorCode::WindowNotFound, "no windows on the desktop"))?,
        };
        let tree = Self::build_tree(&win, &inner.state);
        let ax = condense_ax_tree(Some(&tree), self.ax_max_nodes, self.ax_max_chars, query);
        let shots = if include_screenshot && win.window_type != "desktop" {
            let key = format!("w:{}:{}:{}x{}:v{}", win.id, win.title, win.width.clamp(64, 2000), win.height.clamp(64, 2000), inner.state.version);
            let cached = inner.memo.get(&key).cloned();
            let shot = match cached {
                Some(s) => s,
                None => {
                    let s = paint_window(&win, inner.state.version);
                    if inner.memo.len() > 12 {
                        inner.memo.clear();
                    }
                    inner.memo.insert(key.clone(), s.clone());
                    s
                }
            };
            vec![shot]
        } else {
            vec![]
        };
        Ok(WindowState { window: win, ax, ax_tree_source: "mock".into(), ax_tree: tree, screenshots: shots, focused_modal: None })
    }

    fn get_screenshot(&self, window_id: Option<i64>) -> ComputerUseResult<Shot> {
        let mut inner = self.inner.lock().unwrap();
        match window_id {
            Some(id) => {
                let win = inner
                    .windows
                    .iter()
                    .find(|w| w.id == id)
                    .cloned()
                    .ok_or_else(|| ComputerUseError::new(ErrorCode::WindowNotFound, format!("window {} not found", id)).with_data(json!({ "window_id": id })))?;
                let version = inner.state.version;
                let key = format!("w:{}:{}:{}x{}:v{}", win.id, win.title, win.width.clamp(64, 2000), win.height.clamp(64, 2000), version);
                if let Some(s) = inner.memo.get(&key) {
                    return Ok(s.clone());
                }
                let shot = paint_window(&win, version);
                inner.memo.insert(key, shot.clone());
                Ok(shot)
            }
            None => {
                let version = inner.state.version;
                let sig = inner
                    .windows
                    .iter()
                    .map(|w| format!("{}:{}:{},{},{},{},{}", w.id, w.title, w.x, w.y, w.width, w.height, if w.focused { 1 } else { 0 }))
                    .collect::<Vec<_>>()
                    .join("|");
                let key = format!("d:v{}:{}", version, sig);
                if let Some(s) = inner.memo.get(&key) {
                    return Ok(s.clone());
                }
                let shot = paint_desktop(&inner.windows, version);
                if inner.memo.len() > 8 {
                    inner.memo.clear();
                }
                inner.memo.insert(key, shot.clone());
                Ok(shot)
            }
        }
    }

    fn list_apps(&self) -> ComputerUseResult<Vec<Value>> {
        let inner = self.inner.lock().unwrap();
        let mut out = Vec::new();
        for a in &inner.apps {
            let id = a.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let wins: Vec<Value> = inner
                .windows
                .iter()
                .filter(|w| w.window_type == "normal" && ((id == "computer-use-docs" && w.id == 1001) || (id == "computer-use-mail" && w.id == 1002)))
                .map(|w| w.to_json())
                .collect();
            out.push(json!({ "id": id, "name": a.get("name").cloned().unwrap_or(Value::Null), "windows": wins }));
        }
        Ok(out)
    }

    fn launch_app(&self, app: &str) -> ComputerUseResult<Value> {
        if app.is_empty() {
            return Err(ComputerUseError::new(ErrorCode::InvalidParams, "launch_app: app is required"));
        }
        let mut inner = self.inner.lock().unwrap();
        inner.state.launched = Some(app.to_string());
        inner.state.last_action = Some(format!("launch_app({})", app));
        inner.state.version += 1;
        Ok(json!({}))
    }

    fn act(&self, action: &Value) -> ComputerUseResult<Value> {
        let ty = action.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let mut inner = self.inner.lock().unwrap();
        match ty {
            "click" => {
                inner.state.clicks += 1;
                let target = match action.get("element_id").and_then(|v| v.as_str()) {
                    Some(e) => e.to_string(),
                    None => format!(
                        "{},{}",
                        action.get("x").map(|v| v.to_string()).unwrap_or_else(|| "undefined".into()),
                        action.get("y").map(|v| v.to_string()).unwrap_or_else(|| "undefined".into())
                    ),
                };
                inner.state.last_action = Some(format!("click({})", target));
                if let Some(e) = action.get("element_id").and_then(|v| v.as_str()) {
                    if e.ends_with(":reply") {
                        inner.state.focused_field = "reply".into();
                    } else if e.ends_with(":search") {
                        inner.state.focused_field = "search".into();
                    }
                    if e.ends_with(":share") {
                        inner.state.doc_text = format!("Shared! {}", inner.state.doc_text);
                    }
                }
            }
            "type_text" | "type_characters" => {
                let text = action.get("text").and_then(|v| v.as_str()).unwrap_or("");
                let to_reply = action.get("element_id").and_then(|v| v.as_str()).map(|e| e.ends_with(":reply")).unwrap_or(false)
                    || inner.state.focused_field == "reply";
                let target = if to_reply { &mut inner.state.reply } else { &mut inner.state.search };
                target.push_str(text);
                let chars: Vec<char> = target.chars().collect();
                if chars.len() > 2000 {
                    *target = chars[chars.len() - 2000..].iter().collect();
                }
                let short: String = text.chars().take(24).collect();
                inner.state.last_action = Some(format!("type_text({})", short));
            }
            "press_key" => {
                let key = action.get("key").and_then(|v| v.as_str()).unwrap_or("").to_string();
                inner.state.last_action = Some(format!("press_key({})", key));
                if key.to_lowercase().contains("backspace") {
                    let target = if inner.state.focused_field == "reply" { &mut inner.state.reply } else { &mut inner.state.search };
                    target.pop();
                }
            }
            "key_down" | "key_up" => {
                let key = action.get("key").and_then(|v| v.as_str()).unwrap_or("");
                inner.state.last_action = Some(format!("{}({})", ty, key));
            }
            "move" | "move_relative" | "drag" | "scroll" => {
                inner.state.last_action = Some(format!("{}()", ty));
            }
            "activate_window" => {
                let wid = action.get("window_id").and_then(|v| v.as_i64()).unwrap_or(-1);
                if !inner.windows.iter().any(|w| w.id == wid) {
                    return Err(ComputerUseError::new(ErrorCode::WindowNotFound, format!("window {} not found", wid)).with_data(json!({ "window_id": wid })));
                }
                for w in inner.windows.iter_mut() {
                    w.focused = w.id == wid;
                }
                inner.state.last_action = Some(format!("activate_window({})", wid));
            }
            "launch_app" => {
                let app = action.get("app").and_then(|v| v.as_str()).unwrap_or("").to_string();
                drop(inner);
                return self.launch_app(&app);
            }
            "clipboard_read" => {
                let handle = format!("clip-{}", inner.seq);
                inner.seq += 1;
                return Ok(json!({ "handle": handle }));
            }
            "clipboard_write" | "clipboard_release" => {
                inner.state.last_action = Some(format!("{}()", ty));
            }
            "perform_secondary_action" => {
                let a = action.get("action").and_then(|v| v.as_str()).unwrap_or("");
                inner.state.last_action = Some(format!("perform_secondary_action({})", a));
            }
            other => {
                return Err(ComputerUseError::new(ErrorCode::Unsupported, format!("mock backend does not support action \"{}\"", other)));
            }
        }
        inner.state.version += 1;
        Ok(json!({}))
    }
}
