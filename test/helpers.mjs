/**
 * Shared helpers for the node:test suite.
 */
import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { winPipeName } from "../src/shared/paths.js";

export const ROOT = fileURLToPath(new URL("..", import.meta.url));
export const DAEMON_MAIN = path.join(ROOT, "src", "daemon", "main.js");
export const MCP_MAIN = path.join(ROOT, "src", "mcp", "main.js");
export const CLI_MAIN = path.join(ROOT, "src", "cli", "computer-use.js");

/** Daemon endpoint for a child env: unix socket path on POSIX, named pipe on Windows. */
export function endpointFor(env) {
  if (process.platform === "win32") return winPipeName(env.COMPUTER_USE_RUNTIME_DIR);
  return path.join(env.COMPUTER_USE_RUNTIME_DIR, "computer-used.sock");
}

/** Create an isolated runtime/state/config directory set and matching env. */
export function makeTempEnv(extra = {}) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "computer-use-test-"));
  const env = {
    ...process.env,
    COMPUTER_USE_RUNTIME_DIR: path.join(dir, "rt"),
    COMPUTER_USE_STATE_DIR: path.join(dir, "st"),
    COMPUTER_USE_CONFIG_DIR: path.join(dir, "cfg"),
    COMPUTER_USE_BACKEND: "mock",
    NO_COLOR: "1",
    ...extra,
  };
  return { dir, env };
}

export function cleanupTemp(dir) {
  try {
    fs.rmSync(dir, { recursive: true, force: true });
  } catch {
    /* ignore */
  }
}

export async function waitFor(predicate, { timeoutMs = 6000, intervalMs = 40, what = "condition" } = {}) {
  const end = Date.now() + timeoutMs;
  for (;;) {
    try {
      const v = await predicate();
      if (v) return v;
    } catch {
      /* keep waiting */
    }
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, intervalMs));
  }
}

/**
 * Start a foreground daemon process for the given env and wait until its
 * socket answers. Returns {proc, output(), stop()}.
 */
export async function startDaemon(env, extraArgs = []) {
  const proc = spawn(process.execPath, [DAEMON_MAIN, ...extraArgs], { env, stdio: ["ignore", "pipe", "pipe"] });
  let out = "";
  proc.stdout.on("data", (d) => (out += d));
  proc.stderr.on("data", (d) => (out += d));
  const infoFile = path.join(env.COMPUTER_USE_RUNTIME_DIR, "daemon.json");
  const sockFile = path.join(env.COMPUTER_USE_RUNTIME_DIR, "computer-used.sock");
  await waitFor(() => fs.existsSync(infoFile) && (process.platform === "win32" || fs.existsSync(sockFile)), {
    what: "daemon startup",
    timeoutMs: 8000,
  });
  return {
    proc,
    output: () => out,
    async stop() {
      if (proc.exitCode !== null) return;
      // Windows has no POSIX signals: proc.kill() is TerminateProcess and skips
      // the daemon's shutdown path (which clears session-scoped frames), so ask
      // it to shut down over the socket first — the same path `daemon stop` uses.
      if (process.platform === "win32") {
        try {
          const { ensureDaemon } = await import("../src/sdk/client.mjs");
          const { client } = await ensureDaemon({ socketPath: endpointFor(env), spawnIfMissing: false });
          try {
            await client.shutdown();
          } catch {
            /* already gone */
          }
          client.close();
        } catch {
          /* fall through to kill */
        }
        const exited = await new Promise((resolve) => {
          if (proc.exitCode !== null) return resolve(true);
          const t = setTimeout(() => resolve(false), 3000);
          proc.once("exit", () => {
            clearTimeout(t);
            resolve(true);
          });
        });
        if (exited) return;
      }
      proc.kill("SIGTERM");
      await new Promise((resolve) => {
        const t = setTimeout(() => {
          try {
            proc.kill("SIGKILL");
          } catch {
            /* ignore */
          }
          resolve();
        }, 3000);
        proc.once("exit", () => {
          clearTimeout(t);
          resolve();
        });
      });
    },
  };
}

/** Start the MCP server as a child and return a tiny JSON-RPC client. */
export function startMcp(env) {
  const proc = spawn(process.execPath, [MCP_MAIN], { env, stdio: ["pipe", "pipe", "pipe"] });
  let buf = "";
  let nextId = 1;
  const pending = new Map();
  const notifications = [];
  let stderr = "";
  proc.stderr.on("data", (d) => (stderr += d));
  proc.stdout.setEncoding("utf8");
  proc.stdout.on("data", (chunk) => {
    buf += chunk;
    let nl;
    while ((nl = buf.indexOf("\n")) >= 0) {
      const line = buf.slice(0, nl).trim();
      buf = buf.slice(nl + 1);
      if (!line) continue;
      let msg;
      try {
        msg = JSON.parse(line);
      } catch {
        continue;
      }
      if (msg.id !== undefined && pending.has(msg.id)) {
        const p = pending.get(msg.id);
        pending.delete(msg.id);
        p(msg);
      } else notifications.push(msg);
    }
  });
  return {
    proc,
    notifications,
    stderr: () => stderr,
    request(method, params, timeoutMs = 20000) {
      const id = nextId++;
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => {
          pending.delete(id);
          reject(new Error(`mcp request timeout: ${method}`));
        }, timeoutMs);
        pending.set(id, (msg) => {
          clearTimeout(timer);
          resolve(msg);
        });
        proc.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n");
      });
    },
    notify(method, params) {
      proc.stdin.write(JSON.stringify({ jsonrpc: "2.0", method, params }) + "\n");
    },
    async close() {
      proc.stdin.end();
      await new Promise((resolve) => {
        const t = setTimeout(() => {
          try {
            proc.kill("SIGKILL");
          } catch {
            /* ignore */
          }
          resolve();
        }, 2000);
        proc.once("exit", () => {
          clearTimeout(t);
          resolve();
        });
      });
    },
  };
}
