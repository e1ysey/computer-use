# computer-use — Hermes computer-use provider (local daemon, no-overlay)

A Hermes **computer-use backend plugin** that drives the local `computer-use`
project (`~/Projects/computer-use` by default) through its unix-socket JSON-RPC daemon
(protocol `computer-use/1`). It replaces the built-in `cua` (cua-driver) driver
for Hermes' `computer_use` tool.

## Enable

```yaml
# ~/.hermes/config.yaml
computer_use:
  backend: computer-use
```

(or `hermes tools` → Computer Use → "Computer Use (local daemon, no-overlay)").
No `plugins.enabled` entry is needed — the `computer_use.backend` key selects it.

## What it does

| Hermes `computer_use` action | computer-use daemon RPC |
|---|---|
| `capture(mode=som|vision|ax, app, window_id)` | `windows.list` + `window.state` (AT-SPI outline + inline JPEG/PNG); `vision` uses `screenshot` (skips the AT-SPI walk); `app='screen'` → full-desktop `screenshot` |
| `click` / `double_click` / `right_click` / `middle_click` | `act` → `click` (by `element_id` for element indices, or window-relative `x,y`) |
| `drag` | `act` → `drag` (coordinate path; element drag needs geometry, which the AX tree lacks) |
| `scroll` | `act` → `scroll` (`amount` wheel ticks → 120 px per tick) |
| `type` / `key` / `set_value` | `act` → `type_text` / `press_key` (Hermes combos mapped to keysym chords) / `type_text` on an editable `element_id` |
| `focus_app(raise_window)` | window selection (no focus change) + `activate_window` when raising |
| `list_windows` / `list_apps` | `windows.list` (grouped by app for `list_apps`) |

`delivery_mode="background"` (default) sends window-targeted actions
(`window_id`); `delivery_mode="foreground"` activates the window first and uses
desktop-wide input for coordinates/keys/typing.

**No overlay:** the daemon spawns the bundled Linux helper with
`CUS_LINUX_WINDOW_CURSOR=disabled` and the project has no annotation overlay —
nothing is drawn on the screen.

## Hardening details

- **Modifiers never stick**: `modifiers=[…]` are held with `key_down`/`key_up`
  around the action, and the `key_up` release batch always runs in a `finally`
  (even when the click/drag/scroll fails mid-batch). Foreground actions hold
  modifiers desktop-wide (no `window_id`); background actions hold them on the
  target window.
- **No double-executed input**: a dropped connection is retried once only for
  idempotent reads (`windows.list`, `window.state`, `screenshot`, `apps.list`);
  `act` is never retried, so a click/keystroke cannot run twice.
- **No zombie children**: the daemon is started with `node main.js --detach`
  (the short-lived launcher is reaped); the daemon itself is shared with the
  `computer-use` MCP server and left running on `stop()`.
- **App-alias safe**: `capture(app="X")` / `focus_app("X")` keep the caller's
  name as the sticky app, so `click(app="X")` passes Hermes' input-target guard
  even when the window's own app string differs (e.g. an `apps.list` id).
- **Mock-backend visibility**: if the daemon is on the virtual `mock` backend
  (no native helper / no DISPLAY) a warning is logged and capture notes say so.
- **Protocol check**: a non-`computer-use/1` daemon protocol logs a warning.

## Configuration

- `HERMES_COMPUTER_USE_DIR` — project root (default `~/Projects/computer-use`)
- `HERMES_COMPUTER_USE_NODE` — node binary used to start the daemon (default `node` on PATH)
- `COMPUTER_USE_RUNTIME_DIR` / `XDG_RUNTIME_DIR` — daemon socket location (same as the project's CLI/MCP)

## Check

```bash
hermes computer-use status     # -> Computer Use backend: computer-use ... available
hermes computer-use doctor     # provider doctor: project, node, helper, daemon, no-overlay
```

## Limitations (honest)

- Element **bounds** are unknown: the computer-use AX tree carries no geometry, so
  `UIElement.bounds` is `(0,0,0,0)` and Hermes clicks by element index (mapped to
  the daemon's `element_id` / AT-SPI action). Use `coordinate=` from the
  screenshot for pixel clicks. `drag` by element needs coordinates.
- **SOM badges** are not drawn on the screenshot (no bounds to place them).
- `set_value` works only on editable text elements (implemented as
  `type_text` on the element); other roles report `unsupported_action`.
- On many X11 desktops most apps expose only a `frame` node through AT-SPI, so
  captures often return 0 elements and the model drives by coordinates.
- POSIX unix socket only (Linux/macOS); the Windows named-pipe transport is not implemented here.
- The daemon's own `policy` config (`~/.config/computer-use/config.json`) still
  applies on top of Hermes' approval gate; a denial surfaces as `policy_denied`.
