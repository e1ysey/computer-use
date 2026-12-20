/**
 * HelperBackend — generic backend for any "helper" executable speaking the
 * newline-JSON command protocol (see helper-protocol.js).
 *
 * Used directly for the macOS Swift helper and the Windows PowerShell helper,
 * and subclassed by VendorLinuxBackend for the bundled Linux helper.
 *
 * Adds: child lifecycle, request ids, per-request timeout, window registry
 * (id -> full window record), screenshot ingestion from helper-written files,
 * and AX tree condensation with budgets.
 */
import fs from "node:fs";
import path from "node:path";
import { Backend, normalizeWindow } from "./base.js";
import { helperRequestForAction, helperResultForAction } from "./helper-protocol.js";
import { createRequire } from "node:module";
import { condenseAxTree } from "../../shared/ax.js";
import { ErrorCode, ComputerUseError } from "../../shared/errors.js";
import { imageInfo } from "../../shared/image-meta.js";
import { safeUnlink } from "../../shared/util.js";

export class HelperBackend extends Backend {
  /**
   * @param {{argv: string[], id?: string, native?: boolean, log?: any,
   *          timeoutMs?: number, tmpDir: string, axMaxNodes?: number,
   *          axMaxChars?: number, extraEnv?: Record<string,string>}} opts
   */
  constructor(opts) {
    super(opts);
    if (!Array.isArray(opts.argv) || opts.argv.length === 0) {
      throw new ComputerUseError("HelperBackend requires argv", { code: ErrorCode.BACKEND_UNAVAILABLE });
    }
    this.argv = opts.argv;
    this.id = opts.id ?? "helper";
    this.native = opts.native ?? true;
    this.timeoutMs = opts.timeoutMs ?? 30000;
    this.tmpDir = opts.tmpDir;
    this.axMaxNodes = opts.axMaxNodes ?? 800;
    this.axMaxChars = opts.axMaxChars ?? 24000;
    this.extraEnv = opts.extraEnv ?? {};
    this.child = null;
    this.nextId = 1;
    this.pending = new Map();
    this.stdoutBuf = "";
    this.windows = new Map();
    this.initialized = false;
  }

  info() {
    return { ...super.info(), argv: this.argv, display: process.env.DISPLAY ?? process.env.WAYLAND_DISPLAY ?? null };
  }

  async init() {
    fs.mkdirSync(this.tmpDir, { recursive: true, mode: 0o700 });
    // Probe once so init() fails fast when the helper cannot start.
    await this.listWindows();
    this.initialized = true;
  }

  ensureChild() {
    if (this.child && !this.child.killed && this.child.exitCode === null) return this.child;
    const [cmd, ...args] = this.argv;
    // Lazy so the mock/web backends never pay node:child_process (~4 ms start-up).
    const { spawn } = createRequire(import.meta.url)("node:child_process");
    const child = spawn(cmd, args, {
      stdio: ["pipe", "pipe", "pipe"],
      env: {
        ...process.env,
        TMPDIR: this.tmpDir,
        // The Windows helper writes screenshots to %TEMP% — keep them in our tmp dir.
        ...(process.platform === "win32" ? { TEMP: this.tmpDir, TMP: this.tmpDir } : {}),
        ...this.extraEnv,
      },
    });
    this.child = child;
    this.stdoutBuf = "";
    // A write racing a helper exit raises EPIPE on stdin; without a listener that
    // becomes an uncaught 'error' event.
    child.stdin.on("error", () => {});
    child.stdout.setEncoding("utf8");
    child.stdout.on("data", (chunk) => this.onStdout(chunk));
    child.stderr.setEncoding("utf8");
    child.stderr.on("data", (d) => this.log?.debug?.("helper stderr", { text: String(d).slice(0, 400) }));
    // Bound to this child: a replaced child's late exit must not touch the new one.
    child.on("error", (err) => this.onExit(child, err));
    child.on("exit", (code, signal) => this.onExit(child, new Error(`helper exited (code=${code} signal=${signal})`)));
    return child;
  }

  onExit(child, err) {
    for (const [id, p] of [...this.pending]) {
      if (p.child !== child) continue;
      clearTimeout(p.timer);
      this.pending.delete(id);
      p.reject(new ComputerUseError(`helper unavailable: ${err.message}`, { code: ErrorCode.BACKEND_UNAVAILABLE, cause: err }));
    }
    if (this.child === child) this.child = null;
  }

  onStdout(chunk) {
    this.stdoutBuf += chunk;
    for (;;) {
      const nl = this.stdoutBuf.indexOf("\n");
      if (nl === -1) return;
      const line = this.stdoutBuf.slice(0, nl).trim();
      this.stdoutBuf = this.stdoutBuf.slice(nl + 1);
      if (!line) continue;
      let msg;
      try {
        msg = JSON.parse(line);
      } catch {
        this.log?.warn?.("helper emitted invalid JSON", { line: line.slice(0, 200) });
        continue;
      }
      const p = this.pending.get(msg.id);
      if (!p) continue;
      this.pending.delete(msg.id);
      clearTimeout(p.timer);
      if (msg.ok) p.resolve(msg.output);
      else {
        const emsg = typeof msg.error === "string" ? msg.error : JSON.stringify(msg.error ?? "helper error");
        p.reject(new ComputerUseError(emsg, { code: ErrorCode.ACTION_FAILED }));
      }
    }
  }

  request(command, input = {}, { timeoutMs } = {}) {
    const child = this.ensureChild();
    const id = this.nextId++;
    const ms = timeoutMs ?? this.timeoutMs;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new ComputerUseError(`helper timed out after ${ms}ms on "${command}"`, { code: ErrorCode.TIMEOUT }));
        // The helper may be wedged mid-request; drop it so the next call starts clean.
        try {
          child.kill("SIGKILL");
        } catch {
          /* ignore */
        }
      }, ms);
      this.pending.set(id, { resolve, reject, timer, command, child });
      try {
        child.stdin.write(JSON.stringify({ id, command, input }) + "\n");
      } catch (err) {
        clearTimeout(timer);
        this.pending.delete(id);
        reject(new ComputerUseError(`failed to write to helper: ${err.message}`, { code: ErrorCode.BACKEND_UNAVAILABLE }));
      }
    });
  }

  cachedWindow(windowId) {
    return this.windows.get(windowId) ?? null;
  }

  async listWindows() {
    const raw = await this.request("list_windows", {}, { timeoutMs: 15000 });
    const wins = (Array.isArray(raw) ? raw : []).map(normalizeWindow).filter(Boolean);
    this.windows = new Map(wins.map((w) => [w.id, w]));
    return wins;
  }

  async resolveWindow(windowId) {
    if (windowId === undefined || windowId === null) return undefined;
    let w = this.windows.get(windowId);
    if (!w) {
      await this.listWindows();
      w = this.windows.get(windowId);
    }
    if (!w) {
      throw new ComputerUseError(`window ${windowId} not found (known: ${[...this.windows.keys()].join(", ") || "none"})`, {
        code: ErrorCode.WINDOW_NOT_FOUND,
        data: { window_id: windowId },
      });
    }
    return w;
  }

  async readShotFile(filepath) {
    // The helper writes screenshots into our private tmp dir; accept only paths
    // that really resolve inside it (no `..`, no symlink escape) and delete only those.
    let root;
    let real;
    try {
      root = fs.realpathSync(this.tmpDir);
      real = fs.realpathSync(filepath);
    } catch (err) {
      throw new ComputerUseError(`failed to read helper screenshot ${filepath}: ${err.message}`, { code: ErrorCode.ACTION_FAILED });
    }
    if (real !== root && !real.startsWith(root + path.sep)) {
      throw new ComputerUseError(`helper wrote a screenshot outside its temp dir: ${filepath}`, { code: ErrorCode.ACTION_FAILED });
    }
    try {
      // The helper just wrote this file to our private tmp dir (page-cache hot,
      // tens to hundreds of KB): a sync read avoids the fs/promises threadpool
      // hop (~0.1 ms p50, ~0.8 ms p95 jitter) on every screenshot request.
      const bytes = fs.readFileSync(real);
      const info = imageInfo(bytes) ?? { mime: "image/jpeg", width: null, height: null };
      return { bytes, mime: info.mime, width: info.width, height: info.height };
    } finally {
      safeUnlink(real);
    }
  }

  async getWindowState({ window_id, include_screenshot = true, query, follow_focused_modal = false } = {}) {
    let win;
    if (window_id === undefined || window_id === null) {
      const wins = await this.listWindows();
      win = wins.find((w) => w.focused) ?? wins.find((w) => w.window_type === "normal") ?? wins[0];
      if (!win) throw new ComputerUseError("no windows on the desktop", { code: ErrorCode.WINDOW_NOT_FOUND });
    } else {
      win = await this.resolveWindow(window_id);
    }
    const input = { window: win, include_screenshot: !!include_screenshot };
    if (query) input.query = query;
    if (follow_focused_modal) input.follow_focused_modal = true;
    const out = await this.request("get_window_state", input, { timeoutMs: 60000 });
    const shots = [];
    for (const s of out.screenshots ?? []) {
      if (s && s.filepath) shots.push(await this.readShotFile(s.filepath));
    }
    // Condense client-side too: helpers that ignore `query` (macOS/Windows) still
    // get filtered, and vendors that already filtered are unaffected.
    const ax = condenseAxTree(out.ax_tree, { maxNodes: this.axMaxNodes, maxChars: this.axMaxChars, query });
    return {
      window: normalizeWindow(out.window ?? win),
      ax: { text: ax.text, nodes: ax.nodes, total: ax.total, truncated: ax.truncated, hash: ax.hash },
      ax_tree_source: out.ax_tree_source ?? "ax",
      ax_tree: out.ax_tree ?? null,
      screenshots: shots,
      ...(out.focused_modal ? { focused_modal: normalizeWindow(out.focused_modal) } : {}),
    };
  }

  async getScreenshot({ window_id } = {}) {
    let input = {};
    if (window_id !== undefined && window_id !== null) {
      const win = await this.resolveWindow(window_id);
      input = { window: win };
    }
    let out;
    try {
      out = await this.request("get_screenshot", input, { timeoutMs: 30000 });
    } catch (err) {
      // Some X servers (notably XWayland) reject XGetImage on the root window
      // with BadMatch. get_window_state grabs the window drawable instead, so
      // fall back to it to keep screenshots working on Wayland sessions.
      try {
        const st = await this.getWindowState({ window_id, include_screenshot: true });
        const shot = st.screenshots?.[0];
        if (shot) return shot;
      } catch {
        /* keep the original error */
      }
      throw err;
    }
    const first = Array.isArray(out) ? out[0] : out;
    if (!first || !first.filepath) throw new ComputerUseError("helper returned no screenshot", { code: ErrorCode.ACTION_FAILED });
    return await this.readShotFile(first.filepath);
  }

  async listApps() {
    const raw = await this.request("list_apps", {}, { timeoutMs: 15000 });
    return (Array.isArray(raw) ? raw : []).map((a) => {
      const wins = (a.windows ?? []).map(normalizeWindow).filter(Boolean);
      for (const w of wins) this.windows.set(w.id, w);
      return { id: String(a.id ?? a.app ?? ""), name: String(a.name ?? a.id ?? ""), windows: wins };
    });
  }

  async launchApp(app) {
    await this.request("launch_app", { app });
    return {};
  }

  async act(action) {
    const win = action.window_id !== undefined ? await this.resolveWindow(action.window_id) : undefined;
    const { command, input } = helperRequestForAction(action, win);
    const output = await this.request(command, input);
    return helperResultForAction(action, output);
  }

  async close() {
    const child = this.child;
    if (child && child.exitCode === null) {
      try {
        child.stdin.end();
        child.kill("SIGTERM");
      } catch {
        /* ignore */
      }
    }
    this.child = null;
  }
}

/**
 * VendorLinuxBackend — the bundled Linux helper (X11 + AT-SPI).
 */
export class VendorLinuxBackend extends HelperBackend {
  static CANDIDATE_BINS() {
    return [process.env.COMPUTER_USE_LINUX_BIN];
  }

  static findBinary(pkgRoot) {
    const candidates = [...VendorLinuxBackend.CANDIDATE_BINS(), pkgRoot ? `${pkgRoot}/helpers/linux/computer-use-helper-linux` : null];
    for (const p of candidates) {
      if (!p) continue;
      try {
        fs.accessSync(p, fs.constants.X_OK);
        return p;
      } catch {
        /* keep looking */
      }
    }
    return null;
  }

  constructor(opts = {}) {
    const bin = opts.binPath || VendorLinuxBackend.findBinary(opts.pkgRoot);
    if (!bin) {
      throw new ComputerUseError("Linux helper binary not found (set COMPUTER_USE_LINUX_BIN or config.vendorLinuxBin)", {
        code: ErrorCode.BACKEND_UNAVAILABLE,
      });
    }
    super({
      ...opts,
      argv: [bin, "server"],
      id: "vendor-linux",
      native: true,
      // No overlay: the helper otherwise maps a fullscreen "Computer Use fake cursor"
      // window (a second pointer drawn over the desktop) for background pointer input.
      extraEnv: { CUS_LINUX_WINDOW_CURSOR: "disabled" },
    });
    this.binPath = bin;
  }

  async init() {
    if (!process.env.DISPLAY) {
      throw new ComputerUseError("DISPLAY is not set; the Linux helper needs an X11 display", { code: ErrorCode.BACKEND_UNAVAILABLE });
    }
    await super.init();
  }

  info() {
    return { ...super.info(), binary: this.binPath, display: process.env.DISPLAY ?? null };
  }
}
