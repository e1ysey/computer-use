# Computer Use

**Computer use for any agentic harness, on any OS.**

[![GitHub](https://img.shields.io/badge/GitHub-e1ysey-181717?logo=github&logoColor=white)](https://github.com/e1ysey) [![Hugging Face](https://img.shields.io/badge/Hugging%20Face-elysey-FFD21E?logo=huggingface&logoColor=black)](https://huggingface.co/elysey) [![X](https://img.shields.io/badge/X-%40elysey__-000000?logo=x&logoColor=white)](https://x.com/elysey_)

![Computer Use demo — the agent reads a local weather page through the accessibility tree and saves Reykjavik's weather to notes](docs/media/computer-use-demo.gif)

*22-second demo (animated GIF preview — [open the mp4](docs/media/computer-use-demo.mp4) for full quality) — the agent reads a local weather page through the accessibility tree (no screenshots), finds the search field by label, types, waits for the forecast and saves Reykjavik's weather to notes.*

Computer Use is a small, dependency-free stack that gives an LLM agent *eyes and
hands* on a desktop: windows, accessibility trees, screenshots, clicks, typing,
keys, scrolling, drags and waiting-for-settle. It is **no-overlay**: nothing is
ever drawn on your screen (no annotation layer, no second/fake mouse cursor).
It runs an observe → act → verify loop in tight real-time, with the user in
control. It is harness-neutral (MCP server, CLI, JSON-RPC, Node +
Python SDKs) and platform-neutral (Linux X11 today, macOS / Windows helper
sources included).

```
        ┌──────────────────────── any harness ────────────────────────┐
        │  Claude Code · Hermes · Codex · custom loop · shell scripts  │
        └───────┬───────────────────┬───────────────────────┬─────────┘
                │ MCP (stdio)       │ CLI                   │ JSON-RPC / SDKs
                ▼                   ▼                       ▼
        computer-use-mcp ─────► computer-used ◄───── computer-use (cli)
                                   │
             ┌─────────────────────┼───────────────────────────┐
             ▼                     ▼                           ▼
      unix socket RPC        loopback HTTP                    (no overlay:
   (CLI · MCP · SDKs)   SSE events + dashboard             nothing drawn)
             │
             ▼
   backend (helper protocol, newline JSON on stdio)
     ├─ vendor-linux  → Linux helper (X11 + AT-SPI)             [bundled]
     ├─ mock          → deterministic virtual desktop           [tested]
     ├─ helper/macos  → Swift helper (AXUIElement + CGEvent)    [source included]
     └─ helper/windows→ PowerShell helper (UIAutomation)        [source included]
```

## What you get

Seven MCP tools (also exposed as CLI commands, RPC methods and SDK calls):

| Tool | What it does |
|---|---|
| `computer_windows` | List open windows (id, app, title, geometry, focus, type) |
| `computer_observe` | Window overview, or one window's **accessibility tree** + metadata + optional screenshot (with `query` filtering) |
| `computer_act` | Batch of UI actions: `click`, `move`, `move_relative`, `drag`, `scroll`, `press_key`, `key_down`, `key_up`, `type_text`, `type_characters`, `activate_window`, `launch_app`, `clipboard_*`, `perform_secondary_action`, `wait`, `settle`. Opt-in `settle:true` / `observe:true` add the settle wait and a fresh observation of the action's window to the same response (one-call act → settle → observe) |
| `computer_screenshot` | Full desktop or per-window screenshot, returned inline |
| `computer_wait` | Wait for the UI to settle (AX tree stable) or a plain delay |
| `computer_cancel` | User takeover: stop the current action batch |
| `computer_flow` | One-call recipe run inside the daemon that returns **text instead of pixels**: `goto`, `wait`, `read`, `extract`, `click_text` (clicks the element whose label matches — no coordinates), `click`, `scroll`, `key`, `type`, `screenshot`, `sleep`, plus `if` / `until` / `repeat` control flow. `data.text` is the readable page text (accessibility tree with browser chrome stripped), `data.matches` the regex hits — read the page without a screenshot or a vision step |

Plus: a **daemon** with a live observation stream (session-scoped frames on disk,
`obs.frame` events, change detection), an **audit log** of every action, a **policy gate**
(allow/deny windows and action types, dry-run mode), and a **loopback dashboard**.
No overlay: the daemon never draws on the screen, and the Linux helper is started
with `CUS_LINUX_WINDOW_CURSOR=disabled` so it never maps a fake-cursor window.

## What this does not do

- **It is not a model or an agent.** Computer Use has no LLM, no planner and no policy
  beyond the allow/deny gate. It gives your harness eyes and hands; the harness
  decides what to do.
- **It does not do video or audio.** The observation loop polls frames at
  0.2–10 fps with content-hash change detection. There is no video codec, no
  audio capture and no voice path.
- **It does not do OCR or vision pre-processing.** Clipping, OCR and image
  analysis are left to the harness. `page.read` gives you accessibility-tree
  text; screenshots are for canvas, image and game content.
- **It does not work on Wayland natively.** X11 apps on a Wayland session
  (XWayland, `DISPLAY`) do work; native Wayland clients are invisible to the
  X11 helper.
- **It does not ship a compiled macOS or Windows helper.** Both helpers are
  source only in this repository; compile them on the target OS. Linux X11 +
  AT-SPI is the tested target.
- **It does not sandbox the agent.** The daemon runs as your user and any
  same-user process can connect to its socket. There is no privilege boundary.
- **It is not a semantic safety filter.** The policy gate matches window
  patterns and action types, and can run in dry-run mode. A confused or
  prompt-injected agent can still type into the wrong window.
- **It does not expose a network transport.** The socket and the HTTP API are
  local only (unix socket + 127.0.0.1). It is not a remote-control server.
- **It does not record.** Captured frames are session-scoped: the daemon
  deletes `frames/` when it stops (a killed daemon leaves them until the next
  start). Keep `audit.jsonl` if you need a history.
- **It does not control image scaling or quality.** The observation loop
  accepts `observe.max_width` / `jpeg_quality` but passes only `window_id` to
  the backend: the Linux helper decides the JPEG and the mock renders native
  window size.
- **Accessibility trees are only as rich as the app exposes them.** Chromium
  browsers need accessibility enabled; some apps expose almost nothing.

## Text-first driving (no screenshots)

A screenshot costs a vision call every time, and coordinates cost reasoning. Computer Use
therefore has a second, text-only path that needs neither:

- **`page.read {window_id?, max_lines?}`** → `{window_id, title, app, url, text, lines, chars, truncated}`
  — the readable page: the accessibility tree reduced to role-labelled lines
  (`button: Share`, `# Heading`, `input: Search = …`, `checkbox: Track changes (checked)`),
  browser chrome and boilerplate stripped, repeats removed. No screenshot is taken.
- **`page.find {query, window_id?}`** → `{count, matches:[{role, name, value, element_id, actions, states}]}`
  — text-addressable elements. The `element_id` feeds `computer_act` directly.
- **`flow.run {steps:[…], window_id? | window?, stop_on_error?}`** — a whole task recipe
  executed inside the daemon in one round trip: `goto{url}` · `wait{text|gone|changed|ms}` ·
  `read{max_lines?}` · `extract{regex, flags?, group?, max?}` · `click_text{text}` (finds
  the clickable element whose label matches and clicks it — no coordinates) · `click{x,y}` ·
  `scroll` · `key{chord}` · `type{text}` · `screenshot{true}` · `sleep{ms}`, plus control flow:
  **`{"if": cond, "then":[…], "else":[…]}`**, **`{"until": cond, "steps":[…], "timeout_ms"?, "poll_ms"?}`**
  and **`{"repeat": N, "steps":[…]}`** where a condition is `"text"` / `{"text":"…"}` /
  `{"gone":"…"}` / `{"exists":"label"}` / `{"changed":true}`. A step is `{"op": value}`
  or `{"op":"name", …params}`. The result carries per-step status plus `data.text`,
  `data.matches`, `data.screenshots`.

**Single-call tasks**: write the whole task as ONE recipe — branch with `if`, loop with
`until`/`repeat`, wait for text to appear (`text`) or disappear (`gone`), click by label,
read and extract — instead of spending a model turn per step. Only split into more turns
when the next move genuinely depends on an intermediate result you have to look at.

So reading a page and clicking a link by its label is:
`computer-use flow '[{"goto":"https://…"},{"wait":{"text":"…","timeout_ms":8000}},{"read":{}},{"extract":{"regex":"…"}}]' --window <id>`
or, over MCP, one `computer_flow` call. Model sees text; daemon does the waiting — and the
looping, branching and scrolling.

## Quickstart (Linux X11)

```bash
cd computer-use
node src/cli/computer-use.js status          # auto-starts the daemon; uses the bundled vendor helper
node src/cli/computer-use.js windows
node src/cli/computer-use.js state 1234 --query Save
node src/cli/computer-use.js text 1234              # readable page text (no screenshot)
node src/cli/computer-use.js find "Share" --window 1234
node src/cli/computer-use.js click-text "Share" --window 1234
node src/cli/computer-use.js flow '[{"goto":"https://example.com"},{"wait":{"text":"Example","timeout_ms":8000}},{"read":{}}]' --window 1234
node src/cli/computer-use.js click 640 360 --window 1234
node src/cli/computer-use.js type "hello"
node src/cli/computer-use.js observe --fps 2 --seconds 5
```

Nothing to install: **Node ≥ 20** is the only requirement (zero runtime npm
dependencies). macOS and Windows need a helper and permissions — see
[Install manually (per OS)](#install-manually-per-os), which also covers the
easiest route: just let a coding agent do the setup for you. Try it without a
desktop using the virtual backend:

```bash
COMPUTER_USE_BACKEND=mock node src/cli/computer-use.js demo
```

## Use it from your harness

| Harness | Setup |
|---|---|
| **Claude Code** | `claude mcp add computer-use -- node /ABS/PATH/src/mcp/main.js` — see `integrations/claude-code/` (skill + plugin bundle included) |
| **Hermes** | `hermes mcp add computer-use -- node /ABS/PATH/src/mcp/main.js` — see `integrations/hermes/` |
| **Codex** | copy `integrations/codex/computer-use/` (`.codex-plugin/plugin.json` + `.mcp.json` + skill) |
| **Any MCP host** | `integrations/generic/mcp-config.json` |
| **Function-calling frameworks** | `integrations/generic/tool-schemas.json` (7 tools, JSON Schema) |
| **Node** | `import { ensureDaemon } from "computer-use/client"` — `src/sdk/client.mjs` |
| **Python** | `sdks/python/computer_use_client.py` — stdlib only client + mini CLI |
| **Shell** | `node src/cli/computer-use.js …` or the unix socket directly (`docs/PROTOCOL.md`) |

Replace `/ABS/PATH` in the commands and config files with this repository's
absolute path. The MCP server also exposes the `computer-use` prompt (a
playbook the model can read) and three resources: `computer-use://windows`,
`computer-use://state`, `computer-use://protocol`.

## Install manually (per OS)

There is no installer and zero runtime npm dependencies: **Node ≥ 20** plus a
clone of this repository is the whole install. Each OS needs one extra piece —
a helper backend and its permissions — covered below.

> **Shortcut:** the easiest way to install is to hand this repository to a
> coding agent (Claude Code, Codex, Hermes, …) and ask it to set itself up —
> every step below is a plain command the agent can run for you.

### Linux (X11)

Requirements: Node ≥ 20, an X11 session (`DISPLAY` set) and the AT-SPI
accessibility bus.

```bash
# Debian / Ubuntu
sudo apt-get install -y nodejs at-spi2-core libatspi2.0-0 gir1.2-atspi-2.0
# Fedora
sudo dnf install -y nodejs at-spi2-core
# Arch
sudo pacman -S --needed nodejs at-spi2-core
```

```bash
git clone <this repo> computer-use && cd computer-use
node src/cli/computer-use.js doctor      # environment check
node src/cli/computer-use.js windows     # auto-starts the daemon with the bundled helper
```

The bundled helper (`helpers/linux/computer-use-helper-linux`, X11 + AT-SPI)
is picked automatically whenever `DISPLAY` is set — no configuration needed.
On Wayland, X11 apps running through XWayland work; native Wayland clients are
not visible to the helper. To wire it into a harness, use the MCP command from
the table above, e.g. `claude mcp add computer-use -- node "$PWD/src/mcp/main.js"`.

### macOS (12+)

Requirements: Node ≥ 20 and the Xcode command line tools (`xcode-select --install`).

```bash
git clone <this repo> computer-use && cd computer-use
bash helpers/macos/build.sh                 # -> helpers/macos/bin/computer-use-helper-macos
helpers/macos/bin/computer-use-helper-macos permissions   # both should be true
```

Grant **Accessibility** and **Screen Recording** to the app that launches the
helper (Terminal, iTerm, or your harness) in *System Settings → Privacy &
Security*, then restart that app. Without Accessibility you still get windows
and screenshots, but an empty accessibility tree.

Point Computer Use at the helper, then verify:

```bash
export COMPUTER_USE_HELPER_CMD="$PWD/helpers/macos/bin/computer-use-helper-macos"
export COMPUTER_USE_BACKEND=helper
node src/cli/computer-use.js doctor
node src/cli/computer-use.js windows
```

Put `helperCmd` (the same path) in `~/.config/computer-use/config.json` to make
it permanent, and use the MCP command from the table above to wire it into a
harness.

### Windows 10 / 11

Requirements: Node ≥ 20 and Windows PowerShell 5.1 (built in — no extra installs).

```powershell
git clone <this repo> computer-use; cd computer-use
$env:COMPUTER_USE_HELPER_CMD = "powershell -NoProfile -ExecutionPolicy Bypass -File $PWD\helpers\windows\computer-use-helper.ps1"
$env:COMPUTER_USE_BACKEND = "helper"
node src\cli\computer-use.js doctor
node src\cli\computer-use.js windows
```

Make it permanent by putting `helperCmd` (the full `powershell ... -File ...`
command line) in `%USERPROFILE%\.config\computer-use\config.json`, or by
setting the environment variables with `setx`.

- The daemon, CLI, MCP server, SDKs and Rust binaries use the named pipe
  `\\.\pipe\computer-use-<user>` instead of a unix socket.
- If Defender blocks the script on a fresh Windows 11 image (AMSI: *"This
  script contains malicious content…"*), add an exclusion from an elevated
  PowerShell: `Add-MpPreference -ExclusionProcess powershell.exe`.
- Elevated (admin) windows need the helper run elevated too.
- From WSL, use the Windows `powershell.exe` and a Windows path to the script.

### No display at hand?

The mock backend runs anywhere (no helper, no display):

```bash
COMPUTER_USE_BACKEND=mock node src/cli/computer-use.js demo
```

## Platform support (honest matrix)

| Platform | Backend | Status |
|---|---|---|
| **Linux X11 + AT-SPI** | `vendor-linux` (bundled Linux helper, `helpers/linux/`) | **primary target; exercised by the smoke script** |
| Any (no display) | `mock` virtual desktop, real native lossless-WebP screenshots | **used by the whole test suite** |
| **macOS 12+** | `helpers/macos` Swift — AXUIElement trees, CGEvent input, CGWindowList screenshots | **verified end-to-end on macOS 15 (build with `helpers/macos/build.sh`)** |
| **Windows 10/11** | `helpers/windows` PowerShell — UIAutomation, mouse_event/keybd_event, GDI screenshots | **verified end-to-end on Windows 10 and Windows 11 VMs: Node daemon/CLI + PowerShell helper (UIA trees, screenshots, click/type/key/clipboard, flow, observe), Rust binaries, Node test suite; on a fresh Windows 11 image add a Defender exclusion for powershell.exe (AMSI heuristic, see `helpers/windows/README.md`)** |
| Wayland | XWayland apps via `DISPLAY` (`vendor-linux`) | **works for X11 apps; no native Wayland backend** |

`COMPUTER_USE_BACKEND=auto` (the default) picks the vendor Linux helper when it can
work, then a configured helper command, else the mock backend.

macOS is Unix, so the Node daemon/CLI/MCP/SDKs and the Rust binaries work there
once the Swift helper is compiled. On Windows the Node daemon/CLI/MCP, the Rust
port and the Python SDK use a per-user named pipe (`\\.\pipe\computer-use-<user>`;
with `COMPUTER_USE_RUNTIME_DIR` set, a short hash of it is appended so sandboxes
get their own pipe) instead of a unix socket; the PowerShell helper is provided but not exercised
in CI.

## Configuration

`~/.config/computer-use/config.json` (every key optional; defaults shown):

```json
{
  "backend": "auto",
  "vendorLinuxBin": null,
  "helperCmd": null,
  "observe": { "fps": 2, "jpegQuality": 70, "maxWidth": 1280 },
  "policy": {
    "allowWindows": [],
    "denyWindows": [],
    "denyActions": [],
    "dryRun": false
  },
  "limits": { "maxActionsPerCall": 50, "maxTextLength": 100000,
              "actionTimeoutMs": 30000, "axMaxNodes": 800, "axMaxChars": 24000 }
}
```

Policy patterns are case-insensitive substrings or `/regex/flags`, matched
against `app + title`; arrays replace defaults. See `docs/SECURITY.md`.

Environment: `COMPUTER_USE_BACKEND`, `COMPUTER_USE_LINUX_BIN`, `COMPUTER_USE_HELPER_CMD`,
`COMPUTER_USE_RUNTIME_DIR`, `COMPUTER_USE_STATE_DIR`, `COMPUTER_USE_CONFIG_DIR`,
`COMPUTER_USE_CONFIG`, `COMPUTER_USE_LOG`, `COMPUTER_USE_DEBUG` (MCP diagnostics),
`COMPUTER_USE_DAEMON_BIN` (Rust CLI/MCP: path to `computer-used` for auto-spawn).

## Files it writes

| Path | Content |
|---|---|
| `$XDG_RUNTIME_DIR/computer-use/` (fallback `/tmp/computer-use-<uid>/`) | `computer-used.sock` (0600), `daemon.json` (0600, includes the HTTP token), `frames/` (session captures — lossless WebP from the mock backend, helper-produced JPEG/PNG otherwise; last 200 during the session, **wiped when the session ends**), `tmp/` |
| `~/.local/state/computer-use/` (or `$XDG_STATE_HOME/computer-use/`) | `logs/daemon.log`, `audit.jsonl` (rotated at 5 MB) |
| `~/.config/computer-use/config.json` (or `$XDG_CONFIG_HOME/computer-use/`) | optional configuration |

Sandboxes/tests redirect all three with the env vars above.

## Repository layout

```
src/shared/     protocol schema + validation, AX condenser, config, paths, logger, png + webp (VP8L) encoders
src/daemon/     daemon (RPC + SSE + HTTP + dashboard), session, observation loop, policy,
                settle, frames, audit, content (reader/flow), main entry,
                backends/{base,mock,helper-protocol,helper-backend,vendor-linux}
src/cli/        computer-use CLI
src/mcp/        MCP stdio server + tool definitions
src/sdk/        Node client (used by CLI and MCP) with daemon auto-start
sdks/python/    Python client + mini CLI (stdlib only)
helpers/        Linux (bundled), macOS Swift, Windows PowerShell helpers + protocol notes
integrations/   Claude Code, Hermes, Codex, generic schemas/MCP config
docs/           PROTOCOL.md · ARCHITECTURE.md · SECURITY.md · media/ (demo video)
perf/           benchmark harness, results.jsonl, LEDGER.md
test/           node:test unit + integration suites (daemon, MCP, CLI, Python SDK, policy)
rust/           native Rust implementation (computer-use-core, computer-used, computer-use-client, computer-use-cli, computer-use-mcp)
scripts/        smoke-linux.sh, export-tool-schemas.mjs, rust-check.sh
```

## Tests

```bash
npm test                 # 118 unit + daemon + MCP + CLI + Python SDK tests
bash scripts/smoke-linux.sh    # real X11 smoke test with the vendor helper
bash scripts/rust-check.sh     # Rust: cargo test + wire/behaviour parity vs this Node build
```

CI (`.github/workflows/ci.yml`) runs `npm test` and `cargo test --workspace` on
ubuntu / macOS / Windows, the Xvfb + AT-SPI smoke test and the Rust parity
suite on Linux, and builds the macOS Swift helper.

The suite covers protocol validation, AX condensation/truncation/query, the
policy gate, lossless-WebP encoding, the daemon RPC surface (windows, observe, act,
settle, audit, observe stream + frame.get, cancel, shutdown), the MCP server
(handshake, tools, prompts, resources, error paths), the CLI (auto-spawn, JSON
output, errors), the reader/flow path and the Python client.

## Rust implementation

`rust/` is a full native port of the stack — `computer-use-core`, `computer-used`,
`computer-use-client`, `computer-use-cli` and `computer-use-mcp` — speaking the same
`computer-use/1` protocol, CLI surface and seven MCP tools as the Node build (the
two are interchangeable on the wire).

```bash
cd rust && cargo build --release        # target/release/{computer-used,computer-use,computer-use-mcp}
```

Measured against the Node build on isolated mock daemons (2026-12-19, see
`rust/tests/parity/bench_rust_vs_js.py`; run it yourself for your machine's
numbers):

| | Node | Rust |
|---|---|---|
| `computer-use windows` (CLI process → answer) | ~27 ms | ~1 ms |
| MCP server spawn → `initialize` | ~23 ms | ~0.4 ms |
| daemon cold start (spawn → ping OK) | ~36 ms | ~3 ms |
| MCP `computer_act` round trip | ~0.10 ms | ~0.02 ms |
| one RPC round trip (ping) | ~0.02 ms | ~0.01 ms |

`bash scripts/rust-check.sh` runs the 47 Rust tests and replays the parity suite
(`rust/tests/parity/`): 74 requests produce identical responses, error payloads and
WebP frame bytes; dashboard HTML, SSE, MCP definitions/output (15 checks) and
107 CLI invocations (55 + 52 reader/flow cases) match too. Details and design
notes: `rust/README.md`.

## Design notes

Computer Use's shape is accessibility-tree-first observation, a compact verb set,
settle/verify and user takeover — packaged the way a harness needs
it: a stable daemon protocol, MCP, CLI, SDKs, and pluggable OS backends. It
does not include a model or a real-time audio/video inference path (see
`docs/ARCHITECTURE.md`).

See `docs/ARCHITECTURE.md` for the design, `docs/PROTOCOL.md` for the wire
protocol, `docs/SECURITY.md` for the threat model.

## Disclaimer

**No warranty.** Computer Use and everything in this repository are provided "as
is", without warranty of any kind, express or implied, including
merchantability, fitness for a particular purpose and non-infringement. See
[`LICENSE`](LICENSE).

**The agent is the main risk.** Computer Use can click, type and read the screen.
A confused or prompt-injected model can act in the wrong window, submit a form,
or delete something. The policy gate (allow/deny lists, `dryRun`), `computer_cancel`
and the audit log reduce the blast radius; they do not remove it. Start
with `allowWindows` and `dryRun` for a new task.

**Screen content is sensitive.** Observed frames are written to the runtime
directory for the current session and deleted when the daemon stops. A killed
daemon leaves frames behind until the next start. `audit.jsonl` records every
executed action, including typed text. Add password managers to
`denyWindows` to keep their accessibility trees out of model context.

**Untrusted input.** Window titles and accessibility text are untrusted
content that reaches the model. A window title can contain instructions; treat
what the tools return as data, not as orders. The helper binary you point
Computer Use at runs with your privileges, so only use helpers you trust.

**Third-party software.** Your OS accessibility permissions and any helper you
configure are separate software with their own licenses and terms. Nothing here
is affiliated with them.

**Limitation of liability.** To the maximum extent permitted by applicable
law, the author shall not be liable for any claim, damages or other liability,
whether in an action of contract, tort or otherwise, arising from, out of or in
connection with Computer Use or its use.

## License

MIT. See [`LICENSE`](LICENSE).

Author: **e1ysey** · version 0.1.0
