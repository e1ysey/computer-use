//! Policy gate — evaluated by the daemon before every action in a batch
//! (port of src/daemon/policy.js).
use serde_json::Value;

use crate::backends::Window;
use crate::config::PolicyCfg;
use crate::util::matches_any;

pub enum PolicyDecision {
    Allowed,
    Denied(String),
}

pub fn evaluate_policy(policy: &PolicyCfg, action: &Value, win: Option<&Window>) -> PolicyDecision {
    let ty = action.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if policy.deny_actions.iter().any(|a| a == ty) {
        return PolicyDecision::Denied(format!("action type \"{}\" is denied by policy.denyActions", ty));
    }
    if let Some(w) = win {
        let label = format!("{} {}", w.app, w.title).trim().to_string();
        if matches_any(&label, &policy.deny_windows) {
            return PolicyDecision::Denied(format!("window \"{}\" matches policy.denyWindows", label));
        }
        if !policy.allow_windows.is_empty() && !matches_any(&label, &policy.allow_windows) {
            return PolicyDecision::Denied(format!("window \"{}\" is not in policy.allowWindows", label));
        }
    }
    PolicyDecision::Allowed
}
