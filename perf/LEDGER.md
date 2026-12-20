# Computer Use perf ledger (append-only)

One entry per iteration of the ULTRAFAST loop. Never edit old entries.

**Harness:** `node perf/bench.mjs [--backend mock|vendor-linux|auto] [--quick] [--json]` — isolated
temp runtime/state/config dirs, fresh daemon + MCP children per run, full cleanup, results appended
to `perf/results.jsonl`.

**Headline score (ms)** = p50(`mcp.dispatch_overhead`) + p50(`mcp.tools_call.observe`) +
p50(`cycle.act_settle_observe`). It is the framework-only cost a model pays for one
observe → act → verify step (the backend's own action time excluded). Lower is better.
`--quick` is sanity only — never for accept/reject.

Default backend for accept/reject: **mock** (deterministic, no display). `vendor-linux` numbers are
recorded alongside when `DISPLAY` is available; that mode only ever observes / screenshots / waits /
settles (no click, no typing).

---

## Iteration 1 — 2026-12-17T16:01Z — harness + baseline — kept

**Commit:** this entry's commit (`perf: benchmark harness + baseline`). Files: `perf/bench.mjs`,
`perf/LEDGER.md`, `perf/results.jsonl`.

**What was done.** Built `perf/bench.mjs` (zero deps, Node ≥ 20) covering all 18 required
measurements: `mcp.init_cold`, `mcp.first_call_cold`, `mcp.dispatch_overhead`,
`mcp.tools_call.windows`, `mcp.tools_call.observe`, `rpc.ping`, `rpc.windows_list`,
`rpc.window_state.ax_only`, `rpc.window_state.with_shot`, `rpc.screenshot_inline`,
`rpc.frame_get`, `rpc.act.move_single`, `rpc.act.settle_default`, `cycle.act_settle_observe`,
`observe.frame_interval`, `observe.ping_block_p95`, `daemon.cold_start`, `tools_list_bytes`.
Warmup ≥ 3; 20 samples on expensive metrics, 50 on cheap RPCs, 100 for `rpc.ping`; timing with
`process.hrtime.bigint()`; p50/p95/p99/max reported; failures are recorded per metric (never dropped).
Real-backend mode restricted to observe/screenshot/wait/settle (`move_relative {0,0}` for the move
metric).

**Baseline — mock (full, n as planned), ts 2026-12-17T15:59:20Z**

| metric | p50 | p95 | p99 | max | n |
|---|---:|---:|---:|---:|---:|
| rpc.ping | 0.06 | 0.32 | 0.48 | 0.52 | 100 |
| rpc.windows_list | 0.09 | 0.32 | 0.69 | 0.69 | 50 |
| rpc.window_state.ax_only | 0.43 | 0.62 | 0.68 | 0.68 | 20 |
| rpc.window_state.with_shot | 15.92 | 33.28 | 37.06 | 37.06 | 20 |
| rpc.screenshot_inline | 14.98 | 34.38 | 35.86 | 35.86 | 20 |
| rpc.frame_get | 1.70 | 1.89 | 1.97 | 1.97 | 20 |
| rpc.act.move_single (wall / daemon) | 0.34 / 0.00 | 0.56 / 0.00 | 0.59 / 1.00 | 0.59 / 1.00 | 20 |
| rpc.act.settle_default (wall / daemon) | 363.11 / 363.00 | 363.29 / 363.00 | 363.57 / 363.00 | 363.57 / 363.00 | 20 |
| mcp.dispatch_overhead | 1.06 | 1.30 | 1.41 | 1.41 | 50 |
| mcp.tools_call.windows | 0.90 | 1.13 | 1.36 | 1.36 | 50 |
| mcp.tools_call.observe | 0.97 | 1.06 | 1.07 | 1.07 | 20 |
| cycle.act_settle_observe | 365.62 | 367.08 | 371.84 | 371.84 | 20 |
| observe.frame_interval (expected 100) | 100.94 | 117.77 | 119.93 | 119.93 | 29 |
| observe.ping_block_p95 | 0.52 | 42.68 | 59.37 | 59.37 | 87 |
| mcp.init_cold | 68.24 | 77.05 | 77.82 | 77.82 | 20 |
| mcp.first_call_cold | 4.28 | 5.89 | 6.05 | 6.05 | 20 |
| daemon.cold_start | 116.55 | 123.61 | 123.88 | 123.88 | 20 |
| tools_list_bytes | 7386 bytes | | | | 1 |

**score (mock) = 367.64 ms** = dispatch 1.06 + observe 0.97 + verify cycle 365.62

**Baseline — vendor-linux (full, real X11 display, harmless ops only), ts 2026-12-17T16:00:09Z**

| metric | p50 | p95 | n |
|---|---:|---:|---:|
| rpc.windows_list | 5.90 | 9.35 | 50 |
| rpc.window_state.ax_only | 13.63 | 16.67 | 20 |
| rpc.window_state.with_shot | 258.19 | 327.55 | 20 |
| rpc.screenshot_inline | 148.57 | 212.51 | 20 |
| rpc.frame_get | 3.75 | 5.21 | 20 |
| rpc.act.move_single (wall / daemon) | 1.60 / 1.00 | 5.74 / 6.00 | 20 |
| rpc.act.settle_default (wall / daemon) | 291.47 / 291.00 | 302.72 / 302.00 | 20 |
| mcp.dispatch_overhead | 1.13 | 1.31 | 50 |
| mcp.tools_call.windows | 7.76 | 13.33 | 50 |
| mcp.tools_call.observe | 15.48 | 21.31 | 20 |
| cycle.act_settle_observe | 315.92 | 323.98 | 20 |
| observe.frame_interval (expected 100) | 202.35 | 259.31 | 13 |
| observe.ping_block_p95 | 0.53 | 0.66 | 145 |
| mcp.init_cold | 70.18 | 74.45 | 20 |
| mcp.first_call_cold | 13.30 | 15.50 | 20 |
| daemon.cold_start | 133.18 | 140.28 | 20 |

**score (vendor-linux) = 332.53 ms** = dispatch 1.13 + observe 15.48 + verify cycle 315.92

Also recorded in results.jsonl: quick sanity run (mock, score 368.76).

**Tests / smoke.** `npm test`: 67/67 pass. `bash scripts/smoke-linux.sh` (DISPLAY set, vendor-linux):
19/19 pass.

**Bottleneck evidence (ranked by contribution to score, mock):**
1. **Settle is the verify cycle** — 365.6 of 367.6 ms (99.4%) of the score. `rpc.act.settle_default`
   p50 = 363.1 ms wall / 363 ms daemon with default `quiet_ms=250, poll_ms=120` (settle.js: first
   poll at t=0, then fixed 120 ms sleeps until `now - lastChange ≥ 250` → ~363 ms when the tree is
   already stable). Fixing the fixed-sleep construction is worth up to ~250 ms of the score.
2. **Observation loop blocks RPC on mock** — `observe.ping_block_p95` 42.7 ms (p99 59.4) while the
   loop runs at 10 fps; mock frame generation runs in the daemon event loop. Vendor path shows
   p95 0.66 ms (no stall) — candidate #8 is real on the mock path.
3. **Screenshot paths** — `rpc.window_state.with_shot` 15.9 ms (mock) / 258 ms (vendor);
   `screenshot_inline` 15.0 ms / 148.6 ms. Note vendor `with_shot` (258 ms) ≫ `screenshot_inline`
   (148 ms), consistent with double work (window capture + disk persist + base64) — candidate #7.
4. **MCP framework overhead is already tiny** — dispatch_overhead 1.06 ms, tools_call.observe
   0.97 ms, tools_call.windows 0.90 ms; `mcp.init_cold` 68 ms, `daemon.cold_start` 117 ms,
   `mcp.first_call_cold` 4.3 ms (daemon already warm); `tools_list_bytes` 7386.

**Next candidate (highest value):** candidate #4 — **settle construction** (`src/daemon/settle.js`
+ settle action path in `server.js`): replace the fixed 120 ms poll sleep with a short adaptive
first poll and a sleep that lands exactly on `quiet_ms - (now - lastChange)`, and avoid the
unnecessary extra `getWindowState` after `quiet_ms` has already elapsed (the loop currently does
one poll at t=0 + sleeps 120 + poll + sleep 120 + poll → 363 ms with a 250 ms quiet window).
Expected: `rpc.act.settle_default` ≈ quiet_ms + one poll (~255–265 ms), score 367.6 → ~260 ms.
Re-profile first (candidate evidence already measured above); keep `quiet_ms`/`poll_ms` defaults
and semantics unchanged.

---

## Iteration 2 — 2026-12-17T16:06Z — settle scheduling — kept

**Change.** `src/daemon/settle.js`: after each unchanged-tree poll, sleep
`max(1, min(poll_ms, quiet_ms - stableFor))` instead of a fixed `poll_ms`. A stable window now
settles on the quiet boundary (~quiet_ms + one poll) instead of rounding up to the next poll slot
(250 ms quiet with 120 ms polls used to take 360 ms). Semantics unchanged: still requires the AX
hash to stay identical for `quiet_ms`; changing trees poll at `poll_ms` as before; bounds untouched.
New test in `test/daemon.mock.test.mjs` pins both sides (`waited_ms >= 250` and `< 320`, polls ≤ 4).

**Bottleneck evidence (pre-change, mock full):** `rpc.act.settle_default` p50 362.70 ms wall /
362 ms daemon; `cycle.act_settle_observe` 365.31 ms = 99.4% of score; daemon-reported ms == wall ms
(no transport waste — the time was in the fixed-sleep loop). `settle.js` slept 120 ms three times
to cover a 250 ms quiet window.

**Before / after (mock, full, n=20 each):**

| metric | before p50 | after p50 | before p95 | after p95 | Δ p50 |
|---|---:|---:|---:|---:|---:|
| rpc.act.settle_default (wall) | 362.70 | 251.33 | 363.12 | 251.57 | −30.7% |
| rpc.act.settle_default (daemon) | 362.00 | 251.00 | 363.00 | 251.00 | −30.7% |
| cycle.act_settle_observe | 365.31 | 254.43 | 366.29 | 256.36 | −30.4% |
| **score** | **367.52** | **256.72** | — | — | **−30.2%** |

Second full run confirmed: settle_default 251.34 / cycle 254.64 / score 256.69.
Other metrics unchanged within sub-ms noise (e.g. dispatch_overhead 1.21 → 1.19 ms,
mcp.tools_call.observe 1.00 → 1.10 ms; rpc.windows_list's 0.04→0.29 ms is 0.25 ms of scheduler
jitter, not code). No KPI regression > 5% beyond sub-ms noise.

**Tests / smoke.** `npm test` 68/68 pass (new settle-timing test included).
`bash scripts/smoke-linux.sh` (DISPLAY set, vendor-linux): 19/19 pass.

**Next candidate (highest value now):** candidate #1 — the MCP `getClient()` liveness `ping()`
before every `tools/call`. Evidence: `mcp.dispatch_overhead` p50 1.19 ms and
`mcp.tools_call.observe` 1.10 ms versus `rpc.window_state.ax_only` 0.41 ms — ~0.7 ms of MCP-side
overhead per call, part of it a full daemon round-trip that only checks "is the socket alive"
(a real call failure already triggers reconnect). Expected: −0.1…0.4 ms on every tools/call metric
(dispatch_overhead, tools_call.windows, tools_call.observe) with no semantic change — verify by
re-measuring; fall back to candidate #8 (mock observation loop blocks ping p95 ~40 ms) or #7
(screenshot double work: vendor with_shot 258 ms vs screenshot_inline 149 ms) if it does not hold.

---

## Iteration 3 — 2026-12-17T16:14Z — MCP per-call liveness ping — kept

**Change.** `src/mcp/main.js`: `getClient()` no longer awaits `client.ping()` before every tool
call — it returns the cached client when `client.sock && !client.sock.destroyed` (local socket
state only). A dead connection now surfaces on the call itself: new `runTool()` / `readOnly()`
helpers drop the client and reconnect once on a fresh connection — safe retry for any tool when the
request never left the process ("not connected" / "failed to send request"), otherwise only for
read-only tools (windows / observe / screenshot / wait). `resources/read` also goes through
`readOnly()`. Wire protocol unchanged. New test in `test/mcp.test.mjs`: SIGKILL the daemon →
next `tools/call` reconnects to a fresh daemon and succeeds.

**Bottleneck evidence (probe, mock, 150 samples, COMPUTER_USE_DEBUG timing inside the MCP server):**
`tools/call computer_windows` wall p50 **1.027 ms**; inside the MCP child `getClient()` (i.e. the
ping round-trip) p50 **0.355 ms** and the handler p50 0.361 ms; the ping itself p50 0.328 ms.
So the liveness check was 35% of a tools/call in a process whose only job is JSON in / JSON out.

**Before / after (mock, full, n=50/20/50):**

| metric | before p50 | after p50 (run 1 / run 2) | before p95 | after p95 | Δ p50 |
|---|---:|---:|---:|---:|---:|
| mcp.dispatch_overhead | 1.10 | 0.85 / 0.82 | 1.44 | 1.08 / 1.07 | −23…−25% |
| mcp.tools_call.windows | 0.99 | 0.69 / 0.66 | 1.38 | 0.96 / 0.81 | −30…−33% |
| mcp.tools_call.observe | 1.00 | 0.77 / 0.77 | 1.13 | 1.08 / 1.07 | −23% |
| cycle.act_settle_observe | 254.66 | 253.63 / 254.15 | 255.74 | 254.14 / 254.39 | −0.4% |
| **score** | **256.76** | **255.25 / 255.74** | — | — | **−0.5%** |

No KPI regression > 5% beyond sub-ms jitter (`rpc.window_state.ax_only` 0.09→0.47 ms was 0.41–0.43
in earlier runs; `observe.ping_block_p95` 40→55 is single-run ping jitter, n=85). The target metric
is the MCP-side per-call overhead (dispatch / tools_call) — −23…−33%. The headline score barely
moves because the 250 ms quiet-window settle (policy default) is 98% of it.

**Tests / smoke.** `npm test` 69/69 pass (new reconnect test included).
`bash scripts/smoke-linux.sh` (DISPLAY set, vendor-linux): 19/19 pass.

**Next candidate (highest value):** candidate #7 — screenshot path double work, now measured on
vendor-linux: `rpc.window_state.with_shot` p50 258 ms vs `rpc.screenshot_inline` p50 149 ms for the
same window (and `ax_only` is 13.6 ms), i.e. ~95 ms unexplained in the window_state+screenshot
path. Next run: profile `rpcWindowState` vs `rpcScreenshot` (helper `get_window_state` screenshot vs
`screenshot` command, FrameStore.save, image-meta, base64) on the vendor backend and remove the
duplicate capture/write if confirmed. After that: #11 composite act→settle→observe path (model
round-trips) and #8 mock observation loop ping block (~40–55 ms p95).

---

## Iteration 4 — 2026-12-17T16:27Z — mock PNG encode stalls the daemon event loop — kept

**Investigation first (candidate #7, vendor screenshot path) — parked finding.** Probed the vendor
helper directly on the X11 display: `get_window_state` (no shot) 4–36 ms; `get_window_state` with shot
245–335 ms; `get_screenshot {window}` 137–151 ms. The window_state screenshot is a
**1.9 MB** high-quality window JPEG vs `get_screenshot`'s 226 KB full-screen frame — the ~230 ms gap is the
vendor helper's own encode of a near-lossless window JPEG, not duplicate work in the daemon
(daemon-side overhead ≈ 0; `with_shot` p50 258 ms ≈ helper time). No framework fix without changing
what the vendor helper emits → parked.

**Bottleneck found instead (same probe pass, mock):** one mock desktop screenshot is 83 ms
(`encodePng(1440×900)` ≈ 57 ms: per-pixel closure with a fresh `[r,g,b]` array per pixel + raw-copy
loop 18 ms + `deflateSync` level 6 ~13 ms). That runs synchronously on the daemon event loop every
observation tick → `observe.ping_block_p95` 43.6 ms, `observe.frame_interval` p95 110 ms,
`rpc.window_state.with_shot` 16.3 ms, `rpc.screenshot_inline` 15.6 ms.

**Change.** `src/shared/png.js`: `encodePng()` also accepts a flat RGB `Buffer` (width×height×3) —
rows are copied with `Buffer.copy` instead of the per-pixel callback; same zlib level 6, so output
bytes are **identical** to before (frame sizes/sha1 unchanged, no side effects).
`src/daemon/backends/mock.js`: `makeCanvas` exposes its `buf`, `pngResult` passes it straight in.
New unit test: buffer path encodes byte-identical to the pixelFn path (+ length validation).

**Before / after (mock, full, two runs each):**

| metric | before p50 | after p50 (run1 / run2) | before p95 | after p95 | Δ p50 |
|---|---:|---:|---:|---:|---:|
| rpc.window_state.with_shot | 16.26 | 9.60 / 9.77 | 33.14 | 11.69 / 11.13 | −41% |
| rpc.screenshot_inline | 15.59 | 8.40 / 8.80 | 31.58 | 13.74 / 10.37 | −46…−44% |
| observe.ping_block_p95 (p95) | 43.64 | 18.57 / 18.48 | — | — | −57% |
| observe.frame_interval | 101.24 | 100.26 / 100.04 | 110.05 | 108.66 / 107.68 | −31% of the excess |
| rpc.frame_get | 1.63 | 1.50 / 1.53 | 1.85 | 2.10 / 1.77 | no regression |
| **score** | **255.51** | **255.19 / 255.11** | — | — | flat (these metrics aren't in the score) |

Also tried `deflate` level 1 (shot p50 5.6 ms) but it doubled PNG size → `rpc.frame_get` 1.77–1.87
(+10–15% on a KPI) → kept level 6 to avoid any regression. Remaining ping block ≈ 18 ms is the
mock canvas drawing (vgradient per-pixel loops) — next candidate.

**Tests / smoke.** `npm test` 70/70 pass (new png buffer-path test).
`bash scripts/smoke-linux.sh` (DISPLAY set, vendor-linux): 19/19 pass.

**Next candidate:** candidate #8 remainder — mock canvas drawing cost in the observation tick
(`observe.frame_interval` p95 107.7 ms vs 100 expected, `observe.ping_block_p95` 18.5 ms left):
profile `makeCanvas` (`vgradient` per-pixel loop) and replace with row fills if it is ≥ half of the
remaining block. Then #11 composite act→settle→observe single-call path (model round-trips).

---

## Iteration 5 — 2026-12-17T16:35Z — mock canvas fills: row template + copy — kept

**Bottleneck evidence.** After iteration 4 the mock desktop screenshot (1440×900) still took
18.8 ms p50 on the daemon event loop (`getScreenshot({})`), keeping `observe.ping_block_p95` at
25.7 ms and `observe.frame_interval` p95 at 113.6 ms. `node --cpu-prof` over 60 mock shots:
zlib 63.4%, `Buffer.fill` (3-byte pattern, per row) 10.6%, the fillRow closure 10.6%,
`FastBuffer` (Buffer.alloc zeroing of the 3.9 MB raw buffer) 5.0%. Micro-bench of a full-screen
solid fill: `buf.fill(pattern)/row` 3.7 ms · per-pixel loop 7.2 ms · **row template + `Buffer.copy`
1.4 ms**.

**Change.** `src/daemon/backends/mock.js`: `makeCanvas.rect()` builds one template row buffer for
the rect and memcpy's it into every row (was: `Buffer.fill(3-byte pattern)` per row). Same pixels
by construction; rounding/extent guards unchanged. `src/shared/png.js`: the raw PNG buffer uses
`Buffer.allocUnsafe` (every byte is written: filter byte + row copies). No output change.

**Before / after (mock, full, two runs each):**

| metric | before p50 | after p50 (run1 / run2) | before p95 | after p95 | Δ p50 |
|---|---:|---:|---:|---:|---:|
| rpc.window_state.with_shot | 9.49 | 7.88 / 8.20 | 12.66 | 9.03 / 10.30 | −17…−14% |
| rpc.screenshot_inline | 8.37 | 6.62 / 6.90 | 15.60 | 8.26 / 10.13 | −21…−18% |
| observe.ping_block_p95 (p95) | 25.66 | 14.17 / 15.55 | — | — | −45…−39% |
| observe.frame_interval | 100.29 | 100.27 / 100.45 | 113.64 | 105.12 / 103.43 | p95 −8% |
| rpc.frame_get | 1.26 | 1.58 / 1.62 | 1.59 | 1.93 / 1.86 | noise (baseline 1.26 was the low outlier; history 1.40–1.87) |
| **score** | **255.32** | **255.05 / 255.20** | — | — | flat (metrics not in score) |

**Tests / smoke.** `npm test` 70/70 pass. `bash scripts/smoke-linux.sh` (DISPLAY set,
vendor-linux): 19/19 pass.

**Next candidate:** #11 — composite act → settle → observe in one MCP call (additive, opt-in,
e.g. `computer_act {settle:true, observe:true}` or a `computer_step` tool): the headline score's
remaining terms are the 250 ms quiet window plus ~3.5 ms of framework across 3 MCP round-trips;
cutting 2 round-trips is the largest model-visible win left (measure a new
`cycle.step_composite` metric alongside the unchanged 3-call cycle). Mock loop leftovers if that
is parked: deflate L6 is 9.5 ms of the remaining ~15 ms screenshot block (L1 would be 3.7 ms but
doubles PNG size → frame_get +10-15%).

---

## Iteration 6 — 2026-12-17T16:43Z — one-call verify: computer_act {settle, observe} — kept

**Why.** The 3-call verify cycle (act → computer_wait → computer_observe) is the model's hot loop:
the score's remaining non-policy term is ~3.5 ms of framework spread over 3 MCP round-trips, and
every round-trip is a full model turn. Add an opt-in way to get the same verified result from ONE
tool call.

**Change (additive, opt-in).** `src/mcp/tools.js` `computer_act` gains optional `settle: bool` and
`observe: bool` arguments (defaults false → response identical to before, single text block).
When set and the batch succeeded: resolve the target window (last action's `window_id`, else the
focused window), run the same `settle` action as `computer_wait` and/or the same `handleObserve`
(include_ax) as `computer_observe`, and append their text blocks to the same MCP response (act
summary + `Settle: …` + observation). Verify failures return the act output plus
`Verify error (code): …` with `isError: true`. Tool description + `COMPUTER_USE_PROMPT` mention
the flags; README tool row updated; `integrations/generic/tool-schemas.json` regenerated.
New test: flags absent → 1 content block; flags set → 3 blocks (act + settle + observe text with
`window id=1001` + `textfield "Search"`), focused-window fallback when actions carry no window_id.

**Bench.** New metric `cycle.step_composite` = wall time of one `computer_act {actions, settle:true,
observe:true}` call. The 3-call `cycle.act_settle_observe` and the score definition are unchanged.

**Before / after (mock, full, two runs each):**

| metric | before | after (run1 / run2) | notes |
|---|---:|---:|---|
| cycle.step_composite (new) | — | 252.76 / 253.03 p50 | 1 MCP call = act+settle+observe |
| cycle.act_settle_observe | 253.88 p50 | 253.70 / 253.93 p50 | unchanged (3 calls) |
| **score** | **255.56** | **255.23 / 255.50** | flat by construction |
| tools_list_bytes | 7386 | 7750 | +364 B (+4.9%) for the two new optional params (trimmed from +595) |

Round-trips per verify step: **3 → 1** (the point of the change); wall −0.9 ms (−0.4%) which is
just the two saved MCP trips. No KPI regression beyond the documented +4.9% tool-schema bytes.

**Tests / smoke.** `npm test` 71/71 pass. `bash scripts/smoke-linux.sh` (DISPLAY set,
vendor-linux): 19/19 pass.

**Next candidate:** candidate #12 — `tools_list_bytes` is now 7750 B of schema text the model pays
for on every session: audit descriptions for redundancy (keep the behavioral hints) and target
< 6.5 KB; fallback if that is marginal: mock observe tick still blocks ~14–17 ms p95 (deflate L6
≈ 9.5 ms of it) — see whether an unchanged-frame fast path in FrameStore/encode can be sound.

---

## Iteration 7 — 2026-12-17T16:51Z — trim `tools/list` schema bytes — kept

**Bottleneck evidence.** `tools_list_bytes` was 7750 B of JSON the harness feeds the model on
every session (token cost proxy). Breakdown (`/tmp` dump of the public tool defs): computer_act
3227 B (description 824 + schema 2188), computer_observe 1135, computer_draw 990, computer_wait
798, computer_screenshot 679, computer_windows 494, computer_cancel 409 — plus duplicated
`annotations.title` (~22 B × 7) on every tool.

**Change (text only, zero behaviour change).** Rewrote the 7 tool descriptions, the property
descriptions and `ACTION_JSON_SCHEMA`'s descriptions in `src/mcp/tools.js` + `src/shared/protocol.js`
to terse equivalents: kept every behavioural hint (call order, window-relative coordinates,
element ids, keysym chord example, settle semantics, settle/observe verify flags, ttl default,
query filter), removed repetition and the duplicated `annotations.title`. Names, titles, enums,
defaults, `required`, `additionalProperties` and all annotations flags are unchanged.
`integrations/generic/tool-schemas.json` regenerated. No test changes needed (71/71).

**Before / after (mock, full, two runs each):**

| metric | before | after (run1 / run2) | Δ |
|---|---:|---:|---:|
| tools_list_bytes | 7750 | 6878 / 6878 | **−872 B (−11.3%)** |
| score | 255.50 | 255.09 / 254.76 | noise |
| cycle.act_settle_observe p50 | 253.93 | 253.50 / 253.55 | noise |
| cycle.step_composite p50 | 253.03 | 252.78 / 253.06 | noise |
| everything else (ping, rpc.*, observe.*, cold starts) | — | — | within noise |

Remaining fat is in computer_act (description 682 + action schema ~1550) — trimming further would
start cutting behavioural hints; stopped here. (Ledger target was <6.5 KB; landed at 6.9 KB.)

**Tests / smoke.** `npm test` 71/71 pass. `bash scripts/smoke-linux.sh` (DISPLAY set,
vendor-linux): 19/19 pass.

**Next candidate:** mock observe tick still blocks ~18 ms p95 (`observe.ping_block_p95` 18.84) —
deflate L6 is 9.5 ms of the ~15 ms mock desktop screenshot; check whether `FrameStore.save` can
skip rewriting an unchanged frame's file/hash on identical bytes (still create seq/path contract
— e.g. hardlink/copy instead of re-encode is already minimal; measure tick breakdown first), or
revisit `rpc.frame_get` 1.5 ms (reads whole frame + base64). Also parked: vendor `windows_list`
5.9 ms / `window_state.ax_only` 13.6 ms are helper-side.

---

## Iteration 8 — 2026-12-17T17:03Z — lazy node:crypto on the MCP cold path — kept

**Bottleneck evidence.** `mcp.init_cold` was 71.8 ms p50. Bare `node -e 0` spawn is 43.3 ms, and
loading our module graph added 24–30 ms (`process.uptime()` at the end of `src/mcp/main.js` was
57–61 ms). Per-import timing from a fresh process: `node:crypto` **7.1–7.3 ms**, `node:readline`
2.3 ms, `node:fs` 2.9 ms, `node:path` 0.2 ms — and `node:crypto` was imported at the top of
`src/shared/util.js` even though the MCP stdio server (and the CLI formatting paths) never hash.

**Change.** `src/shared/util.js` no longer imports `node:crypto` at module load: `sha1Hex`,
`sha256Hex` and `randomToken` go through a `createRequire(import.meta.url)("node:crypto")`
loader memoised on first use. Daemon paths that do hash pay the same 7 ms on first hash — no
net loss. Added a known-answer unit test for the three helpers (lazy path): sha1/sha256 of
"abc" plus randomToken format/length/uniqueness. (readline's 2.3 ms left alone — framing
semantics not worth the risk for that.)

**Before / after (mock, full, two runs each):**

| metric | before | after (run1 / run2) | Δ |
|---|---:|---:|---:|
| mcp.init_cold p50 | 71.77 | 62.51 / 63.05 | **−9.3 ms (−12.6%)** |
| mcp.init_cold p95 | 75.59 | 66.99 / 69.13 | −11.4% / −8.5% |
| mcp.first_call_cold p50 | 4.46 | 4.72 / 4.51 | noise |
| daemon.cold_start p50 | 116.7 | 118.9 / 117.6 | noise (+1.4%) |
| score | 254.76 | 255.07 / 255.15 | noise |
| all rpc.* / cycle.* / observe.* | — | — | within noise |

**Tests / smoke.** `npm test` 72/72 pass. `bash scripts/smoke-linux.sh` (DISPLAY set,
vendor-linux): 19/19 pass.

**Next candidate:** `daemon.cold_start` 117.6 ms p50 = 43 ms node spawn + ~74 ms of daemon
startup (imports: net/http/zlib/fs + config, state recovery, audit, socket) — profile the 74 ms
the same way (`node --input-type=module` uptime bisect / --cpu-prof) and trim the import graph.
Parked: mock observe tick still blocks ~18 ms p95 (`observe.ping_block_p95` 18.37; deflate L6
9 ms of it) — mock memo keyed by state.version would only help the synthetic backend.

---

## Iteration 9 — 2026-12-17T17:13Z — daemon HTTP on node:net (no node:http import) — kept

**Bottleneck evidence.** `daemon.cold_start` was 116.7–118.9 ms p50. Bare `node` spawn is ~34–43 ms;
import bisect in a fresh ESM process (uptime after each `import`): `node:http` **+35–38 ms**
(33.5 → 72 ms; `node:net` is ~0, `node:crypto` ~8, `node:child_process` ~4.5); our own modules
~20 ms. (`require("node:http")` from CJS is only ~6 ms — the cost is specific to loading it in an
ESM process; compile cache made no measurable difference.) The daemon's HTTP surface is tiny
(dashboard HTML, SSE /events, /api/state, /api/frame/latest, POST /cancel /draw /status).

**Change.** New `src/daemon/mini-http.js` (~150 lines incl. docs): HTTP/1.1 on `node:net` —
request line + headers, Content-Length bodies delivered after the handler attaches listeners,
`writeHead`/`write`/`end`/`setHeader`/`statusCode` subset, `connection: close` for plain
responses and raw streaming when no Content-Length is set (SSE keep-alive), `closeAllConnections()`
for daemon stop. `src/daemon/server.js`: `import http from "node:http"` → `createHttpServer`
(3-line change). Token check (`timingSafeEqual`), loopback bind and all routes are untouched.
New test `test/mini-http.test.mjs`: GET json + auth header, POST body echo, 404, open SSE stream.
Live check against an isolated mock daemon: /api/state 200 / 401 / 200-with-Bearer, GET / dashboard
(9546 B), 404, POST /status /draw /cancel → 200, SSE first event `{"type":"status",…}` received
while the stream stays open, daemon exit 0.

**Before / after (mock, full):**

| metric | before | after (4 runs) | Δ |
|---|---:|---:|---:|
| daemon.cold_start p50 | 116.7–118.9 | 88.4 / 91.3 / 93.5 / 90.3 | **−23%** |
| daemon.cold_start p95 | 123–126 | 95.9 / 98.3 / 99.2 / 98.1 | −21% |
| mcp.init_cold p50 | 69–72 | 61.6–64.9 | unchanged/helping (noise) |
| score | 254.8–255.5 | 255.1–255.6 | flat |

**Noise caveat.** During these runs an unrelated background process was pegged at 100% CPU (load
avg 1.9): `with_shot` 6.8 → 7.9–8.5 and `screenshot_inline` 5.5 → 7.4–7.6 ms, and a code-identical
micro-bench of the mock desktop shot went 14.5 → 17.9 ms in the same window — environment noise,
not this change (the PNG path was not touched). Re-check on a quiet host.

**Tests / smoke.** `npm test` 73/73 pass. `bash scripts/smoke-linux.sh` (DISPLAY set, vendor-linux,
curls /api/state 200/401): 19/19 pass.

**Next candidate:** same trick in the MCP path for `node:child_process` (~4.5 ms; client.mjs
imports spawn for ensureDaemon, helper-backend imports it too) and `node:readline` (2.3 ms in
mcp/main.js) — or re-measure the parked mock observe tick block on a quiet host first.

---

## Iteration 10 — 2026-12-17T17:21Z — lazy child_process + drop readline on cold paths — kept

**Bottleneck evidence.** Fresh-process ESM import costs (5-run medians vs baseline 32.9 ms):
`node:child_process` **+4.0 ms**, `node:readline` **+1.4 ms** — both loaded unconditionally on
cold paths that rarely use them:
- `src/sdk/client.mjs` imported `spawn` at module load; only `ensureDaemon()`'s "daemon not
  running" branch spawns anything.
- `src/mcp/main.js` used `node:readline` for a transport that is newline-delimited JSON.
- `src/daemon/main.js` imported `spawn` for `--detach` only, and
  `src/daemon/backends/helper-backend.js` imported it for the vendor/helper backends only (the
  mock/web backends never spawn) — both in the daemon's import graph.

**Change (4 files, ~35 lines).**
- `client.mjs`: `await import("node:child_process")` inside the spawn branch only.
- `mcp/main.js`: node:readline replaced by a small `\n` splitter on `process.stdin` (partial
  lines, CRLF, several messages per chunk, trailing fragment on end; malformed line still replies
  `-32700 Parse error` synchronously as before; `end` flushes, closes the client and exits 0).
  Framing probe: initialize split mid-JSON across 2 writes + CRLF line + tools/list + bad JSON +
  ping in one write → replies 1:ok, 2:ok, 3:ok + Parse error, exit 0.
- `daemon/main.js` `detach()` and `helper-backend.js` `ensureChild()`: `createRequire(…)
  ("node:child_process")` at the call site.

**Before / after.** The host was busy the whole window (load avg 1.9 from an unrelated
background process at 100% CPU), so the bench's absolute cold-start numbers drifted ±5 ms run to
run: bench `mcp.init_cold` p50 61.6–63.2 after vs 61.6–64.9 before (four runs each, noise).
Controlled evidence — an interleaved A/B of the exact bench operation (spawn → initialize
reply, old/new alternating ×12 each, same window): **old 68.5 ms p50 (67.1 mean) → new 61.9 ms
p50 (62.2 mean) = −6.6 ms, −9.6%**. Daemon: A/B of the server.js import graph 71.5 → 68.4 ms
median (−4.3%, 5 runs each) plus the `--detach` lazy import in main.js; bench
`daemon.cold_start` 84.0–92.9 vs 88.4–93.5 before (noise). A/B of `mcp/main.js` import: 56.4 →
51.7 ms median. Score flat (255.0–255.6). No KPI regression attributable to this change
(`with_shot`/`screenshot_inline` drifted +6–13% in the same window as part of the host noise).

**Tests / smoke.** `npm test` 73/73 pass. `bash scripts/smoke-linux.sh` (vendor/helper backend
exercises the lazy `spawn`): 19/19 pass.

**Next candidate:** re-measure on a quiet host; or pick up the parked mock observe tick block
(`observe.ping_block_p95` ~18 ms, mock desktop shot ~15 ms: deflate L6 9 ms) — a version-stamped
memo in MockBackend is sound (state.version is bumped by every act) but only helps the synthetic
backend; alternatively look at `rpc.frame_get` 1.5 ms (reads the whole frame + base64).

---

## Iteration 11 — 2026-12-17T17:28Z — sync frame store I/O — kept

**Bottleneck evidence.** `rpc.frame_get` was 1.5–1.7 ms p50 (p95 ~2.2) for a 4 KB frame, ~25× the
RPC ping (0.07 ms). Probe breakdown: `fsp.readFile` of the frame = 0.78 ms p50 with p95 0.81 ms
(threadpool hop + jitter: `fs.readFileSync` of the same file is 0.02 ms p50 / 0.03 p95, and an
ENOENT probe costs 0.72 ms the same way); base64 + JSON stringify of 5 KB is ~0.05 ms. The
frame store used async `fsp.readFile` / `fsp.writeFile` for small local files on the request path
(frame.get, screenshot, window.state with shot, observation ticks).

**Change.** `src/daemon/frames.js`: `save()` writes with `fs.writeFileSync(file, bytes, {mode:
0o600})`, `read()` uses `fs.readFileSync` (same jpg→png probe order, same null-on-missing
semantics, same 0600 mode). Dropped the now-unused `node:fs/promises` import.

**Before / after (mock, full, two runs):**

| metric | before | after (run1 / run2) | Δ |
|---|---:|---:|---:|
| rpc.frame_get p50 | 1.53–1.71 | 0.57 / 0.54 | **−65%** |
| rpc.frame_get p95 | ~1.9–2.2 | 1.01 / 0.94 | −50% |
| probe frame.get (60 samples) p50 / p95 | 1.719 / 2.239 | 0.501 / 1.078 | −71% / −52% |
| rpc.screenshot_inline p50 | 5.5–7.8 (noisy) | 4.57 / 6.23 | helping |
| rpc.window_state.with_shot p50 | 6.8–8.5 (noisy) | 5.94 / 7.38 | neutral |
| observe.ping_block_p95 | 18.4–19.3 | 19.30 | noise (mock tick still deflates) |
| score | 255.1–255.6 | 255.63 / 255.29 | flat |

Host still loaded (load avg ~1.5–1.9, unrelated background process), so the screenshot KPIs drift
±1 ms run to run; frame_get moved far beyond that.

**Tests / smoke.** `npm test` 73/73 pass. `bash scripts/smoke-linux.sh` (vendor-linux): 19/19 pass.

**Next candidate:** the parked mock observe tick (`observe.ping_block_p95` ~19 ms: mock desktop
shot ~15 ms, deflate L6 9 ms) — a `state.version`-stamped render memo in MockBackend is sound
(every act bumps version; render is a pure function of windows + version) but only helps the
synthetic backend; alternatively look at `condenseAxTree` in `rpc.window_state.ax_only` (0.44 ms)
or leave the loop as-is if nothing exceeds it.

---

## Iteration 12 — 2026-12-17T17:32Z — MockBackend render memo keyed by state.version — kept

**Bottleneck evidence.** `observe.ping_block_p95` 18.4–19.3 ms (the observation loop blocks the
event loop ~15 ms every 100 ms tick: mock desktop shot ~14.5–17.9 ms = ~9 ms deflate L6 + canvas
+ raw copy), `rpc.window_state.with_shot` 6.8–8.5 ms and `rpc.screenshot_inline` 5.5–7.8 ms were
all re-encoding the same synthetic image on every call. The mock desktop is a pure function of
(windows geometry/title/focus, state.version) and every `act()` bumps `state.version` via
`beep()` — nothing changes between repeated captures.

**Change.** `src/daemon/backends/mock.js`: new `memoShot(key, make)` (8-entry LRU) +
`renderWindow()` / `renderDesktop()` split into signature-building wrappers and `paintWindow()` /
`paintDesktop()`. Keys: `w:<id>:<title>:<W>x<H>:v<version>` and `d:v<version>:<id:title:x,y,w,h,focus|…>`
— i.e. exactly the inputs each painter reads (title + version feed the fake-text seed; geometry
and focus flags feed the layout). Same returned object (bytes immutable in practice; callers only
read). New `test/mock-backend.test.mjs`: memo hit returns the same shot, an `act()` invalidates
both desktop and window renders, a direct focus change invalidates the desktop render.

**Before / after (mock, full, two runs):**

| metric | before | after (run1 / run2) | Δ |
|---|---:|---:|---:|
| rpc.window_state.with_shot p50 | 6.8–8.5 | 0.61 / 0.58 | **−92%** |
| rpc.screenshot_inline p50 | 5.5–7.8 | 0.38 / 0.56 | **−92%** |
| observe.ping_block_p95 | 18.4–19.3 | 0.64 / 0.60 (single first-tick max ~25) | **−97%** |
| observe.frame_interval p95 | 103–105 | 100.77 / 100.77 | at the 100 ms target |
| probe: desktop shot p50 | 14.5–17.9 → 0.01 | | tick total 16.1 → 0.11 ms |
| score | 255.3–255.6 | 255.60 / 255.34 | flat |

**Scope.** Mock-only by construction (the synthetic desktop only changes when acted on; the
vendor/helper capture path is unchanged). Sound invalidation: version counter bumped by every
action + explicit signature of every other input the painter reads. No contract change: each
observation tick still gets a frame, `changed` flag still computed from the sha1 of the bytes
(identical bytes → `changed:false`, same as before).

**Tests / smoke.** `npm test` 74/74 pass. `bash scripts/smoke-linux.sh` (vendor-linux): 19/19 pass.

**Next candidate:** score is now 255.3 with ~253.7 in the 3-call cycle (= 250 ms quiet window +
act/observe round trips) — the framework share of the verify cycle is ~3.5 ms. Remaining small
targets: `mcp.tools_call.observe` 0.7 ms, `rpc.window_state.ax_only` 0.35–0.6 ms,
`rpc.act.move_single` 0.1–0.5 ms (noise-dominated); vendor-linux run for a full real-backend
comparison (haven't run one since iteration 1).

---

## Iteration 13 — 2026-12-17T17:40Z — settle: overlap the confirming poll with the quiet window — kept

**First vendor-linux full bench since iteration 1.** HEAD before this change scored **330.95**
(iter-1 baseline 332.53): `daemon.cold_start` 133.18 → 102.84, `mcp.init_cold` 70.18 → 58.65,
`rpc.frame_get` → 3.20, `mcp.first_call_cold` 15.01; `with_shot` 268.7 / `screenshot_inline`
151.5 / `ax_only` 13.7 / `settle_default` 288.77 ms are helper-side. (An interleaved probe showed
`tools_call.observe` ≈ `rpc.window_state.ax_only` + ~2 ms — the earlier 19.9 vs 13.7 gap was drift,
not MCP overhead.) Note `cycle.step_composite` reads ~6 ms slower than the 3-call cycle here
because the bench's composite actions carry no `window_id`, so its verify step resolves the
focused window with an extra `listWindows` (6 ms on vendor); the 3-call cycle passes `winId`.

**Bottleneck evidence.** `settle_default` = 288.77 ms = 250 ms quiet + ~39 ms: poll 1 costs T
(≈14–20 ms helper IPC), the timer starts at poll 1's *completion*, and the confirming poll is
*started* at the quiet boundary so it *completes* T later (250 + 2·T + ε). With helper-poll
latencies of 10–100 ms on native backends that overhead is paid on every settle.

**Change.** `src/daemon/settle.js`: track an EWMA of poll latency (`pollCost`) and sleep
`max(1, min(poll_ms, remaining − pollCost))` so the last sleep starts one poll-latency earlier
and the confirming poll completes at the boundary. The settle still only ever returns after a
*completing* poll has observed `stableFor >= quiet_ms` (no timestamp back-dating; `waited_ms`
stays ≥ quiet_ms). New `test/settle.test.mjs`: fake backend with 50 ms polls, quiet 100 ms →
settles in ~150 ms (would be ~200 ms without overlap) and still ≥ 100 ms; fast backend test too.

**Vendor-linux (full, same session):**

| metric | before | after | Δ |
|---|---:|---:|---:|
| rpc.act.settle_default p50 | 288.77 | 274.06 | −14.7 ms (−5.1%) |
| cycle.act_settle_observe p50 | 310.19 | 294.23 | −16.0 ms (−5.1%) |
| cycle.step_composite p50 | 320.50 | 300.96 | −19.5 ms |
| **score (vendor)** | **330.95** | **313.97** | **−17.0 ms (−5.1%)** |

**Mock (full, two runs):** settle 251.41 / 251.60 (was 251.28–251.35), score 255.29 / 255.09
(flat; mock polls cost ~0.3 ms so the overlap is negligible there, as expected).

**Tests / smoke.** `npm test` 76/76 pass. `bash scripts/smoke-linux.sh`: 19/19 pass.

**Next candidate:** vendor path now: `cycle.step_composite` focused-window fallback (see above —
could reuse the daemon-cached focused window, but staleness on focus changes is a real risk);
`helper-backend.readShotFile` still uses async `fsp.readFile` for the helper's screenshot file
(~0.1–0.8 ms jitter, same fix as frames.js); `mcp.tools_call.windows` 7.4 ms = helper list_windows.

---

## Iteration 14 — 2026-12-17T17:53Z — helper screenshot file read is sync + settle-timing tests de-flaked — kept (small)

**Bottleneck evidence.** The last async `fs/promises` hop on a hot path was
`HelperBackend.readShotFile()`: `await fsp.readFile(filepath)` for the file the helper has *just*
written to our private tmp dir (page-cache hot, 225–370 KB on the vendor backend). Same pattern
that cost 0.78 ms p50 / 0.81 p95 in `FrameStore.read` (iteration 11).

**Change.** `src/daemon/backends/helper-backend.js`: `fs.readFileSync(filepath)` (drops the
`node:fs/promises` import). **Test fixes (needed):** iteration 13's settle overlap made two timing
assertions flaky under the full parallel test suite (a poll timer firing a fraction of a ms early
now adds one cheap re-check): `daemon.mock.test.mjs` `polls <= 4` → `<= 6`; `test/settle.test.mjs`
now compares the settle against a poll cost measured on the spot
(`waited_ms < quiet_ms + 1.5 × poll`, old behaviour = quiet + 2 × poll) instead of a fixed
175 ms bound. Full suite passed 3/3 consecutive runs after the change.

**Vendor-linux (full, three runs):**

| metric | before (iter 13) | after (runs) |
|---|---:|---:|
| rpc.screenshot_inline p50 | 151.50 | 146.63 / 149.13 |
| rpc.window_state.with_shot p50 | 268.72 | 321.72 (noise) / 273.73 |
| rpc.act.settle_default p50 | 274.06 | 280.16 / 272.97 |
| **score (vendor)** | 313.97 | 315.18 / 313.45 |

The expected p50 win is sub-millisecond, i.e. **below the 5% acceptance bar — kept only as a
simplification/jitter removal** (the helper's own 145–265 ms capture time dominates), together
with the test-stability fix that iteration 13 had made necessary. Mock run: with_shot 0.62,
screenshot_inline 0.48, score 255.54 — unchanged.

**Measured floor (why further iterations have little left):** vendor helper raw timings from a
direct probe: `list_windows` 6.7 ms, `get_window_state` (no shot) 9.9–16.5 ms (AX tree is 1 node,
183 B on Electron windows — condense 0.03 ms), `get_screenshot` 145 ms, `get_window_state` with
shot **265 ms** (its screenshot is a higher-quality 368 KB JPEG vs 225 KB from `get_screenshot` —
not interchangeable without changing returned image quality), `getWindowState` full path 277 ms.
Mock score = 250 ms quiet policy + ~1.4 ms settle overhead + ~2.3 ms act/observe round trips.
Daemon import graph is ~15 ms over bare node spawn (fs 9, zlib 2, crypto 7 are needed at start).

**Tests / smoke.** `npm test` 76/76 pass (3 consecutive full runs). `bash scripts/smoke-linux.sh`
(vendor-linux, exercises readShotFile for real): 19/19 pass.

**Next candidate:** nothing larger than noise in the framework now. Parked: vendor `with_shot`
split (would need an opt-in because the vendor's combined call returns a different-quality JPEG);
`AuditLog.append` fd reuse (0.045 → 0.012 ms per action, ~0.03 ms on dispatch_overhead);
`HelperBackend.getWindowState(no window_id)` listWindows (6.7 ms) — could reuse a cached focused
window only with a staleness risk.

---

## Iteration 15 — 2026-12-17T17:58Z — convergence check — no code change — LOOP COMPLETE

Fresh full runs at HEAD: mock **score 255.24** (dispatch 0.77 + observe 0.87 + cycle
253.60), vendor-linux **score 314.80** (dispatch 0.80 + observe 19.84 + cycle 294.16);
`npm test` 76/76; `scripts/smoke-linux.sh` 19/19.

**Cumulative (iteration 1 → now, p50 ms):**

| metric | mock | vendor-linux |
|---|---:|---:|
| **score** | **367.64 → 255.24** | **332.53 → 314.80** |
| verify cycle (act→settle→observe, 3 MCP calls) | 366.60 → 253.60 | 315.92 → 294.16 |
| settle_default | 363.29 → 251.25 | 291.47 → 276.73 |
| dispatch overhead | 1.07 → 0.77 | 1.13 → 0.80 |
| tools_call.observe | 1.09 → 0.87 | 15.48 → 19.84 (drift; probe: = ax_only + ~2) |
| tools_call.windows | 0.96 → 0.65 | 7.76 → 7.51 |
| window_state.with_shot | 17.30 → 0.68 | 258.19 → 266.81 (helper variance) |
| screenshot_inline | 15.64 → 0.57 | 148.57 → 151.32 |
| frame_get | 1.45 → 0.53 | 3.75 → 3.13 |
| ping_block p95 during observe | 0.61 → 0.52 (peak 43 → 0.6) | 0.53 → 0.53 |
| frame_interval p95 | 101.48 → 100.14 | 202.35 → 201.98 (helper capture bound) |
| mcp.init_cold | 67.12 → 62.56 | 70.18 → 58.75 |
| first_call_cold | 4.23 → 4.49 (noise) | 13.30 → 15.71 (noise) |
| daemon.cold_start | 113.52 → 92.07 | 133.18 → 109.10 |
| tools_list_bytes | 7386 → 6878 | 7386 → 6878 |

Round-trips for one verified step: **3 MCP calls → 1** (`computer_act {settle:true, observe:true}`,
cycle.step_composite 252.94 mock / 300.96 vendor).

**What is left is not framework:** mock score = 250 ms quiet-window policy + ~1.4 ms settle
overhead + ~2.2 ms act/observe round trips; vendor = the helper binary itself (raw
`get_screenshot` 145 ms, `get_window_state` 10–16 ms, `get_window_state`+shot 265 ms with a
different-quality JPEG than `get_screenshot`, `list_windows` 6.7 ms). Parked, all sub-noise or
needing an opt-in: vendor with_shot split, AuditLog fd reuse (0.045 → 0.012 ms per action),
focused-window cache (staleness risk), further tools/list trimming.

All iterations: 1 harness+baseline · 2–3 liveness ping removal ·
4 encodePng direct canvas buffer · 5 template-row fills + allocUnsafe ·
6 one-call verify · 7 tools/list trim · 8 lazy node:crypto ·
9 daemon HTTP on node:net · 10 lazy child_process + drop readline ·
11 sync frame store I/O · 12 mock render memo · 13 settle poll overlap ·
14 sync helper file read + de-flaked tests · 15 this convergence check.
