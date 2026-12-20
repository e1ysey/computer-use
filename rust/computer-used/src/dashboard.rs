//! Loopback dashboard served at GET /?token=… (port of src/daemon/dashboard.js).
use computer_use_core::VERSION;

const TEMPLATE: &str = include_str!("dashboard.html");

pub fn render_dashboard(token: &str) -> String {
    let quoted = serde_json::to_string(token).unwrap_or_else(|_| "\"\"".to_string());
    TEMPLATE.trim_end_matches('\n').replace("__VERSION__", VERSION).replace("__TOKEN__", &quoted)
}
