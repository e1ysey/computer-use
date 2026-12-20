# Architecture

## Goals

1. **A tight observe → act → verify loop, harness-neutral.** With small
   batches, a settle step and user takeover — exposed through MCP, a CLI,
   JSON-RPC and SDKs rather than tied to one app. Nothing is drawn on the
   screen: Computer Use is no-overlay.
2. **OS-neutral.** Everything desktop-specific lives behind a tiny stdio
   "helper" protocol; Linux ships a bundled helper, macOS/Windows helpers
   are drop-in.
3. **Boring, fast and inspectable.** Zero runtime npm dependencies; one daemon;
   plain JSON lines over a unix socket; screenshots on disk, not in messages;
   every action audited.
4. **Safe-ish by default.** Loopback-only HTTP with a token, 0600 socket,
   policy gate (allow/deny/dry-run), no shell execution on the action path.

## Components

```
src/shared/      protocol (action schema + validation), ax condenser, config,
                 paths, logger, png + webp (VP8L) encoders, image meta, util
src/daemon/      main.js (entry) → server.js (RPC, HTTP/SSE, dashboard)
                 session.js   seq counter, status, subscribers, cancel flag
                 observation.js  fps loop: screenshot → FrameStore → obs.frame
                 frames.js    numbered frame files: session-scoped (cleared at start/stop), GC past 200
                 policy.js    allowWindows/denyWindows/denyActions/dryRun
                 settle.js    AX-hash stability wait
                 audit.js     JSONL action audit, rotation
                 content.js   reader-mode page text, element lookup, clickable pick
                 backends/    base.js (interface), mock.js, helper-protocol.js
                              (canonical↔helper mapping), helper-backend.js
                              (child lifecycle, timeouts, window registry,
                              screenshot ingestion, AX condensation), vendor-linux
                 dashboard.js inline HTML dashboard (SSE)
src/cli/         computer-use.js — argument parser, ANSI tables, every command
src/mcp/         main.js (stdio JSON-RPC, lifecycle, error mapping)
                 tools.js (7 tool defs + handlers + computer-use prompt)
src/sdk/         client.mjs — ComputerUseClient + ensureDaemon (auto-spawn)
sdks/python/     computer_use_client.py — same protocol, stdlib only
helpers/linux/   bundled Linux helper binary (`computer-use-helper-linux`), spawned
                 with CUS_LINUX_WINDOW_CURSOR=disabled so it draws no fake cursor
helpers/macos/   Swift helper (AXUIElement, CGEvent, CGWindowListCreateImage)
helpers/windows/ PowerShell helper (UIAutomation, mouse_event/keybd_event, GDI)
```

## Data flow: how an action happens

1. A harness calls `computer_act` (MCP) / `act` (RPC) / `computer-use act` (CLI) /
   `client.act()` (SDK) with `actions:[…]`.
2. The daemon **validates every action up front** (`normalizeActions`); bad
   input fails before anything runs (JSON-RPC `-32602`).
3. The batch runs sequentially, marking session status `acting`. For each action:
   - `wait` → cancellable sleep; `settle` → AX stability loop.
   - Otherwise: **policy gate** (window lookup from the backend's window cache;
     deny/allow/dry-run) → **backend.act(action)** → helper maps the canonical
     action onto the helper command, writes one JSON line, awaits its reply
     (per-request timeout, killed child on timeout) → result `{ok,ms,output?}`.
   - Every result is appended to `audit.jsonl`; the whole batch emits `act.done`.
4. The harness observes again (`computer_observe`) to verify. Nothing is drawn
   on the desktop in this path — Computer Use is no-overlay (the Linux helper's
   virtual-cursor window is disabled).

## Observation stream

`observe.start {fps, window_id?}` starts a loop (one frame in flight at a time):
screenshot via the backend → `FrameStore.save(seq)` (WebP/PNG/JPEG sniffed, sha1
computed, old frames GC'd past 200; the whole `frames/` dir is wiped when the
daemon stops and any stale frames are dropped at startup) → `obs.frame` event with `changed` =
sha1 differs from the previous frame. Five consecutive failures stop the loop.
`frame.get` returns base64 for MCP image blocks; `observe.latest` is the last
metadata. This is the "live view" half of the loop, minus a video codec: at 0.2–10
fps over localhost it is cheap, and `changed` lets a loop skip identical frames.

Captures that Computer Use encodes itself (the mock backend) are written natively
as **lossless WebP (VP8L)** by `src/shared/webp.js` — a pure-JS encoder, no
ffmpeg or system codec: ~5× smaller than PNG on screen content and pixel-exact.
Frames are session-scoped: `FrameStore.clear()` runs at daemon start (stale
files) and at shutdown, so captures never outlive the session.

## Why a daemon + helper split

- The daemon holds state (seq, observation loop, frame store, audit, policy,
  subscribers) across many short-lived harness calls; helpers stay trivially
  stateless-ish (one process per daemon, stdio only, no sockets, no ports).
- Any harness on the same machine shares one daemon.
- A new OS is ~20 commands in any language (`docs/PROTOCOL.md` §3), and can be
  tested against the daemon with `COMPUTER_USE_HELPER_CMD` + `COMPUTER_USE_BACKEND=helper`.
- The bundled Linux helper already speaks this protocol, so its whole Linux
  implementation (AT-SPI trees, XSendEvent targeting, clipboard snapshots) is
  used as-is.

## Security posture (details in SECURITY.md)

- Unix socket 0600 in a 0700 runtime dir; daemon.json 0600 (contains the HTTP token).
- HTTP binds 127.0.0.1 only, ephemeral port, constant-time token check.
- Policy gate evaluated per action; dry-run mode skips the backend action
  (`wait` and `settle` still run).
- Actions are data: no shell, no command execution (except `launch_app`, which
  the helper passes to the OS launcher).

## Feature map

| Capability | Computer Use |
|---|---|
| Sees the screen continuously (live video feed) | Observation loop (frames + change detection) — no video codec |
| Clicks, types, scrolls, navigates apps | `computer_act` verbs via helper (Linux X11/AT-SPI, macOS AX, Windows UIA) |
| Accessibility/tree reasoning + coordinates fallback | `computer_observe` condensed AX text (`id=` per element) + `query` filter + screenshots |
| Fast, spontaneous driving without screenshots or geometry reasoning | `page.read` (reader-mode page text), `page.find` (text-addressed `element_id`s), `flow.run` / `computer_flow` (goto → wait → read → extract → click_text inside the daemon, one round trip) |
| Stop immediately | `computer_cancel` / `input.cancel` |
| User input always wins; agent waits for settle | `input.cancel` flag checked between actions + `settle` (AX stability) |
| Speaks and listens (voice stream) | not implemented (out of scope) |
| Real-time model streaming (video+audio tokens) | out of scope: harness calls `computer_*` tools in its own loop |
| Safeguards blocking dangerous actions in real time | policy gate (deny lists, dryRun) + `stop_on_error` + audit log |
| Platform coverage | MCP + CLI + RPC + SDKs; Linux X11/AT-SPI and XWayland tested; macOS and Windows helpers tested end-to-end on real VMs; no native Wayland backend |

## Deliberate trade-offs

- **JSON lines, not WebSocket** for RPC: trivial to implement in any language,
  survives with `nc -U`; SSE covers the push side for the dashboard.
- **Screenshots on disk, not over the socket**: keeps `obs.frame` events tiny;
  MCP inlines images only when asked (`include_screenshot`/`inline`).
- **No scheduler in the daemon**: batches are synchronous so a harness can
  reason about ordering; parallelism is the harness's job (multiple clients are
  welcomed; actions themselves are serialized per call).
- **Mock backend**: makes the whole stack testable headlessly (the test suite and
  `computer-use demo` use it), renders real lossless-WebP frames (native VP8L encoder,
  no external codec), and documents the backend contract.

## Known gaps

- macOS/Windows helpers are built from source on the target OS (CI builds the
  macOS Swift helper and syntax-checks the Windows PowerShell helper). Both are
  exercised end-to-end on real VMs: macOS (AX trees, screenshots, input,
  flow) and Windows (UIA trees, screenshots, click/type/key/clipboard,
  flow, observe, plus the Node test suite and the Rust binaries). On Windows the
  Node daemon/CLI/MCP, the Rust port and the Python SDK use a per-user named
  pipe (hashed with the runtime dir when `COMPUTER_USE_RUNTIME_DIR` is set, so
  sandboxes get their own).
- Wayland: no native backend yet. X11 apps on a Wayland session (XWayland via
  `DISPLAY`) are supported: screenshots fall back to the window drawable when
  the X server rejects root `XGetImage` (XWayland returns `BadMatch`). Native
  Wayland clients are not visible to the X11 helper.
- No image scaling/quality control: the observation loop passes only
  `window_id` to the backend (`observe.max_width` / `jpeg_quality` are accepted
  but not forwarded); the Linux helper decides the JPEG and the mock renders
  native window size.
- Clip/OCR/vision pre-processing is left to the harness (use `computer_screenshot`).
