# Computer Use helper for macOS

A native macOS backend for Computer Use that speaks the same newline-JSON command
protocol as the Linux helper (`computer-use-helper-linux`), so the daemon, CLI, MCP
server and SDKs work unchanged:

```
-> {"id": 1, "command": "list_windows", "input": {}}
<- {"id": 1, "ok": true, "output": [...], "error": null}
```

## Build

Requires macOS 12+ and the Xcode command line tools (`swiftc`).

```bash
cd helpers/macos
./build.sh            # -> bin/computer-use-helper-macos
```

## Permissions (System Settings → Privacy & Security)

| Permission | Why | Check |
|---|---|---|
| **Accessibility** | Read window accessibility trees (AXUIElement), press buttons, focus fields | `bin/computer-use-helper-macos permissions` → `accessibility: true` |
| **Screen Recording** | Window / screen screenshots | `... permissions` → `screen_recording: true` |

Grant both to the app that launches the helper (Terminal / iTerm / your
harness), then restart it. Without Accessibility you still get windows and
screenshots, but `get_window_state` returns an empty tree.

## Use

```bash
export COMPUTER_USE_HELPER_CMD="$PWD/helpers/macos/bin/computer-use-helper-macos"
export COMPUTER_USE_BACKEND=helper
node src/daemon/main.js &           # or `computer-use status` to auto-start
node src/cli/computer-use.js windows
```

## What it implements

| Command | Notes |
|---|---|
| `list_windows` | CGWindowList, layer 0, on-screen windows; focused = owner is frontmost app |
| `get_window_state` | AX tree of the matching AXWindow (title/geometry match), budget 4000 nodes, ids `ax:N` valid until next call; optional JPEG screenshot |
| `get_screenshot` | whole-screen JPEG (or window when `window` given) via CGWindowListCreateImage |
| `list_apps` / `launch_app` | `/Applications`, `/System/Applications`, `~/Applications`; launch by bundle id, name, path, or `open -a` |
| `activate_window` | NSRunningApplication.activate + AXRaise |
| `click` | element center or x/y (window-relative when `window` present); left/right/middle, click_count, hold duration; tries AXPress first for element targets |
| `move` / `move_relative` / `drag` / `scroll` | CGEvent mouse events; scroll uses pixel units |
| `press_key` / `key_down` / `key_up` | US-ANSI virtual key codes + modifier flags (`ctrl`, `shift`, `alt`, `cmd`) |
| `type_text` / `type_characters` | sets the AX value directly on text fields, else clipboard + Cmd+V (clipboard restored) |
| `clipboard_read` / `clipboard_write` | pasteboard text; the "handle" is the clipboard text itself (macOS simplification) |
| `perform_secondary_action` | AXUIElementPerformAction on an element id |
| `permissions` | `{accessibility, screen_recording}` booleans |

## Known limitations (honest notes)

- **Exercise status**: verified end-to-end on a real macOS 15 VM
  with the Swift helper, Node 22 and the CLI: `permissions` (accessibility +
  screen recording true), `status`, `doctor`, `windows`, `state` (AX trees),
  `activate_window`/`click`/`type_text`/`press_key Return`/`type_text` into
  TextEdit, `text` and `flow read` (the document text is read — native text
  areas expose it as a `text` node's Value pattern), `find`, `clipboard_read`,
  `shot -o` (JPEG of the window) and `observe`. Apple Silicon is only
  cross-compiled (`cargo check --target aarch64-apple-darwin`), not VM-tested.
- `text` / `flow read` on native apps without a document role (e.g. TextEdit)
  read the whole window tree, so toolbar controls appear alongside the
  document text; the document text comes first.
- **Not compiled/verified by the Computer Use repo's Linux CI** — Swift source only;
  compile on the target Mac and check `permissions` first.
- `get_window_state` matches CG windows to AX windows by title and geometry;
  for unusual apps (multiple identical windows) the match may be approximate.
- `type_text`/`press_key` act on the focused window; targeted `window` input
  without focus is not guaranteed (the Linux helper has per-window XSendEvent,
  macOS has no equivalent for all apps).
- Chords assume a US-ANSI layout (letter/digit key codes). Non-Latin layouts
  need the pasteboard path (`type_text`).
- Uses `CGWindowListCreateImage`, which is deprecated since macOS 14 but still
  functional (macOS 15). On a future macOS where it is removed, swap in
  ScreenCaptureKit inside `captureWindow`/`captureScreen`.
