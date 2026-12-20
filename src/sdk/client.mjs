/**
 * Computer Use Node client — zero-dependency JSON-RPC over the daemon's unix
 * socket. This is the transport the CLI and the MCP server are built on, and
 * it is the SDK for custom harnesses:
 *
 *   import { ensureDaemon } from "computer-use/client";
 *   const { client } = await ensureDaemon();     // auto-starts the daemon
 *   const { windows } = await client.listWindows();
 *   const st = await client.windowState({ window_id: windows[0].id });
 *   await client.act([{ type: "click", x: 200, y: 160 }]);
 */
import fs from "node:fs";
import net from "node:net";
import { fileURLToPath } from "node:url";
import { daemonInfoPath, socketPath } from "../shared/paths.js";
import { ErrorCode, ComputerUseError } from "../shared/errors.js";
import { sleep } from "../shared/util.js";

const DAEMON_MAIN = fileURLToPath(new URL("../daemon/main.js", import.meta.url));

export class ComputerUseClient {
  /** @param {{socketPath?: string, timeoutMs?: number}} [opts] */
  constructor(opts = {}) {
    this.socketPath = opts.socketPath || socketPath();
    this.timeoutMs = opts.timeoutMs ?? 60000;
    this.sock = null;
    this.buf = "";
    this.nextId = 1;
    this.pending = new Map();
    this.subscribers = new Set();
    this.closed = false;
  }

  static async connect(opts = {}) {
    const c = new ComputerUseClient(opts);
    await c.connect();
    return c;
  }

  connect() {
    return new Promise((resolve, reject) => {
      const s = net.createConnection(this.socketPath);
      s.setEncoding("utf8");
      const onErr = (err) => {
        s.destroy();
        reject(
          new ComputerUseError(`daemon not reachable at ${this.socketPath}`, {
            code: ErrorCode.DAEMON_UNAVAILABLE,
            cause: err,
          })
        );
      };
      s.once("error", onErr);
      s.once("connect", () => {
        s.removeListener("error", onErr);
        s.on("error", () => {});
        this.sock = s;
        s.on("data", (chunk) => this._onData(chunk));
        s.on("close", () => this._onClose());
        resolve();
      });
    });
  }

  _onData(chunk) {
    this.buf += chunk;
    for (;;) {
      const nl = this.buf.indexOf("\n");
      if (nl === -1) return;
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
        if (msg.error) {
          const data = msg.error.data ?? {};
          p.reject(
            new ComputerUseError(msg.error.message || "request failed", {
              code: data.code ?? ErrorCode.INTERNAL,
              rpcCode: msg.error.code,
              data,
            })
          );
        } else p.resolve(msg.result);
      } else if (msg.method === "event" && msg.params) {
        for (const fn of this.subscribers) {
          try {
            fn(msg.params);
          } catch {
            /* subscriber errors must not break the socket */
          }
        }
      }
    }
  }

  _onClose() {
    for (const { reject, timer } of this.pending.values()) {
      clearTimeout(timer);
      reject(new ComputerUseError("daemon connection closed", { code: ErrorCode.DAEMON_UNAVAILABLE }));
    }
    this.pending.clear();
    this.sock = null;
  }

  /**
   * @param {string} method
   * @param {any} [params]
   * @param {{timeoutMs?: number}} [opts]
   */
  call(method, params = {}, opts = {}) {
    if (!this.sock) {
      return Promise.reject(new ComputerUseError("not connected", { code: ErrorCode.DAEMON_UNAVAILABLE }));
    }
    const id = this.nextId++;
    const ms = opts.timeoutMs ?? this.timeoutMs;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new ComputerUseError(`request timed out after ${ms}ms: ${method}`, { code: ErrorCode.TIMEOUT }));
      }, ms);
      this.pending.set(id, { resolve, reject, timer });
      try {
        this.sock.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n");
      } catch (err) {
        clearTimeout(timer);
        this.pending.delete(id);
        reject(new ComputerUseError(`failed to send request: ${err.message}`, { code: ErrorCode.DAEMON_UNAVAILABLE }));
      }
    });
  }

  /** Subscribe to daemon events ({"type":"obs.frame",...}). Returns an unsubscribe fn. */
  subscribe(fn) {
    this.subscribers.add(fn);
    if (!this._evSubscribed && this.sock) {
      this._evSubscribed = true;
      this.call("events.subscribe").catch(() => {
        this._evSubscribed = false;
      });
    }
    return () => this.subscribers.delete(fn);
  }

  close() {
    this.closed = true;
    try {
      this.sock?.end();
      this.sock?.destroy();
    } catch {
      /* ignore */
    }
    this.sock = null;
  }

  // ---------------------------------------------------------------- typed helpers
  hello() {
    return this.call("system.hello");
  }
  ping() {
    return this.call("system.ping");
  }
  backendInfo() {
    return this.call("backend.info");
  }
  listWindows() {
    return this.call("windows.list");
  }
  windowState(params = {}) {
    return this.call("window.state", params, { timeoutMs: 120000 });
  }
  screenshot(params = {}) {
    return this.call("screenshot", params);
  }
  frameGet(seq) {
    return this.call("frame.get", { seq });
  }
  /** @param {object[]} actions @param {{stopOnError?: boolean, timeoutMs?: number}} [opts] */
  act(actions, opts = {}) {
    return this.call(
      "act",
      { actions, stop_on_error: opts.stopOnError !== false },
      { timeoutMs: opts.timeoutMs ?? 300000 }
    );
  }
  apps() {
    return this.call("apps.list");
  }
  launchApp(app) {
    return this.call("apps.launch", { app });
  }
  observeStart(params = {}) {
    return this.call("observe.start", params);
  }
  observeStop() {
    return this.call("observe.stop");
  }
  observeLatest() {
    return this.call("observe.latest");
  }
  setStatus(state, label) {
    return this.call("status.set", { state, ...(label ? { label } : {}) });
  }
  cancel() {
    return this.call("input.cancel");
  }
  auditTail(n = 20) {
    return this.call("audit.tail", { n });
  }
  pageRead(params = {}) {
    return this.call("page.read", params, { timeoutMs: 120000 });
  }
  pageFind(params = {}) {
    return this.call("page.find", params, { timeoutMs: 120000 });
  }
  /** Run a flow (compound daemon-side recipe) — see flow.run in docs/PROTOCOL.md */
  flow(params = {}) {
    return this.call("flow.run", params, { timeoutMs: params.timeoutMs ?? 300000 });
  }
  subscribeEvents() {
    return this.call("events.subscribe");
  }
  shutdown() {
    return this.call("system.shutdown");
  }

  /** Resolve when an event matching `predicate` arrives (used by tests/scripts). */
  waitForEvent(predicate, { timeoutMs = 5000 } = {}) {
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        unsub();
        reject(new ComputerUseError("timed out waiting for event", { code: ErrorCode.TIMEOUT }));
      }, timeoutMs);
      const unsub = this.subscribe((ev) => {
        let ok = false;
        try {
          ok = predicate(ev);
        } catch {
          ok = false;
        }
        if (ok) {
          clearTimeout(timer);
          unsub();
          resolve(ev);
        }
      });
    });
  }
}

export function readDaemonInfo() {
  try {
    return JSON.parse(fs.readFileSync(daemonInfoPath(), "utf8"));
  } catch {
    return null;
  }
}

/**
 * Connect to a running daemon, optionally starting one first.
 * @param {{socketPath?: string, spawnIfMissing?: boolean, timeoutMs?: number}} [opts]
 * @returns {Promise<{client: ComputerUseClient, spawned: boolean}>}
 */
export async function ensureDaemon(opts = {}) {
  const sock = opts.socketPath || socketPath();
  const timeoutMs = opts.timeoutMs ?? 20000;
  const tryConnect = async () => {
    const c = await ComputerUseClient.connect({ socketPath: sock });
    try {
      await c.hello();
      return c;
    } catch (err) {
      c.close();
      throw err;
    }
  };
  try {
    return { client: await tryConnect(), spawned: false };
  } catch (err) {
    if (opts.spawnIfMissing === false) throw err;
  }
  // Spawn a detached daemon and wait for the socket.
  try {
    // Loaded only when a daemon actually has to be started: node:child_process
    // costs ~4 ms of start-up and the common path (daemon already running)
    // never needs it.
    const { spawn } = await import("node:child_process");
    const child = spawn(process.execPath, [DAEMON_MAIN], { detached: true, stdio: "ignore", env: process.env });
    child.unref();
  } catch (err) {
    throw new ComputerUseError(`failed to spawn daemon: ${err.message}`, { code: ErrorCode.DAEMON_UNAVAILABLE });
  }
  const deadline = Date.now() + timeoutMs;
  let lastErr = null;
  while (Date.now() < deadline) {
    await sleep(120);
    try {
      return { client: await tryConnect(), spawned: true };
    } catch (err) {
      lastErr = err;
    }
  }
  throw new ComputerUseError(
    `daemon did not come up within ${timeoutMs}ms (socket ${sock}); check the log: ${process.env.XDG_STATE_HOME || "~/.local/state"}/computer-use/logs/daemon.log` +
      (lastErr ? ` (${lastErr.message})` : ""),
    { code: ErrorCode.DAEMON_UNAVAILABLE, cause: lastErr }
  );
}
