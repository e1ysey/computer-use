#!/usr/bin/env node
/**
 * Computer Use performance benchmark harness (zero dependencies, Node >= 20).
 *
 *   node perf/bench.mjs [--backend mock|vendor-linux|auto] [--quick] [--json]
 *
 * What it measures (every run, never dropped):
 *   mcp.init_cold                spawn MCP server -> initialize reply
 *   mcp.first_call_cold          first tools/call (computer_windows) from a fresh MCP server
 *   mcp.dispatch_overhead        wall(computer_act {wait 0}) - daemon-reported ms
 *   mcp.tools_call.windows       tools/call computer_windows (warm MCP server)
 *   mcp.tools_call.observe       tools/call computer_observe {window_id, include_ax:true}
 *   rpc.ping                     ComputerUseClient system.ping round-trip
 *   rpc.windows_list             windows.list
 *   rpc.window_state.ax_only     window.state include_screenshot:false
 *   rpc.window_state.with_shot   window.state include_screenshot:true
 *   rpc.screenshot_inline        screenshot {window_id, inline:true}
 *   rpc.frame_get                frame.get on the latest observed frame
 *   rpc.act.move_single          act [move]        (wall + daemon-reported ms)
 *   rpc.act.settle_default       act [settle] default (wall + daemon-reported ms)
 *   cycle.act_settle_observe     3 MCP calls: act -> computer_wait(settle) -> computer_observe
 *   cycle.step_composite        1 MCP call: computer_act {settle:true, observe:true} (one-call verify)
 *   observe.frame_interval       achieved interval at observe.start {fps:10} for 3 s
 *   observe.ping_block_p95       ping latency while the observation loop runs
 *   daemon.cold_start            spawn computer-used -> first system.hello reply
 *   tools_list_bytes             JSON.stringify(tools/list).length (token-cost proxy)
 *
 * Headline score (ms) = p50(mcp.dispatch_overhead)
 *                     + p50(mcp.tools_call.observe)
 *                     + p50(cycle.act_settle_observe)
 *   i.e. the framework-only latency a model pays for one observe -> act -> verify
 *   step, with the backend's own action time excluded.
 *
 * Default backend is the deterministic `mock` desktop (no display needed).
 * `vendor-linux` / `auto` need DISPLAY and only ever observe / screenshot /
 * wait / settle (never click or type on the real desktop).
 *
 * Each run uses isolated temp runtime/state/config dirs under the system temp
 * dir, spawns fresh daemon / MCP children and cleans up (also on error).
 * A JSON line {ts, git_commit, backend, metrics, score, ...} is appended to
 * perf/results.jsonl. --quick uses fewer samples for sanity checks only.
 */
import { spawn, execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { ComputerUseClient } from "../src/sdk/client.mjs";

const ROOT = fileURLToPath(new URL("..", import.meta.url));
const DAEMON_MAIN = path.join(ROOT, "src", "daemon", "main.js");
const MCP_MAIN = path.join(ROOT, "src", "mcp", "main.js");
const RESULTS = path.join(ROOT, "perf", "results.jsonl");

const USAGE = `usage: node perf/bench.mjs [--backend mock|vendor-linux|auto] [--quick] [--json]`;

// ------------------------------------------------------------------ args
let backend = "mock";
let quick = false;
let jsonOut = false;
{
  const argv = process.argv.slice(2);
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === "--backend") backend = String(argv[++i] ?? "");
    else if (a === "--quick") quick = true;
    else if (a === "--json") jsonOut = true;
    else if (a === "--help" || a === "-h") {
      console.log(USAGE);
      process.exit(0);
    } else {
      console.error(`unknown argument: ${a}\n${USAGE}`);
      process.exit(2);
    }
  }
  if (!["mock", "vendor-linux", "auto"].includes(backend)) {
    console.error(`--backend must be mock|vendor-linux|auto (got "${backend}")`);
    process.exit(2);
  }
  if (backend !== "mock" && !process.env.DISPLAY) {
    console.error(`--backend ${backend} needs DISPLAY (real X11 backend); use --backend mock otherwise`);
    process.exit(2);
  }
}

const PLAN = quick
  ? {
      coldInit: { warmup: 1, n: 3 },
      coldFirst: { warmup: 1, n: 3 },
      cheap: { warmup: 2, n: 10 },
      ping: { warmup: 2, n: 20 },
      std: { warmup: 1, n: 5 },
      settle: { warmup: 1, n: 4 },
      cycle: { warmup: 1, n: 3 },
      daemonCold: { warmup: 1, n: 3 },
      observeMs: 1200,
    }
  : {
      coldInit: { warmup: 3, n: 20 },
      coldFirst: { warmup: 3, n: 20 },
      cheap: { warmup: 3, n: 50 },
      ping: { warmup: 5, n: 100 },
      std: { warmup: 3, n: 20 },
      settle: { warmup: 2, n: 20 },
      cycle: { warmup: 3, n: 20 },
      daemonCold: { warmup: 3, n: 20 },
      observeMs: 3000,
    };

const OBSERVE_FPS = 10;

// ------------------------------------------------------------------ timing helpers
const now = () => process.hrtime.bigint();
const msBetween = (a, b) => Number(b - a) / 1e6;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const round = (v) => Math.round(v * 1000) / 1000;

function dist(samples) {
  const s = samples.filter((v) => Number.isFinite(v)).sort((a, b) => a - b);
  if (!s.length) return { n: 0, p50: null, p95: null, p99: null, max: null };
  const q = (p) => s[Math.min(s.length - 1, Math.max(0, Math.ceil((p / 100) * s.length) - 1))];
  return { n: s.length, p50: round(q(50)), p95: round(q(95)), p99: round(q(99)), max: round(s[s.length - 1]) };
}

/** Run `warmup` unmeasured iterations then `n` measured ones; fn returns a number (ms) or {wall, daemon}. */
async function sample(spec, fn) {
  for (let i = 0; i < spec.warmup; i++) await fn(i);
  const wall = [];
  const daemon = [];
  for (let i = 0; i < spec.n; i++) {
    const v = await fn(i + spec.warmup);
    if (typeof v === "number") wall.push(v);
    else if (v && typeof v === "object") {
      if (Number.isFinite(v.wall)) wall.push(v.wall);
      if (Number.isFinite(v.daemon)) daemon.push(v.daemon);
    }
  }
  return { wall, daemon };
}

// ------------------------------------------------------------------ git
function gitCommit() {
  try {
    return execFileSync("git", ["-C", ROOT, "rev-parse", "--short", "HEAD"], { encoding: "utf8" }).trim();
  } catch {
    return "unknown";
  }
}

// ------------------------------------------------------------------ MCP stdio child
class McpProc {
  constructor(env) {
    this.proc = spawn(process.execPath, [MCP_MAIN], { env, stdio: ["pipe", "pipe", "pipe"] });
    this.proc.stderr.resume();
    this.proc.stdout.setEncoding("utf8");
    this.buf = "";
    this.nextId = 1;
    this.pending = new Map();
    this.proc.stdout.on("data", (chunk) => {
      this.buf += chunk;
      let nl;
      while ((nl = this.buf.indexOf("\n")) >= 0) {
        const line = this.buf.slice(0, nl).trim();
        this.buf = this.buf.slice(nl + 1);
        if (!line) continue;
        let msg;
        try {
          msg = JSON.parse(line);
        } catch {
          continue;
        }
        if (msg.id !== undefined && this.pending.has(msg.id)) {
          const p = this.pending.get(msg.id);
          this.pending.delete(msg.id);
          clearTimeout(p.timer);
          p.resolve(msg);
        }
      }
    });
  }
  request(method, params, timeoutMs = 30000) {
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`mcp request timeout: ${method}`));
      }, timeoutMs);
      this.pending.set(id, { resolve, reject, timer });
      this.proc.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n");
    });
  }
  notify(method, params) {
    this.proc.stdin.write(JSON.stringify({ jsonrpc: "2.0", method, params }) + "\n");
  }
  async init() {
    const r = await this.request("initialize", {
      protocolVersion: "2025-06-18",
      capabilities: {},
      clientInfo: { name: "computer-use-bench", version: "1" },
    });
    this.notify("notifications/initialized", {});
    return r;
  }
  callTool(name, args) {
    return this.request("tools/call", { name, arguments: args ?? {} });
  }
  async close() {
    try {
      this.proc.stdin.end();
    } catch {
      /* ignore */
    }
    if (this.proc.exitCode !== null) return;
    await new Promise((resolve) => {
      const t = setTimeout(() => {
        try {
          this.proc.kill("SIGKILL");
        } catch {
          /* ignore */
        }
        resolve();
      }, 1500);
      this.proc.once("exit", () => {
        clearTimeout(t);
        resolve();
      });
    });
  }
}

// ------------------------------------------------------------------ daemon helpers
const cleanupFns = [];

function makeBaseEnv() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "computer-use-bench-"));
  const env = {
    ...process.env,
    COMPUTER_USE_RUNTIME_DIR: path.join(dir, "rt"),
    COMPUTER_USE_STATE_DIR: path.join(dir, "st"),
    COMPUTER_USE_CONFIG_DIR: path.join(dir, "cfg"),
    COMPUTER_USE_BACKEND: backend,
    NO_COLOR: "1",
  };
  return { dir, env };
}

function spawnDaemon(env) {
  const proc = spawn(process.execPath, [DAEMON_MAIN], { env, stdio: ["ignore", "pipe", "pipe"] });
  proc.stdout.resume();
  proc.stderr.resume();
  return proc;
}

async function killProc(proc) {
  if (!proc || proc.exitCode !== null) return;
  proc.kill("SIGTERM");
  await new Promise((resolve) => {
    const t = setTimeout(() => {
      try {
        proc.kill("SIGKILL");
      } catch {
        /* ignore */
      }
      resolve();
    }, 2500);
    proc.once("exit", () => {
      clearTimeout(t);
      resolve();
    });
  });
}

async function connectWithRetry(socketPath, { attempts = 400, intervalMs = 5 } = {}) {
  for (let i = 0; i < attempts; i++) {
    const c = new ComputerUseClient({ socketPath, timeoutMs: 20000 });
    try {
      await c.connect();
      return c;
    } catch {
      await sleep(intervalMs);
    }
  }
  throw new Error(`daemon socket never became reachable: ${socketPath}`);
}

// ------------------------------------------------------------------ the run
async function run() {
  const { dir, env } = makeBaseEnv();
  cleanupFns.push(() => fs.rmSync(dir, { recursive: true, force: true }));

  const socketPath = path.join(env.COMPUTER_USE_RUNTIME_DIR, "computer-used.sock");
  const transport = { transport: "unix-socket", socketPath };

  // ---- warm daemon used for every rpc.* metric
  const daemon = spawnDaemon(env);
  cleanupFns.push(() => killProc(daemon));
  const client = await connectWithRetry(socketPath);
  cleanupFns.push(() => client.close());
  const hello = await client.hello();

  const wins = await client.listWindows();
  const normal = wins.windows.filter((w) => w.window_type === "normal" || !w.window_type);
  const target = normal.find((w) => w.focused) ?? normal[0] ?? wins.windows[0];
  if (!target) throw new Error("no windows on this backend");
  const winId = target.id;
  const real = backend !== "mock";

  const metrics = {};
  const recordMetric = (name, r) => {
    const m = dist(r.wall);
    if (r.daemon && r.daemon.length) m.daemon = dist(r.daemon);
    metrics[name] = m;
  };
  /** Run one metric in isolation; a failure is recorded (never silently dropped). */
  async function metric(name, fn) {
    try {
      await fn();
    } catch (err) {
      metrics[name] = { error: String(err?.message ?? err) };
    }
  }

  // ---- warm MCP server shared by the tools/call metrics
  let mcpWarm = null;
  const getMcpWarm = async () => {
    if (!mcpWarm) {
      mcpWarm = new McpProc(env);
      cleanupFns.push(() => mcpWarm?.close());
      await mcpWarm.init();
    }
    return mcpWarm;
  };

  // 1) rpc.ping
  await metric("rpc.ping", async () => {
    const r = await sample(PLAN.ping, async () => {
      const t0 = now();
      await client.ping();
      return msBetween(t0, now());
    });
    recordMetric("rpc.ping", r);
  });

  // 2) rpc.windows_list
  await metric("rpc.windows_list", async () => {
    const r = await sample(PLAN.cheap, async () => {
      const t0 = now();
      await client.listWindows();
      return msBetween(t0, now());
    });
    recordMetric("rpc.windows_list", r);
  });

  // 3) rpc.window_state.ax_only
  await metric("rpc.window_state.ax_only", async () => {
    const r = await sample(PLAN.std, async () => {
      const t0 = now();
      await client.windowState({ window_id: winId, include_screenshot: false });
      return msBetween(t0, now());
    });
    recordMetric("rpc.window_state.ax_only", r);
  });

  // 4) rpc.window_state.with_shot
  await metric("rpc.window_state.with_shot", async () => {
    const r = await sample(PLAN.std, async () => {
      const t0 = now();
      await client.windowState({ window_id: winId, include_screenshot: true });
      return msBetween(t0, now());
    });
    recordMetric("rpc.window_state.with_shot", r);
  });

  // 5) rpc.screenshot_inline
  await metric("rpc.screenshot_inline", async () => {
    const r = await sample(PLAN.std, async () => {
      const t0 = now();
      await client.screenshot({ window_id: winId, inline: true });
      return msBetween(t0, now());
    });
    recordMetric("rpc.screenshot_inline", r);
  });

  // 6) rpc.frame_get — capture one observation frame first, then read it repeatedly
  await metric("rpc.frame_get", async () => {
    let seq = null;
    const unsub = client.subscribe((ev) => {
      if (ev.type === "obs.frame" && seq === null) seq = ev.seq;
    });
    try {
      await client.observeStart({ fps: OBSERVE_FPS });
      const tEnd = Date.now() + 3000;
      while (seq === null && Date.now() < tEnd) await sleep(15);
    } finally {
      await client.observeStop().catch(() => {});
      unsub();
    }
    if (seq === null) throw new Error("no observation frame arrived");
    const r = await sample(PLAN.std, async () => {
      const t0 = now();
      await client.frameGet(seq);
      return msBetween(t0, now());
    });
    recordMetric("rpc.frame_get", r);
  });

  // 7) rpc.act.move_single (real backend: zero-distance relative move — no click/type)
  await metric("rpc.act.move_single", async () => {
    const action = real ? { type: "move_relative", dx: 0, dy: 0 } : { type: "move", x: 40, y: 40 };
    const r = await sample(PLAN.std, async () => {
      const t0 = now();
      const res = await client.act([action]);
      const wall = msBetween(t0, now());
      return { wall, daemon: Number(res.ms) };
    });
    recordMetric("rpc.act.move_single", r);
  });

  // 8) rpc.act.settle_default
  await metric("rpc.act.settle_default", async () => {
    const r = await sample(PLAN.settle, async () => {
      const t0 = now();
      const res = await client.act([{ type: "settle", window_id: winId }]);
      const wall = msBetween(t0, now());
      return { wall, daemon: Number(res.ms) };
    });
    recordMetric("rpc.act.settle_default", r);
  });

  // 9) mcp.dispatch_overhead — wall(computer_act wait 0) minus the daemon-reported ms
  await metric("mcp.dispatch_overhead", async () => {
    const m = await getMcpWarm();
    const r = await sample(PLAN.cheap, async () => {
      const t0 = now();
      const res = await m.callTool("computer_act", { actions: [{ type: "wait", ms: 0 }] });
      const wall = msBetween(t0, now());
      const text = res?.result?.content?.[0]?.text ?? "";
      const mm = text.match(/([\d.]+)ms total/);
      const dms = mm ? parseFloat(mm[1]) : 0;
      return Math.max(0, wall - dms);
    });
    recordMetric("mcp.dispatch_overhead", r);
  });

  // 10) mcp.tools_call.windows
  await metric("mcp.tools_call.windows", async () => {
    const m = await getMcpWarm();
    const r = await sample(PLAN.cheap, async () => {
      const t0 = now();
      const res = await m.callTool("computer_windows", {});
      const wall = msBetween(t0, now());
      if (res?.result?.isError) throw new Error(res.result.content?.[0]?.text ?? "computer_windows failed");
      return wall;
    });
    recordMetric("mcp.tools_call.windows", r);
  });

  // 11) mcp.tools_call.observe
  await metric("mcp.tools_call.observe", async () => {
    const m = await getMcpWarm();
    const r = await sample(PLAN.std, async () => {
      const t0 = now();
      const res = await m.callTool("computer_observe", { window_id: winId, include_ax: true });
      const wall = msBetween(t0, now());
      if (res?.result?.isError) throw new Error(res.result.content?.[0]?.text ?? "computer_observe failed");
      return wall;
    });
    recordMetric("mcp.tools_call.observe", r);
  });

  // 12) cycle.act_settle_observe — the three-call verify cycle through MCP
  await metric("cycle.act_settle_observe", async () => {
    const m = await getMcpWarm();
    const actAction = real ? { type: "wait", ms: 0 } : { type: "move", window_id: winId, x: 40, y: 40 };
    const r = await sample(PLAN.cycle, async () => {
      const t0 = now();
      const a = await m.callTool("computer_act", { actions: [actAction] });
      if (a?.result?.isError) throw new Error(a.result.content?.[0]?.text ?? "act failed");
      const w = await m.callTool("computer_wait", { window_id: winId });
      if (w?.result?.isError) throw new Error(w.result.content?.[0]?.text ?? "wait failed");
      const o = await m.callTool("computer_observe", { window_id: winId, include_ax: true });
      if (o?.result?.isError) throw new Error(o.result.content?.[0]?.text ?? "observe failed");
      return msBetween(t0, now());
    });
    recordMetric("cycle.act_settle_observe", r);
  });

  // 12b) cycle.step_composite — the same act -> settle -> observe verify cycle in ONE MCP call
  await metric("cycle.step_composite", async () => {
    const m = await getMcpWarm();
    const actAction = real ? { type: "wait", ms: 0 } : { type: "move", window_id: winId, x: 40, y: 40 };
    const r = await sample(PLAN.cycle, async () => {
      const t0 = now();
      const res = await m.callTool("computer_act", { actions: [actAction], settle: true, observe: true });
      const wall = msBetween(t0, now());
      if (res?.result?.isError) throw new Error(res.result.content?.[0]?.text ?? "composite act failed");
      if ((res?.result?.content?.length ?? 0) < 3) throw new Error("composite response is missing the verify blocks");
      return wall;
    });
    recordMetric("cycle.step_composite", r);
  });

  // 13) tools_list_bytes — schema / token cost proxy (single reading)
  await metric("tools_list_bytes", async () => {
    const m = await getMcpWarm();
    const res = await m.request("tools/list", {});
    metrics.tools_list_bytes = { bytes: JSON.stringify(res.result).length };
  });

  // 14) observe.frame_interval + observe.ping_block_p95 — observation loop at 10 fps
  await metric("observe.frame_interval", async () => {
    const pinger = await ComputerUseClient.connect({ socketPath });
    cleanupFns.push(() => pinger.close());
    const arrivals = [];
    const unsub = client.subscribe((ev) => {
      if (ev.type === "obs.frame") arrivals.push(Number(now()));
    });
    const pings = [];
    await client.observeStart({ fps: OBSERVE_FPS });
    const tEnd = Number(now()) + PLAN.observeMs * 1e6;
    try {
      while (Number(now()) < tEnd) {
        const p0 = now();
        await pinger.ping();
        pings.push(msBetween(p0, now()));
        await sleep(20);
      }
    } finally {
      await client.observeStop().catch(() => {});
      unsub();
    }
    const iv = [];
    for (let i = 1; i < arrivals.length; i++) iv.push(msBetween(BigInt(arrivals[i - 1]), BigInt(arrivals[i])));
    recordMetric("observe.frame_interval", { wall: iv });
    recordMetric("observe.ping_block_p95", { wall: pings });
    metrics["observe.frame_interval"].expected_ms = 1000 / OBSERVE_FPS;
  });

  // 15) mcp.init_cold — spawn MCP server -> initialize reply (fresh child per sample)
  await metric("mcp.init_cold", async () => {
    const r = await sample(PLAN.coldInit, async () => {
      const t0 = now();
      const m = new McpProc(env);
      try {
        await m.request("initialize", {
          protocolVersion: "2025-06-18",
          capabilities: {},
          clientInfo: { name: "computer-use-bench", version: "1" },
        });
        return msBetween(t0, now());
      } finally {
        await m.close();
      }
    });
    recordMetric("mcp.init_cold", r);
  });

  // 16) mcp.first_call_cold — fresh MCP server, init, then first tools/call (computer_windows)
  await metric("mcp.first_call_cold", async () => {
    const r = await sample(PLAN.coldFirst, async () => {
      const m = new McpProc(env);
      try {
        await m.init();
        const t0 = now();
        const res = await m.callTool("computer_windows", {});
        const wall = msBetween(t0, now());
        if (res?.result?.isError) throw new Error(res.result.content?.[0]?.text ?? "computer_windows failed");
        return wall;
      } finally {
        await m.close();
      }
    });
    recordMetric("mcp.first_call_cold", r);
  });

  // 17) daemon.cold_start — spawn computer-used -> first system.hello reply
  await metric("daemon.cold_start", async () => {
    const r = await sample(PLAN.daemonCold, async () => {
      const sub = fs.mkdtempSync(path.join(os.tmpdir(), "computer-use-bench-cold-"));
      const subEnv = {
        ...env,
        COMPUTER_USE_RUNTIME_DIR: path.join(sub, "rt"),
        COMPUTER_USE_STATE_DIR: path.join(sub, "st"),
        COMPUTER_USE_CONFIG_DIR: path.join(sub, "cfg"),
      };
      const sock = path.join(subEnv.COMPUTER_USE_RUNTIME_DIR, "computer-used.sock");
      const t0 = now();
      const proc = spawnDaemon(subEnv);
      let c = null;
      try {
        c = await connectWithRetry(sock);
        await c.hello();
        return msBetween(t0, now());
      } finally {
        if (c) {
          await c.shutdown().catch(() => {});
          c.close();
        }
        await killProc(proc);
        fs.rmSync(sub, { recursive: true, force: true });
      }
    });
    recordMetric("daemon.cold_start", r);
  });

  // 18) let the warm MCP child exit, stop the daemon
  if (mcpWarm) await mcpWarm.close().catch(() => {});
  await client.shutdown().catch(() => {});
  client.close();
  await killProc(daemon);

  // ---- score: framework-only cost of one observe -> act -> verify step
  const p50 = (n) => metrics[n]?.p50 ?? null;
  const terms = {
    dispatch_overhead: p50("mcp.dispatch_overhead"),
    observe_roundtrip: p50("mcp.tools_call.observe"),
    verify_cycle: p50("cycle.act_settle_observe"),
  };
  const usable = Object.values(terms).every((v) => typeof v === "number");
  const score = {
    value: usable ? round(terms.dispatch_overhead + terms.observe_roundtrip + terms.verify_cycle) : null,
    terms,
  };

  const record = {
    ts: new Date().toISOString(),
    git_commit: gitCommit(),
    backend: hello.backend?.id ?? backend,
    requested_backend: backend,
    quick,
    node: process.version,
    platform: `${process.platform}-${process.arch}`,
    display: process.env.DISPLAY ?? null,
    score,
    metrics,
  };
  return record;
}

// ------------------------------------------------------------------ output
function fmt(v) {
  if (v === null || v === undefined) return "—";
  return Number(v).toFixed(2);
}

function printTable(rec) {
  const padR = (s, n) => String(s).padStart(n);
  console.log(`\nComputer Use bench — backend=${rec.backend} commit=${rec.git_commit} node=${rec.node} quick=${rec.quick}`);
  console.log(`ts=${rec.ts}${rec.quick ? "   (quick: sanity only)" : ""}`);
  console.log("");
  console.log(`${"metric".padEnd(34)}${padR("n", 5)}${padR("p50", 10)}${padR("p95", 10)}${padR("p99", 10)}${padR("max", 10)}   unit`);
  for (const [name, m] of Object.entries(rec.metrics)) {
    if (m.error) {
      console.log(`${name.padEnd(34)}  ERROR: ${m.error}`);
      continue;
    }
    if (m.bytes !== undefined) {
      console.log(`${name.padEnd(34)}${padR(m.bytes, 5)}${padR("", 40)}   bytes (tools/list JSON)`);
      continue;
    }
    console.log(`${name.padEnd(34)}${padR(m.n, 5)}${padR(fmt(m.p50), 10)}${padR(fmt(m.p95), 10)}${padR(fmt(m.p99), 10)}${padR(fmt(m.max), 10)}   ms`);
    if (m.daemon) {
      console.log(`${"  └ daemon-reported".padEnd(34)}${padR(m.daemon.n, 5)}${padR(fmt(m.daemon.p50), 10)}${padR(fmt(m.daemon.p95), 10)}${padR(fmt(m.daemon.p99), 10)}${padR(fmt(m.daemon.max), 10)}   ms`);
    }
    if (m.expected_ms !== undefined) {
      console.log(`${"  └ expected interval".padEnd(34)}${padR(m.expected_ms, 5)}   ms`);
    }
  }
  const t = rec.score.terms;
  console.log("");
  console.log(
    `score (p50 ms)  ${fmt(rec.score.value)}   = dispatch ${fmt(t.dispatch_overhead)} + observe ${fmt(t.observe_roundtrip)} + verify cycle ${fmt(t.verify_cycle)}`
  );
  console.log(`appended → perf/results.jsonl`);
}

let exitCode = 0;
try {
  const rec = await run();
  fs.mkdirSync(path.dirname(RESULTS), { recursive: true });
  fs.appendFileSync(RESULTS, JSON.stringify(rec) + "\n");
  if (jsonOut) console.log(JSON.stringify(rec, null, 2));
  else printTable(rec);
} catch (err) {
  console.error("bench failed:", err?.stack ?? err);
  exitCode = 1;
} finally {
  for (const fn of cleanupFns.reverse()) {
    try {
      await fn();
    } catch {
      /* ignore */
    }
  }
}
process.exit(exitCode);
