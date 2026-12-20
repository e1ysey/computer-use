/**
 * Canonical action schema + validation.
 *
 * Every action is a plain object with a `type` field. Validation throws
 * ComputerUseError(INVALID_PARAMS) with a precise message on any problem; the
 * returned object is the normalized form (defaults applied, unknown keys
 * dropped) that backends consume.
 */
import { ErrorCode, ComputerUseError } from "./errors.js";

const isNum = (v) => typeof v === "number" && Number.isFinite(v);
const isInt = (v) => Number.isInteger(v);
const isStr = (v) => typeof v === "string";
const isObj = (v) => v !== null && typeof v === "object" && !Array.isArray(v);

const BUTTONS = new Set(["left", "right", "middle", "l", "r", "m"]);
const DIRECTIONS = new Set(["up", "down", "left", "right", "u", "d", "l", "r"]);

export const LIMITS = Object.freeze({
  maxActions: 50,
  maxTextLength: 100000,
  maxKeyLength: 128,
});

export const ACTION_TYPES = Object.freeze([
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
]);

function fail(msg) {
  throw new ComputerUseError(`invalid action: ${msg}`, {
    code: ErrorCode.INVALID_PARAMS,
    rpcCode: -32602,
  });
}

function optWindowId(a) {
  if (a.window_id === undefined || a.window_id === null) return undefined;
  if (!isInt(a.window_id)) fail("window_id must be an integer");
  return a.window_id;
}

function reqWindowId(a) {
  const id = optWindowId(a);
  if (id === undefined) fail(`${a.type}: window_id is required`);
  return id;
}

function optKey(a) {
  if (a.key === undefined) return undefined;
  if (!isStr(a.key) || a.key.length === 0 || a.key.length > LIMITS.maxKeyLength) {
    fail("key must be a non-empty string");
  }
  return a.key;
}

function reqKey(a, field = "key") {
  const k = a[field];
  if (!isStr(k) || k.length === 0 || k.length > LIMITS.maxKeyLength) {
    fail(`${a.type}: ${field} must be a non-empty string (keysym-style, e.g. "ctrl+a")`);
  }
  return k;
}

function optXy(a, { requireBoth = false } = {}) {
  const hasX = a.x !== undefined;
  const hasY = a.y !== undefined;
  if (hasX !== hasY) fail(`${a.type}: x and y must be given together`);
  if (requireBoth && !hasX) fail(`${a.type}: x and y are required`);
  if (hasX && (!isNum(a.x) || !isNum(a.y))) fail(`${a.type}: x and y must be numbers`);
  return hasX ? { x: a.x, y: a.y } : {};
}

function optDuration(a) {
  if (a.duration_ms === undefined) return {};
  if (!isNum(a.duration_ms) || a.duration_ms < 0 || a.duration_ms > 60000) {
    fail("duration_ms must be a number between 0 and 60000");
  }
  return { duration_ms: Math.round(a.duration_ms) };
}

/**
 * Validate + normalize a single action.
 * @param {any} action
 * @param {{maxTextLength?: number}} [opts]
 * @returns {object} normalized action
 */
export function normalizeAction(action, opts = {}) {
  if (!isObj(action)) fail("action must be an object");
  const type = action.type;
  if (!isStr(type)) fail('action.type is required (e.g. "click")');
  if (!ACTION_TYPES.includes(type)) {
    fail(`unknown action type "${type}" (known: ${ACTION_TYPES.join(", ")})`);
  }
  const a = action;

  switch (type) {
    case "click": {
      const { x, y } = optXy(a);
      const element_id = a.element_id;
      if (element_id !== undefined && (!isStr(element_id) || element_id.length === 0)) {
        fail("click: element_id must be a non-empty string");
      }
      if (element_id !== undefined && (x !== undefined)) {
        fail("click: give either x/y or element_id, not both");
      }
      if (element_id !== undefined && a.window_id === undefined) {
        fail("click: element_id requires window_id");
      }
      if (x === undefined && element_id === undefined && a.window_id !== undefined) {
        fail("click: a window-targeted click needs x/y or element_id");
      }
      const button = a.button ?? a.mouse_button ?? "left";
      if (!BUTTONS.has(button)) fail(`click: button must be one of left|right|middle`);
      const count = a.count ?? a.click_count ?? 1;
      if (!isInt(count) || count < 1 || count > 5) fail("click: count must be an integer 1..5");
      return {
        type,
        ...(optWindowId(a) !== undefined ? { window_id: a.window_id } : {}),
        ...(x !== undefined ? { x, y } : {}),
        ...(element_id !== undefined ? { element_id } : {}),
        button,
        count,
        ...(optKey(a) !== undefined ? { key: a.key } : {}),
        ...optDuration(a),
      };
    }

    case "move": {
      const { x, y } = optXy(a, { requireBoth: true });
      const key = optKey(a);
      return { type, x, y, ...(optWindowId(a) !== undefined ? { window_id: a.window_id } : {}), ...(key ? { key } : {}) };
    }

    case "move_relative": {
      if (!isInt(a.dx) || !isInt(a.dy)) fail("move_relative: dx and dy must be integers");
      if (Math.abs(a.dx) > 32767 || Math.abs(a.dy) > 32767) fail("move_relative: dx/dy out of range");
      return { type, dx: a.dx, dy: a.dy, ...(optKey(a) !== undefined ? { key: a.key } : {}) };
    }

    case "drag": {
      if (!Array.isArray(a.path) || a.path.length < 2) fail("drag: path must contain at least two points");
      if (a.path.length > 64) fail("drag: path is too long (max 64 points)");
      const path = a.path.map((p, i) => {
        if (!isObj(p) || !isNum(p.x) || !isNum(p.y)) fail(`drag: path[${i}] must be {x, y}`);
        return { x: p.x, y: p.y };
      });
      return {
        type,
        path,
        ...(optWindowId(a) !== undefined ? { window_id: a.window_id } : {}),
        ...(optKey(a) !== undefined ? { key: a.key } : {}),
      };
    }

    case "scroll": {
      if (!DIRECTIONS.has(a.direction)) fail("scroll: direction must be up|down|left|right");
      const pixels = a.pixels ?? 240;
      if (!isNum(pixels) || pixels <= 0 || pixels > 20000) fail("scroll: pixels must be 1..20000");
      const { x, y } = optXy(a);
      if (a.element_id !== undefined && (a.window_id === undefined || !isStr(a.element_id))) {
        fail("scroll: element_id requires window_id");
      }
      return {
        type,
        direction: a.direction,
        pixels,
        ...(x !== undefined ? { x, y } : {}),
        ...(optWindowId(a) !== undefined ? { window_id: a.window_id } : {}),
        ...(a.element_id !== undefined ? { element_id: a.element_id } : {}),
        ...(optKey(a) !== undefined ? { key: a.key } : {}),
      };
    }

    case "press_key":
      return {
        type,
        key: reqKey(a),
        ...(optWindowId(a) !== undefined ? { window_id: a.window_id } : {}),
        ...optDuration(a),
      };

    case "key_down":
    case "key_up":
      return {
        type,
        key: reqKey(a),
        ...(optWindowId(a) !== undefined ? { window_id: a.window_id } : {}),
      };

    case "type_text": {
      if (!isStr(a.text) || a.text.length === 0) fail("type_text: text must be a non-empty string");
      if (a.text.length > (opts.maxTextLength ?? LIMITS.maxTextLength)) fail("type_text: text too long");
      if (a.element_id !== undefined && a.window_id === undefined) fail("type_text: element_id requires window_id");
      if (a.element_id !== undefined && !isStr(a.element_id)) fail("type_text: element_id must be a string");
      return {
        type,
        text: a.text,
        ...(optWindowId(a) !== undefined ? { window_id: a.window_id } : {}),
        ...(a.element_id !== undefined ? { element_id: a.element_id } : {}),
      };
    }

    case "type_characters": {
      if (!isStr(a.text) || a.text.length === 0) fail("type_characters: text must be a non-empty string");
      if (a.text.length > 10000) fail("type_characters: text too long (max 10000)");
      return { type, text: a.text, window_id: reqWindowId(a) };
    }

    case "clipboard_read":
      return { type, window_id: reqWindowId(a) };

    case "clipboard_write": {
      const handle = a.handle ?? a.clipboard_handle;
      if (!isStr(handle) || handle.length === 0) fail("clipboard_write: handle (from clipboard_read) is required");
      return { type, handle, window_id: reqWindowId(a) };
    }

    case "clipboard_release": {
      const handle = a.handle ?? a.clipboard_handle;
      if (!isStr(handle) || handle.length === 0) fail("clipboard_release: handle is required");
      return { type, handle };
    }

    case "activate_window":
      return { type, window_id: reqWindowId(a) };

    case "launch_app":
      if (!isStr(a.app) || a.app.length === 0) fail("launch_app: app must be a non-empty string");
      return { type, app: a.app };

    case "perform_secondary_action": {
      if (!isStr(a.element_id) || a.element_id.length === 0) fail("perform_secondary_action: element_id is required");
      if (!isStr(a.action) || a.action.length === 0) fail("perform_secondary_action: action is required");
      if (a.text !== undefined && !isStr(a.text)) fail("perform_secondary_action: text must be a string");
      return {
        type,
        window_id: reqWindowId(a),
        element_id: a.element_id,
        action: a.action,
        ...(a.text !== undefined ? { text: a.text } : {}),
      };
    }

    case "wait": {
      const ms = a.ms ?? 300;
      if (!isNum(ms) || ms < 0 || ms > 60000) fail("wait: ms must be 0..60000");
      return { type, ms: Math.round(ms) };
    }

    case "settle": {
      const max_ms = a.max_ms ?? 4000;
      const quiet_ms = a.quiet_ms ?? 250;
      const poll_ms = a.poll_ms ?? 120;
      if (!isNum(max_ms) || max_ms < 50 || max_ms > 60000) fail("settle: max_ms must be 50..60000");
      if (!isNum(quiet_ms) || quiet_ms < 30 || quiet_ms > Math.min(max_ms, 10000)) {
        fail("settle: quiet_ms must be 30..min(max_ms, 10000)");
      }
      if (!isNum(poll_ms) || poll_ms < 20 || poll_ms > 2000) fail("settle: poll_ms must be 20..2000");
      return {
        type,
        ...(optWindowId(a) !== undefined ? { window_id: a.window_id } : {}),
        max_ms: Math.round(max_ms),
        quiet_ms: Math.round(quiet_ms),
        poll_ms: Math.round(poll_ms),
      };
    }

    default:
      fail(`unknown action type "${type}"`);
  }
}

/**
 * Validate a batch of actions.
 * @param {any} actions
 * @param {{max?: number}} [opts]
 * @returns {object[]} normalized actions
 */
export function normalizeActions(actions, opts = {}) {
  if (!Array.isArray(actions) || actions.length === 0) {
    fail("actions must be a non-empty array");
  }
  const max = opts.max ?? LIMITS.maxActions;
  if (actions.length > max) fail(`too many actions (${actions.length} > ${max})`);
  return actions.map((a, i) => {
    try {
      return normalizeAction(a, opts);
    } catch (e) {
      if (e instanceof ComputerUseError) e.message = `actions[${i}]: ${e.message}`;
      throw e;
    }
  });
}

/** The JSON schema (for MCP tool definitions) describing one action. */
export const ACTION_JSON_SCHEMA = Object.freeze({
  type: "object",
  description: "One UI action: set `type` + its fields. Coordinates are desktop px, or window-relative with window_id.",
  properties: {
    type: { type: "string", enum: [...ACTION_TYPES] },
    window_id: { type: "integer", description: "Target window id." },
    x: { type: "number" },
    y: { type: "number" },
    dx: { type: "integer" },
    dy: { type: "integer" },
    element_id: { type: "string", description: "Element id from computer_observe." },
    button: { type: "string", enum: ["left", "right", "middle"], default: "left" },
    count: { type: "integer", minimum: 1, maximum: 5, default: 1 },
    key: { type: "string", description: 'Key chord, e.g. "ctrl+a" or "Return".' },
    duration_ms: { type: "number" },
    text: { type: "string" },
    direction: { type: "string", enum: ["up", "down", "left", "right"] },
    pixels: { type: "number", default: 240 },
    path: { type: "array", items: { type: "object", properties: { x: { type: "number" }, y: { type: "number" } }, required: ["x", "y"] }, minItems: 2 },
    app: { type: "string", description: "App id or name." },
    action: { type: "string", description: "Secondary action name." },
    handle: { type: "string", description: "Clipboard handle from clipboard_read." },
    ms: { type: "number", description: "wait: milliseconds." },
    max_ms: { type: "number" },
    quiet_ms: { type: "number" },
    poll_ms: { type: "number" },
  },
  required: ["type"],
});
