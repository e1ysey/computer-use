/**
 * Append-only JSONL audit trail for every executed action
 * (state dir: audit.jsonl, rotated to audit.jsonl.1 past maxBytes).
 */
import fs from "node:fs";
import path from "node:path";
import { ensureDir } from "../shared/util.js";

export class AuditLog {
  /** @param {string} file @param {{maxBytes?: number}} [opts] */
  constructor(file, opts = {}) {
    this.file = file;
    this.maxBytes = opts.maxBytes ?? 5 * 1024 * 1024;
    this.size = 0;
    try {
      this.size = fs.statSync(file).size;
    } catch {
      this.size = 0;
    }
  }

  /** @param {object} entry */
  append(entry) {
    const rec = { ts: new Date().toISOString(), ...entry };
    let line;
    try {
      line = JSON.stringify(rec) + "\n";
    } catch {
      return;
    }
    try {
      ensureDir(path.dirname(this.file));
      fs.appendFileSync(this.file, line, { mode: 0o600 });
      this.size += line.length;
      if (this.size > this.maxBytes) this.rotate();
    } catch {
      /* auditing must never break the request path */
    }
  }

  rotate() {
    try {
      fs.renameSync(this.file, `${this.file}.1`);
    } catch {
      /* ignore */
    }
    this.size = 0;
  }

  /** @param {number} n @returns {object[]} */
  tail(n = 20) {
    try {
      const text = fs.readFileSync(this.file, "utf8").trim();
      if (!text) return [];
      // A non-numeric n must not turn into slice(-NaN) === slice(0) (the whole file).
      const k = Number(n);
      const want = Number.isFinite(k) ? Math.max(1, Math.min(1000, Math.trunc(k))) : 20;
      const lines = text.split("\n").slice(-want);
      return lines.map((l) => {
        try {
          return JSON.parse(l);
        } catch {
          return { raw: l };
        }
      });
    } catch {
      return [];
    }
  }
}
