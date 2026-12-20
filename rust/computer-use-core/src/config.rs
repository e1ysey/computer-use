//! Configuration: defaults + config.json (deep-merged). Mirrors src/shared/config.js.
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::paths::config_path;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ObserveCfg {
    pub fps: f64,
    pub jpeg_quality: f64,
    pub max_width: u32,
}

impl Default for ObserveCfg {
    fn default() -> Self {
        ObserveCfg { fps: 2.0, jpeg_quality: 70.0, max_width: 1280 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PolicyCfg {
    pub allow_windows: Vec<String>,
    pub deny_windows: Vec<String>,
    pub deny_actions: Vec<String>,
    pub dry_run: bool,
}

impl Default for PolicyCfg {
    fn default() -> Self {
        PolicyCfg { allow_windows: vec![], deny_windows: vec![], deny_actions: vec![], dry_run: false }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LimitsCfg {
    pub max_actions_per_call: usize,
    pub max_text_length: usize,
    pub action_timeout_ms: u64,
    pub ax_max_nodes: usize,
    pub ax_max_chars: usize,
}

impl Default for LimitsCfg {
    fn default() -> Self {
        LimitsCfg { max_actions_per_call: 50, max_text_length: 100_000, action_timeout_ms: 30_000, ax_max_nodes: 800, ax_max_chars: 24_000 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Config {
    pub backend: String,
    pub vendor_linux_bin: Option<String>,
    pub helper_cmd: Option<Value>,
    pub observe: ObserveCfg,
    pub policy: PolicyCfg,
    pub limits: LimitsCfg,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            backend: "auto".into(),
            vendor_linux_bin: None,
            helper_cmd: None,
            observe: ObserveCfg::default(),
            policy: PolicyCfg::default(),
            limits: LimitsCfg::default(),
        }
    }
}

fn deep_merge(base: &mut Value, extra: &Value) {
    match (base, extra) {
        (Value::Object(b), Value::Object(e)) => {
            for (k, v) in e {
                match b.get_mut(k) {
                    Some(bv) if bv.is_object() && v.is_object() => deep_merge(bv, v),
                    _ => {
                        b.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (b, e) => *b = e.clone(),
    }
}

fn clamp_f64(v: f64, lo: f64, hi: f64, dflt: f64) -> f64 {
    if !v.is_finite() {
        return dflt;
    }
    v.max(lo).min(hi)
}

pub fn load_config() -> Config {
    let defaults = serde_json::to_value(Config::default()).unwrap_or(Value::Null);
    let mut merged = defaults;
    if let Some(file_val) = crate::util::read_json_file(&config_path()) {
        if file_val.is_object() {
            deep_merge(&mut merged, &file_val);
        }
    }
    // Parse section by section: one malformed section (e.g. "policy": null or a
    // wrong-typed field) must fall back to its defaults, not discard the whole file.
    let mut cfg = Config::default();
    if let Some(obj) = merged.as_object() {
        if let Some(b) = obj.get("backend").and_then(|v| v.as_str()) {
            cfg.backend = b.to_string();
        }
        if let Some(b) = obj.get("vendorLinuxBin") {
            cfg.vendor_linux_bin = b.as_str().map(|s| s.to_string());
        }
        if let Some(h) = obj.get("helperCmd") {
            cfg.helper_cmd = if h.is_null() { None } else { Some(h.clone()) };
        }
        if let Ok(o) = serde_json::from_value::<ObserveCfg>(obj.get("observe").cloned().unwrap_or(Value::Null)) {
            cfg.observe = o;
        }
        if let Ok(p) = serde_json::from_value::<PolicyCfg>(obj.get("policy").cloned().unwrap_or(Value::Null)) {
            cfg.policy = p;
        }
        if let Ok(l) = serde_json::from_value::<LimitsCfg>(obj.get("limits").cloned().unwrap_or(Value::Null)) {
            cfg.limits = l;
        }
    }
    // Sanitize numbers that could hang the daemon (same bounds as the JS).
    cfg.observe.fps = clamp_f64(cfg.observe.fps, 0.2, 10.0, 2.0);
    cfg.observe.jpeg_quality = clamp_f64(cfg.observe.jpeg_quality, 20.0, 95.0, 70.0);
    cfg.limits.max_actions_per_call = cfg.limits.max_actions_per_call.clamp(1, 200);
    cfg.limits.max_text_length = cfg.limits.max_text_length.clamp(1, 10_000_000);
    cfg.limits.action_timeout_ms = cfg.limits.action_timeout_ms.clamp(100, 600_000);
    cfg.limits.ax_max_nodes = cfg.limits.ax_max_nodes.clamp(50, 5000);
    cfg.limits.ax_max_chars = cfg.limits.ax_max_chars.clamp(1000, 200_000);
    cfg
}
