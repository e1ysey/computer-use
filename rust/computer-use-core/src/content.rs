//! Reader-mode content extraction from a raw accessibility tree + text-addressable
//! element lookup — the Rust twin of `src/daemon/content.js`.
//!
//! `content_text()` starts at the web-content document node (role "document web" /
//! "document"), so browser chrome never pollutes the reading view; if there is no
//! document node (mock backend, native apps) the whole window tree is read.
use serde_json::{json, Value};

use crate::util::one_line;

const CONTENT_ROOT_ROLES: [&str; 4] = ["document web", "document", "document frame", "web document"];
const CONTAINER_ROLES: &[&str] = &[
    "frame", "panel", "section", "group", "list", "list box", "tree", "table", "grid", "row", "row group",
    "document web", "document", "document frame", "web document", "article", "landmark", "region",
    "navigation", "banner", "contentinfo", "complementary", "main", "form", "dialog", "filler", "viewport",
    "scroll pane", "split pane", "tab list", "page tab list", "menu bar", "menubar", "menu", "tool bar",
    "toolbar", "status bar", "separator", "page tab", "tab", "heading", "application", "alert", "window",
    "root pane", "scroll bar", "column header", "row header",
];
const TEXTY_ROLES: &[&str] = &["static", "text", "label", "paragraph", "description", "listitem", "list item", "cell", "table cell", "caption", "content"];
pub const CLICKABLE_ROLES: &[&str] = &[
    "link", "push button", "button", "toggle button", "menu item", "menuitem", "check box", "checkbox", "radio button",
    "radiobutton", "list item", "listitem", "tab", "page tab", "tree item", "combo box", "check menu item", "radio menu item",
    // Raw UIA ControlType spellings (helpers that do not normalise roles).
    "hyperlink", "tabitem", "combobox", "treeitem",
];

fn value_str(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn field(n: &Value, key: &str) -> String {
    value_str(n.get(key))
}

pub fn role_of(n: &Value) -> String {
    let r = field(n, "role").to_lowercase();
    // Tolerate raw AX roles ("AXButton") from older macOS helpers.
    match r.strip_prefix("ax") {
        Some(rest) if !rest.is_empty() => rest.to_string(),
        _ => r,
    }
}

/// First document node (breadth-first); falls back to the whole tree.
pub fn find_content_root(root: &Value) -> Option<&Value> {
    if !root.is_object() {
        return None;
    }
    let mut queue: Vec<&Value> = vec![root];
    let mut idx = 0usize;
    while idx < queue.len() {
        let n = queue[idx];
        idx += 1;
        if !n.is_object() {
            continue;
        }
        if CONTENT_ROOT_ROLES.contains(&role_of(n).as_str()) {
            return Some(n);
        }
        if let Some(kids) = n.get("children").and_then(|v| v.as_array()) {
            for k in kids {
                queue.push(k);
            }
        }
    }
    Some(root)
}

#[derive(Clone, Debug)]
pub struct ContentText {
    pub text: String,
    pub lines: usize,
    pub chars: usize,
    pub truncated: bool,
}

/// JS `.length` counts UTF-16 code units; mirror that for `chars`.
fn u16_len(s: &str) -> usize {
    s.chars().map(|c| c.len_utf16()).sum()
}

fn is_punct_only(s: &str) -> bool {
    let mut any = false;
    for c in s.chars() {
        any = true;
        if !(c.is_whitespace() || "·•|,.-–—:;()".contains(c)) {
            return false;
        }
    }
    any
}

struct Ctx {
    lines: Vec<String>,
    chars: usize,
    truncated: bool,
    recent: Vec<String>,
    buf: String,
    max_lines: usize,
    max_chars: usize,
}

impl Ctx {
    fn emit(&mut self, s: &str) {
        let s = one_line(s, 400);
        if s.is_empty() || is_punct_only(&s) {
            return;
        }
        if self.recent.iter().any(|r| r == &s) {
            return;
        }
        let sl = u16_len(&s);
        if self.lines.len() >= self.max_lines || self.chars + sl + 1 > self.max_chars {
            self.truncated = true;
            return;
        }
        self.chars += sl + 1;
        self.lines.push(s.clone());
        self.recent.push(s);
        if self.recent.len() > 3 {
            self.recent.remove(0);
        }
    }

    fn flush(&mut self) {
        if !self.buf.trim().is_empty() {
            let b = std::mem::take(&mut self.buf);
            self.emit(&b);
        }
        self.buf.clear();
    }
}

/// Readable text of a window's AX tree.
pub fn content_text(root: &Value, max_lines: usize, max_chars: usize) -> ContentText {
    let empty = ContentText { text: String::new(), lines: 0, chars: 0, truncated: false };
    let top = match find_content_root(root) {
        Some(t) => t,
        None => return empty,
    };
    let mut ctx = Ctx { lines: Vec::new(), chars: 0, truncated: false, recent: Vec::new(), buf: String::new(), max_lines, max_chars };
    walk(top, 0, &mut ctx);
    ctx.flush();
    let text = ctx.lines.join("\n");
    ContentText { chars: u16_len(&text), text, lines: ctx.lines.len(), truncated: ctx.truncated }
}

fn walk(n: &Value, depth: usize, ctx: &mut Ctx) {
    if !n.is_object() || depth > 80 || ctx.truncated {
        return;
    }
    let role = role_of(n);
    let name = field(n, "name");
    let value = field(n, "value");
    let desc = field(n, "description");
    // A document node can carry its text in the Value pattern instead of child
    // text nodes (Windows 11's WinUI Notepad "document" node does exactly this).
    if CONTENT_ROOT_ROLES.contains(&role.as_str()) && !value.trim().is_empty() {
        ctx.flush();
        for ln in value.split('\n') {
            ctx.emit(ln.trim_end_matches('\r'));
        }
    }
    let pick_name = |first: &str, second: &str| -> String {
        if first.is_empty() {
            second.to_string()
        } else {
            first.to_string()
        }
    };
    match role.as_str() {
        "heading" => {
            ctx.flush();
            let t = one_line(&pick_name(&name, &desc), 180);
            if !t.is_empty() {
                ctx.emit(&format!("# {}", t));
            }
        }
        "link" => {
            ctx.flush();
            let t = one_line(&pick_name(&name, &desc), 180);
            if !t.is_empty() && !ctx.recent.iter().any(|r| r == &format!("# {}", t)) {
                ctx.emit(&format!("link: {}", t));
            }
        }
        "image" => {
            let t = one_line(&pick_name(&name, &desc), 120);
            if t.chars().count() > 1 {
                ctx.flush();
                ctx.emit(&format!("image: {}", t));
            }
        }
        "push button" | "button" | "toggle button" | "menu item" | "menuitem" | "check menu item" | "radio menu item" => {
            let t = one_line(&pick_name(&name, &desc), 120);
            if !t.is_empty() {
                ctx.flush();
                ctx.emit(&format!("button: {}", t));
            }
        }
        "check box" | "checkbox" | "radio button" => {
            let t = one_line(&pick_name(&name, &desc), 120);
            if !t.is_empty() {
                let states = n.get("states").and_then(|v| v.as_array()).cloned().unwrap_or_default();
                let checked = states.iter().any(|s| s.as_str() == Some("checked"));
                ctx.flush();
                let prefix = if role == "radio button" { "radio: " } else { "checkbox: " };
                ctx.emit(&format!("{}{}{}", prefix, t, if checked { " (checked)" } else { "" }));
            }
        }
        "entry" | "text field" | "textfield" | "password text" | "combo box" | "edit" => {
            ctx.flush();
            let label = one_line(&name, 80);
            let val = one_line(&value, 160);
            let mut line = String::from("input:");
            if !label.is_empty() {
                line.push(' ');
                line.push_str(&label);
            }
            if !val.is_empty() {
                line.push_str(" = ");
                line.push_str(&val);
            }
            ctx.emit(&line);
        }
        other => {
            if TEXTY_ROLES.contains(&other) {
                // Text nodes carry their text in `name` on the web, but in `value` on
                // native toolkits (macOS AXTextArea → role "text" with value only).
                let t = if !name.trim().is_empty() { name.trim().to_string() } else { value.trim().to_string() };
                if !t.is_empty() {
                    if !ctx.buf.is_empty() {
                        ctx.buf.push(' ');
                    }
                    ctx.buf.push_str(&t);
                }
            } else if !CONTAINER_ROLES.contains(&other) && !name.trim().is_empty() {
                if !ctx.buf.is_empty() {
                    ctx.buf.push(' ');
                }
                ctx.buf.push_str(&name);
            }
        }
    }
    if let Some(kids) = n.get("children").and_then(|v| v.as_array()) {
        for k in kids {
            walk(k, depth + 1, ctx);
        }
    }
    if matches!(role.as_str(), "paragraph" | "listitem" | "list item" | "cell" | "table cell") {
        ctx.flush();
    }
}

/// Text-addressable search over the whole window tree.
pub fn find_nodes(root: &Value, query: &str, max: usize) -> Vec<Value> {
    let q = query.trim().to_lowercase();
    if q.is_empty() || !root.is_object() {
        return vec![];
    }
    let mut out: Vec<Value> = Vec::new();
    let mut queue: Vec<&Value> = vec![root];
    let mut idx = 0usize;
    while idx < queue.len() && out.len() < max {
        let n = queue[idx];
        idx += 1;
        if !n.is_object() {
            continue;
        }
        let name = field(n, "name");
        let value = field(n, "value");
        let desc = field(n, "description");
        let hay = format!("{} {} {}", name, value, desc).to_lowercase();
        if hay.contains(&q) {
            let role = role_of(n);
            let element_id = match n.get("id") {
                None | Some(Value::Null) => Value::Null,
                Some(Value::String(s)) => Value::String(s.clone()),
                Some(other) => Value::String(other.to_string()),
            };
            let actions: Vec<Value> = n
                .get("actions")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().map(|x| Value::String(value_str(Some(x)))).collect())
                .unwrap_or_default();
            let states: Vec<Value> = n
                .get("states")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().map(|x| Value::String(value_str(Some(x)))).collect())
                .unwrap_or_default();
            let display_name = if name.is_empty() { desc.clone() } else { name.clone() };
            out.push(json!({
                "role": if role.is_empty() { "node".to_string() } else { role },
                "name": one_line(&display_name, 160),
                "value": one_line(&value, 160),
                "element_id": element_id,
                "actions": actions,
                "states": states,
            }));
        }
        if let Some(kids) = n.get("children").and_then(|v| v.as_array()) {
            for k in kids {
                queue.push(k);
            }
        }
    }
    out
}

/// Choose the best click target for a text needle among search hits:
/// clickable roles only, element-id-bearing first, with actions, then shortest name.
pub fn pick_clickable(hits: &[Value]) -> Option<Value> {
    let mut cl: Vec<&Value> = hits
        .iter()
        .filter(|h| CLICKABLE_ROLES.contains(&h.get("role").and_then(|r| r.as_str()).unwrap_or("").to_lowercase().as_str()))
        .collect();
    if cl.is_empty() {
        return None;
    }
    let score = |h: &Value| -> (u8, u8, usize) {
        let has_id = matches!(h.get("element_id"), Some(Value::String(_)));
        let has_actions = h.get("actions").and_then(|v| v.as_array()).map(|a| !a.is_empty()).unwrap_or(false);
        let name_len = h.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_lowercase().chars().count();
        (if has_id { 0 } else { 1 }, if has_actions { 0 } else { 1 }, name_len)
    };
    cl.sort_by_key(|h| score(h));
    Some(cl[0].clone())
}

/// Best-effort page URL from the browser chrome (address-bar entry value).
pub fn page_url(root: &Value) -> Option<String> {
    if !root.is_object() {
        return None;
    }
    let mut queue: Vec<&Value> = vec![root];
    let mut idx = 0usize;
    while idx < queue.len() {
        let n = queue[idx];
        idx += 1;
        if !n.is_object() {
            continue;
        }
        if role_of(n) == "entry" {
            let name = field(n, "name").to_lowercase();
            let val = field(n, "value");
            if !val.is_empty() && (name.contains("address") || looks_like_url(&val)) {
                return Some(val);
            }
        }
        if let Some(kids) = n.get("children").and_then(|v| v.as_array()) {
            for k in kids {
                queue.push(k);
            }
        }
    }
    None
}

fn looks_like_url(v: &str) -> bool {
    if v.starts_with("http://") || v.starts_with("https://") || v.contains("://") {
        return true;
    }
    // /^[\w.-]+\.[a-z]{2,}\b/i
    let host_end = v.find(|c: char| c == '/' || c == '?' || c == '#').unwrap_or(v.len());
    let host = &v[..host_end];
    let mut parts = host.split('.');
    let first = parts.next().unwrap_or("");
    let last = host.rsplit('.').next().unwrap_or("");
    !first.is_empty()
        && first.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
        && last.len() >= 2
        && last.chars().all(|c| c.is_ascii_alphabetic())
}
