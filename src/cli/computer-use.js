#!/usr/bin/env node
/**
 * computer-use — CLI for the Computer Use daemon.
 *
 * Every command talks to computer-used over its unix socket and auto-starts a
 * daemon if none is running (except `daemon stop`).
 */
import fs from "node:fs";
import path from "node:path";
import { VERSION, PROTOCOL } from "../shared/version.js";
import { ComputerUseError, ErrorCode } from "../shared/errors.js";
import { daemonInfoPath, logsDir, runtimeDir, socketPath, stateDir, configPath } from "../shared/paths.js";
import { ensureDaemon, ComputerUseClient } from "../sdk/client.mjs";
import { formatBytes, msHuman, stableStringify } from "../shared/util.js";

// ------------------------------------------------------------------ tiny arg parser
const GLOBAL_FLAGS = new Set(["--json", "--quiet", "-q", "--no-spawn", "--help", "-h", "--version", "-V"]);

function parseArgv(argv) {
  const flags = { json: false, quiet: false, noSpawn: false };
  const rest = [];
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === "--json") flags.json = true;
    else if (a === "--quiet" || a === "-q") flags.quiet = true;
    else if (a === "--no-spawn") flags.noSpawn = true;
    else if (a === "--socket") {
      flags.socket = argv[++i];
    } else if (a === "--timeout") {
      flags.timeout = Number(argv[++i]);
    } else rest.push(a);
  }
  // secondary command-level flags
  const pos = [];
  const opt = {};
  for (let i = 0; i < rest.length; i++) {
    const a = rest[i];
    if (a === "--window" || a === "-w") opt.window = Number(rest[++i]);
    else if (a === "--button") opt.button = rest[++i];
    else if (a === "--count") opt.count = Number(rest[++i]);
    else if (a === "--query") opt.query = rest[++i];
    else if (a === "--no-shot") opt.noShot = true;
    else if (a === "--out" || a === "-o") opt.out = rest[++i];
    else if (a === "--fps") opt.fps = Number(rest[++i]);
    else if (a === "--seconds" || a === "-s") opt.seconds = Number(rest[++i]);
    else if (a === "--n") opt.n = Number(rest[++i]);
    else if (a === "--max") opt.max = Number(rest[++i]);
    else if (a === "--at") {
      const [x, y] = String(rest[++i]).split(",").map(Number);
      opt.x = x;
      opt.y = y;
    } else if (a === "--title") opt.title = true;
    else if (a === "--app") opt.app = rest[++i];
    else if (a === "--") {
      for (i++; i < rest.length; i++) pos.push(rest[i]);
      break;
    } else if (a.startsWith("--") && a.includes("=")) {
      const [k, ...v] = a.slice(2).split("=");
      opt[k] = v.join("=");
    } else pos.push(a);
  }
  return { flags, pos, opt };
}

// ------------------------------------------------------------------ styling
const useColor = process.stdout.isTTY && !process.env.NO_COLOR && process.env.TERM !== "dumb";
const paint = (code) => (s) => (useColor ? `\x1b[${code}m${s}\x1b[0m` : String(s));
const c = {
  bold: paint("1"),
  dim: paint("2"),
  red: paint("38;5;203"),
  green: paint("38;5;114"),
  yellow: paint("38;5;221"),
  blue: paint("38;5;75"),
  gray: paint("38;5;244"),
  accent: paint("38;5;202"),
  sky: paint("38;5;75"),
  amber: paint("38;5;221"),
  rose: paint("38;5;210"),
  bone: paint("38;5;255"),
};
const out = (...parts) => console.log(...parts);
const errOut = (...parts) => console.error(...parts);

function printTable(rows, columns) {
  const widths = columns.map((col) => {
    let w = col.header.length;
    for (const r of rows) w = Math.max(w, String(r[col.key] ?? "").length);
    return Math.min(w, col.max ?? 80);
  });
  const head = columns.map((col, i) => col.header.padEnd(widths[i])).join("  ");
  out(c.gray(head));
  out(c.dim("─".repeat(Math.min(96, Math.max(20, head.length)))));
  for (const r of rows) {
    out(
      columns
        .map((col, i) => {
          const text = String(r[col.key] ?? "").slice(0, widths[i]).padEnd(widths[i]);
          return col.paint ? col.paint(text, r, i) : text;
        })
        .join("  ")
    );
  }
}

// ------------------------------------------------------------------ main
const argv = process.argv.slice(2);
if (argv.includes("--version") || argv.includes("-V") || argv[0] === "version") {
  out(`computer-use ${VERSION} (protocol ${PROTOCOL})`);
  process.exit(0);
}
if (argv.length === 0 || argv[0] === "help" || argv.includes("--help") || argv.includes("-h")) {
  printHelp(argv[0] === "help" ? argv[1] : undefined);
  process.exit(0);
}

const { flags, pos, opt } = parseArgv(argv);
const cmd = pos.shift();

try {
  await main();
} catch (err) {
  const code = err instanceof ComputerUseError ? err.code : "error";
  errOut(c.red(`error: ${err.message ?? err}`) + (code ? c.gray(` [${code}]`) : ""));
  process.exit(1);
}

async function connect(spawn = true) {
  const { client } = await ensureDaemon({
    socketPath: flags.socket,
    spawnIfMissing: spawn && !flags.noSpawn,
    // Generous default: a native helper (Windows PowerShell + UIA) can take
    // several seconds to answer its first list_windows, and the daemon only
    // opens its socket after the backend has initialised.
    timeoutMs: flags.timeout ?? 20000,
  });
  // An explicit --timeout also bounds the requests this CLI makes.
  if (Number.isFinite(flags.timeout) && flags.timeout > 0) client.timeoutMs = flags.timeout;
  return client;
}

async function main() {
  switch (cmd) {
    case "status":
      return cmdStatus();
    case "windows":
    case "ls":
      return cmdWindows();
    case "state":
    case "observe-window":
      return cmdState();
    case "shot":
    case "screenshot":
      return cmdShot();
    case "apps":
      return cmdApps();
    case "launch":
      return cmdLaunch();
    case "click":
      return cmdClick();
    case "move":
      return cmdMove();
    case "type":
      return cmdType();
    case "key":
      return cmdKey();
    case "scroll":
      return cmdScroll();
    case "drag":
      return cmdDrag();
    case "act":
      return cmdAct();
    case "flow":
      return cmdFlow();
    case "text":
    case "read":
      return cmdText();
    case "find":
      return cmdFind();
    case "click-text":
    case "clicktext":
      return cmdClickText();
    case "observe":
      return cmdObserve();
    case "status-set":
      return cmdStatusSet();
    case "cancel":
    case "stop":
      return cmdCancel();
    case "audit":
      return cmdAudit();
    case "doctor":
      return cmdDoctor();
    case "daemon":
      return cmdDaemon();
    case "demo":
      return cmdDemo();
    default:
      errOut(c.red(`unknown command: ${cmd}`));
      printHelp();
      process.exit(2);
  }
}

// ------------------------------------------------------------------ commands
async function cmdStatus() {
  const client = await connect();
  const h = await client.hello();
  client.close();
  if (flags.json) return out(JSON.stringify(h, null, 2));
  const s = h.session ?? {};
  const st = s.status ?? "idle";
  const stPaint = st === "acting" ? c.accent : st === "watching" ? c.sky : st === "paused" ? c.amber : c.gray;
  out(`${c.accent("◆")} ${c.bold("computer-use")} ${c.gray("v" + h.version)}   ${stPaint("● " + st)}${s.statusLabel ? c.gray(" · " + s.statusLabel) : ""}   ${c.gray("pid " + h.pid + " · up " + msHuman(h.uptime_ms))}`);
  out(`  ${c.gray("backend")}   ${c.accent(h.backend.id)}${h.backend.native ? "" : c.amber(" (non-native)")}  ${c.gray("display " + (h.display ?? "-"))}`);
  out(`  ${c.gray("caps")}      ${c.gray(Object.entries(h.backend.capabilities).filter(([, v]) => v).map(([k]) => k).join(" · "))}`);
  out(`  ${c.gray("session")}   seq ${s.seq ?? 0}  ${c.gray("observing")} ${s.observing ? c.sky("yes") : "no"}  ${c.gray("last frame")} ${s.lastFrame ? "#" + s.lastFrame.seq : c.gray("none")}`);
  out(`  ${c.gray("runtime")}   ${h.runtime_dir}`);
  out(`  ${c.gray("state")}     ${h.state_dir}`);
  out(`  ${c.gray("config")}    ${h.config_path}`);
  out(`  ${c.gray("dashboard")} ${c.gray("http://127.0.0.1:" + h.http_port + "/  (token in daemon.json)")}`);
}

async function cmdWindows() {
  const client = await connect();
  const res = await client.listWindows();
  client.close();
  if (flags.json) return out(JSON.stringify(res, null, 2));
  if (res.count === 0) return	out(c.yellow("no windows"));
  printTable(
    res.windows.map((w) => ({
      id: w.id,
      app: w.app,
      type: w.window_type,
      f: w.focused ? "*" : "",
      geometry: `${w.width}×${w.height} @ ${w.x},${w.y}`,
      title: w.title,
    })),
    [
      { key: "id", header: "ID", max: 12, paint: (t) => c.accent(t) },
      { key: "app", header: "APP", max: 22, paint: (t) => c.bold(t) },
      { key: "type", header: "TYPE", max: 10, paint: (t) => c.gray(t) },
      { key: "f", header: "", max: 1, paint: (t) => c.accent(t) },
      { key: "geometry", header: "GEOMETRY", max: 18, paint: (t) => c.gray(t) },
      { key: "title", header: "TITLE", max: 70 },
    ]
  );
  out(c.gray(`${res.count} window(s)`));
}

async function cmdState() {
  const client = await connect();
  if (pos[0] !== undefined && !Number.isFinite(Number(pos[0]))) {
    client.close();
    throw new ComputerUseError(`window id must be a number, got "${pos[0]}"`, { code: ErrorCode.INVALID_PARAMS });
  }
  const windowId = pos[0] ? Number(pos[0]) : opt.window;
  const res = await client.windowState({
    window_id: windowId,
    include_screenshot: !opt.noShot,
    ...(opt.query ? { query: opt.query } : {}),
  });
  client.close();
  if (flags.json) return out(JSON.stringify(res, null, 2));
  const w = res.window || {};
  out(c.accent(`◆ window ${w.id ?? "?"}`) + `  ${c.bold(w.title ?? "")}  ${c.gray(`(${w.app ?? "?"})`)}  ${c.gray(`${w.width}×${w.height} @ ${w.x},${w.y}`)}${w.focused ? "  " + c.accent("● focused") : ""}`);
  for (const s of res.screenshots ?? []) {
    out(c.gray("screenshot  ") + `${s.path}  ${s.width ?? "?"}×${s.height ?? "?"}  ${formatBytes(s.bytes)}`);
  }
  out(c.gray(`ax source ${res.ax_tree_source}   nodes ${res.ax.nodes}${res.ax.truncated ? " (truncated)" : ""}`));
  out("");
  out(res.ax.text || c.yellow("(empty accessibility tree)"));
}

async function cmdShot() {
  const client = await connect();
  if (pos[0] !== undefined && !Number.isFinite(Number(pos[0]))) {
    client.close();
    throw new ComputerUseError(`window id must be a number, got "${pos[0]}"`, { code: ErrorCode.INVALID_PARAMS });
  }
  const windowId = pos[0] ? Number(pos[0]) : opt.window;
  const res = await client.screenshot({ window_id: windowId });
  client.close();
  let finalPath = res.path;
  if (opt.out) {
    fs.copyFileSync(res.path, opt.out);
    finalPath = path.resolve(opt.out);
  }
  if (flags.json) {
    out(JSON.stringify({ ...res, path: finalPath }, null, 2));
    return;
  }
  out(finalPath);
}

async function cmdApps() {
  const client = await connect();
  const res = await client.apps();
  client.close();
  if (flags.json) return out(JSON.stringify(res, null, 2));
  if (!res.apps.length) return out(c.yellow("no apps"));
  for (const a of res.apps) out(`${c.blue(a.id)}  ${a.name}${a.windows.length ? c.gray(`  (${a.windows.length} window${a.windows.length > 1 ? "s" : ""})`) : ""}`);
}

async function cmdLaunch() {
  const app = pos.join(" ") || opt.app;
  if (!app) throw new ComputerUseError("usage: computer-use launch <app>", { code: ErrorCode.INVALID_PARAMS });
  const client = await connect();
  const res = await client.launchApp(app);
  client.close();
  if (flags.json) return out(JSON.stringify(res));
  out(c.green("launched ") + app);
}

function printActResult(res) {
  if (flags.json) return out(JSON.stringify(res, null, 2));
  for (const r of res.results) {
    const mark = r.ok ? c.green("ok  ") : c.red("fail");
    const detail = r.ok ? (r.output && Object.keys(r.output).length ? c.gray(JSON.stringify(r.output)) : "") : c.red(`${r.error.code}: ${r.error.message}`);
    out(`${mark} ${String(r.index).padStart(2)} ${r.type.padEnd(16)} ${String(r.ms).padStart(5)}ms  ${detail}`);
  }
  out(c.gray(`${res.ok ? "ok" : "FAILED"} — ${res.results.length} action(s), ${msHuman(res.ms)}`));
}

async function runActions(actions, opts = {}) {
  const client = await connect();
  const res = await client.act(actions, opts);
  client.close();
  printActResult(res);
  if (!res.ok) process.exitCode = 1;
}

function numArg(s, name) {
  const n = Number(s);
  if (!Number.isFinite(n)) throw new ComputerUseError(`expected a number for ${name}, got "${s}"`, { code: ErrorCode.INVALID_PARAMS });
  return n;
}

function windowOpt() {
  return opt.window !== undefined ? { window_id: opt.window } : {};
}

async function cmdClick() {
  const [x, y] = pos;
  const a = { type: "click", ...windowOpt() };
  if (x !== undefined && y !== undefined) {
    a.x = numArg(x, "x");
    a.y = numArg(y, "y");
  }
  if (opt.button) a.button = opt.button;
  if (opt.count) a.count = opt.count;
  await runActions([a]);
}

async function cmdMove() {
  const [x, y] = pos;
  await runActions([{ type: "move", x: numArg(x, "x"), y: numArg(y, "y"), ...windowOpt() }]);
}

async function cmdType() {
  const text = pos.join(" ");
  if (!text) throw new ComputerUseError("usage: computer-use type <text>", { code: ErrorCode.INVALID_PARAMS });
  await runActions([{ type: "type_text", text, ...windowOpt() }]);
}

async function cmdKey() {
  const key = pos[0];
  if (!key) throw new ComputerUseError("usage: computer-use key <chord>  e.g. ctrl+a", { code: ErrorCode.INVALID_PARAMS });
  await runActions([{ type: "press_key", key, ...windowOpt() }]);
}

async function cmdScroll() {
  const [direction, pixels] = pos;
  if (!direction) throw new ComputerUseError("usage: computer-use scroll <up|down|left|right> [pixels] [--at x,y]", { code: ErrorCode.INVALID_PARAMS });
  const a = { type: "scroll", direction, ...(pixels ? { pixels: numArg(pixels, "pixels") } : {}), ...windowOpt() };
  if (opt.x !== undefined) {
    a.x = opt.x;
    a.y = opt.y;
  }
  await runActions([a]);
}

async function cmdDrag() {
  const [x1, y1, x2, y2] = pos;
  await runActions([
    {
      type: "drag",
      path: [
        { x: numArg(x1, "x1"), y: numArg(y1, "y1") },
        { x: numArg(x2, "x2"), y: numArg(y2, "y2") },
      ],
      ...windowOpt(),
    },
  ]);
}

async function cmdAct() {
  let text = pos.join(" ");
  if (text === "-" || !text) text = fs.readFileSync(0, "utf8");
  let parsed;
  try {
    parsed = JSON.parse(text);
  } catch (e) {
    throw new ComputerUseError(`invalid JSON for act: ${e.message}`, { code: ErrorCode.INVALID_PARAMS });
  }
  const actions = Array.isArray(parsed) ? parsed : parsed.actions ?? [parsed];
  const stopOnError = parsed && !Array.isArray(parsed) && parsed.stop_on_error === false ? false : true;
  await runActions(actions, { stopOnError });
}

async function cmdObserve() {
  const client = await connect();
  const fps = Number.isFinite(opt.fps) && opt.fps > 0 ? opt.fps : 2;
  const seconds = Number.isFinite(opt.seconds) && opt.seconds > 0 ? opt.seconds : 5;
  const info = await client.observeStart({ fps, ...(opt.window !== undefined ? { window_id: opt.window } : {}) });
  if (flags.json) out(JSON.stringify(info));
  else out(c.gray(`observing at ${info.fps} fps (${info.interval_ms} ms) — ${seconds}s, ctrl-c to stop`));
  let frames = 0;
  const unsub = client.subscribe((ev) => {
    if (ev.type === "obs.frame") {
      frames++;
      if (flags.json) out(JSON.stringify(ev));
      else out(`${c.gray("#" + String(ev.seq).padStart(4, "0"))}  ${ev.changed ? c.green("changed") : c.gray("same   ")}  ${ev.width ?? "?"}×${ev.height ?? "?"}  ${formatBytes(ev.bytes)}  ${ev.path}`);
    } else if (ev.type === "obs.error" && !flags.json) {
      errOut(c.yellow(`obs error: ${ev.message}`));
    }
  });
  await new Promise((r) => setTimeout(r, Math.max(1, seconds) * 1000));
  unsub();
  await client.observeStop().catch(() => {});
  client.close();
  if (!flags.json) out(c.gray(`${frames} frame(s)`));
}

async function cmdStatusSet() {
  const [state, ...label] = pos;
  const client = await connect();
  await client.setStatus(state, label.join(" ") || undefined);
  client.close();
  out(c.green(`status set to ${state}`));
}

async function cmdCancel() {
  const client = await connect();
  await client.cancel();
  client.close();
  out(c.green("cancel signalled"));
}

async function cmdAudit() {
  const client = await connect();
  const res = await client.auditTail(opt.n ?? 20);
  client.close();
  if (flags.json) return out(JSON.stringify(res, null, 2));
  if (!res.lines.length) return out(c.yellow("audit log is empty"));
  for (const l of res.lines) {
    out(`${c.gray(l.ts ?? "")}  ${l.ok ? c.green("ok  ") : c.red("fail")}  ${String(l.type ?? "").padEnd(18)} ${String(l.ms ?? "").padStart(5)}ms  ${l.error ? c.red(l.error) : ""}`);
  }
}

// ------------------------------------------------------------------ flows + reader (text-first, no screenshots)

function parseFlowArg(raw) {
  let src = raw;
  if (src === undefined || src === "-") src = fs.readFileSync(0, "utf8");
  let v;
  try {
    v = JSON.parse(src);
  } catch (e) {
    throw new ComputerUseError(`flow: invalid JSON: ${e.message}`, { code: ErrorCode.INVALID_PARAMS });
  }
  if (Array.isArray(v)) return { steps: v };
  if (v && typeof v === "object" && Array.isArray(v.steps)) return v;
  throw new ComputerUseError('flow: expected a JSON array of steps or {"steps": [...]}', { code: ErrorCode.INVALID_PARAMS });
}

async function cmdFlow() {
  const flow = parseFlowArg(pos[0]);
  if (opt.window !== undefined && flow.window_id === undefined) flow.window_id = opt.window;
  const client = await connect();
  const res = await client.flow(flow);
  client.close();
  if (flags.json) {
    out(JSON.stringify(res, null, 2));
    if (!res.ok) process.exitCode = 1;
    return;
  }
  out(c.gray("◆ flow  ") + (res.ok ? c.green("ok") : c.red("FAILED")) + c.gray(`  ${msHuman(res.ms)}  window ${res.window_id}`));
  for (const s of res.steps) {
    const mark = s.ok ? c.green("ok  ") : c.red("fail");
    // sorted-key JSON so the Node and Rust CLIs print identical strings
    const detail = s.ok
      ? s.output && Object.keys(s.output).length
        ? c.gray(stableStringify(s.output))
        : ""
      : c.red(`${s.error.code}: ${s.error.message}`);
    out(`  [${String(s.index).padStart(2)}] ${String(s.op ?? "?").padEnd(10)} ${mark} ${String(s.ms).padStart(6)}ms  ${detail}`);
  }
  if (res.data && res.data.text !== undefined) {
    out("");
    out(c.gray("--- text ---"));
    out(res.data.text);
  }
  if (res.data && Array.isArray(res.data.matches)) out(c.gray("matches: ") + JSON.stringify(res.data.matches));
  if (res.data && Array.isArray(res.data.screenshots)) for (const s of res.data.screenshots) out(c.gray("screenshot: ") + s.path);
  if (!res.ok) process.exitCode = 1;
}

async function cmdText() {
  const windowId = pos[0] !== undefined ? Number(pos[0]) : opt.window;
  if (pos[0] !== undefined && !Number.isFinite(Number(pos[0]))) {
    throw new ComputerUseError(`window id must be a number, got "${pos[0]}"`, { code: ErrorCode.INVALID_PARAMS });
  }
  const client = await connect();
  const res = await client.pageRead({ window_id: windowId, ...(Number.isFinite(opt.max) ? { max_lines: opt.max } : {}) });
  client.close();
  if (flags.json) return out(JSON.stringify(res, null, 2));
  out(c.gray(`◆ text ${res.window_id}  ${res.title ?? ""}${res.truncated ? "  (truncated)" : ""}  ${res.lines} lines`));
  if (res.url) out(c.gray(`  url ${res.url}`));
  out("");
  out(res.text || c.yellow("(no readable text)"));
}

async function cmdFind() {
  const query = pos.join(" ");
  if (!query) throw new ComputerUseError("usage: computer-use find <text> [--window ID]", { code: ErrorCode.INVALID_PARAMS });
  const client = await connect();
  const res = await client.pageFind({ query, ...windowOpt() });
  client.close();
  if (flags.json) return out(JSON.stringify(res, null, 2));
  out(c.gray(`◆ find "${query}"  window ${res.window_id}  ${res.count} match(es)`));
  for (const m of res.matches) {
    out(
      `  ${m.role} "${m.name}"` +
        (m.value ? ` = "${m.value}"` : "") +
        (m.element_id ? c.gray(`  id=${m.element_id}`) : "") +
        (m.actions && m.actions.length ? c.gray(`  actions=[${m.actions.join(",")}]`) : "")
    );
  }
}

async function cmdClickText() {
  const needle = pos.join(" ");
  if (!needle) throw new ComputerUseError("usage: computer-use click-text <text> [--window ID]", { code: ErrorCode.INVALID_PARAMS });
  const client = await connect();
  const res = await client.flow({ ...windowOpt(), steps: [{ click_text: needle }] });
  client.close();
  if (flags.json) {
    out(JSON.stringify(res, null, 2));
    if (!res.ok) process.exitCode = 1;
    return;
  }
  const s = res.steps[0] ?? {};
  if (s.ok) out(c.green("clicked ") + `"${s.output?.clicked ?? needle}"` + c.gray(`  (${s.output?.role ?? "?"})  ${msHuman(res.ms)}`));
  else {
    out(c.red(`click-text failed: ${s.error?.code}: ${s.error?.message}`));
    process.exitCode = 1;
  }
}

async function cmdDaemon() {
  const sub = pos[0] ?? "status";
  if (sub === "logs") {
    const f = path.join(logsDir(), "daemon.log");
    if (!fs.existsSync(f)) return out(c.yellow("no daemon log yet"));
    const lines = fs.readFileSync(f, "utf8").trim().split("\n");
    out(lines.slice(-(opt.n ?? 30)).join("\n"));
    return;
  }
  if (sub === "stop") {
    try {
      const client = await ComputerUseClient.connect({ socketPath: flags.socket });
      await client.shutdown();
      client.close();
      out(c.green("daemon stopped"));
    } catch {
      out(c.yellow("daemon not running"));
    }
    return;
  }
  if (sub === "start") {
    const client = await connect(true);
    const h = await client.hello();
    client.close();
    out(c.green(`daemon running (pid ${h.pid}, backend ${h.backend.id})`));
    return;
  }
  // status
  try {
    const client = await ComputerUseClient.connect({ socketPath: flags.socket });
    const h = await client.hello();
    client.close();
    out(`running  pid ${h.pid}  backend ${h.backend.id}  socket ${h.runtime_dir}/computer-used.sock`);
  } catch {
    out("not running");
    process.exitCode = 1;
  }
}

async function cmdDoctor() {
  const checks = [];
  const add = (name, ok, detail) => checks.push({ name, ok, detail });
  add("node version", process.versions.node.split(".")[0] >= 20, process.version);
  add("runtime dir", fs.existsSync(runtimeDir()), runtimeDir());
  add("state dir", fs.existsSync(stateDir()), stateDir());
  add("config file", fs.existsSync(configPath()), fs.existsSync(configPath()) ? configPath() : "(defaults in use)");
  add("DISPLAY", !!process.env.DISPLAY, process.env.DISPLAY ?? "(unset)");
  let h = null;
  try {
    const client = await ComputerUseClient.connect({ socketPath: flags.socket });
    h = await client.hello();
    client.close();
    add("daemon", true, `pid ${h.pid}  ${h.backend.id}`);
    add("backend native", !!h.backend.native, h.backend.id);
  } catch {
    add("daemon", false, "not running (will auto-start on use)");
  }
  if (flags.json) return out(JSON.stringify({ checks }, null, 2));
  for (const ch of checks) out(`${ch.ok ? c.green("✔") : c.yellow("•")} ${ch.name.padEnd(16)} ${c.gray(ch.detail)}`);
}

async function cmdDemo() {
  // A quick tour of the mock backend (works everywhere).
  const client = await connect();
  const h = await client.hello();
  const wins = await client.listWindows();
  const target = wins.windows.find((w) => w.window_type === "normal") ?? wins.windows[0];
  out(`backend ${h.backend.id}: ${wins.count} window(s); target: ${target.title}`);
  const res = await client.act([
    { type: "activate_window", window_id: target.id },
    { type: "click", element_id: `m:${target.id}:search`, window_id: target.id },
    { type: "type_text", text: "computer-use demo", window_id: target.id },
  ]);
  out(`actions: ${res.ok ? "ok" : "FAILED"}`);
  out(c.green("demo done"));
  client.close();
}

// ------------------------------------------------------------------ help
function printHelp(topic) {
  out(`${c.accent("◆")} ${c.bold("computer-use")} ${c.gray("v" + VERSION)}  —  computer use for any harness

${c.accent(c.bold("USAGE"))}
  computer-use <command> [args] [--json] [--socket PATH] [--timeout MS] [--no-spawn]

${c.accent(c.bold("OBSERVE"))}
  status                        daemon + session status
  windows | ls                  list windows
  state [window_id] [--query Q] [--no-shot]   window accessibility tree + screenshot path
  text [window_id] [--max N]    readable page text (AX tree, no screenshot): "what does this window say?"
  find <text> [--window ID]     text-addressable element lookup (role, element_id, actions)
  flow '<json>' | flow -        one-call recipe: goto/wait/read/extract/click_text/click/key/type/screenshot/sleep
  click-text <text>             click the element whose label matches (no coordinates needed)
  shot [window_id] [-o FILE]    screenshot (saved, path printed)
  observe [--fps N] [--seconds S] [--window ID]   stream observation frames
  apps                          list launchable apps

${c.accent(c.bold("ACT"))}
  click <x> <y> [--window ID]       (add --button left|right|middle, --count N)
  move <x> <y>                  move pointer
  type <text...>                type text
  key <chord>                   press key chord (e.g. "ctrl+a", "Return")
  scroll <up|down|left|right> [pixels] [--at x,y]
  drag <x1> <y1> <x2> <y2> [--window ID]
  launch <app>                  launch app
  act '<json>' | act -          run raw action(s) JSON (array or {actions:[…]})
  cancel                        signal user takeover (stops current batch)

${c.accent(c.bold("SESSION"))}
  status-set <state> [label]    idle|watching|acting|paused

${c.accent(c.bold("DAEMON"))}
  daemon start|stop|status|logs [-n N]
  audit [--n N]                 recent audited actions
  doctor                        environment check
  demo                          run the mock tour (mock backend only)

${c.accent(c.bold("EXAMPLES"))}
  computer-use windows
  computer-use state 1001 --query "Search"
  computer-use click 640 360 --window 1001
  computer-use type "hello world"; computer-use key Return

Environment: COMPUTER_USE_RUNTIME_DIR, COMPUTER_USE_STATE_DIR, COMPUTER_USE_CONFIG_DIR,
             COMPUTER_USE_BACKEND (auto|mock|vendor-linux|helper), COMPUTER_USE_LINUX_BIN, COMPUTER_USE_LOG.
`);
}
