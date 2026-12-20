/**
 * Mapping between Computer Use's canonical action schema and the "helper" wire
 * protocol shared by the Linux helper, the macOS Swift helper and the
 * Windows PowerShell helper:
 *
 *   request  {"id":N,"command":"<name>","input":{...}}
 *   response {"id":N,"ok":true,"output":...} | {"id":N,"ok":false,"error":"..."}
 *
 * Commands (all platforms): list_windows, get_window_state, get_screenshot,
 * list_apps, launch_app, activate_window, click, move, move_relative, drag,
 * scroll, press_key, key_down, key_up, type_text, type_characters,
 * clipboard_read, clipboard_write, clipboard_release, perform_secondary_action
 */
import { ErrorCode, ComputerUseError } from "../../shared/errors.js";

/**
 * @param {object} action normalized Computer Use action
 * @param {object|undefined} win full window record (when action targets a window)
 * @returns {{command: string, input: object}}
 */
export function helperRequestForAction(action, win) {
  const w = win ? { window: win } : {};
  switch (action.type) {
    case "click":
      return {
        command: "click",
        input: {
          ...w,
          ...(action.x !== undefined ? { x: action.x, y: action.y } : {}),
          ...(action.element_id !== undefined ? { element_id: action.element_id } : {}),
          mouse_button: action.button,
          click_count: action.count,
          ...(action.key !== undefined ? { key: action.key } : {}),
          ...(action.duration_ms !== undefined ? { duration: action.duration_ms } : {}),
        },
      };
    case "move":
      return {
        command: "move",
        input: { ...w, x: action.x, y: action.y, ...(action.key ? { key: action.key } : {}) },
      };
    case "move_relative":
      return { command: "move_relative", input: { dx: action.dx, dy: action.dy, ...(action.key ? { key: action.key } : {}) } };
    case "drag":
      return { command: "drag", input: { ...w, path: action.path, ...(action.key ? { key: action.key } : {}) } };
    case "scroll":
      return {
        command: "scroll",
        input: {
          ...w,
          direction: action.direction,
          pixels: action.pixels,
          ...(action.x !== undefined ? { x: action.x, y: action.y } : {}),
          ...(action.element_id ? { element_id: action.element_id } : {}),
          ...(action.key ? { key: action.key } : {}),
        },
      };
    case "press_key":
      return {
        command: "press_key",
        input: { ...w, key: action.key, ...(action.duration_ms !== undefined ? { duration: action.duration_ms } : {}) },
      };
    case "key_down":
      return { command: "key_down", input: { ...w, key: action.key } };
    case "key_up":
      return { command: "key_up", input: { ...w, key: action.key } };
    case "type_text":
      return {
        command: "type_text",
        input: { ...w, text: action.text, ...(action.element_id ? { element_id: action.element_id } : {}) },
      };
    case "type_characters":
      return { command: "type_characters", input: { ...w, text: action.text } };
    case "clipboard_read":
      return { command: "clipboard_read", input: { ...w } };
    case "clipboard_write":
      return { command: "clipboard_write", input: { ...w, handle: action.handle } };
    case "clipboard_release":
      return { command: "clipboard_release", input: { handle: action.handle } };
    case "activate_window":
      return { command: "activate_window", input: { ...w } };
    case "launch_app":
      return { command: "launch_app", input: { app: action.app } };
    case "perform_secondary_action":
      return {
        command: "perform_secondary_action",
        input: { ...w, element_id: action.element_id, action: action.action, ...(action.text !== undefined ? { text: action.text } : {}) },
      };
    default:
      throw new ComputerUseError(`helper backend does not support action "${action.type}"`, { code: ErrorCode.UNSUPPORTED });
  }
}

/** Convert a helper command output into the Computer Use action result. */
export function helperResultForAction(action, output) {
  if (action.type === "clipboard_read") {
    // Helpers return either an opaque snapshot handle (Linux) or the clipboard text itself
    // (macOS/Windows); an object {handle} is tolerated too.
    if (typeof output === "string") return { handle: output };
    if (output && typeof output === "object" && typeof output.handle === "string") return { handle: output.handle };
    return { handle: String(output ?? "") };
  }
  if (action.type === "type_characters" && typeof output === "number") return { sent: output };
  return {};
}
