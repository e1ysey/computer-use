/**
 * MCP tool definitions + handlers for Computer Use.
 *
 * Every handler receives (client, args) where `client` is a connected
 * ComputerUseClient, and returns an MCP CallToolResult:
 *   { content: [ {type:"text", text} | {type:"image", data, mimeType} ], isError?: boolean }
 */
import { ACTION_JSON_SCHEMA } from "../shared/protocol.js";
import { formatBytes, oneLine, stableStringify } from "../shared/util.js";

export const COMPUTER_USE_PROMPT = `# Computer use with Computer Use

You can see and control the user's desktop through the computer_* tools.
Work in a tight loop: observe → act → verify.

## Rules
1. Start with computer_windows, then computer_observe on the target window. Without a
   window_id, computer_observe returns an overview (window list + focused window).
2. The observation text is an accessibility tree: one element per line, indented by
   depth. Each line shows the role, name, value, states, available actions and the
   element id. Prefer element_id over raw coordinates, and prefer actions addressed to
   a window_id over desktop-wide input.
3. After every batch of actions, verify the result: call computer_observe again, or
   computer_wait (settle) first when the UI may be slow (navigation, dialogs, loading).
   Never assume an action worked.
4. Coordinates are desktop pixels unless you pass window_id — then they are relative
   to that window's top-left corner.
5. Keep batches small (1–5 actions). If an action fails, re-observe, then retry with
   fresh element ids (ids can go stale when the UI changes).
6. press_key takes keysym-style chords: "ctrl+a", "shift+Tab", "Return", "Super_L+d".
7. To type into a field: click the textfield (element_id + window_id), then call
   computer_act with type_text (text, window_id).
8. If the user takes over, in-flight actions may be cancelled (error code "cancelled"):
   stop, re-observe, and continue only if asked.
9. Do not loop endlessly: if the screen does not change after 3 attempts, report what
   you see instead of repeating the same action.

## Example
1. computer_windows → choose a window id
2. computer_observe {window_id} → find the element id of the "Search" field
3. computer_act {actions:[
     {type:"click", window_id, element_id},
     {type:"type_text", window_id, text:"quarterly report"},
     {type:"press_key", window_id, key:"Return"}]}
4. computer_wait {window_id}            (settle until the UI stops changing)
5. computer_observe {window_id}         (confirm the result)

Faster: steps 3–5 in one call — computer_act {actions:[...], settle:true, observe:true}
appends the settle result and a fresh observation of the action's window to the response.

## Reading pages as text: computer_flow
computer_flow runs a small recipe inside the daemon and returns text, not pixels:
  steps: [{"goto":"https://duckduckgo.com/?q=…"},{"wait":{"text":"…","timeout_ms":8000}},{"read":{}},{"extract":{"regex":"…"}}]
Steps: goto{url} · wait{text|gone|changed|ms} · read{max_lines?} · extract{regex,flags?,group?,max?} ·
click_text{text} (clicks the element whose label matches — no coordinates) · click{x,y} · scroll ·
key{chord} · type{text} · screenshot{true} · sleep{ms}. A step is {"op": value} or {"op":"name", …params}.
Control flow runs inside the same call — write the whole task as ONE recipe:
  {"if": {"exists":"Accept"} | "text" | {"gone":"…"} | {"changed":true}, "then":[…], "else":[…]}
  {"until": <cond>, "steps":[…], "timeout_ms":8000, "poll_ms":100, "max":100}
  {"repeat": 3, "steps":[…]}
Prefer ONE computer_flow call for the whole task (goto → wait → click_text → wait → read → extract);
split into more turns only when you truly need to look at an intermediate result and re-plan.
data.text holds the readable page text, data.matches the regex hits — read those directly; call
computer_screenshot only when you actually need to see pixels.
`;

function text(s) {
  return { type: "text", text: s };
}

function imageBlock(data_b64, mimeType) {
  return { type: "image", data: data_b64, mimeType };
}

function ok(content) {
  return { content };
}

function toolError(err) {
  const code = err?.code ? ` (${err.code})` : "";
  return { content: [text(`Error${code}: ${err?.message ?? String(err)}`)], isError: true };
}

function windowLine(w) {
  const flags = [w.focused ? "focused" : null, w.modal ? "modal" : null, w.window_type && w.window_type !== "normal" ? w.window_type : null].filter(Boolean);
  return `- id=${w.id} app=${JSON.stringify(w.app)} title=${JSON.stringify(oneLine(w.title, 90))} ${w.width}×${w.height}@${w.x},${w.y}${flags.length ? " [" + flags.join(",") + "]" : ""}`;
}

export function formatWindowList(windows) {
  if (!windows.length) return "No windows are open on the desktop.";
  const focused = windows.find((w) => w.focused);
  const lines = [`${windows.length} window(s):`];
  for (const w of windows) lines.push(windowLine(w));
  lines.push("");
  lines.push(focused ? `focused: id=${focused.id} ${JSON.stringify(oneLine(focused.title, 90))} (${focused.app})` : "focused: none");
  return lines.join("\n");
}

// ------------------------------------------------------------------ tool handlers

async function handleWindows(client) {
  const res = await client.listWindows();
  return ok([text(formatWindowList(res.windows))]);
}

async function handleObserve(client, args = {}) {
  if (args.window_id === undefined || args.window_id === null) {
    const res = await client.listWindows();
    return ok([text(formatWindowList(res.windows) + "\n\nCall computer_observe with a window_id to read that window's accessibility tree.")]);
  }
  const includeAx = args.include_ax !== false;
  const includeShot = args.include_screenshot === true;
  const res = await client.windowState({
    window_id: Number(args.window_id),
    include_screenshot: includeShot || !includeAx,
    ...(args.query ? { query: String(args.query) } : {}),
    ...(includeShot ? { inline: true } : {}),
  });
  const w = res.window ?? {};
  const header =
    `window id=${w.id} ${JSON.stringify(oneLine(w.title ?? "", 100))} (${w.app ?? "?"}) ` +
    `${w.width}×${w.height}@${w.x},${w.y}${w.focused ? " focused" : ""} · ax_source=${res.ax_tree_source} · ` +
    `nodes=${res.ax.nodes}${res.ax.truncated ? " (truncated)" : ""}`;
  const body = includeAx ? res.ax.text || "(empty accessibility tree)" : "(accessibility tree skipped; include_ax=false)";
  const content = [text(header + "\n\n" + body)];
  for (const s of res.screenshots ?? []) {
    if (s.data_b64) content.push(imageBlock(s.data_b64, s.mime));
  }
  return ok(content);
}

/** Window id of the last action that names one (target for settle/observe verify flags). */
function lastActionWindowId(actions) {
  for (let i = actions.length - 1; i >= 0; i--) {
    const w = actions[i]?.window_id;
    if (w !== undefined && w !== null && Number.isFinite(Number(w))) return Number(w);
  }
  return undefined;
}

async function handleAct(client, args = {}) {
  const actions = Array.isArray(args.actions) ? args.actions : args.actions ? [args.actions] : [];
  if (actions.length === 0) return toolError(new Error("computer_act: actions must be a non-empty array"));
  const res = await client.act(actions, { stopOnError: args.stop_on_error !== false });
  const lines = [];
  for (const r of res.results) {
    if (r.ok) {
      const extra = r.output && Object.keys(r.output).length ? " " + JSON.stringify(r.output) : "";
      lines.push(`ok   [${r.index}] ${r.type} (${r.ms}ms)${extra}`);
    } else {
      lines.push(`FAIL [${r.index}] ${r.type} (${r.ms}ms) — ${r.error?.code}: ${r.error?.message}`);
    }
  }
  lines.push("");
  lines.push(`${res.ok ? "All actions succeeded" : "One or more actions failed"} — ${res.results.length} executed, ${res.ms}ms total.`);
  const content = [text(lines.join("\n"))];

  // Opt-in one-call verify (settle:true / observe:true): wait for the target
  // window's UI to settle and/or append a fresh accessibility-tree observation
  // to this same response — act → settle → observe without two extra round-trips.
  if (res.ok && (args.settle === true || args.observe === true)) {
    try {
      let target = lastActionWindowId(actions);
      if (target === undefined) target = (await client.listWindows()).windows.find((w) => w.focused)?.id;
      if (target === undefined) {
        content.push(text("Verify skipped: no target window (name a window_id in an action)."));
      } else {
        if (args.settle === true) {
          const sr = await client.act([{ type: "settle", window_id: target }]);
          const one = sr.results[0];
          if (one?.ok) {
            const o = one.output ?? {};
            content.push(
              text(`Settle: ${o.settled ? "UI is stable" : "timed out before the UI stopped changing"} after ${o.waited_ms}ms (${o.polls} poll(s)).`)
            );
          } else {
            content.push(text(`Settle failed: ${one?.error?.message ?? "unknown error"}`));
          }
        }
        if (args.observe === true) {
          const obs = await handleObserve(client, { window_id: target, include_ax: true });
          content.push(...obs.content);
        }
      }
    } catch (err) {
      content.push(text(`Verify error${err?.code ? ` (${err.code})` : ""}: ${err?.message ?? String(err)}`));
      return { content, isError: true };
    }
  }
  return ok(content);
}

async function handleScreenshot(client, args = {}) {
  const res = await client.screenshot({
    ...(args.window_id !== undefined && args.window_id !== null ? { window_id: Number(args.window_id) } : {}),
    inline: true,
  });
  const cap = `screenshot seq=${res.seq} ${res.width ?? "?"}×${res.height ?? "?"} ${formatBytes(res.bytes)} ${res.mime} (file: ${res.path})`;
  const content = [text(cap)];
  if (res.data_b64 && args.inline !== false) content.push(imageBlock(res.data_b64, res.mime));
  return ok(content);
}

async function handleWait(client, args = {}) {
  const ms = Number.isFinite(args.ms) ? Math.max(0, Math.min(60000, args.ms)) : 500;
  if (args.settle === false) {
    await new Promise((r) => setTimeout(r, ms));
    return ok([text(`Waited ${ms}ms.`)]);
  }
  const res = await client.act([
    {
      type: "settle",
      ...(args.window_id !== undefined && args.window_id !== null ? { window_id: Number(args.window_id) } : {}),
      ...(args.max_ms ? { max_ms: Number(args.max_ms) } : {}),
      ...(args.quiet_ms ? { quiet_ms: Number(args.quiet_ms) } : {}),
    },
  ]);
  const r = res.results[0];
  if (!r?.ok) return toolError(new Error(r?.error?.message ?? "settle failed"));
  const o = r.output ?? {};
  return ok([text(`Settle: ${o.settled ? "UI is stable" : "timed out before the UI stopped changing"} after ${o.waited_ms}ms (${o.polls} poll(s)).`)]);
}

async function handleFlow(client, args = {}) {
  const steps = Array.isArray(args.steps) ? args.steps : null;
  if (!steps || steps.length === 0) return toolError(new Error("computer_flow: steps must be a non-empty array"));
  const params = { steps };
  if (args.window_id !== undefined && args.window_id !== null) params.window_id = Number(args.window_id);
  if (args.window !== undefined && args.window !== null && args.window !== "") {
    params.window = typeof args.window === "string" ? { app: args.window } : args.window;
  }
  if (args.stop_on_error === false) params.stop_on_error = false;
  const res = await client.flow(params);
  const lines = [];
  lines.push(`flow ${res.ok ? "ok" : "FAILED"} — ${res.steps.length} step(s), ${res.ms}ms, window ${res.window_id}`);
  for (const s of res.steps) {
    const extra = s.ok
      ? s.output && Object.keys(s.output).length
        ? " " + stableStringify(s.output)
        : ""
      : ` — ${s.error?.code}: ${s.error?.message}`;
    lines.push(`${s.ok ? "ok  " : "FAIL"} [${s.index}] ${s.op ?? "?"} (${s.ms}ms)${extra}`);
  }
  const data = res.data ?? {};
  if (data.text !== undefined) lines.push("", "--- text ---", data.text);
  if (Array.isArray(data.matches)) lines.push("", "matches: " + JSON.stringify(data.matches));
  if (Array.isArray(data.screenshots)) lines.push("", "screenshots: " + data.screenshots.map((s) => s.path).join(", "));
  return ok([text(lines.join("\n"))]);
}

async function handleCancel(client) {
  await client.cancel();
  return ok([text("Cancel signalled: the current action batch will stop, remaining actions are skipped.")]);
}

// ------------------------------------------------------------------ definitions

export const TOOL_DEFS = [
  {
    name: "computer_windows",
    title: "List desktop windows",
    description:
      "List open desktop windows (id, app, title, geometry, focused/modal, type) and the focused one. Read-only. Start here: window ids feed computer_observe and computer_act.",
    inputSchema: { type: "object", properties: {}, additionalProperties: false },
    annotations: { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false },
    handler: handleWindows,
  },
  {
    name: "computer_observe",
    title: "Observe a window (accessibility tree + optional screenshot)",
    description:
      "Observe the desktop. Without window_id: window list + focused window. With window_id: that window's accessibility tree as indented text (role, name, value, states, actions, stable element ids for computer_act), window metadata and an optional screenshot. `query` filters a huge tree to matches + ancestors. Read-only.",
    inputSchema: {
      type: "object",
      properties: {
        window_id: { type: "integer", description: "Window id from computer_windows." },
        include_ax: { type: "boolean", default: true, description: "Include the AX text (default true)." },
        include_screenshot: { type: "boolean", default: false, description: "Include a screenshot of the window." },
        query: { type: "string", description: "Case-insensitive filter; keeps matches and ancestors." },
      },
      additionalProperties: false,
    },
    annotations: { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false },
    handler: handleObserve,
  },
  {
    name: "computer_act",
    title: "Act on the desktop",
    description:
      "Run UI actions in order: click (x,y or element_id+window_id; button, count), move (x,y), drag (path), scroll (direction, pixels, x,y), press_key (chord: 'ctrl+a', 'Return', 'Super_L+d'), key_down, key_up, type_text (text, optional element_id), type_characters (text+window_id), activate_window, launch_app (app), clipboard_read/write/release, perform_secondary_action (element_id+action), wait (ms), settle (max_ms, quiet_ms). Coordinates are desktop px, or window-relative when window_id is given. Stops at first error unless stop_on_error=false. Verify via computer_observe — or pass settle:true / observe:true here to append settle + a fresh observation of the action's window.",
    inputSchema: {
      type: "object",
      properties: {
        actions: { type: "array", items: ACTION_JSON_SCHEMA, minItems: 1, maxItems: 50, description: "Actions to run in order." },
        stop_on_error: { type: "boolean", default: true },
        settle: { type: "boolean", description: "After the actions, wait for the window to settle (like computer_wait)." },
        observe: { type: "boolean", description: "Append a fresh observation of the action's window to this response." },
      },
      required: ["actions"],
      additionalProperties: false,
    },
    annotations: { readOnlyHint: false, destructiveHint: true, idempotentHint: false, openWorldHint: true },
    handler: handleAct,
  },
  {
    name: "computer_screenshot",
    title: "Screenshot the desktop or a window",
    description: "Capture the desktop (omit window_id) or one window as an inline image with dimensions. Use when the AX tree is not enough (canvas, images, games).",
    inputSchema: {
      type: "object",
      properties: {
        window_id: { type: "integer", description: "Window id; omit for the desktop." },
        inline: { type: "boolean", default: true, description: "Return the image inline (default true)." },
      },
      additionalProperties: false,
    },
    annotations: { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false },
    handler: handleScreenshot,
  },
  {
    name: "computer_wait",
    title: "Wait for the UI to settle",
    description:
      "Wait. Default (settle=true): until the window's accessibility tree stops changing for quiet_ms (up to max_ms) — use after actions that trigger slow UI. settle=false: plain delay of ms.",
    inputSchema: {
      type: "object",
      properties: {
        window_id: { type: "integer", description: "Window to watch (default: focused)." },
        settle: { type: "boolean", default: true },
        max_ms: { type: "integer", default: 4000 },
        quiet_ms: { type: "integer", default: 250 },
        ms: { type: "integer", default: 500, description: "Delay for settle=false." },
      },
      additionalProperties: false,
    },
    annotations: { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false },
    handler: handleWait,
  },
  {
    name: "computer_cancel",
    title: "Cancel in-flight actions",
    description: "Signal user takeover: stop the current action batch; remaining actions fail with code 'cancelled'.",
    inputSchema: { type: "object", properties: {}, additionalProperties: false },
    annotations: { readOnlyHint: false, destructiveHint: false, idempotentHint: true, openWorldHint: false },
    handler: handleCancel,
  },
  {
    name: "computer_flow",
    title: "Run a compound recipe (text-first)",
    description:
      "Run a whole task recipe inside the daemon in ONE call and get text back instead of a screenshot: goto{url}, wait{text|gone|changed|ms}, read{max_lines?}, extract{regex,flags?,group?,max?}, click_text{text}, click{x,y}, scroll, key{chord}, type{text}, screenshot{true}, sleep{ms}, plus control flow {if:{exists|text|gone|changed}, then, else}, {until:cond, steps, timeout_ms, poll_ms}, {repeat:N, steps}. A step is {op: value} or {op:\"name\", ...params}. data.text is the readable page text (accessibility tree, browser chrome stripped) and data.matches the regex hits. Prefer one call for the whole task; split into more turns only when you need to re-plan.",
    inputSchema: {
      type: "object",
      properties: {
        steps: {
          type: "array",
          items: { type: "object" },
          description: 'e.g. [{"goto":"https://…"},{"wait":{"text":"…","timeout_ms":8000}},{"read":{}},{"extract":{"regex":"…"}}]',
          minItems: 1,
          maxItems: 80,
        },
        window_id: { type: "integer", description: "Target window (default: focused)." },
        window: { type: "string", description: "Window match when the id is unknown: substring or /regex/ against app or title." },
        stop_on_error: { type: "boolean", default: true },
      },
      required: ["steps"],
      additionalProperties: false,
    },
    annotations: { readOnlyHint: false, destructiveHint: false, idempotentHint: false, openWorldHint: true },
    handler: handleFlow,
  },
];

export const TOOL_HANDLERS = Object.fromEntries(TOOL_DEFS.map((t) => [t.name, t.handler]));
export const PUBLIC_TOOL_DEFS = TOOL_DEFS.map(({ handler, ...rest }) => rest);

/** Tool definitions in a generic function-calling shape (name/description/parameters). */
export function toolSchemasForHarnesses() {
  return PUBLIC_TOOL_DEFS.map((t) => ({ name: t.name, description: t.description, parameters: t.inputSchema }));
}
