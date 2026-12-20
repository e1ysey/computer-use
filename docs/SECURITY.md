# Security notes

Computer Use can click, type and read the screen — that is its job. This page is
what you need to know to trust it in a given setup.

## Local surface

| Thing | Exposure |
|---|---|
| `computer-used.sock` | unix socket, mode 0600, inside a 0700 runtime dir (`$XDG_RUNTIME_DIR/computer-use`, fallback `/tmp/computer-use-<uid>`). Only your user can connect. |
| `daemon.json` | 0600; contains pid, socket path, HTTP port and **HTTP token**. Readable by your user only. |
| HTTP API | `127.0.0.1:<ephemeral port>`; every route requires the token, as `?token=` or an `Authorization: Bearer <token>` header (constant-time compare). Loopback only — not reachable from the LAN. |
| SSE stream | same token; events include frame metadata and status (never screenshots' bytes). |
| `frames/` | screenshots (lossless WebP / PNG / JPEG) of what the agent observed, 0600, last 200 kept during the session; **deleted when the daemon stops** (and stale ones at startup). |
| `audit.jsonl` | every executed action (type, params incl. typed text), 0600, rotated. |

## Policy gate

Config (`~/.config/computer-use/config.json`):

```json
{
  "policy": {
    "denyWindows": ["1password", "/bitwarden/i"],
    "allowWindows": ["firefox", "code"],
    "denyActions": ["launch_app"],
    "dryRun": false
  }
}
```

- Patterns match `app + " " + title`, case-insensitive substring or `/regex/flags`.
- The target window is resolved before the gate — the backend's window cache
  first, then a window-list refresh — so a window that appeared after the last
  listing is still checked.
- `denyWindows`: any window-targeted action on a matching window → `policy_denied`.
- `allowWindows`: if non-empty, window-targeted actions must match one.
- `denyActions`: action types refused outright.
- Desktop-wide actions (no `window_id`) are only affected by `denyActions`.
- `dryRun: true`: actions are validated and audited without being executed.
  `act` results carry `output.dry_run` (except `wait` and `settle`, which still
  run); `flow.run` acting steps skip the backend action but return their normal
  step output without a `dry_run` field.

The gate is evaluated inside the daemon before each action, so it applies to
every harness (MCP, CLI, SDK, HTTP).

## Threat model / advice

- **The agent is the main risk.** A confused or prompt-injected model can type
  into the wrong window. Mitigations: start with `allowWindows` + `dryRun` for a
  new task; call `computer_cancel` to abort the running batch; read
  `audit.jsonl`.
- **Same-user processes can drive Computer Use.** The socket is user-only; any
  program running as you could connect. That is equivalent to being able to
  click yourself; there is no privilege boundary. Don't run the daemon as root.
- **Screen content is sensitive.** `frames/` keeps the last 200 screenshots in
  your runtime dir (tmpfs usually) **only for the current session**: the daemon
  wipes `frames/` when it stops and clears stale frames at startup. A killed
  daemon leaves frames behind until the next start (or delete `frames/`).
  Password managers: add them to `denyWindows` to keep their AX trees out of
  model context. The audit log records typed text.
- **No overlay.** Computer Use draws nothing on the desktop: there is no
  annotation layer, and the Linux helper is spawned with
  `CUS_LINUX_WINDOW_CURSOR=disabled` so it never maps a fake-cursor window.
- **The helper is trusted code.** Backends spawn a binary
  (`helpers/linux/computer-use-helper-linux` or your `COMPUTER_USE_HELPER_CMD`) with
  your privileges. Only point it at helpers you trust.
- **MCP server** speaks stdio to your harness; it does not listen on the
  network. Tool outputs (AX text, window titles) are untrusted content — the
  usual prompt-injection caveats apply: a window title could contain
  instructions. The `computer-use` prompt already tells the model to verify.

## Hardening checklist

1. `policy.allowWindows` for the task at hand; `dryRun` first.
2. `denyWindows: ["1password", "keepass", "keychain"]` for password managers.
3. Run the harness with the least privilege it needs (it can already run shell
   commands in most setups, so this is about the desktop surface).
4. `COMPUTER_USE_RUNTIME_DIR` on tmpfs (default `$XDG_RUNTIME_DIR`) — frames vanish on reboot.
5. `chmod 700` your runtime dir if you override it somewhere shared
   (`Computer Use` creates dirs 0700 itself).
6. Review `~/.local/state/computer-use/audit.jsonl` after unattended runs.
