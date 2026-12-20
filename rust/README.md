# Computer Use — native Rust implementation

A complete, wire-compatible Rust port of the Computer Use stack: the daemon, the
CLI, the MCP server and the client SDK, plus the shared core (protocol
validation, accessibility-tree condenser, lossless-WebP encoder, frame store,
policy gate, audit log, settle logic, mock + helper backends).

It speaks the **same `computer-use/1` protocol** as the Node reference in `../src`:
same socket (unix socket on POSIX, per-user named pipe `\\.\pipe\computer-use-<user>`
on Windows — plus a hash of `COMPUTER_USE_RUNTIME_DIR` when set —), same JSON-RPC methods and payloads, same loopback HTTP/SSE
dashboard, same helper stdio protocol, same CLI surface and the same seven MCP
tools — so anything written against the Node build works unchanged with the
Rust binaries (and vice versa: you can run the Rust daemon under the Node CLI,
or the Node daemon under the Rust CLI).

Zero async runtime, zero third-party runtime dependencies beyond `serde` /
`serde_json` / `libc` / `regex`; std threads + blocking I/O only.

## Binaries

| Binary | Replaces | Size (release) | Cold start |
|---|---|---|---|
| `computer-used` | `node src/daemon/main.js` | ~2.9 MB | ~3 ms (was ~36 ms) |
| `computer-use` | `node src/cli/computer-use.js` | ~0.75 MB | ~1 ms per command (was ~26 ms) |
| `computer-use-mcp` | `node src/mcp/main.js` | ~0.7 MB | ~0.4 ms to `initialize` (was ~23 ms) |

`computer-use-client` is the library SDK that the CLI and MCP server are built on.

## Layout

```
rust/
  Cargo.toml            cargo workspace
  PORT_SPEC.md          shared contract (paths, wire format, CLI/MCP surface)
  computer-use-core/        lib: errors, protocol validation, ax condenser,
                        image meta + VP8L WebP encoder, frames, settle, policy,
                        audit, paths, config, backends (mock + helper/vendor-linux)
  computer-used/            binary: local-socket (unix socket / named pipe) JSON-RPC daemon, loopback HTTP/SSE
                        dashboard, observation loop, session state
  computer-use-client/      lib: local-socket JSON-RPC client + daemon auto-spawn
  computer-use-cli/         binary `computer-use` (port of src/cli/computer-use.js)
  computer-use-mcp/         binary `computer-use-mcp` (port of src/mcp/*)
  tests/parity/         python parity + smoke + benchmark scripts vs the Node build
```

## Build

```bash
cd rust
cargo build --release          # binaries in rust/target/release/
cargo test --workspace         # 47 unit + integration tests
```

## Verify parity with the Node reference

```bash
../scripts/rust-check.sh
```

runs the cargo tests, then (with the Node build present) replays an identical
script against both daemons and compares the normalised responses:

- `smoke_rust_daemon.py` — 56 checks: socket 0600, daemon.json, RPC surface,
  frames, WebP payloads, settle, policy, audit, events, SSE, HTTP, shutdown
  cleanup (socket + daemon.json removed, session frames deleted).
- `parity_rust_vs_js.py` — 74 requests: every response, error payload and the
  produced WebP frame bytes are identical to the Node daemon.
- `parity_http.py` — dashboard HTML, `/api/state`, SSE snapshot, `/status`,
  `/cancel`, 401/404 paths identical (22 checks).
- `parity_mcp.py` — `initialize`, instructions, all 7 tool definitions and the
  tool-call text/image output identical (15 checks).
- `parity_cli.py` — 55 CLI invocations: identical output after normalising
  volatile fields (paths, timings, hashes, seq, pid/port) and identical exit codes.
- `parity_flow.py` — 52 reader/flow CLI invocations (text, find, click-text, flow).
- `smoke_rust_vendor.py` — read-only smoke against the bundled Linux helper
  (`helpers/linux/computer-use-helper-linux`) on a live X11 display (needs
  `DISPLAY`, harmless actions only).

`bench_rust_vs_js.py` measures Rust vs Node on isolated mock daemons (measured
2026-12-19; run it yourself for your machine's numbers):

```
metric (ms)                             node      rust  speedup
rpc.ping p50                            0.02      0.01     1.9x
rpc.window.state(shot) p50              0.13      0.05     2.5x
rpc.act(click) p50                      0.05      0.06     0.9x
rpc.act(settle 150ms/60ms) p50        150.66    150.74     1.0x
cli.status p50                         26.42      1.29    20.4x
cli.windows p50                        26.56      0.97    27.3x
cli.state1001 p50                      26.25      0.95    27.5x
cli.act(click) p50                     27.43      0.70    39.1x
mcp.spawn→initialize p50               22.70      0.40    57.4x
mcp.computer_observe p50                0.16      0.05     3.1x
mcp.computer_act(click) p50             0.10      0.02     4.7x
daemon.cold_start p50                  35.7       2.7    13.3x
```

The per-RPC latency is at parity (both are a single round trip over a unix
socket); what changes is how much it costs to *start* the pieces, which is
where Node spent ~23–36 ms per CLI call, per MCP server spawn and per daemon
start.

## Design notes (why it is fast)

- **Accept + inline dispatch.** Each unix-socket connection is read on its own
  thread; requests that cannot block (ping, windows.list, window.state, short
  act batches, …) are handled inline on that thread and the response goes
  straight to the socket.
- **Worker pool for blocking work.** An `act` batch containing `wait`/`settle`
  or more than 8 actions is handed to a pool of parked worker threads, so
  `input.cancel` and other requests on the same connection are still serviced
  immediately (same semantics as the Node async handler). The cancel flag is
  reset at receipt of the batch, mirroring the synchronous part of `rpcAct`.
- **Mock backend memoisation** per `state.version` and straight-line pixel
  rasterisation; the VP8L encoder is a direct port of `src/shared/webp.js`
  (byte-identical output, verified by frame sha1 in the parity run).
- **Session-scoped frames.** Screenshots live in `runtime/frames/<seq>.{webp,jpg,png}`
  (0600), are written with `O_CLOEXEC` + mode 0600 in one syscall, and are
  cleared at daemon start and on shutdown.
- **Persistent audit handle** (append-mode fd) so each action costs one write.

## Compatibility notes

- JSON object key order differs where serde_json sorts keys (e.g. error
  objects, `webp` tool output). Values, structure and text output match.
- `normalize_window` truncates fractional geometry to whole pixels (the mock
  and the Linux helper both return integers).
- No overlay: like the Node build, the Rust daemon spawns the bundled Linux
  helper with `CUS_LINUX_WINDOW_CURSOR=disabled` and never draws on screen.
- macOS / Windows helpers are the existing Swift / PowerShell sources; the
  generic `helper` backend drives them exactly like the Node build.
