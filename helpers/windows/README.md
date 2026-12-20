# Computer Use helper for Windows

A Windows backend for Computer Use written in PowerShell (5.1+, built-in
`UIAutomationClient` — no extra installs). It speaks the same newline-JSON
protocol as the Linux helper, so the daemon / CLI / MCP work
unchanged.

```
-> {"id": 1, "command": "list_windows", "input": {}}
<- {"id": 1, "ok": true, "output": [...], "error": null}
```

## Use

```powershell
$env:COMPUTER_USE_HELPER_CMD = "powershell -NoProfile -ExecutionPolicy Bypass -File C:\path\to\computer-use-helper.ps1"
$env:COMPUTER_USE_BACKEND = "helper"
node src\daemon\main.js
node src\cli\computer-use.js windows
```

(From WSL, use the Windows `powershell.exe` and a Windows path — the helper is a
Windows process.)

## What it implements

| Command | How |
|---|---|
| `list_windows` | `Get-Process` with a `MainWindowHandle` → `GetWindowRect` for geometry, focused = `GetForegroundWindow()` |
| `get_window_state` | `AutomationElement.FromHandle` → UIA control-view walk (budget 2000 nodes, depth 40), UIA `ControlType` names normalized to the shared role vocabulary, `ax:N` ids; optional JPEG of the window rect |
| `get_screenshot` | `Graphics.CopyFromScreen` → JPEG in `%TEMP%` |
| `list_apps` / `launch_app` | Start-Menu `.lnk` targets / `Start-Process` |
| `activate_window` | `ShowWindow(SW_RESTORE)` + `SetForegroundWindow` |
| `click` / `move` / `move_relative` / `drag` / `scroll` | `SetCursorPos` + `mouse_event` (left/right/middle, click_count, hold duration, wheel) |
| `press_key` / `key_down` / `key_up` | `keybd_event` + `VkKeyScan` (US layout); chords `ctrl+shift+a`, `Return`, `F5`, … |
| `type_text` / `type_characters` | `ValuePattern.SetValue` on the element when possible, else clipboard + Ctrl+V (clipboard restored) |
| `clipboard_read` / `clipboard_write` | `Get-Clipboard` / `Set-Clipboard` (+ Ctrl+V); the "handle" is the clipboard text itself |
| `perform_secondary_action` | Invoke / Toggle / Value patterns |

## Known limitations (honest notes)

- **Exercise status**: verified on real Windows 10 and Windows 11 VMs
  with Windows PowerShell 5.1 and Node 22:
  `node --test` passes on both (3 platform skips), and the daemon + CLI drive
  the helper end-to-end — `list_windows`, `get_window_state` (UIA tree,
  `ax_tree_source: "uia"`), `get_screenshot`, `activate_window`, `click`,
  `type_text`, `press_key` (letters, `Return`, `space`, `Tab`, `Backspace`,
  `ctrl+a`/`ctrl+c`), `clipboard_read`/`write`, `find`, `flow` (`read`),
  `observe` and `shot -o`.
  - Windows 10 classic Notepad exposes its document as a single `pane` whose
    name is the text (all actions verified against it).
  - Windows 11's new WinUI Notepad exposes a much richer UIA tree (document
    with `setValue`, tab strip, menubar, buttons — verified end-to-end on
    Windows 11: type_text/press_key/clipboard/text/flow read/find/shot all
    work). Its document text lives in the Value pattern, and `text`/`flow
    read` read it (the reader emits a document node's `value`). Its window
    content is composed by DWM — `CopyFromScreen` grabs whatever is on screen
    at the window rect, so bring the window to the foreground first
    (`activate_window`) before `shot`.
  - Defender's AMSI heuristic can false-positive on this script on a fresh
    Windows 11 image ("This script contains malicious content and has
    been blocked by your antivirus software"; the daemon then reports
    `helper unavailable: helper exited (code=1)` / "daemon did not come up").
    Fix: add a Defender exclusion for PowerShell, e.g. (elevated)
    `Add-MpPreference -ExclusionProcess powershell.exe` or
    `Set-MpPreference -DisableScriptScanning $true`.
  The helper also runs under Wine (PowerShell 7.4), but Wine's UIA providers
  are empty, so use a real Windows host for the AX path.
- **Daemon start-up wait**: the CLI/MCP/SDK/Rust client wait up to 20 s for a
  freshly spawned daemon. A Windows helper needs several seconds to answer its
  first `list_windows` (PowerShell start + UIA assemblies + process scan) and
  the daemon only opens its socket after the backend has initialised.
- **Daemon transport on Windows is a named pipe.** The Node daemon/CLI/MCP, the
  Rust port and the Python SDK use `\\.\pipe\computer-use-<user>` on Windows (unix
  socket path on POSIX; with `COMPUTER_USE_RUNTIME_DIR` set a short hash of it is
  appended so sandboxes get their own pipe). The helper protocol itself is
  platform-neutral.
- Elevated (admin) windows can't be inspected/automated from a non-elevated
  helper (UIPI). Run the helper elevated if you need those.
- UIA trees are slow on large apps (budget capped at 2000 nodes).
- `press_key` chords assume a US keyboard layout.
- `scroll` uses pixel deltas; some apps may apply system scroll settings.
- `get_screenshot` for a window captures the screen region (overlapping windows
  would be included); `PrintWindow` could be added later if needed.
