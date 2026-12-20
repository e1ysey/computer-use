---
name: computer-use
description: See and control the user's desktop with Computer Use computer_* MCP tools.
---

# Computer Use

Computer Use exposes the desktop through seven MCP tools: `computer_windows`,
`computer_observe`, `computer_act`, `computer_screenshot`, `computer_wait`,
`computer_cancel`, `computer_flow`. It is no-overlay: nothing is drawn on the
user's screen.

## Loop

1. `computer_windows` → pick the target window id.
2. `computer_observe {window_id}` → read the accessibility tree; find the element id.
3. `computer_act {actions:[…]}` → click / type / key (small batches, 1–5 actions).
4. `computer_wait {window_id}` → wait for the UI to settle.
5. `computer_observe {window_id}` → verify the result.

Faster: steps 3–5 in one call — `computer_act {actions:[…], settle:true, observe:true}`
appends the settle result and a fresh observation of the action's window to the response.

## Text-first driving (no screenshots): computer_flow

`computer_flow {steps:[…]}` runs a whole recipe inside the daemon and returns
**text**, not pixels — no screenshot, no vision step, no coordinate arithmetic:

```json
{"steps":[
  {"goto":"https://duckduckgo.com/?q=quarterly+report"},
  {"wait":{"text":"Quarterly Report","timeout_ms":8000}},
  {"read":{}},
  {"extract":{"regex":"…","max":10}}
]}
```

- Steps: `goto{url}` · `wait{text|gone|changed|ms}` · `read{max_lines?}` ·
  `extract{regex,flags?,group?,max?}` · `click_text{text}` (clicks the element
  whose label matches — no coordinates) · `click{x,y}` · `scroll` · `key{chord}` ·
  `type{text}` · `screenshot{true}` · `sleep{ms}`.
- Control flow runs inside the same call: `{"if": cond, "then":[…], "else":[…]}`,
  `{"until": cond, "steps":[…], "timeout_ms"?, "poll_ms"?}`, `{"repeat": N, "steps":[…]}`.
  A condition is `"text"` / `{"text":"…"}` / `{"gone":"…"}` / `{"exists":"label"}` /
  `{"changed":true}`.
- The response text carries the readable page text (`data.text` — accessibility
  tree, browser chrome stripped) and the regex hits (`data.matches`). Read those
  directly; call `computer_screenshot` only when you truly need pixels.
- `window_id` picks the target (default: focused); `window:"/regex/"` matches by
  app/title when you don't know the id. `stop_on_error:false` keeps going after a
  failed step.
- **Write the whole task as ONE `computer_flow` call** (goto → wait → click_text →
  wait → read → extract, with if/until/repeat when needed). Split into more turns
  only when you genuinely need to look at an intermediate result and re-plan.

## Rules

- Observation text is an accessibility tree; one element per line; the `id=` on a
  line is what `element_id` accepts. Ids are valid only for the latest observe.
- Prefer `element_id` over coordinates; prefer `window_id`-scoped actions over
  desktop-wide input. Coordinates are desktop pixels unless `window_id` is given
  (then window-relative).
- Keys are keysym-style chords: `ctrl+a`, `shift+Tab`, `Return`, `Super_L+d`.
- Huge trees: pass `query` to `computer_observe` (case-insensitive, keeps ancestors).
- Screenshots: only when the AX tree is not enough (canvas, images, games). Use
  `computer_screenshot` or `computer_observe {include_screenshot:true}`.
- If an action fails, re-observe before retrying: element ids and coordinates may
  be stale. Don't repeat the same action more than 3 times.
- If the user takes over, in-flight actions may fail with code `cancelled`:
  stop, re-observe, continue only if asked.

Example batch:

```json
{"actions":[
  {"type":"click","window_id":1001,"element_id":"ax:12"},
  {"type":"type_text","window_id":1001,"text":"quarterly report"},
  {"type":"press_key","window_id":1001,"key":"Return"}
]}
```

No Computer Use MCP? Shell out to the CLI instead: `computer-use windows`,
`computer-use state <id> --query …`, `computer-use act '<json>'`, `computer-use observe`,
`computer-use text <id>`, `computer-use find <text> --window <id>`,
`computer-use flow '<json>'`, `computer-use click-text <text> --window <id>`.
