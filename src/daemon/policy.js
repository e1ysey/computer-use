/**
 * Policy gate. Evaluated by the daemon before every action in a batch.
 *
 *   denyActions  — action types that are refused outright (e.g. ["launch_app"])
 *   denyWindows  — if the target window's "app title" matches, refuse
 *   allowWindows — if non-empty, window-targeted actions must match one
 *   dryRun       — actions are validated + audited but never executed
 *
 * Patterns are case-insensitive substrings or "/regex/flags".
 * Desktop-wide actions (no window_id) are only affected by denyActions.
 */
import { matchesAny } from "../shared/util.js";

/**
 * @param {object} policy
 * @param {object} action normalized action
 * @param {object|null|undefined} win target window record (when known)
 * @returns {{allowed: true} | {allowed: false, reason: string}}
 */
export function evaluatePolicy(policy, action, win) {
  if (!policy || typeof policy !== "object") return { allowed: true };
  if (Array.isArray(policy.denyActions) && policy.denyActions.includes(action.type)) {
    return { allowed: false, reason: `action type "${action.type}" is denied by policy.denyActions` };
  }
  if (win) {
    const label = `${win.app ?? ""} ${win.title ?? ""}`.trim();
    if (matchesAny(label, policy.denyWindows)) {
      return { allowed: false, reason: `window "${label}" matches policy.denyWindows` };
    }
    if (Array.isArray(policy.allowWindows) && policy.allowWindows.length > 0 && !matchesAny(label, policy.allowWindows)) {
      return { allowed: false, reason: `window "${label}" is not in policy.allowWindows` };
    }
  }
  return { allowed: true };
}
