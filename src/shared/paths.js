/**
 * Filesystem layout. Everything Computer Use writes lives under:
 *
 *   runtime (0600 dir, ephemeral):  socket, daemon.json, frames/
 *   state   (persistent):           logs/, audit.jsonl
 *   config  (persistent):           config.json
 *
 * All three roots can be redirected (COMPUTER_USE_RUNTIME_DIR, COMPUTER_USE_STATE_DIR,
 * COMPUTER_USE_CONFIG_DIR) which is how tests and sandboxes isolate themselves.
 */
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { ensureDir } from "./util.js";

export function uid() {
  return typeof process.getuid === "function" ? process.getuid() : 0;
}

/** FNV-1a 32-bit over UTF-8 bytes (must match paths.rs / computer_use_client.py). */
function fnv1a32(text) {
  let h = 0x811c9dc5;
  for (const b of Buffer.from(text, "utf8")) {
    h ^= b;
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h >>> 0;
}

/**
 * Per-user named-pipe name (Node's net module uses named pipes for IPC on Windows).
 * When COMPUTER_USE_RUNTIME_DIR is set, a short hash of it is appended so sandboxes
 * and test suites get their own pipe, mirroring the unix socket living in the
 * runtime dir.
 */
export function winPipeName(runtimeDirOverride) {
  let user = "default";
  try {
    const u = os.userInfo().username;
    if (u) user = String(u).replace(/[^A-Za-z0-9_.-]/g, "_");
  } catch {
    /* ignore */
  }
  let name = `computer-use-${user}`;
  const rt = runtimeDirOverride ?? process.env.COMPUTER_USE_RUNTIME_DIR;
  if (rt) {
    const norm = String(rt).replace(/[\\/]+$/, "") || "/";
    name += `-${fnv1a32(norm).toString(16).padStart(8, "0")}`;
  }
  return `\\\\.\\pipe\\${name}`;
}

export function runtimeDir() {
  if (process.env.COMPUTER_USE_RUNTIME_DIR) return process.env.COMPUTER_USE_RUNTIME_DIR;
  if (process.env.XDG_RUNTIME_DIR) return path.join(process.env.XDG_RUNTIME_DIR, "computer-use");
  return path.join(os.tmpdir(), `computer-use-${uid()}`);
}

export function stateDir() {
  if (process.env.COMPUTER_USE_STATE_DIR) return process.env.COMPUTER_USE_STATE_DIR;
  const base = process.env.XDG_STATE_HOME || path.join(os.homedir(), ".local", "state");
  return path.join(base, "computer-use");
}

export function configDir() {
  if (process.env.COMPUTER_USE_CONFIG_DIR) return process.env.COMPUTER_USE_CONFIG_DIR;
  const base = process.env.XDG_CONFIG_HOME || path.join(os.homedir(), ".config");
  return path.join(base, "computer-use");
}

export function socketPath() {
  // Windows local IPC is a named pipe, not a filesystem socket.
  if (process.platform === "win32") return winPipeName();
  return path.join(runtimeDir(), "computer-used.sock");
}

export function daemonInfoPath() {
  return path.join(runtimeDir(), "daemon.json");
}

export function framesDir() {
  return path.join(runtimeDir(), "frames");
}

export function logsDir() {
  return path.join(stateDir(), "logs");
}

export function auditPath() {
  return path.join(stateDir(), "audit.jsonl");
}

export function configPath() {
  if (process.env.COMPUTER_USE_CONFIG) return process.env.COMPUTER_USE_CONFIG;
  return path.join(configDir(), "config.json");
}

export function packageRoot() {
  // src/shared/paths.js -> repo root is two levels up
  return path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
}

export function ensureRuntimeLayout() {
  ensureDir(runtimeDir());
  ensureDir(framesDir());
  ensureDir(stateDir());
  ensureDir(logsDir());
  ensureDir(configDir());
  return { runtimeDir: runtimeDir(), stateDir: stateDir(), configDir: configDir() };
}

export function daemonInfoExists() {
  return fs.existsSync(daemonInfoPath());
}
