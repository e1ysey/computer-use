# Platform helpers

Computer Use's daemon is platform-neutral; all OS-specific work happens behind a
**backend** that speaks the "helper" protocol (newline-JSON on stdio):

```
-> {"id": 1, "command": "list_windows", "input": {}}
<- {"id": 1, "ok": true, "output": [...], "error": null}
```

| Platform | Backend | State |
|---|---|---|
| Linux (X11 + AT-SPI) | `vendor-linux` — wraps the bundled Linux helper (`helpers/linux/computer-use-helper-linux`) | **included binary, used by the smoke script** |
| Any platform | `mock` — deterministic virtual desktop with real lossless-WebP screenshots | **used by the whole unit/integration test-suite** |
| Linux (no vendor binary) | `mock` (auto fallback) | works anywhere |
| macOS 12+ | `helpers/macos` — Swift (AXUIElement, CGEvent, CGWindowListCreateImage) | source + build script; compile on a Mac |
| Windows 10/11 | `helpers/windows` — PowerShell 5.1 (UIAutomation, mouse_event/keybd_event, GDI) | source only |
| Anything else | implement the 20 helper commands in any language | protocol in `docs/PROTOCOL.md` |

## Selecting a backend

```
COMPUTER_USE_BACKEND = auto | mock | vendor-linux | helper   (helper aliases: macos, windows)
COMPUTER_USE_LINUX_BIN = /path/to/computer-use-helper-linux  (vendor-linux binary override)
COMPUTER_USE_HELPER_CMD = "cmd arg..." or []          (anything speaking the helper protocol)
```

`auto` tries, in order: vendor Linux helper (Linux + DISPLAY), configured
`helperCmd`, then `mock`.

## Writing a new helper

1. Read a line of JSON from stdin `{"id": <n>, "command": "<name>", "input": {...}}`.
2. Write one JSON line to stdout `{"id": <n>, "ok": true, "output": <any>}` or
   `{"id": <n>, "ok": false, "error": "<message>"}`.
3. Implement: `list_windows`, `get_window_state`, `get_screenshot`, `list_apps`,
   `launch_app`, `activate_window`, `click`, `move`, `move_relative`, `drag`,
   `scroll`, `press_key`, `key_down`, `key_up`, `type_text`, `type_characters`,
   `clipboard_read`, `clipboard_write`, `clipboard_release`,
   `perform_secondary_action`.
4. Output shapes are documented in `docs/PROTOCOL.md` → "Backend helper
   protocol". Look at `helpers/macos/Sources/.../Windows.swift` for a compact
   reference of every output shape.
