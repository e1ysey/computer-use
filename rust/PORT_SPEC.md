# Computer Use Rust port — shared contract

`rust/` is a cargo workspace that re-implements the Computer Use runtime natively in Rust.
It must be wire-compatible with the JS implementation (`../src`, `../docs/PROTOCOL.md`):
same socket paths, same JSON-RPC methods/payloads, same helper protocol, same CLI surface,
same MCP tools.

```
rust/
  Cargo.toml            workspace (members below)
  computer-use-core/        lib: errors, protocol validation, ax condenser, image codecs
                        (webp VP8L + image meta), frames, settle, policy, audit, paths,
                        config, session state, backends (mock + helper)
  computer-used/            binary `computer-used` — local-socket (unix socket / named pipe) JSON-RPC daemon, loopback HTTP+SSE
                        dashboard, observation loop
  computer-use-client/      lib: local-socket JSON-RPC client (ComputerUseClient equivalent) +
                        ensure_daemon() (auto-spawn `computer-used`)
  computer-use-cli/         binary `computer-use` — CLI (port of src/cli/computer-use.js)
  computer-use-mcp/         binary `computer-use-mcp` — MCP stdio server (port of src/mcp/*)
```

Dependencies: `serde`, `serde_json`, `libc`, `regex` only (already in workspace deps).
No async runtime: std threads + blocking I/O.

## Runtime layout (same as JS `src/shared/paths.js`)

- runtime dir: `$COMPUTER_USE_RUNTIME_DIR` → `$XDG_RUNTIME_DIR/computer-use` → `/tmp/computer-use-<uid>`
  - `computer-used.sock` (unix socket, 0600; on Windows the endpoint is the named pipe
    `\\.\pipe\computer-use-<user>` — plus `-<8 hex>` FNV-1a of `COMPUTER_USE_RUNTIME_DIR`
    when that env var is set — instead of a socket file), `daemon.json` (0600: pid, socket, httpPort,
    httpToken, backend, native, display, startedAt), `frames/` (session-scoped screenshots),
    `tmp/` (helper temp files)
- state dir: `$COMPUTER_USE_STATE_DIR` → `$XDG_STATE_HOME/computer-use` → `~/.local/state/computer-use`
  - `logs/daemon.log`, `audit.jsonl`
- config dir: `$COMPUTER_USE_CONFIG_DIR` → `$XDG_CONFIG_HOME/computer-use` → `~/.config/computer-use`
  (config.json)

Other env: `COMPUTER_USE_BACKEND` (auto|mock|vendor-linux|helper; helper aliases:
`macos`, `windows`), `COMPUTER_USE_LINUX_BIN`, `COMPUTER_USE_HELPER_CMD`, `COMPUTER_USE_CONFIG`,
`COMPUTER_USE_LOG`, `COMPUTER_USE_DAEMON_BIN` (path to the `computer-used` binary for auto-spawn).

## Unix-socket JSON-RPC wire format (newline-delimited)

Request:  `{"jsonrpc":"2.0","id":N,"method":"<name>","params":{...}}\n`
Response: `{"jsonrpc":"2.0","id":N,"result":{...}}\n`
Error:    `{"jsonrpc":"2.0","id":N,"error":{"code":-32602,"message":"...","data":{"code":"invalid_params","message":"..."}}}`

Error codes (`data.code` values): parse_error, invalid_request, method_not_found,
invalid_params, internal_error, backend_unavailable, window_not_found, action_failed,
unsupported, policy_denied, cancelled, timeout, daemon_unavailable.
JSON-RPC codes: -32700, -32600, -32601, -32602, -32603, else -32000.

Methods (see `../src/daemon/server.js` `handleRpc`): system.hello, system.ping,
system.shutdown, backend.info, windows.list, window.state, page.read, page.find,
flow.run, screenshot, apps.list, apps.launch, act, observe.start, observe.stop,
observe.latest, frame.get, events.subscribe, input.cancel, status.set,
policy.get, audit.tail.

Notifications (no id) from daemon to subscribers (after `events.subscribe`):
`{"jsonrpc":"2.0","method":"event","params":{"type":"obs.frame", ...}}`.

`system.hello` result (must match JS):
`{name:"computer-used", version, protocol:"computer-use/1", pid, uptime_ms, backend:{id,native,...},
runtime_dir, state_dir, config_path, http_port, display, session:{status,statusLabel,seq,
lastFrame,observers,subscribers,observing}}`.

## Crates owned by the subagent (do not touch others)

- `computer-use-client` — API used by CLI/MCP:
  - `pub fn socket_path() -> std::path::PathBuf`
  - `pub struct Client` with:
    - `pub fn connect(socket_path: &std::path::Path) -> Result<Client, ClientError>`
    - `pub fn call(&mut self, method: &str, params: serde_json::Value) -> Result<serde_json::Value, ClientError>`
    - typed helpers mirroring `../src/sdk/client.mjs` (hello, ping, list_windows,
      window_state, screenshot, act, observe_start/stop/latest, frame_get,
      status_set, cancel, apps_list, apps_launch, policy_get, audit_tail, shutdown)
    - `pub fn close(&mut self)`
  - `pub fn ensure_daemon(socket: Option<&Path>, spawn_if_missing: bool, timeout_ms: u64) -> Result<Client, ClientError>`
    — try connect+hello, on failure spawn the daemon binary (`$COMPUTER_USE_DAEMON_BIN` →
    sibling `computer-used` next to the current executable → `computer-used` on PATH), detached,
    then retry until timeout.
  - `pub struct ClientError { pub code: String, pub rpc_code: i64, pub message: String, pub data: Option<serde_json::Value> }`
    — `Display` + `std::error::Error`.

- `computer-use-cli` — `computer-use` binary: port of `../src/cli/computer-use.js` command surface.
  Commands: `status` (default), `windows`/`ls`, `state <win>`/`observe-window`, `shot [win] [--out f]`/`screenshot`,
  `text <win>`/`read`, `find <text>`, `click-text <text>`/`clicktext`, `flow <json>|-`,
  `apps`, `launch <app>`, `click`, `move`, `type`, `key`, `scroll`, `drag`, `act <json>`,
  `observe [--fps N] [--seconds S]`, `status-set <state>`,
  `cancel`/`stop`, `audit [--n N]`, `doctor`, `daemon start|stop|status|logs`, `demo`,
  `--json`, `--help`, `--version`, `--socket P`, `--timeout MS`, `--no-spawn`.
  Output may be plain (no ANSI needed when not a TTY); `--json` must print raw JSON.

- `computer-use-mcp` — `computer-use-mcp` binary: port of `../src/mcp/main.js` + `../src/mcp/tools.js`.
  - stdio: one JSON-RPC message per line on stdin/stdout (no extra logging on stdout;
    debug to stderr only when `COMPUTER_USE_DEBUG` is set).
  - methods: initialize (protocolVersion negotiation: accept 2025-06-18 / 2025-03-26 /
    2024-11-05), notifications/initialized, ping, tools/list (7 tools: computer_windows, computer_flow,
    computer_observe, computer_act, computer_screenshot, computer_wait,
    computer_cancel — same names, titles, descriptions, inputSchema as tools.js),
    tools/call (same handlers and text output formats as tools.js), resources/list,
    resources/read (computer-use://windows etc. as in main.js), prompts/list, prompts/get
    (computer-use playbook text = COMPUTER_USE_PROMPT from tools.js).
  - tools/call replies: `{content:[{type:"text",text}|{type:"image",data,mimeType}], isError?}`;
    unknown tool → `{content:[{type:"text",text:"Unknown tool: <name>"}],isError:true}`;
    handler errors → `{content:[{type:"text",text:"Error[ (code)]: msg"}],isError:true}`.
  - The MCP process connects to the daemon lazily on the first tool call, reconnects once
    on connection failure, retries a failed read-only tool call once (same as main.js).

## Status: implemented and verified

All five crates are implemented. `scripts/rust-check.sh` builds the release
binaries, runs `cargo test --workspace` (47 tests) and replays the parity
suite in `tests/parity/` against the Node reference (identical responses, error
payloads, WebP frame bytes, dashboard HTML, MCP tool definitions + output and
CLI output). See `README.md` for the measured Node-vs-Rust numbers.

Deliberate differences (all cosmetic / documented):
- serde_json maps sort keys, so JSON object key order can differ; values and
  text formatting match.
- `normalize_window` truncates fractional geometry to whole pixels.
- `computer-use-mcp` keeps one daemon connection per process (same as JS).
