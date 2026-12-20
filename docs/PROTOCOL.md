# Computer Use wire protocol (v0.1.0 · protocol `computer-use/1`)

Three transports, one action vocabulary:

1. **Daemon socket** — newline-delimited JSON-RPC 2.0. Used by the CLI,
   the MCP server and both SDKs. Path: `$XDG_RUNTIME_DIR/computer-use/computer-used.sock`
   (mode 0600; `daemon.json` in the same directory carries the pid, HTTP port
   and HTTP token). On Windows the same JSON-RPC runs over a per-user named
   pipe, `\\.\pipe\computer-use-<user>` (plus `-<8 hex>` FNV-1a of the runtime dir
   when `COMPUTER_USE_RUNTIME_DIR` is set), with `daemon.json` in the runtime dir.
2. **Loopback HTTP** — SSE event hub + small REST API for the dashboard.
   `127.0.0.1:<port>` only, bearer token required.
3. **Helper protocol** — what a *backend* process speaks (vendor Linux helper,
   macOS/Windows helpers). Computer Use's daemon is a client of this protocol.

---

## 1. Unix socket JSON-RPC

Request: `{"jsonrpc":"2.0","id":1,"method":"windows.list","params":{}}\n`
Response: `{"jsonrpc":"2.0","id":1,"result":{…}}\n`
Error: `{"jsonrpc":"2.0","id":1,"error":{"code":-32602,"message":"…","data":{"code":"invalid_params"}}}`

Standard codes: `-32700` parse, `-32600` invalid request, `-32601` method not
found, `-32602` invalid params, `-32603` internal.
`error.data.code` carries the application code:

| code | meaning |
|---|---|
| `parse_error` | request was not valid JSON |
| `invalid_request` | JSON-RPC envelope is malformed |
| `method_not_found` | unknown RPC method |
| `invalid_params` | schema/argument problem (see message) |
| `internal_error` | unexpected daemon failure |
| `window_not_found` | unknown `window_id` |
| `action_failed` | backend reported failure |
| `unsupported` | backend lacks the capability |
| `policy_denied` | refused by config.policy |
| `cancelled` | input.cancel interrupted the action |
| `timeout` | backend call exceeded its deadline |
| `backend_unavailable` | helper missing / display missing |
| `daemon_unavailable` | SDK only: cannot reach the socket |

### Methods

| method | params | result |
|---|---|---|
| `system.hello` | — | `{name,version,protocol,pid,uptime_ms,backend:{id,native,capabilities,…},runtime_dir,state_dir,config_path,http_port,display,session}` |
| `system.ping` | — | `{pong:true,ts}` |
| `system.shutdown` | — | `{ok:true}` then the daemon exits |
| `backend.info` | — | `{id,native,capabilities,…}` |
| `windows.list` | — | `{windows:[Window],count}` |
| `window.state` | `{window_id?,include_screenshot?:true,query?,inline?:false,follow_focused_modal?:false}` | `{window,ax:{text,nodes,total,truncated,hash},ax_tree_source,screenshots:[Shot],focused_modal?}` |
| `page.read` | `{window_id?,max_lines?=300,max_chars?=24000}` | `{window_id,title,app,url,lines,chars,truncated,text}` — reader-mode text, **no screenshot** |
| `page.find` | `{query,window_id?,max?=20}` | `{window_id,title,query,count,matches:[{role,name,value,element_id,actions,states}]}` |
| `flow.run` | `{steps:[Step],window_id?,window?:{app},stop_on_error?=true}` | `{ok,ms,window_id,steps:[{index,op,ok,ms,output?,error?}],data:{text?,title?,app?,url?,matches?,screenshots?}}` |
| `screenshot` | `{window_id?,inline?:false}` | `Shot` |
| `frame.get` | `{seq}` | `{seq,path,mime,bytes,data_b64}` |
| `apps.list` | — | `{apps:[{id,name,windows}]}` |
| `apps.launch` | `{app}` | `{ok:true}` (policy-gated like `launch_app`, and audited) |
| `act` | `{actions:[Action],stop_on_error?:true}` | `{ok,results:[{index,type,ok,ms,output?,error?}],ms}` |
| `observe.start` | `{fps?,window_id?,jpeg_quality?,max_width?}` | `{sub_id,fps,interval_ms,window_id}` |
| `observe.stop` | — | `{ok:true}` |
| `observe.latest` | — | `{frame:Frame|null}` |
| `events.subscribe` | — | `{ok:true}`; the connection then receives `{"jsonrpc":"2.0","method":"event","params":{type,…}}` notifications |
| `input.cancel` | — | `{ok:true}` — marks user takeover; current batch stops |
| `status.set` | `{state:"idle"|"watching"|"acting"|"paused",label?}` | `{ok:true}` |
| `policy.get` | — | `{policy}` |
| `audit.tail` | `{n?:20}` | `{lines:[…]}` |

**Window**: `{id:number, app:string, title:string, x,y,width,height:number,
focused:boolean, modal:boolean, window_type:string}`

**Shot**: `{seq, ts, path, mime, width, height, bytes, sha1, data_b64?}`
(`path` is a local file in the runtime `frames/` dir; `data_b64` only when `inline:true`.
`mime` is `image/webp` for Computer Use's own lossless captures — the mock backend —
and whatever the helper produced (`image/jpeg`) otherwise. Frames are session-
scoped: they are deleted when the daemon stops.)

**`window.state` notes**: without `window_id` the focused window is used.
`query` filters the accessibility tree to nodes whose name/value/description/role
contain the string (case-insensitive), keeping their ancestors. `screenshots` is
empty when `include_screenshot:false`. Element ids in `ax.text` are valid for
the latest observation of that window.

### Reader mode + flows (`page.read` / `page.find` / `flow.run`)

These three methods let a model drive the desktop from **text** instead of
screenshots: no image round-trip, no vision step, no coordinate arithmetic.

**Daemon-side observation cache** (speed): after any action (`act`, flow steps) the daemon
prefetches the touched window's accessibility state in the background — valid for 30 s or until
the next action — so the following `page.read`/`page.find` is served without another helper
round-trip (the helper's tree walk costs 0.1–5 s on real apps). A `page.read` also caches what it
fetched for 1.5 s (repeated reads coalesce). `window.state`, `flow.run` steps and `wait` polls
always read the live tree, and any action bumps a version counter that invalidates the cache
immediately. Inside a flow, a `read` right after the baseline snapshot, a matched `wait`, or an
`extract` with no prior `read` reuses that same snapshot instead of re-reading the window.

**`page.read`** renders the window's accessibility tree the way a reader would see
the page: the document subtree is preferred (browser chrome/frames dropped),
roles become line prefixes (`# heading`, `button: …`, `link: …`,
`input: <name> = <value>`, `checkbox: … (checked)`), consecutive text blocks are
merged, duplicated lines are dropped, and the tree is flattened to plain text.
The window `title`/`app` are returned as separate fields. `max_lines` defaults to 300 (clamped 1..2000), `max_chars` to 24000
(200..200000); `truncated:true` when either cut something. `url` is the address-bar
value when one is present in the tree, else `null`. No screenshot is captured.
Unknown window → `window_not_found`.

**`page.find`** searches the full accessibility tree (name/value/description,
case-insensitive substring) and returns up to `max` (default 20, 1..100) matches:
`{role, name, value, element_id, actions, states}`. `element_id` is accepted by
`act` (`{"type":"click","window_id":…,"element_id":…}`). Empty `query` →
`invalid_params` (RPC -32602).

**`flow.run`** executes a recipe inside the daemon in one round trip. `window`
selects the target when the id is unknown — a string or `{app}`: a substring or
`/regex/` literal matched against the window's app or title; an unmatched target
fails the RPC with `window_not_found`. More than 80 steps → `invalid_params`.
Each step is `{"op": value}` or `{"op":"name", …params}`:

| step | params | output |
|---|---|---|
| `goto` | url string (or `{url}`) | `{url}` — press ctrl+L (Cmd+L on macOS), sleep 120 ms, type the URL, Return |
| `wait` | `{text?:string}`, `{gone?:string}`, `{changed?:true}` or `{ms:number}` (or a bare string = text) | `{text}` / `{gone}` / `{changed:true}` / `{slept_ms}`; `timeout_ms` default 8000 (1..60000), `poll_ms` default 100 (20..5000); a timeout fails the step with code `timeout` |
| `read` | `{max_lines?,max_chars?}` (also accepts `max` for `max_lines`) | `{lines,chars,truncated}` and fills `data.text` (+ `data.title/app/url`) |
| `extract` | `{regex:string,flags?:string,group?=0,max?=10}` | `{count}` and fills `data.matches`; applied to the last `read` text, or to a fresh read when the UI changed since (any mutating step, `sleep`); `flags` accepts `i/m/s` (`g` is implied); `max` clamped 1..200 |
| `click_text` | text (or `{text}`/`{match}`) | `{clicked,role,element_id}` — finds the best clickable match by label and clicks it via `element_id`; no match → `action_failed` |
| `click` | `{x,y}` | `{x,y}` — window-relative click (left, once) |
| `scroll` | `"up"|"down"|"left"|"right"` or `{direction, pixels?=240, x?,y?, element_id?}` | `{direction,pixels}` — window-relative scroll |
| `key` | chord string (or `{key}`) | `{key}` |
| `type` | text (or `{text}`) | `{typed}` — character count |
| `screenshot` | `true` | `{seq,path}` and appends `{seq,path,mime,width,height,bytes}` to `data.screenshots` |
| `sleep` | ms (or `{ms}`) | `{slept_ms}` (capped 60000) |
| `if` | `{"if": COND, "then": [steps], "else": [steps]}` | `{branch:"then"|"else", cond, steps}` — runs one branch |
| `until` | `{"until": COND, "steps": [steps], "timeout_ms?":8000, "poll_ms?":100, "max?":100}` | `{iterations, matched:true}` — check the condition, run the steps, repeat; `timeout` if never met |
| `repeat` | `{"repeat": N, "steps": [steps]}` (N 1..200) | `{repeated:N}` — run the steps N times |

**COND** is a string (text present) or one of `{"text":"…"}` (present),
`{"gone":"…"}` (absent), `{"exists":"label"}` (a clickable element whose label
matches, same lookup as `click_text`), `{"changed":true}` (the window's AX hash
differs from the last state the flow observed; a matched `changed` advances that
baseline, so it is true once per change). `if`/`until`/`repeat` nest up to 5
levels; at most 500 steps execute per call (the budget error is
`invalid_params`). A failing child step fails the construct with a labelled
message like `if/then step 0 (click_text): …` carrying the child's error code.
Control constructs appear in `steps` as a single entry (their own `index`); the
nested steps are summarised by the count in `output.steps` — they do not add
entries to `steps`.

Steps run in order. On the first failed step `stop_on_error` (default `true`)
stops the flow and `ok` becomes `false`; with `stop_on_error:false` the remaining
steps still run. Acting steps pass the same policy gate as `act` (`policy_denied`
fails the step; dry-run mode skips the backend action and does nothing — unlike
`act`, flow step outputs keep their normal shape and do not include `dry_run`)
and mutating steps (`goto`, `key`, `type`, `click_text`, `click`, `scroll`) are
written to the audit log with `kind:"flow"`, `op`, `ok`, `ms`, `window_id`.

A whole task belongs in ONE `flow.run` call: a recipe can branch (`if`), loop
(`until`/`repeat`), scroll, wait for text to appear or disappear, read, extract
and act — only hand control back to the model when it must look at an
intermediate result and decide what to do next.
Example — navigate, wait for text, read the page, pull headlines:

```json
{"window_id":1001,"steps":[
  {"goto":"https://duckduckgo.com/?q=transparency+act"},
  {"wait":{"text":"Transparency Act","timeout_ms":8000}},
  {"read":{}},
  {"extract":{"regex":"link: ([^\\n]+)","max":5}}
]}
```

### Actions (`act.actions[]`)

All actions: `{type, …}`. Unknown keys are dropped; invalid input is rejected
before anything runs (`-32602`). Coordinates are **desktop pixels** unless
`window_id` is present, then they are **window-relative**.

| type | fields | notes |
|---|---|---|
| `click` | `x,y` \| `element_id`+`window_id` \| (nothing = current pointer); `button?` left\|right\|middle; `count?` 1..5; `duration_ms?`; `key?` | `element_id` needs `window_id`; window-targeted click needs x/y or element_id |
| `move` | `x,y`; `window_id?`; `key?` | |
| `move_relative` | `dx,dy` (int, ±32767); `key?` | desktop pointer |
| `drag` | `path:[{x,y},{x,y},…]` ≥2; `window_id?`; `key?` | |
| `scroll` | `direction` up\|down\|left\|right; `pixels?`=240; `x?,y?`; `element_id?`+`window_id?`; `key?` | |
| `press_key` | `key` (keysym chord `"ctrl+a"`, `"Return"`, `"Super_L+d"`); `window_id?`; `duration_ms?` | |
| `key_down` / `key_up` | `key`; `window_id?` | hold/release across actions |
| `type_text` | `text`; `window_id?`; `element_id?` | element needs window |
| `type_characters` | `text`; `window_id` (required) | printable keys |
| `clipboard_read` | `window_id` | → `output.handle` |
| `clipboard_write` | `handle`; `window_id` | paste the saved snapshot |
| `clipboard_release` | `handle` | |
| `activate_window` | `window_id` | |
| `launch_app` | `app` | id or name from `apps.list` |
| `perform_secondary_action` | `window_id`,`element_id`,`action`,`text`? | action name from the AX node's `actions`; `text` is the new value for `setvalue` |
| `wait` | `ms` 0..60000 | plain delay (cancellable) |
| `settle` | `window_id?`; `max_ms?`=4000; `quiet_ms?`=250; `poll_ms?`=120 | wait until the window's AX tree is unchanged for `quiet_ms`; output `{settled,waited_ms,polls,hash}` |

Result of `act`: actions run in order; each gets `{index,type,ok,ms,output?,
error?:{code,message}}`; the batch stops at the first failure unless
`stop_on_error:false`. Policy is evaluated per action (`policy_denied`).

### Events (after `events.subscribe`)

| type | payload |
|---|---|
| `obs.frame` | `{seq,ts,path,mime,width,height,bytes,sha1,changed,interval_ms}` |
| `obs.started` / `obs.stopped` | `{sub_id,fps,interval_ms,window_id}` / `{reason}` |
| `obs.error` | `{message,consecutive}` |
| `act.done` | `{ok,executed,ms}` |
| `status` | `{state,label}` |
| `human.input` | `{kind:"cancel",reason}` |
| `daemon.stopping` | `{}` |

Computer Use is **no-overlay**: nothing is drawn on the desktop (no annotation
layer, no virtual cursor). The Linux helper is started with
`CUS_LINUX_WINDOW_CURSOR=disabled` so it never maps its fake-cursor window.

---

## 2. Loopback HTTP (dashboard)

Base: `http://127.0.0.1:<http_port>/?token=<httpToken>` — the port and token
are in `<runtime>/daemon.json`. The token may also be sent in an `Authorization`
header with the `Bearer` scheme. 401 on a wrong/missing token.

| route | method | body/params | returns |
|---|---|---|---|
| `/` | GET | — | dashboard HTML |
| `/events` | GET | `?token` | `text/event-stream`; each message is `data: {"type":…}\n\n` |
| `/api/state` | GET | `?token` | `{version,backend,status,statusLabel,seq,lastFrame,observing,observers,subscribers,windows,uptime_ms}` |
| `/api/frame/latest` | GET | `?token` | latest observed frame bytes |
| `/cancel` | POST | `?token` | same as `input.cancel` |
| `/status` | POST | `{"state":…,"label":…}` | same as `status.set` |

SSE clients first receive a `status` snapshot, then every event listed above,
plus `: ping` comments every 15 s.

---

## 3. Backend helper protocol (stdio, newline JSON)

The daemon spawns a helper process (e.g. `computer-use-helper-linux server`,
`computer-use-helper-macos`, `powershell -File computer-use-helper.ps1`) and talks:

```
-> {"id": 1, "command": "list_windows", "input": {}}
<- {"id": 1, "ok": true, "output": [...], "error": null}
<- {"id": 1, "ok": false, "output": null, "error": "message"}
```

Commands and their inputs (window-targeted commands take the full `window`
record from `list_windows`):

| command | input | output |
|---|---|---|
| `list_windows` | `{}` | `[Window]` |
| `get_window_state` | `{window, include_screenshot?, query?, follow_focused_modal?}` | `{window, ax_tree, ax_tree_source, screenshots:[{filepath}], focused_modal?}` |
| `get_screenshot` | `{window?}` | `[{filepath}]` |
| `list_apps` | `{}` | `[{id,name,windows}]` |
| `launch_app` | `{app}` | null |
| `activate_window` | `{window}` | null |
| `click` | `{window?, x?,y?, element_id?, mouse_button?, click_count?, key?, duration?}` | null |
| `move` | `{window?, x,y, key?}` | null |
| `move_relative` | `{dx,dy, key?}` | null |
| `drag` | `{window?, path:[{x,y}], key?}` | null |
| `scroll` | `{window?, direction, pixels?, x?,y?, element_id?, key?}` | null |
| `press_key` | `{window?, key, duration?}` | null |
| `key_down` / `key_up` | `{window?, key}` | null |
| `type_text` | `{window?, text, element_id?}` | null |
| `type_characters` | `{window, text}` | number sent |
| `clipboard_read` | `{window}` | handle (string) |
| `clipboard_write` | `{window, handle}` | null |
| `clipboard_release` | `{handle}` | null |
| `perform_secondary_action` | `{window, element_id, action}` | null |

`ax_tree` node: `{id, role, name?, description?, value?, states?:[], actions?:[],
children:[]}`. Roles use the cross-platform vocabulary (AT-SPI-style lowercase
names: `push button`, `menu item`, `check box`, `label`, `entry`, `text`,
`panel`, `window`, …) — the macOS helper maps `AXButton`/`AXStaticText`/… onto
it, the Windows helper maps UIA `ControlType` names onto it, and the daemon also
tolerates raw `AX…` roles from older helpers. Screenshots are **files the helper
writes** (usually under `TMPDIR`, which the daemon points at `<runtime>/tmp`)
and the daemon reads then deletes them. The daemon condenses the tree to text
itself (budget from `limits.axMaxNodes` / `axMaxChars`).

---

## Versioning

`system.hello.protocol` is `computer-use/1`. Additive methods/fields are minor
changes; any rename/removal bumps the protocol string. The MCP server
negotiates MCP protocol versions `2025-06-18`, `2025-03-26`, `2024-11-05`
(falling back to `2025-06-18`).
