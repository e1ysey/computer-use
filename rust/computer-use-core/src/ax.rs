//! Accessibility-tree condenser (port of src/shared/ax.js).
//!
//! Turns a raw AX tree ({id, role, name?, value?, description?, states[],
//! actions[], children[]}) into a compact outline with a hard node/char budget
//! plus a `query` filter that keeps matching nodes and their ancestors.
use serde::Serialize;
use serde_json::Value;

use crate::util::{one_line, sha1_hex};

const MAX_SCAN_NODES: usize = 20_000;

#[derive(Clone, Debug, Serialize)]
pub struct AxSummary {
    pub text: String,
    pub nodes: usize,
    pub total: usize,
    pub truncated: bool,
    pub hash: String,
}

fn js_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn json_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| format!("\"{}\"", s))
}

fn node_line(n: &Value) -> String {
    let obj = match n.as_object() {
        Some(o) => o,
        None => return "node".to_string(),
    };
    let mut s = obj.get("role").map(js_string).filter(|r| !r.is_empty()).unwrap_or_else(|| "node".to_string());
    if let Some(name) = obj.get("name") {
        if !name.is_null() {
            let ns = js_string(name);
            if !ns.is_empty() {
                s.push_str(&format!(" \"{}\"", one_line(&ns, 110)));
            }
        }
    }
    if let Some(val) = obj.get("value") {
        if !val.is_null() {
            let vs = js_string(val);
            if !vs.is_empty() {
                s.push_str(&format!(" value={}", json_string(&one_line(&vs, 110))));
            }
        }
    }
    if let Some(desc) = obj.get("description") {
        if !desc.is_null() {
            let ds = js_string(desc);
            let same = obj.get("name").map(|n| js_string(n) == ds).unwrap_or(false);
            if !ds.is_empty() && !same {
                s.push_str(&format!(" desc={}", json_string(&one_line(&ds, 80))));
            }
        }
    }
    if let Some(states) = obj.get("states").and_then(|v| v.as_array()) {
        if !states.is_empty() {
            let list: Vec<String> = states.iter().take(8).map(js_string).collect();
            s.push_str(&format!(" [{}]", list.join(",")));
        }
    }
    if let Some(actions) = obj.get("actions").and_then(|v| v.as_array()) {
        if !actions.is_empty() {
            let list: Vec<String> = actions.iter().take(8).map(js_string).collect();
            s.push_str(&format!(" actions=[{}]", list.join(",")));
        }
    }
    if let Some(id) = obj.get("id") {
        if !id.is_null() && js_string(id) != "" {
            s.push_str(&format!(" id={}", js_string(id)));
        }
    }
    s
}

struct Flat<'a> {
    node: &'a Value,
    depth: usize,
    parent: isize,
}

fn flatten(root: &Value) -> Vec<Flat<'_>> {
    let mut flat: Vec<Flat> = Vec::new();
    let mut stack: Vec<(&Value, usize, isize)> = vec![(root, 0, -1)];
    while let Some((node, depth, parent)) = stack.pop() {
        if flat.len() >= MAX_SCAN_NODES {
            break;
        }
        if !node.is_object() {
            continue;
        }
        let idx = flat.len();
        flat.push(Flat { node, depth, parent });
        if let Some(kids) = node.get("children").and_then(|v| v.as_array()) {
            for kid in kids.iter().rev() {
                stack.push((kid, depth + 1, idx as isize));
            }
        }
    }
    flat
}

fn node_matches(n: &Value, q: &str) -> bool {
    let obj = match n.as_object() {
        Some(o) => o,
        None => return false,
    };
    for field in ["name", "value", "description", "role"] {
        if let Some(v) = obj.get(field) {
            if !v.is_null() && js_string(v).to_lowercase().contains(q) {
                return true;
            }
        }
    }
    false
}

pub fn condense_ax_tree(root: Option<&Value>, max_nodes: usize, max_chars: usize, query: Option<&str>) -> AxSummary {
    let query = query.unwrap_or("").trim().to_lowercase();
    let root = match root {
        Some(r) if r.is_object() && (r.get("role").map(|v| !v.is_null()).unwrap_or(false) || r.get("children").map(|v| v.is_array()).unwrap_or(false)) => r,
        _ => {
            return AxSummary { text: String::new(), nodes: 0, total: 0, truncated: false, hash: sha1_hex(b"") };
        }
    };
    let flat = flatten(root);
    let total = flat.len();

    let mut marked: Option<Vec<bool>> = None;
    if !query.is_empty() {
        let mut m = vec![false; flat.len()];
        for i in 0..flat.len() {
            if node_matches(flat[i].node, &query) {
                let mut p = i as isize;
                while p >= 0 && !m[p as usize] {
                    m[p as usize] = true;
                    p = flat[p as usize].parent;
                }
            }
        }
        marked = Some(m);
    }

    let mut lines: Vec<String> = Vec::new();
    let mut chars = 0usize;
    let mut rendered = 0usize;
    let mut truncated = false;
    for (i, f) in flat.iter().enumerate() {
        if let Some(m) = &marked {
            if !m[i] {
                continue;
            }
        }
        if rendered >= max_nodes {
            truncated = true;
            break;
        }
        let indent = "  ".repeat(f.depth.min(40));
        let line = format!("{}{}", indent, node_line(f.node));
        if chars + line.len() + 1 > max_chars {
            truncated = true;
            break;
        }
        chars += line.len() + 1;
        lines.push(line);
        rendered += 1;
    }
    let mut text = lines.join("\n");
    if truncated {
        let more = if marked.is_some() { String::new() } else { format!(" of {}", total) };
        text.push_str(&format!("\n… (truncated after {}{} nodes)", rendered, more));
    }
    if !query.is_empty() && rendered == 0 {
        text = format!("(no accessibility nodes matched query \"{}\")", query);
    }
    let hash = sha1_hex(text.as_bytes());
    AxSummary { text, nodes: rendered, total, truncated, hash }
}
