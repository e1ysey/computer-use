/**
 * ComputerUseDaemon — the core process.
 *
 * Transports:
 *   • Unix-domain socket  (newline-delimited JSON-RPC 2.0; the CLI/MCP/SDK path)
 *   • Loopback HTTP       (SSE event hub + small REST API for the built-in
 *                          dashboard; bearer token required)
 *
 * State: Session (seq/status/subscribers), FrameStore (screenshots on disk),
 * AuditLog (JSONL), ObservationLoop (optional frame stream), Backend.
 */
import crypto from "node:crypto";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { VERSION, PROTOCOL } from "../shared/version.js";
import { ErrorCode, ComputerUseError, toRpcError } from "../shared/errors.js";
import { normalizeActions } from "../shared/protocol.js";
import { auditPath, configPath, daemonInfoPath, ensureRuntimeLayout, framesDir, runtimeDir, socketPath, stateDir } from "../shared/paths.js";
import { randomToken, nowMs, writeJsonFile, safeUnlink, ensureDir, matchPattern } from "../shared/util.js";
import { createBackend } from "./backends/index.js";
import { FrameStore } from "./frames.js";
import { Session } from "./session.js";
import { ObservationLoop } from "./observation.js";
import { AuditLog } from "./audit.js";
import { evaluatePolicy } from "./policy.js";
import { waitForSettle } from "./settle.js";
import { renderDashboard } from "./dashboard.js";
import { createHttpServer } from "./mini-http.js";
import { contentText, findNodes, pickClickable, pageUrl } from "./content.js";

const STATUS_STATES = new Set(["idle", "watching", "acting", "paused"]);
const MAX_BODY_BYTES = 1 << 20;
const FLOW_MUTATING = new Set(["goto", "key", "type", "click_text", "click", "scroll"]);

function clampInt(v, lo, hi, dflt) {
  const n = Number(v);
  if (!Number.isFinite(n)) return dflt;
  return Math.min(hi, Math.max(lo, Math.round(n)));
}

/**
 * Accept "1001" for window_id (models often send strings) and reject anything
 * that is not an integer: a silently ignored id used to fall back to the
 * focused window / whole desktop.
 */
function coerceWindowId(v) {
  if (v === undefined || v === null) return undefined;
  if (typeof v === "number" && Number.isInteger(v)) return v;
  if (typeof v === "string" && /^\s*-?\d+\s*$/.test(v)) return Number(v);
  throw new ComputerUseError("window_id must be an integer", { code: ErrorCode.INVALID_PARAMS, rpcCode: -32602 });
}

/** A flow step is {op: value} or {op: "name", ...params}; control steps carry their own keys. */
const FLOW_CONTROL_KEYS = {
  if: ["if", "then", "else"],
  until: ["until", "steps", "timeout_ms", "poll_ms", "max"],
  repeat: ["repeat", "steps"],
};
function normalizeFlowStep(step) {
  if (!step || typeof step !== "object" || Array.isArray(step)) return null;
  if (typeof step.op === "string") {
    const { op, ...rest } = step;
    return [op, rest];
  }
  const keys = Object.keys(step);
  if (keys.length === 1) return [keys[0], step[keys[0]]];
  for (const [op, allowed] of Object.entries(FLOW_CONTROL_KEYS)) {
    if (step[op] !== undefined && keys.every((k) => allowed.includes(k))) return [op, step];
  }
  return null;
}

/** How long a state read cached in passing may be reused (burst coalescing). */
const STATE_CACHE_TTL_MS = 1500;
/** How long the post-action prefetch stays valid — the agent thinks ~10 s between turns. */
const STATE_PREFETCH_TTL_MS = 30000;

export class ComputerUseDaemon {
  /**
   * @param {{log: any, config: any, env?: NodeJS.ProcessEnv}} args
   */
  constructor({ log, config, env = process.env }) {
    this.log = log;
    this.config = config;
    this.env = env;
    this.session = new Session({ log });
    this.frames = null;
    this.audit = null;
    this.backend = null;
    this.http = null;
    this.httpPort = 0;
    this.httpToken = randomToken();
    this.sockServer = null;
    this.sockConns = new Set();
    this.startedAt = 0;
    this.closing = false;
    // Short-lived observation cache: a text-read right after our own action is
    // served from a post-action prefetch instead of paying the helper round-trip again.
    this._stateCache = new Map();
    this._stateVer = 0;
  }

  // ------------------------------------------------------------------ lifecycle
  async start() {
    ensureRuntimeLayout();
    this.frames = new FrameStore(framesDir());
    this.frames.clear(); // frames are session-scoped: drop anything left by a previous run
    this.audit = new AuditLog(auditPath());
    this.backend = await createBackend({ config: this.config, log: this.log, runtimeDir: runtimeDir(), env: this.env });
    await this.startHttp();
    await this.startSocket();
    this.startedAt = nowMs();
    this.writeInfo();
    this.log.info("daemon started", {
      version: VERSION,
      backend: this.backend.id,
      native: this.backend.native,
      pid: process.pid,
      socket: socketPath(),
      httpPort: this.httpPort,
      runtimeDir: runtimeDir(),
    });
  }

  async stop() {
    if (this.closing) return;
    this.closing = true;
    try {
      this.session.observe?.stop("shutdown");
    } catch {
      /* ignore */
    }
    for (const sse of [...this.session.sseClients]) {
      try {
        sse.send({ type: "daemon.stopping", ts: nowMs() });
      } catch {
        /* ignore */
      }
    }
    try {
      await this.backend?.close();
    } catch {
      /* ignore */
    }
    if (this.http) {
      try {
        this.http.close();
        this.http.closeAllConnections?.();
      } catch {
        /* ignore */
      }
    }
    for (const c of this.sockConns) {
      try {
        c.socket.destroy();
      } catch {
        /* ignore */
      }
    }
    if (this.sockServer) {
      await new Promise((res) => this.sockServer.close(() => res()));
    }
    safeUnlink(socketPath());
    safeUnlink(daemonInfoPath());
    // Session is over: captured images are session-scoped, never kept on disk.
    try {
      this.frames?.clear();
    } catch {
      /* ignore */
    }
    this.log.info("daemon stopped");
  }

  writeInfo() {
    writeJsonFile(
      daemonInfoPath(),
      {
        version: VERSION,
        protocol: PROTOCOL,
        pid: process.pid,
        socket: socketPath(),
        httpPort: this.httpPort,
        httpToken: this.httpToken,
        backend: this.backend.id,
        native: this.backend.native,
        display: this.env.DISPLAY ?? this.env.WAYLAND_DISPLAY ?? null,
        startedAt: new Date().toISOString(),
      },
      { mode: 0o600 }
    );
  }

  // ------------------------------------------------------------------ HTTP (SSE + dashboard)
  startHttp() {
    return new Promise((resolve, reject) => {
      this.http = createHttpServer((req, res) => {
        this.handleHttp(req, res).catch((err) => {
          this.log.warn("http handler error", { error: err?.message });
          try {
            res.statusCode = 500;
            res.setHeader("content-type", "application/json");
            res.end(JSON.stringify({ error: "internal" }));
          } catch {
            /* ignore */
          }
        });
      });
      this.http.on("error", reject);
      this.http.listen(0, "127.0.0.1", () => {
        this.httpPort = this.http.address().port;
        resolve();
      });
    });
  }

  checkToken(token) {
    if (!token) return false;
    const a = Buffer.from(String(token));
    const b = Buffer.from(this.httpToken);
    return a.length === b.length && crypto.timingSafeEqual(a, b);
  }

  async readBody(req) {
    return new Promise((resolve, reject) => {
      let size = 0;
      const chunks = [];
      req.on("data", (c) => {
        size += c.length;
        if (size > MAX_BODY_BYTES) {
          reject(new ComputerUseError("request body too large", { code: ErrorCode.INVALID_REQUEST }));
          req.destroy();
          return;
        }
        chunks.push(c);
      });
      req.on("end", () => {
        if (chunks.length === 0) return resolve({});
        try {
          resolve(JSON.parse(Buffer.concat(chunks).toString("utf8")));
        } catch {
          reject(new ComputerUseError("invalid JSON body", { code: ErrorCode.PARSE_ERROR, rpcCode: -32700 }));
        }
      });
      req.on("error", reject);
    });
  }

  async handleHttp(req, res) {
    const u = new URL(req.url, "http://127.0.0.1");
    const token = u.searchParams.get("token") || (req.headers.authorization || "").replace(/^Bearer\s+/i, "");
    if (!this.checkToken(token)) {
      res.writeHead(401, { "content-type": "application/json" });
      res.end(JSON.stringify({ error: "unauthorized" }));
      return;
    }
    const sendJson = (status, obj) => {
      res.writeHead(status, { "content-type": "application/json", "cache-control": "no-store" });
      res.end(JSON.stringify(obj));
    };

    if (req.method === "GET" && u.pathname === "/") {
      res.writeHead(200, { "content-type": "text/html; charset=utf-8", "cache-control": "no-store" });
      res.end(renderDashboard(this.httpToken));
      return;
    }

    if (req.method === "GET" && u.pathname === "/events") {
      res.writeHead(200, {
        "content-type": "text/event-stream",
        "cache-control": "no-cache, no-transform",
        connection: "keep-alive",
        "x-accel-buffering": "no",
      });
      res.write(": computer-use events\n\n");
      const client = {
        send: (ev) => {
          try {
            res.write(`data: ${JSON.stringify(ev)}\n\n`);
          } catch {
            /* ignore */
          }
        },
      };
      this.session.addSse(client);
      // Snapshot first so a fresh subscriber knows the current status.
      client.send({ type: "status", state: this.session.status, label: this.session.statusLabel, ts: nowMs() });
      const ping = setInterval(() => {
        try {
          res.write(": ping\n\n");
        } catch {
          /* ignore */
        }
      }, 15000);
      ping.unref?.();
      req.on("close", () => {
        clearInterval(ping);
        this.session.removeSse(client);
      });
      return;
    }

    if (req.method === "GET" && u.pathname === "/api/state") {
      let windows = [];
      try {
        windows = await this.backend.listWindows();
      } catch {
        windows = [];
      }
      sendJson(200, {
        version: VERSION,
        backend: this.backend.id,
        ...this.session.snapshot(),
        windows,
        uptime_ms: nowMs() - this.startedAt,
      });
      return;
    }

    if (req.method === "GET" && u.pathname === "/api/frame/latest") {
      const lf = this.session.lastFrame;
      if (!lf) {
        sendJson(404, { error: "no frame yet" });
        return;
      }
      const f = await this.frames.read(lf.seq);
      if (!f) {
        sendJson(404, { error: "frame expired" });
        return;
      }
      res.writeHead(200, { "content-type": f.mime, "cache-control": "no-store" });
      res.end(f.bytes);
      return;
    }

    if (req.method === "POST" && u.pathname === "/cancel") {
      this.session.cancel("http");
      this.session.setStatus("idle");
      sendJson(200, { ok: true });
      return;
    }

    if (req.method === "POST" && u.pathname === "/status") {
      try {
        const body = await this.readBody(req);
        if (!STATUS_STATES.has(body.state)) throw new Error("state must be idle|watching|acting|paused");
        this.session.setStatus(body.state, body.label ?? null);
        sendJson(200, { ok: true });
      } catch (err) {
        sendJson(400, { ok: false, error: err.message });
      }
      return;
    }

    sendJson(404, { error: "not found" });
  }

  // ------------------------------------------------------------------ Unix socket / Windows named pipe JSON-RPC
  startSocket() {
    const sock = socketPath();
    const isWin = process.platform === "win32";
    if (!isWin) safeUnlink(sock); // Windows named pipes vanish when the last handle closes
    return new Promise((resolve, reject) => {
      this.sockServer = net.createServer((socket) => this.handleConn(socket));
      this.sockServer.once("error", reject);
      this.sockServer.listen(sock, () => {
        if (!isWin) {
          try {
            fs.chmodSync(sock, 0o600);
          } catch {
            /* ignore */
          }
        }
        resolve();
      });
    });
  }

  handleConn(socket) {
    socket.setEncoding("utf8");
    const conn = {
      socket,
      subscribed: false,
      send: (obj) => {
        try {
          socket.write(JSON.stringify(obj) + "\n");
        } catch {
          /* ignore */
        }
      },
    };
    this.sockConns.add(conn);
    let buf = "";
    socket.on("data", (chunk) => {
      buf += chunk;
      if (buf.length > 16 * 1024 * 1024) {
        // A client that never sends a newline must not grow the buffer forever.
        socket.destroy();
        return;
      }
      let nl;
      while ((nl = buf.indexOf("\n")) >= 0) {
        const line = buf.slice(0, nl).trim();
        buf = buf.slice(nl + 1);
        if (line) this.handleLine(conn, line);
      }
    });
    const cleanup = () => {
      this.sockConns.delete(conn);
      if (conn.subscribed) this.session.removeSubscriber(conn);
    };
    socket.on("close", cleanup);
    socket.on("error", cleanup);
  }

  async handleLine(conn, line) {
    let msg;
    try {
      msg = JSON.parse(line);
    } catch {
      conn.send({ jsonrpc: "2.0", id: null, error: { code: -32700, message: "Parse error" } });
      return;
    }
    if (!msg || typeof msg !== "object" || Array.isArray(msg) || msg.jsonrpc !== "2.0" || typeof msg.method !== "string") {
      conn.send({ jsonrpc: "2.0", id: msg && msg.id !== undefined ? msg.id : null, error: { code: -32600, message: "Invalid Request" } });
      return;
    }
    const isNotification = msg.id === undefined || msg.id === null;
    try {
      const result = await this.handleRpc(msg.method, msg.params ?? {}, { conn });
      if (!isNotification) conn.send({ jsonrpc: "2.0", id: msg.id, result });
    } catch (err) {
      if (!isNotification) conn.send({ jsonrpc: "2.0", id: msg.id, error: toRpcError(err) });
    }
  }

  // ------------------------------------------------------------------ RPC methods
  /**
   * @param {string} method
   * @param {any} params
   * @param {{conn: any}} ctx
   */
  async handleRpc(method, params, ctx) {
    switch (method) {
      case "system.hello":
        return {
          name: "computer-used",
          version: VERSION,
          protocol: PROTOCOL,
          pid: process.pid,
          uptime_ms: nowMs() - this.startedAt,
          backend: this.backend.info(),
          runtime_dir: runtimeDir(),
          state_dir: stateDir(),
          config_path: configPath(),
          http_port: this.httpPort,
          display: this.env.DISPLAY ?? this.env.WAYLAND_DISPLAY ?? null,
          session: this.session.snapshot(),
        };
      case "system.ping":
        return { pong: true, ts: nowMs() };
      case "system.shutdown":
        setTimeout(() => {
          this.stop().then(
            () => process.exit(0),
            () => process.exit(1)
          );
        }, 30);
        return { ok: true };
      case "backend.info":
        return this.backend.info();
      case "windows.list": {
        const windows = await this.backend.listWindows();
        return { windows, count: windows.length };
      }
      case "window.state":
        return this.rpcWindowState(params);
      case "screenshot":
        return this.rpcScreenshot(params);
      case "apps.list":
        return { apps: await this.backend.listApps() };
      case "apps.launch": {
        if (!params || typeof params.app !== "string" || !params.app) {
          throw new ComputerUseError("apps.launch: app is required", { code: ErrorCode.INVALID_PARAMS, rpcCode: -32602 });
        }
        const action = { type: "launch_app", app: params.app };
        const pol = evaluatePolicy(this.config.policy, action, null);
        if (!pol.allowed) throw new ComputerUseError(pol.reason, { code: ErrorCode.POLICY_DENIED });
        if (this.config.policy.dryRun) return { ok: true, dry_run: true };
        const t0 = nowMs();
        try {
          await this.backend.launchApp(params.app);
        } catch (err) {
          this.audit.append({ kind: "action", type: "launch_app", ok: false, ms: nowMs() - t0, window_id: null, error: err.message, action });
          throw err;
        }
        this.audit.append({ kind: "action", type: "launch_app", ok: true, ms: nowMs() - t0, window_id: null, action });
        return { ok: true };
      }
      case "act":
        return this.rpcAct(params);
      case "observe.start":
        return this.rpcObserveStart(params);
      case "observe.stop": {
        this.session.observe?.stop("rpc");
        return { ok: true };
      }
      case "observe.latest":
        return { frame: this.session.lastFrame };
      case "frame.get":
        return this.rpcFrameGet(params);
      case "events.subscribe":
        this.session.addSubscriber(ctx.conn);
        return { ok: true };
      case "input.cancel":
        this.session.cancel("rpc");
        this.session.setStatus("idle");
        return { ok: true };
      case "status.set": {
        if (!params || !STATUS_STATES.has(params.state)) {
          throw new ComputerUseError("status.set: state must be idle|watching|acting|paused", {
            code: ErrorCode.INVALID_PARAMS,
            rpcCode: -32602,
          });
        }
        this.session.setStatus(params.state, params.label ?? null);
        return { ok: true };
      }
      case "page.read":
        return this.rpcPageRead(params);
      case "page.find":
        return this.rpcPageFind(params);
      case "flow.run":
        return this.rpcFlow(params);
      case "policy.get":
        return { policy: this.config.policy };
      case "audit.tail":
        return { lines: this.audit.tail(params?.n ?? 20) };
      default:
        throw new ComputerUseError(`method not found: ${method}`, { code: ErrorCode.METHOD_NOT_FOUND, rpcCode: -32601 });
    }
  }

  async saveShot(shot, inline = false) {
    const seq = this.session.nextSeq();
    const meta = await this.frames.save(seq, shot.bytes);
    if (inline) meta.data_b64 = shot.bytes.toString("base64");
    return meta;
  }

  async rpcWindowState(params) {
    const include = params.include_screenshot !== false;
    const st = await this.backend.getWindowState({
      window_id: coerceWindowId(params.window_id),
      include_screenshot: include,
      query: params.query,
      follow_focused_modal: !!params.follow_focused_modal,
    });
    const inline = params.inline === true;
    const shots = [];
    for (const s of st.screenshots) shots.push(await this.saveShot(s, inline));
    return {
      window: st.window,
      ax: st.ax,
      ax_tree_source: st.ax_tree_source,
      screenshots: shots,
      ...(st.focused_modal ? { focused_modal: st.focused_modal } : {}),
    };
  }

  async rpcScreenshot(params) {
    const shot = await this.backend.getScreenshot({ window_id: coerceWindowId(params.window_id) });
    return await this.saveShot(shot, params.inline === true);
  }

  async rpcFrameGet(params) {
    const seq = Number(params?.seq);
    if (!Number.isInteger(seq) || seq < 0) {
      throw new ComputerUseError("frame.get: seq must be a non-negative integer", { code: ErrorCode.INVALID_PARAMS, rpcCode: -32602 });
    }
    const f = await this.frames.read(seq);
    if (!f) throw new ComputerUseError(`frame ${seq} not found (expired or unknown)`, { code: ErrorCode.INVALID_PARAMS, rpcCode: -32602 });
    return { seq, path: f.path, mime: f.mime, bytes: f.bytes.length, data_b64: f.bytes.toString("base64") };
  }

  rpcObserveStart(params = {}) {
    if (this.session.observe?.running) this.session.observe.stop("replaced");
    const loop = new ObservationLoop({
      backend: this.backend,
      session: this.session,
      store: this.frames,
      log: this.log,
      opts: {
        fps: params.fps ?? this.config.observe.fps,
        window_id: coerceWindowId(params.window_id) ?? null,
        jpeg_quality: params.jpeg_quality ?? this.config.observe.jpegQuality,
        max_width: params.max_width ?? this.config.observe.maxWidth,
      },
    });
    this.session.observe = loop;
    return loop.start();
  }

  /** Sleep `ms`, aborting early when input.cancel arrives. */
  async sleepCancellable(ms) {
    const end = nowMs() + ms;
    while (nowMs() < end) {
      if (this.session.cancelRequested) throw new ComputerUseError("cancelled by user", { code: ErrorCode.CANCELLED });
      await new Promise((r) => setTimeout(r, Math.min(25, Math.max(1, end - nowMs()))));
    }
    if (this.session.cancelRequested) throw new ComputerUseError("cancelled by user", { code: ErrorCode.CANCELLED });
  }

  async rpcAct(params) {
    const actions = normalizeActions(params?.actions, {
      max: this.config.limits.maxActionsPerCall,
      maxTextLength: this.config.limits.maxTextLength,
    });
    const stopOnError = params.stop_on_error !== false;
    const t0 = nowMs();
    const results = [];
    let allOk = true;
    this._stateVer++; // any action invalidates cached observations
    this.session.resetCancel();
    const prevStatus = this.session.status === "acting" ? "idle" : this.session.status;
    this.session.setStatus("acting");
    try {
      for (let i = 0; i < actions.length; i++) {
        const a = actions[i];
        if (this.session.cancelRequested) {
          results.push({ index: i, type: a.type, ok: false, ms: 0, error: { code: ErrorCode.CANCELLED, message: "cancelled by user" } });
          allOk = false;
          break;
        }
        const a0 = nowMs();
        try {
          let output = {};
          if (Array.isArray(this.config.policy?.denyActions) && this.config.policy.denyActions.includes(a.type)) {
            throw new ComputerUseError(`action type "${a.type}" is denied by policy.denyActions`, { code: ErrorCode.POLICY_DENIED });
          }
          if (a.type === "wait") {
            await this.sleepCancellable(a.ms);
            output = { waited_ms: a.ms };
          } else if (a.type === "settle") {
            // Settle is window-targeted: denyWindows/allowWindows apply (denyActions was checked above).
            const pol = await this.policyCheck(a);
            if (!pol.allowed) throw new ComputerUseError(pol.reason, { code: ErrorCode.POLICY_DENIED });
            // A settle timeout is information, not an error: `settled:false` in the output says so.
            output = await waitForSettle({
              backend: this.backend,
              window_id: a.window_id,
              max_ms: a.max_ms,
              quiet_ms: a.quiet_ms,
              poll_ms: a.poll_ms,
            });
          } else {
            const pol = await this.policyCheck(a);
            if (!pol.allowed) throw new ComputerUseError(pol.reason, { code: ErrorCode.POLICY_DENIED });
            if (this.config.policy?.dryRun) output = { dry_run: true };
            else output = (await this.backend.act(a)) ?? {};
          }
          const ms = nowMs() - a0;
          results.push({ index: i, type: a.type, ok: true, ms, ...(output && Object.keys(output).length ? { output } : {}) });
          this.audit.append({ kind: "action", type: a.type, ok: true, ms, window_id: a.window_id ?? null, action: a });
        } catch (err) {
          const ms = nowMs() - a0;
          allOk = false;
          const code = err.code ?? ErrorCode.ACTION_FAILED;
          results.push({ index: i, type: a.type, ok: false, ms, error: { code, message: err.message } });
          this.audit.append({ kind: "action", type: a.type, ok: false, ms, window_id: a.window_id ?? null, error: err.message, action: a });
          if (stopOnError) break;
        }
      }
    } finally {
      this.session.setStatus(prevStatus);
    }
    const total = nowMs() - t0;
    this.session.emit("act.done", { ok: allOk, executed: results.length, ms: total });
    // Warm the observation cache for the window(s) the batch touched so the
    // agent's next read is instant (the helper round-trip happens while it thinks).
    const touched = [...new Set(actions.map((a) => a.window_id).filter((v) => Number.isFinite(v)))];
    if (touched.length) for (const w of touched) this.prefetchState(w);
    else this.backend.listWindows().then((ws) => {
      const f = ws.find((w) => w.focused);
      if (f) this.prefetchState(f.id);
    }).catch(() => {});
    return { ok: allOk, results, ms: total };
  }

  /**
   * Policy decision for one action. The target window is resolved before the
   * gate — the backend's cache first, then a lookup that refreshes the window
   * list — so `denyWindows`/`allowWindows` cannot be skipped by a stale cache.
   */
  async policyCheck(action) {
    let win = null;
    if (action.window_id !== undefined) {
      win = this.backend.cachedWindow?.(action.window_id) ?? null;
      if (!win) {
        try {
          win = (await this.backend.getWindow?.(action.window_id)) ?? null;
        } catch {
          win = null;
        }
      }
      if (!win && Array.isArray(this.config.policy?.allowWindows) && this.config.policy.allowWindows.length > 0) {
        return { allowed: false, reason: `window ${action.window_id} could not be resolved and policy.allowWindows is set` };
      }
    }
    return evaluatePolicy(this.config.policy, action, win);
  }

  /** Text-read state: served from the post-action prefetch when it is still valid. */
  async cachedState(windowId, { query = undefined, follow_focused_modal = false } = {}) {
    const cacheable = query === undefined && !follow_focused_modal;
    if (cacheable) {
      const c = this._stateCache.get(windowId);
      if (c && c.ver === this._stateVer && Date.now() - c.at <= c.ttl) return c.state;
    }
    const st = await this.backend.getWindowState({
      window_id: windowId,
      include_screenshot: false,
      ...(query !== undefined ? { query } : {}),
      ...(follow_focused_modal ? { follow_focused_modal: true } : {}),
    });
    if (cacheable) this._stateCache.set(windowId, { at: Date.now(), ttl: STATE_CACHE_TTL_MS, ver: this._stateVer, state: st });
    return st;
  }

  /** Background prefetch of a window's accessibility state (best effort, version-guarded). */
  prefetchState(windowId) {
    if (!Number.isFinite(windowId) || this.closing) return;
    const ver = this._stateVer;
    setImmediate(() => {
      if (this.closing || ver !== this._stateVer) return;
      this.backend
        .getWindowState({ window_id: windowId, include_screenshot: false })
        .then((st) => {
          if (ver === this._stateVer) this._stateCache.set(windowId, { at: Date.now(), ttl: STATE_PREFETCH_TTL_MS, ver, state: st });
        })
        .catch(() => {});
    });
  }

  // ------------------------------------------------------------------ reader + flows
  //
  // page.read / page.find / flow.run: text-first, one-call browsing.
  //   • page.read  — readable text of a window (document subtree of the AX
  //                  tree, browser chrome stripped) → no screenshot/vision needed
  //   • page.find  — text-addressable element lookup (role, element_id, actions)
  //   • flow.run   — a small declarative recipe executed in the daemon:
  //                  goto, wait, read, extract, click_text, click, key, type,
  //                  screenshot, sleep. One round trip for a whole task.

  /** Resolve the window a page/flow call targets. */
  async resolveTargetWindow(params = {}) {
    const wid = coerceWindowId(params.window_id);
    if (wid !== undefined) return wid;
    const wins = await this.backend.listWindows();
    // `window` is a string (app/title pattern) or {app: "..."} — anything else is a caller mistake.
    let spec = null;
    if (typeof params.window === "string") spec = { app: params.window };
    else if (params.window && typeof params.window === "object" && !Array.isArray(params.window)) spec = params.window;
    else if (params.window !== undefined && params.window !== null) {
      throw new ComputerUseError('window: give a string or {"app": "..."}', { code: ErrorCode.INVALID_PARAMS, rpcCode: -32602 });
    }
    if (spec && spec.app) {
      const pat = String(spec.app);
      const hit = wins.find((w) => w.window_type !== "desktop" && (matchPattern(w.app, pat) || matchPattern(w.title, pat)));
      if (!hit) {
        throw new ComputerUseError(`no window matching "${pat}" (windows: ${wins.map((w) => w.id + ":" + w.app).join(", ") || "none"})`, {
          code: ErrorCode.WINDOW_NOT_FOUND,
        });
      }
      return hit.id;
    }
    const pick = wins.find((w) => w.focused) ?? wins.find((w) => w.window_type === "normal") ?? wins[0];
    if (!pick) throw new ComputerUseError("no windows on the desktop", { code: ErrorCode.WINDOW_NOT_FOUND });
    return pick.id;
  }

  async rpcPageRead(params = {}) {
    const windowId = await this.resolveTargetWindow(params);
    const st = await this.cachedState(windowId);
    const ct = contentText(st.ax_tree, {
      maxLines: clampInt(params.max_lines, 1, 2000, 300),
      maxChars: clampInt(params.max_chars, 200, 200000, 24000),
    });
    return {
      window_id: st.window.id,
      title: st.window.title,
      app: st.window.app,
      url: pageUrl(st.ax_tree),
      lines: ct.lines,
      chars: ct.chars,
      truncated: ct.truncated,
      text: ct.text,
    };
  }

  async rpcPageFind(params = {}) {
    const query = typeof params.query === "string" ? params.query : "";
    if (!query.trim()) {
      throw new ComputerUseError("page.find: query is required", { code: ErrorCode.INVALID_PARAMS, rpcCode: -32602 });
    }
    const windowId = await this.resolveTargetWindow(params);
    const st = await this.cachedState(windowId);
    const matches = findNodes(st.ax_tree, query, { max: clampInt(params.max, 1, 100, 20) });
    return { window_id: st.window.id, title: st.window.title, query, count: matches.length, matches };
  }

  async rpcFlow(params = {}) {
    const steps = Array.isArray(params.steps) ? params.steps : Array.isArray(params) ? params : null;
    if (!steps || steps.length === 0) {
      throw new ComputerUseError("flow.run: steps must be a non-empty array", { code: ErrorCode.INVALID_PARAMS, rpcCode: -32602 });
    }
    if (steps.length > 80) {
      throw new ComputerUseError("flow.run: too many steps (max 80)", { code: ErrorCode.INVALID_PARAMS, rpcCode: -32602 });
    }
    const windowId = await this.resolveTargetWindow(params);
    const stopOnError = params.stop_on_error !== false;
    const t0 = nowMs();
    const results = [];
    const data = {};
    let lastText = null;
    let baseHash = null;
    let lastState = null;   // most recent raw window state (reused by read/extract)
    let stateFresh = false; // true while lastState still reflects the live UI
    let ok = true;
    const MAX_DEPTH = 5;
    const MAX_EXECUTED = 500;
    let executed = 0;

    const sleep = async (ms) => {
      const end = nowMs() + ms;
      while (nowMs() < end) {
        if (this.session.cancelRequested) throw new ComputerUseError("cancelled by user", { code: ErrorCode.CANCELLED });
        await new Promise((r) => setTimeout(r, Math.min(25, Math.max(1, end - nowMs()))));
      }
      if (this.session.cancelRequested) throw new ComputerUseError("cancelled by user", { code: ErrorCode.CANCELLED });
    };
    const getState = async () => {
      const st = await this.backend.getWindowState({ window_id: windowId, include_screenshot: false });
      lastState = st;
      stateFresh = true;
      return st;
    };
    try {
      const st0 = await getState();
      baseHash = st0.ax.hash; // baseline for {changed:true}; advanced only when the flow observes a change
    } catch {
      /* the wait/read steps will surface the backend error */
    }

    const flowAct = async (action) => {
      const pol = await this.policyCheck(action);
      if (!pol.allowed) throw new ComputerUseError(pol.reason, { code: ErrorCode.POLICY_DENIED });
      if (this.config.policy.dryRun) return { dry_run: true };
      this._stateVer++; // an action invalidates cached reads
      stateFresh = false;
      return (await this.backend.act(action)) ?? {};
    };

    // ---- control-flow conditions: "text" | {text} | {gone} | {exists} | {changed}
    const condOf = (cond) => {
      if (typeof cond === "string") return { kind: "text", value: cond };
      if (cond && typeof cond === "object" && !Array.isArray(cond)) {
        if (typeof cond.text === "string") return { kind: "text", value: cond.text };
        if (typeof cond.gone === "string") return { kind: "gone", value: cond.gone };
        if (typeof cond.exists === "string") return { kind: "exists", value: cond.exists };
        if (cond.changed === true) return { kind: "changed", value: "" };
      }
      return null;
    };
    const condLabel = (c) =>
      c.kind === "changed" ? "changed" : c.kind === "exists" ? `exists "${c.value}"` : `${c.kind} "${c.value}"`;
    const condHolds = async (c) => {
      const st = stateFresh && lastState ? lastState : await getState();
      if (c.kind === "changed") {
        if (st.ax.hash === baseHash) return false;
        baseHash = st.ax.hash; // the flow has now seen this state
        return true;
      }
      if (c.kind === "exists") return !!pickClickable(findNodes(st.ax_tree, c.value, { max: 40 }));
      const ct = contentText(st.ax_tree, { maxLines: 2000, maxChars: 200000 });
      const has = ct.text.toLowerCase().includes(c.value.toLowerCase());
      return c.kind === "text" ? has : !has;
    };

    // Run a nested list into its own sink; returns {ok, steps, fail?}
    const runSub = async (list, depth, label) => {
      if (!Array.isArray(list)) throw new ComputerUseError(`${label}: steps must be an array`, { code: ErrorCode.INVALID_PARAMS });
      if (depth > MAX_DEPTH) throw new ComputerUseError(`${label}: nested too deep (max ${MAX_DEPTH})`, { code: ErrorCode.INVALID_PARAMS });
      const sink = [];
      const subOk = await runSteps(list, depth, sink);
      const fail = sink.find((s) => !s.ok) ?? null;
      return { ok: subOk, steps: sink.length, fail };
    };
    const rethrowSub = (label, r) => {
      const e = r.fail?.error ?? { code: ErrorCode.ACTION_FAILED, message: "step failed" };
      throw new ComputerUseError(`${label} step ${r.fail?.index ?? 0} (${r.fail?.op ?? "?"}): ${e.message}`, { code: e.code });
    };

    const runSteps = async (list, depth, sink) => {
      let allOk = true;
      for (let i = 0; i < list.length; i++) {
        if (executed >= MAX_EXECUTED) {
          sink.push({
            index: i,
            op: null,
            ok: false,
            ms: 0,
            error: { code: ErrorCode.INVALID_PARAMS, message: `flow: step budget exceeded (${MAX_EXECUTED} executed steps)` },
          });
          return false;
        }
        if (this.session.cancelRequested) {
          sink.push({ index: i, op: null, ok: false, ms: 0, error: { code: ErrorCode.CANCELLED, message: "cancelled by user" } });
          return false;
        }
        const entry = await runOneStep(list[i], i, depth);
        sink.push(entry);
        if (!entry.ok) {
          allOk = false;
          if (stopOnError) break;
        }
      }
      return allOk;
    };

    const runOneStep = async (step, i, depth) => {
      const parsed = normalizeFlowStep(step);
      if (!parsed) {
        return {
          index: i,
          op: null,
          ok: false,
          ms: 0,
          error: { code: ErrorCode.INVALID_PARAMS, message: 'flow: step must be {"op": value} or {"op": "name", ...params}' },
        };
      }
      const [op, arg] = parsed;
      const a = arg && typeof arg === "object" && !Array.isArray(arg) ? arg : null;
      const s0 = nowMs();
      executed++;
      try {
        let stepOut = null;
        if (op === "goto") {
          const url = typeof arg === "string" ? arg : String(a?.url ?? "");
          if (!url) throw new ComputerUseError("goto: url is required", { code: ErrorCode.INVALID_PARAMS });
          // Browser address bar: Ctrl+L on X11/Windows, Cmd+L on macOS.
          await flowAct({ type: "press_key", key: process.platform === "darwin" ? "cmd+l" : "ctrl+l", window_id: windowId });
          await sleep(120);
          if (/^[\x20-\x7e]+$/.test(url)) await flowAct({ type: "type_characters", text: url, window_id: windowId });
          else await flowAct({ type: "type_text", text: url, window_id: windowId });
          await flowAct({ type: "press_key", key: "Return", window_id: windowId });
          stepOut = { url };
        } else if (op === "key") {
          const key = typeof arg === "string" ? arg : String(a?.key ?? "");
          if (!key) throw new ComputerUseError("key: key is required", { code: ErrorCode.INVALID_PARAMS });
          await flowAct({ type: "press_key", key, window_id: windowId });
          stepOut = { key };
        } else if (op === "type") {
          const text = typeof arg === "string" ? arg : String(a?.text ?? "");
          if (!text) throw new ComputerUseError("type: text is required", { code: ErrorCode.INVALID_PARAMS });
          if (/^[\x20-\x7e]+$/.test(text)) await flowAct({ type: "type_characters", text, window_id: windowId });
          else await flowAct({ type: "type_text", text, window_id: windowId });
          stepOut = { typed: text.length };
        } else if (op === "click_text") {
          const needle = typeof arg === "string" ? arg : String(a?.text ?? a?.match ?? "");
          if (!needle) throw new ComputerUseError("click_text: text is required", { code: ErrorCode.INVALID_PARAMS });
          const st = await this.backend.getWindowState({ window_id: windowId, include_screenshot: false });
          const target = pickClickable(findNodes(st.ax_tree, needle, { max: 40 }));
          if (!target) throw new ComputerUseError(`click_text: no clickable element matches "${needle}"`, { code: ErrorCode.ACTION_FAILED });
          if (!target.element_id) throw new ComputerUseError(`click_text: "${target.name}" has no element id`, { code: ErrorCode.ACTION_FAILED });
          await flowAct({ type: "click", window_id: windowId, element_id: target.element_id, button: "left", count: 1 });
          stepOut = { clicked: target.name, role: target.role, element_id: target.element_id };
        } else if (op === "click") {
          const x = Number(a?.x);
          const y = Number(a?.y);
          if (!Number.isFinite(x) || !Number.isFinite(y)) throw new ComputerUseError("click: x and y are required", { code: ErrorCode.INVALID_PARAMS });
          await flowAct({ type: "click", window_id: windowId, x, y, button: "left", count: 1 });
          stepOut = { x, y };
        } else if (op === "scroll") {
          const dir = typeof arg === "string" ? arg : String(a?.direction ?? "");
          if (!["up", "down", "left", "right"].includes(dir)) {
            throw new ComputerUseError("scroll: direction must be up|down|left|right", { code: ErrorCode.INVALID_PARAMS });
          }
          const pixels = clampInt(a?.pixels, 1, 20000, 240);
          await flowAct({
            type: "scroll",
            direction: dir,
            pixels,
            window_id: windowId,
            ...(a?.x !== undefined && a?.y !== undefined ? { x: Number(a.x), y: Number(a.y) } : {}),
            ...(typeof a?.element_id === "string" ? { element_id: a.element_id } : {}),
          });
          stepOut = { direction: dir, pixels };
        } else if (op === "wait") {
          const w = typeof arg === "string" ? { text: arg } : typeof arg === "number" ? { ms: arg } : a ?? {};
          const gone = typeof w.gone === "string" ? w.gone : null;
          if (w.text === undefined && gone === null && !w.changed && w.ms !== undefined) {
            const ms = Math.max(0, Math.min(60000, Number(w.ms) || 0));
            await sleep(ms);
            stateFresh = false;
            stepOut = { slept_ms: ms };
          } else if (w.text === undefined && gone === null && !w.changed) {
            throw new ComputerUseError('wait: give {"text": "..."}, {"gone": "..."} or {"changed": true}', { code: ErrorCode.INVALID_PARAMS });
          } else {
            const timeout = clampInt(w.timeout_ms, 1, 60000, 8000);
            const poll = clampInt(w.poll_ms, 20, 5000, 100);
            const needle = w.text === undefined ? null : String(w.text).toLowerCase();
            const goneNeedle = gone === null ? null : gone.toLowerCase();
            const t1 = nowMs();
            let matched = false;
            for (;;) {
              const st = await this.backend.getWindowState({ window_id: windowId, include_screenshot: false });
              if (w.changed) {
                if (st.ax.hash !== baseHash) {
                  baseHash = st.ax.hash;
                  lastState = st;
                  stateFresh = true;
                  matched = true;
                  break;
                }
              } else {
                const ct = contentText(st.ax_tree, { maxLines: 2000, maxChars: 200000 });
                const low = ct.text.toLowerCase();
                const hit = goneNeedle !== null ? !low.includes(goneNeedle) : low.includes(needle);
                if (hit) {
                  baseHash = st.ax.hash;
                  lastState = st;
                  stateFresh = true;
                  matched = true;
                  break;
                }
              }
              const left = timeout - (nowMs() - t1);
              if (left <= 0) break;
              await sleep(Math.min(poll, Math.max(1, left)));
            }
            if (!matched) {
              const what = w.changed ? "window did not change" : goneNeedle !== null ? `text "${w.gone}" still present` : `text "${w.text}" not found`;
              throw new ComputerUseError(`wait: ${what} within ${timeout} ms`, { code: ErrorCode.TIMEOUT });
            }
            stepOut = w.changed ? { changed: true } : goneNeedle !== null ? { gone: w.gone } : { text: w.text };
          }
        } else if (op === "read") {
          const st = stateFresh && lastState ? lastState : await getState();
          stateFresh = true;
          const ct = contentText(st.ax_tree, {
            maxLines: clampInt(a?.max_lines ?? a?.max, 1, 2000, 300),
            maxChars: clampInt(a?.max_chars, 200, 200000, 24000),
          });
          lastText = ct.text;
          data.text = ct.text;
          data.title = st.window.title;
          if (st.window.app) data.app = st.window.app;
          const url = pageUrl(st.ax_tree);
          if (url) data.url = url;
          stepOut = { lines: ct.lines, chars: ct.chars, truncated: ct.truncated };
        } else if (op === "extract") {
          if (!a || typeof a.regex !== "string" || !a.regex) throw new ComputerUseError("extract: regex is required", { code: ErrorCode.INVALID_PARAMS });
          if (lastText === null || !stateFresh) {
            // No read yet, or the UI changed since the last one: read the live tree.
            const st = stateFresh && lastState ? lastState : await getState();
            lastText = contentText(st.ax_tree, { maxLines: 2000, maxChars: 200000 }).text;
          }
          const flags = (typeof a.flags === "string" ? a.flags : "").replace(/g/g, "");
          let re;
          try {
            re = new RegExp(a.regex, flags + "g");
          } catch (e) {
            throw new ComputerUseError(`extract: bad regex: ${e.message}`, { code: ErrorCode.INVALID_PARAMS });
          }
          const group = Number.isInteger(a.group) ? a.group : 0;
          const limit = clampInt(a.max, 1, 200, 10);
          const matches = [];
          for (const m of lastText.matchAll(re)) {
            const v = m[group];
            if (v !== undefined) matches.push(String(v).trim());
            if (matches.length >= limit) break;
          }
          data.matches = matches;
          stepOut = { count: matches.length };
        } else if (op === "screenshot") {
          const shot = await this.backend.getScreenshot({ window_id: windowId });
          const seq = this.session.nextSeq();
          const meta = await this.frames.save(seq, shot.bytes);
          const entry = { seq, path: meta.path, mime: meta.mime, width: meta.width, height: meta.height, bytes: meta.bytes };
          data.screenshots = [...(data.screenshots ?? []), entry];
          stepOut = { seq, path: meta.path };
        } else if (op === "sleep") {
          const ms = Math.max(0, Math.min(60000, Number(typeof arg === "number" ? arg : a?.ms ?? 0) || 0));
          await sleep(ms);
          stateFresh = false;
          stepOut = { slept_ms: ms };
        } else if (op === "if") {
          const c = condOf(a && a.if !== undefined ? a.if : arg);
          if (!c) throw new ComputerUseError('if: condition must be a string or {"text"|"gone"|"exists": "..."} / {"changed": true}', { code: ErrorCode.INVALID_PARAMS });
          if (a?.then !== undefined && !Array.isArray(a.then)) throw new ComputerUseError("if: then must be an array of steps", { code: ErrorCode.INVALID_PARAMS });
          if (a?.else !== undefined && !Array.isArray(a.else)) throw new ComputerUseError("if: else must be an array of steps", { code: ErrorCode.INVALID_PARAMS });
          if (a?.then === undefined && a?.else === undefined) throw new ComputerUseError("if: give then: [...] and/or else: [...]", { code: ErrorCode.INVALID_PARAMS });
          const holds = await condHolds(c);
          const branch = holds ? "then" : "else";
          const r = await runSub((holds ? a?.then : a?.else) ?? [], depth + 1, `if/${branch}`);
          if (!r.ok) rethrowSub(`if/${branch}`, r);
          stepOut = { branch, cond: condLabel(c), steps: r.steps };
        } else if (op === "until") {
          const c = condOf(a?.until);
          if (!c) throw new ComputerUseError('until: condition must be a string or {"text"|"gone"|"exists": "..."} / {"changed": true}', { code: ErrorCode.INVALID_PARAMS });
          if (!Array.isArray(a?.steps) || a.steps.length === 0) throw new ComputerUseError("until: steps must be a non-empty array", { code: ErrorCode.INVALID_PARAMS });
          const timeout = clampInt(a.timeout_ms, 1, 60000, 8000);
          const poll = clampInt(a.poll_ms, 20, 5000, 100);
          const max = clampInt(a.max, 1, 200, 100);
          const t1 = nowMs();
          let iterations = 0;
          let matched = false;
          for (;;) {
            if (await condHolds(c)) {
              matched = true;
              break;
            }
            if (iterations >= max || nowMs() - t1 >= timeout) break;
            const r = await runSub(a.steps, depth + 1, `until iteration ${iterations + 1}`);
            if (!r.ok) rethrowSub(`until iteration ${iterations + 1}`, r);
            iterations++;
            await sleep(Math.min(poll, Math.max(1, timeout - (nowMs() - t1))));
          }
          if (!matched) {
            throw new ComputerUseError(`until: ${condLabel(c)} not met within ${timeout} ms (${iterations} iteration(s))`, { code: ErrorCode.TIMEOUT });
          }
          stepOut = { iterations, matched: true };
        } else if (op === "repeat") {
          const n = a?.repeat;
          if (!Number.isInteger(n) || n < 1 || n > 200) throw new ComputerUseError("repeat: count must be an integer 1..200", { code: ErrorCode.INVALID_PARAMS });
          if (!Array.isArray(a?.steps) || a.steps.length === 0) throw new ComputerUseError("repeat: steps must be a non-empty array", { code: ErrorCode.INVALID_PARAMS });
          for (let k = 0; k < n; k++) {
            const r = await runSub(a.steps, depth + 1, `repeat iteration ${k + 1}`);
            if (!r.ok) rethrowSub(`repeat iteration ${k + 1}`, r);
          }
          stepOut = { repeated: n };
        } else {
          throw new ComputerUseError(
            `flow: unknown step "${op}" (goto|wait|read|extract|click_text|click|scroll|key|type|screenshot|sleep|if|until|repeat)`,
            { code: ErrorCode.INVALID_PARAMS }
          );
        }
        const ms = nowMs() - s0;
        if (FLOW_MUTATING.has(op)) this.audit.append({ kind: "flow", op, ok: true, ms, window_id: windowId });
        return { index: i, op, ok: true, ms, ...(stepOut ? { output: stepOut } : {}) };
      } catch (err) {
        const ms = nowMs() - s0;
        if (FLOW_MUTATING.has(op)) this.audit.append({ kind: "flow", op, ok: false, ms, window_id: windowId, error: String(err?.message ?? err) });
        return { index: i, op, ok: false, ms, error: { code: err?.code ?? ErrorCode.ACTION_FAILED, message: String(err?.message ?? err) } };
      }
    };

    this.session.resetCancel();
    const prevStatus = this.session.status === "acting" ? "idle" : this.session.status;
    this.session.setStatus("acting");
    try {
      ok = await runSteps(steps, 0, results);
    } finally {
      this.session.setStatus(prevStatus);
    }
    // warm the observation cache for whatever the agent reads next
    this.prefetchState(windowId);
    return { ok, ms: nowMs() - t0, window_id: windowId, steps: results, data };
  }
}
