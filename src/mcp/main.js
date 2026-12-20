#!/usr/bin/env node
/**
 * computer-use-mcp — MCP (Model Context Protocol) server over stdio.
 *
 * Transport: newline-delimited JSON-RPC 2.0 on stdin/stdout (stdout carries
 * protocol messages only; diagnostics go to stderr when COMPUTER_USE_DEBUG=1).
 *
 * Implements: initialize, ping, tools/list, tools/call, resources/list,
 * resources/read, prompts/list, prompts/get (+ notifications).
 *
 * The daemon is started lazily on the first tool call and reconnected
 * automatically if it restarts.
 */
import { ensureDaemon } from "../sdk/client.mjs";
import { VERSION } from "../shared/version.js";
import { COMPUTER_USE_PROMPT, PUBLIC_TOOL_DEFS, TOOL_HANDLERS, formatWindowList } from "./tools.js";

const SUPPORTED_PROTOCOLS = ["2025-06-18", "2025-03-26", "2024-11-05"];
const LATEST_PROTOCOL = SUPPORTED_PROTOCOLS[0];
const DEBUG = !!process.env.COMPUTER_USE_DEBUG;

const INSTRUCTIONS =
  "Computer Use gives you eyes and hands on the user's desktop: computer_windows, computer_observe " +
  "(accessibility tree + optional screenshot), computer_act (click/type/key/scroll/drag/...), " +
  "computer_screenshot, computer_wait (settle), computer_cancel and computer_flow (one-call " +
  "recipes: goto/wait/read/extract/click_text that return page text instead of screenshots). " +
  "Always observe before acting and verify after acting. Read the computer-use prompt " +
  "(prompts/get name=\"computer-use\") for the full playbook.";

let client = null;
let clientPromise = null;

function dropClient() {
  try {
    client?.close();
  } catch {
    /* ignore */
  }
  client = null;
  clientPromise = null;
}

async function getClient() {
  // Liveness is judged from local socket state — a per-call ping() round-trip
  // cost ~0.35 ms on every tools/call. A dead connection surfaces as
  // daemon_unavailable on the call itself; runTool()/readOnly() drop the client
  // and retry once on a fresh connection.
  if (client && client.sock && !client.sock.destroyed) return client;
  // Requests are handled concurrently (so computer_cancel can interrupt a
  // running act/flow): share one in-flight connect instead of spawning a daemon per call.
  if (!clientPromise) {
    clientPromise = ensureDaemon({ spawnIfMissing: true, timeoutMs: 20000 })
      .then(({ client: c }) => {
        client = c;
        return c;
      })
      .finally(() => {
        clientPromise = null;
      });
  }
  return clientPromise;
}

/** Tools that are safe to repeat after an ambiguous connection failure. */
const READ_ONLY_TOOLS = new Set(["computer_windows", "computer_observe", "computer_screenshot", "computer_wait"]);

function isConnectionFailure(err) {
  return err?.code === "daemon_unavailable" || err?.code === "timeout";
}

function neverSent(err) {
  return err?.code === "daemon_unavailable" && /not connected|failed to send request/.test(String(err?.message ?? ""));
}

/** Run a read-only operation, reconnecting once if the connection died between calls. */
async function readOnly(fn) {
  try {
    return await fn(await getClient());
  } catch (err) {
    if (!isConnectionFailure(err)) throw err;
    dropClient();
    return fn(await getClient());
  }
}

/** Run a tool handler, reconnecting once when the connection died between calls. */
async function runTool(name, handler, args) {
  if (READ_ONLY_TOOLS.has(name)) return readOnly((c) => handler(c, args));
  try {
    return await handler(await getClient(), args);
  } catch (err) {
    if (!isConnectionFailure(err)) throw err;
    dropClient();
    // Only retry an acting tool when the request never reached the daemon;
    // a timeout may have been executed already.
    if (neverSent(err)) return handler(await getClient(), args);
    throw err;
  }
}

function dbg(...a) {
  if (DEBUG) process.stderr.write(`[computer-use-mcp] ${a.map(String).join(" ")}\n`);
}

function send(obj) {
  process.stdout.write(JSON.stringify(obj) + "\n");
}
function sendResult(id, result) {
  send({ jsonrpc: "2.0", id, result });
}
function sendError(id, code, message, data) {
  send({ jsonrpc: "2.0", id, error: { code, message, ...(data !== undefined ? { data } : {}) } });
}

const RESOURCES = [
  {
    uri: "computer-use://windows",
    name: "windows",
    title: "Open windows",
    description: "Current desktop windows as text (id, app, title, geometry, focus).",
    mimeType: "text/plain",
  },
  {
    uri: "computer-use://state",
    name: "state",
    title: "Daemon session state",
    description: "JSON snapshot: backend, status, observation seq, last frame, uptime.",
    mimeType: "application/json",
  },
  {
    uri: "computer-use://protocol",
    name: "protocol",
    title: "Computer Use protocol reference",
    description: "Short reference of the Computer Use action schema and tool set.",
    mimeType: "text/plain",
  },
];

const PROTOCOL_REFERENCE = `Computer Use tool set (v${VERSION})

computer_windows {}                       list windows
computer_observe {window_id?, include_ax?, include_screenshot?, query?}
computer_act {actions:[...], stop_on_error?}
computer_screenshot {window_id?, inline?}
computer_wait {window_id?, settle?, max_ms?, quiet_ms?, ms?}
computer_cancel {}
computer_flow {steps:[...], window_id?, window?, stop_on_error?}

Flow step types (computer_flow.steps[i]):
  {"goto":url} {"wait":{text|gone|changed|ms}} {"read":{max_lines?}} {"extract":{regex,flags?,group?,max?}}
  {"click_text":text} {"click":{x,y}} {"scroll":"down"} {"key":chord} {"type":text} {"screenshot":true} {"sleep":ms}
  {"if":{exists|text|gone|changed},then,else} {"until":cond,steps,timeout_ms,poll_ms} {"repeat":N,steps}
  — or {"op":"name", ...params}

Action types (computer_act.actions[i].type):
  click, move, move_relative, drag, scroll, press_key, key_down, key_up,
  type_text, type_characters, activate_window, launch_app, clipboard_read,
  clipboard_write, clipboard_release, perform_secondary_action, wait, settle

Coordinate rule: desktop pixels, unless window_id is present -> window-relative.
Element rule: element_id comes from the line's "id=..." in computer_observe.
`;

async function readResource(uri) {
  if (uri === "computer-use://windows") {
    const res = await readOnly((c) => c.listWindows());
    return { contents: [{ uri, mimeType: "text/plain", text: formatWindowList(res.windows) }] };
  }
  if (uri === "computer-use://state") {
    const h = await readOnly((c) => c.hello());
    const snapshot = { ...h.session, backend: h.backend, uptime_ms: h.uptime_ms, version: h.version };
    return { contents: [{ uri, mimeType: "application/json", text: JSON.stringify(snapshot, null, 2) }] };
  }
  if (uri === "computer-use://protocol") {
    return { contents: [{ uri, mimeType: "text/plain", text: PROTOCOL_REFERENCE }] };
  }
  throw Object.assign(new Error(`Resource not found: ${uri}`), { rpc: -32002 });
}

async function handle(msg) {
  const id = msg.id;
  const isNotification = id === undefined || id === null;
  const method = msg.method;
  if (typeof method !== "string") {
    if (!isNotification) sendError(id ?? null, -32600, "Invalid Request");
    return;
  }
  const params = msg.params ?? {};
  try {
    switch (method) {
      case "initialize": {
        const requested = String(params.protocolVersion ?? "");
        const protocolVersion = SUPPORTED_PROTOCOLS.includes(requested) ? requested : LATEST_PROTOCOL;
        if (isNotification) return;
        sendResult(id, {
          protocolVersion,
          capabilities: {
            tools: { listChanged: false },
            resources: { subscribe: false, listChanged: false },
            prompts: { listChanged: false },
          },
          serverInfo: { name: "computer-use", title: "Computer Use", version: VERSION },
          instructions: INSTRUCTIONS,
        });
        return;
      }
      case "notifications/initialized":
      case "notifications/cancelled":
      case "notifications/roots/list_changed":
        return;
      case "ping":
        if (!isNotification) sendResult(id, {});
        return;
      case "logging/setLevel":
        if (!isNotification) sendResult(id, {});
        return;
      case "tools/list":
        sendResult(id, { tools: PUBLIC_TOOL_DEFS });
        return;
      case "tools/call": {
        const name = params.name;
        const args = params.arguments ?? {};
        const handler = TOOL_HANDLERS[name];
        if (!handler) {
          sendResult(id, { content: [{ type: "text", text: `Unknown tool: ${name}` }], isError: true });
          return;
        }
        try {
          sendResult(id, await runTool(name, handler, args));
        } catch (err) {
          sendResult(id, { content: [{ type: "text", text: `Error${err?.code ? ` (${err.code})` : ""}: ${err?.message ?? String(err)}` }], isError: true });
        }
        return;
      }
      case "resources/list":
        sendResult(id, { resources: RESOURCES });
        return;
      case "resources/read": {
        try {
          const res = await readResource(String(params.uri ?? ""));
          sendResult(id, res);
        } catch (err) {
          sendError(id, err.rpc ?? -32602, err.message ?? "resource read failed");
        }
        return;
      }
      case "resources/templates/list":
        sendResult(id, { resourceTemplates: [] });
        return;
      case "prompts/list":
        sendResult(id, {
          prompts: [
            {
              name: "computer-use",
              title: "Computer-use playbook",
              description: "How to operate the desktop with the computer_* tools",
              arguments: [],
            },
          ],
        });
        return;
      case "prompts/get": {
        if (params.name !== "computer-use") {
          sendError(id, -32602, `Unknown prompt: ${params.name}`);
          return;
        }
        sendResult(id, {
          description: "How to operate the desktop with the computer_* tools",
          messages: [{ role: "user", content: { type: "text", text: COMPUTER_USE_PROMPT } }],
        });
        return;
      }
      default:
        if (!isNotification) sendError(id, -32601, `Method not found: ${method}`);
    }
  } catch (err) {
    dbg("handler error", err?.stack ?? err);
    if (!isNotification) sendError(id, -32603, err?.message ?? "Internal error");
  }
}

// ------------------------------------------------------------------ stdio transport
// MCP stdio framing is one JSON message per line. A tiny splitter beats
// node:readline here: the import costs ~1.5 ms of start-up in every harness
// session for a transport that only needs "\n" splitting.
// Requests run concurrently: a tools/call that blocks (computer_act, computer_flow)
// must not delay a following computer_cancel. Responses carry their own id, so
// JSON-RPC does not require them in request order.
const inflight = new Set();
function handleLine(line) {
  const trimmed = line.trim();
  if (!trimmed) return;
  let msg;
  try {
    msg = JSON.parse(trimmed);
  } catch {
    sendError(null, -32700, "Parse error");
    return;
  }
  const p = Promise.resolve()
    .then(() => handle(msg))
    .catch((err) => dbg("unhandled", err?.stack ?? err))
    .finally(() => inflight.delete(p));
  inflight.add(p);
}

let pending = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (chunk) => {
  pending += chunk;
  let nl;
  while ((nl = pending.indexOf("\n")) !== -1) {
    const line = pending.slice(0, nl);
    pending = pending.slice(nl + 1);
    handleLine(line.endsWith("\r") ? line.slice(0, -1) : line);
  }
});
process.stdin.on("error", () => {});
process.stdin.on("end", () => {
  if (pending.trim()) handleLine(pending);
  pending = "";
  Promise.allSettled([...inflight]).finally(() => {
    try {
      client?.close();
    } catch {
      /* ignore */
    }
    process.exit(0);
  });
});

process.on("SIGTERM", () => process.exit(0));
process.on("SIGINT", () => process.exit(0));
process.on("uncaughtException", (err) => dbg("uncaughtException", err?.stack ?? err));
process.on("unhandledRejection", (err) => dbg("unhandledRejection", err?.stack ?? err));
