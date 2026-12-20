/**
 * FrameStore — screenshots observed by the agent land here as numbered files
 * (000001.jpg, …), so large image bytes never travel over the RPC socket.
 * Clients read the file path; MCP tools that must inline an image ask for
 * `inline: true` / `frame.get`.
 */
import fs from "node:fs";
import path from "node:path";
import { imageInfo } from "../shared/image-meta.js";
import { ensureDir, sha1Hex } from "../shared/util.js";

export class FrameStore {
  /** @param {string} dir @param {{keep?: number}} [opts] */
  constructor(dir, opts = {}) {
    this.dir = ensureDir(dir);
    this.keep = opts.keep ?? 200;
    this.savesSinceGc = 0;
  }

  static extFor(mime) {
    if (mime === "image/png") return "png";
    if (mime === "image/webp") return "webp";
    return "jpg";
  }

  static mimeFor(ext) {
    return ext === "png" ? "image/png" : ext === "webp" ? "image/webp" : "image/jpeg";
  }

  /**
   * @param {number} seq
   * @param {Buffer} bytes
   * @returns {Promise<{seq:number, ts:number, path:string, mime:string, width:number|null, height:number|null, bytes:number, sha1:string}>}
   */
  async save(seq, bytes, ts = Date.now()) {
    const info = imageInfo(bytes);
    const mime = info?.mime ?? "image/jpeg";
    const file = path.join(this.dir, `${String(seq).padStart(6, "0")}.${FrameStore.extFor(mime)}`);
    // Sync writes/reads: frame files are small (tens of KB) and local, and a
    // threadpool hop costs ~0.1–0.8 ms of jitter per call (readFile p95 0.8 ms
    // vs readFileSync 0.02 ms) on the request path (frame.get, screenshot).
    fs.writeFileSync(file, bytes, { mode: 0o600 });
    const meta = {
      seq,
      ts,
      path: file,
      mime,
      width: info?.width ?? null,
      height: info?.height ?? null,
      bytes: bytes.length,
      sha1: sha1Hex(bytes),
    };
    if (++this.savesSinceGc >= 25) {
      this.savesSinceGc = 0;
      this.gc();
    }
    return meta;
  }

  gc() {
    try {
      const files = fs
        .readdirSync(this.dir)
        .filter((f) => /^\d+\.(jpg|png|webp)$/.test(f))
        .sort();
      while (files.length > this.keep) {
        const f = files.shift();
        try {
          fs.unlinkSync(path.join(this.dir, f));
        } catch {
          /* ignore */
        }
      }
    } catch {
      /* ignore */
    }
  }

  /** @returns {Promise<{bytes: Buffer, path: string, mime: string}|null>} */
  async read(seq) {
    const base = String(seq).padStart(6, "0");
    for (const ext of ["webp", "jpg", "png"]) {
      const p = path.join(this.dir, `${base}.${ext}`);
      try {
        const bytes = fs.readFileSync(p);
        return { bytes, path: p, mime: FrameStore.mimeFor(ext) };
      } catch {
        /* try next ext */
      }
    }
    return null;
  }

  /** Remove every frame file — used at session start (stale frames) and session end. */
  clear() {
    let names;
    try {
      names = fs.readdirSync(this.dir);
    } catch {
      return 0;
    }
    let removed = 0;
    for (const f of names) {
      if (/^\d+\.(jpg|png|webp)$/.test(f)) {
        try {
          fs.unlinkSync(path.join(this.dir, f));
          removed++;
        } catch {
          /* ignore */
        }
      }
    }
    this.savesSinceGc = 0;
    return removed;
  }
}
