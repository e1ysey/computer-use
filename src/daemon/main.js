#!/usr/bin/env node
/**
 * computer-used — Computer Use daemon entry point.
 *
 *   computer-used              run in the foreground (logs to stderr if a TTY, else to file)
 *   computer-used --detach     spawn a detached daemon and return immediately
 *   computer-used --help
 *
 * Environment: COMPUTER_USE_BACKEND (auto|mock|vendor-linux|helper),
 *              COMPUTER_USE_RUNTIME_DIR, COMPUTER_USE_STATE_DIR, COMPUTER_USE_CONFIG_DIR,
 *              COMPUTER_USE_CONFIG, COMPUTER_USE_LOG (debug|info|warn|error).
 */
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";
import { VERSION, PROTOCOL } from "../shared/version.js";
import { createLogger } from "../shared/logger.js";
import { loadConfig } from "../shared/config.js";
import { daemonInfoPath, ensureRuntimeLayout, logsDir, readJsonFileSafe, socketPath } from "./main-helpers.js";
import { ComputerUseDaemon } from "./server.js";

const SELF = fileURLToPath(import.meta.url);
const args = process.argv.slice(2);

if (args.includes("--help") || args.includes("-h")) {
  printHelp();
  process.exit(0);
}
if (args.includes("--version")) {
  console.log(`computer-used ${VERSION} (protocol ${PROTOCOL})`);
  process.exit(0);
}
if (args.includes("--detach")) {
  detach();
  process.exit(0);
}

await runForeground();

// ---------------------------------------------------------------------------

function printHelp() {
  console.log(`computer-used — Computer Use daemon (v${VERSION}, ${PROTOCOL})

Usage:
  computer-used              run in the foreground
  computer-used --detach     start a detached daemon (logs -> state dir logs/daemon.log)
  computer-used --version
  computer-used --help

Environment:
  COMPUTER_USE_BACKEND         auto | mock | vendor-linux | helper
  COMPUTER_USE_LINUX_BIN         path to the Linux helper binary
  COMPUTER_USE_HELPER_CMD      command (argv) for the macOS/Windows helper
  COMPUTER_USE_RUNTIME_DIR     override the runtime dir (socket, daemon.json, frames)
  COMPUTER_USE_STATE_DIR       override the state dir (logs, audit.jsonl)
  COMPUTER_USE_CONFIG_DIR      override the config dir (config.json)
  COMPUTER_USE_LOG             debug | info | warn | error

The daemon listens on a unix socket ($XDG_RUNTIME_DIR/computer-use/computer-used.sock)
and a loopback HTTP port for the dashboard. Both are described in
$XDG_RUNTIME_DIR/computer-use/daemon.json.
`);
}

function detach() {
  // node:child_process is ~4 ms of start-up; only the --detach path needs it.
  const { spawn } = createRequire(import.meta.url)("node:child_process");
  ensureRuntimeLayout();
  const logFile = path.join(logsDir(), "daemon.log");
  const out = fs.openSync(logFile, "a", 0o600);
  const child = spawn(process.execPath, [SELF], {
    detached: true,
    stdio: ["ignore", out, out],
    env: { ...process.env, COMPUTER_USE_DETACHED: "1" },
    cwd: process.cwd(),
  });
  child.unref();
  console.log(`computer-used detaching (pid ${child.pid})`);
}

async function runForeground() {
  ensureRuntimeLayout();
  const logFile = path.join(logsDir(), "daemon.log");
  const log = createLogger("computer-used", {
    file: logFile,
    stderr: !!process.stderr.isTTY,
    level: process.env.COMPUTER_USE_LOG ?? "info",
  });

  // Already running? Probe the recorded HTTP port before we steal the socket.
  const existing = await probeExisting();
  if (existing) {
    log.info("daemon already running", existing);
    console.log(`computer-used already running (pid ${existing.pid})`);
    process.exit(0);
  }

  const config = loadConfig();
  if (process.env.COMPUTER_USE_BACKEND) config.backend = process.env.COMPUTER_USE_BACKEND;

  const daemon = new ComputerUseDaemon({ log, config });
  let stopping = false;
  const shutdown = async (sig) => {
    if (stopping) return;
    stopping = true;
    log.info("shutting down", { signal: sig });
    try {
      await daemon.stop();
    } catch (err) {
      log.warn("stop error", { error: err?.message });
    }
    process.exit(0);
  };
  process.on("SIGINT", () => shutdown("SIGINT"));
  process.on("SIGTERM", () => shutdown("SIGTERM"));
  process.on("unhandledRejection", (err) => log.error("unhandledRejection", { error: err?.message ?? String(err) }));
  process.on("uncaughtException", (err) => {
    log.error("uncaughtException", { error: err?.message, stack: err?.stack });
  });

  try {
    await daemon.start();
  } catch (err) {
    log.error("failed to start", { error: err?.message, code: err?.code });
    console.error(`computer-used: ${err?.message ?? err}`);
    process.exit(1);
  }
  log.info("ready", { socket: socketPath() });
  if (process.stderr.isTTY) {
    console.error(`computer-used ${VERSION} listening on ${socketPath()} (backend: ${daemon.backend.id}, http :${daemon.httpPort})`);
  }
}

async function probeExisting() {
  const info = readJsonFileSafe(daemonInfoPath());
  if (!info || !info.httpPort || !info.httpToken) return null;
  try {
    process.kill(info.pid, 0);
  } catch {
    return null;
  }
  try {
    const res = await fetch(`http://127.0.0.1:${info.httpPort}/api/state?token=${encodeURIComponent(info.httpToken)}`, {
      signal: AbortSignal.timeout(600),
    });
    if (res.ok) return { pid: info.pid, port: info.httpPort, backend: info.backend };
  } catch {
    /* not answering */
  }
  return null;
}
