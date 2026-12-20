/**
 * Observation loop — the "live view" half of the loop: captures the desktop (or
 * one window) at a fixed rate, stores frames, detects real change by content
 * hash, and broadcasts `obs.frame` events to subscribers (socket + SSE).
 *
 * Frames are produced strictly one-at-a-time (no overlap); transient capture
 * failures are tolerated and five consecutive failures stop the loop.
 */
import { nowMs } from "../shared/util.js";

export class ObservationLoop {
  /**
   * @param {{backend: any, session: any, store: any, log?: any,
   *          opts?: {fps?: number, window_id?: number|null, jpeg_quality?: number, max_width?: number}}} args
   */
  constructor({ backend, session, store, log, opts = {} }) {
    this.backend = backend;
    this.session = session;
    this.store = store;
    this.log = log;
    this.windowId = opts.window_id ?? null;
    this.fps = clamp(opts.fps ?? 2, 0.2, 10);
    this.intervalMs = Math.max(100, Math.round(1000 / this.fps));
    this.jpegQuality = opts.jpeg_quality ?? 70;
    this.maxWidth = opts.max_width ?? 1280;
    this.timer = null;
    this.running = false;
    this.busy = false;
    this.errors = 0;
    this.lastSha = null;
    this.frames = 0;
  }

  start() {
    if (this.running) this.stop("restart");
    this.running = true;
    this.errors = 0;
    this.lastSha = null;
    const info = { sub_id: 1, fps: this.fps, interval_ms: this.intervalMs, window_id: this.windowId };
    this.timer = setInterval(() => this.tick(), this.intervalMs);
    this.timer.unref?.();
    // Fire immediately so the first frame arrives without waiting an interval.
    setImmediate(() => this.tick());
    this.session.emit("obs.started", info);
    return info;
  }

  stop(reason = "stopped") {
    if (this.timer) clearInterval(this.timer);
    this.timer = null;
    const wasRunning = this.running;
    this.running = false;
    if (wasRunning) this.session.emit("obs.stopped", { reason });
  }

  async tick() {
    if (this.busy || !this.running) return;
    this.busy = true;
    try {
      const shot = await this.backend.getScreenshot({ window_id: this.windowId ?? undefined });
      const seq = this.session.nextSeq();
      const meta = await this.store.save(seq, shot.bytes);
      const changed = meta.sha1 !== this.lastSha;
      if (changed) this.lastSha = meta.sha1;
      this.frames++;
      const payload = { ...meta, changed, interval_ms: this.intervalMs, seq };
      this.session.lastFrame = payload;
      this.session.emit("obs.frame", payload);
      this.errors = 0;
    } catch (err) {
      this.errors++;
      this.log?.warn?.("observation tick failed", { error: err.message, consecutive: this.errors });
      this.session.emit("obs.error", { message: err.message, consecutive: this.errors, ts: nowMs() });
      if (this.errors >= 5) this.stop("errors");
    } finally {
      this.busy = false;
    }
  }
}

function clamp(v, lo, hi) {
  const n = Number(v);
  if (!Number.isFinite(n)) return lo;
  return Math.min(hi, Math.max(lo, n));
}
