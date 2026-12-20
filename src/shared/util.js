/**
 * Small dependency-free helpers (time, ids, hashing, patterns).
 */
import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";

// node:crypto takes ~7 ms to load at process start, and the MCP stdio server
// (plus CLI paths that only format text) never hash — load it on first use.
const requireBuiltin = createRequire(import.meta.url);
let _crypto = null;
const nodeCrypto = () => (_crypto ??= requireBuiltin("node:crypto"));

export const sleep = (ms) => new Promise((r) => setTimeout(r, Math.max(0, ms | 0)));
export const nowMs = () => Date.now();
export const isoNow = () => new Date().toISOString();

export function sha1Hex(data) {
  return nodeCrypto().createHash("sha1").update(data).digest("hex");
}

export function sha256Hex(data) {
  return nodeCrypto().createHash("sha256").update(data).digest("hex");
}

export function randomToken(bytes = 24) {
  return nodeCrypto().randomBytes(bytes).toString("base64url");
}

export function isPlainObject(v) {
  return v !== null && typeof v === "object" && !Array.isArray(v);
}

/** Deep merge: objects merge, everything else (incl. arrays) replaces. Never mutates inputs. */
export function deepMerge(base, extra) {
  if (!isPlainObject(base) || !isPlainObject(extra)) return clone(extra === undefined ? base : extra);
  const out = {};
  for (const k of Object.keys(base)) out[k] = clone(base[k]);
  for (const k of Object.keys(extra)) {
    if (isPlainObject(out[k]) && isPlainObject(extra[k])) out[k] = deepMerge(out[k], extra[k]);
    else out[k] = clone(extra[k]);
  }
  return out;
}

export function clone(v) {
  if (v === undefined) return undefined;
  return JSON.parse(JSON.stringify(v));
}

export function truncate(str, max) {
  if (typeof str !== "string") str = String(str ?? "");
  if (str.length <= max) return str;
  return str.slice(0, Math.max(0, max - 1)) + "…";
}

export function oneLine(str, max = 240) {
  return truncate(String(str ?? "").replace(/\s+/g, " ").trim(), max);
}

export function formatBytes(n) {
  if (!Number.isFinite(n)) return "-";
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1024 * 1024 * 1024) return `${(n / 1024 / 1024).toFixed(1)} MB`;
  return `${(n / 1024 / 1024 / 1024).toFixed(2)} GB`;
}

export function msHuman(ms) {
  if (!Number.isFinite(ms)) return "-";
  if (ms < 1000) return `${Math.round(ms)}ms`;
  return `${(ms / 1000).toFixed(2)}s`;
}

/** Make sure a directory exists (mode 0700 by default). */
export function ensureDir(dir, { mode = 0o700 } = {}) {
  fs.mkdirSync(dir, { recursive: true, mode });
  try {
    fs.chmodSync(dir, mode);
  } catch {
    /* best effort (fs may not support chmod) */
  }
  return dir;
}

export function safeUnlink(file) {
  try {
    fs.unlinkSync(file);
  } catch {
    /* ignore */
  }
}

export function readJsonFile(file, fallback = null) {
  try {
    return JSON.parse(fs.readFileSync(file, "utf8"));
  } catch {
    return fallback;
  }
}

export function writeJsonFile(file, obj, { mode = 0o600 } = {}) {
  ensureDir(path.dirname(file));
  const tmp = `${file}.tmp-${process.pid}`;
  fs.writeFileSync(tmp, JSON.stringify(obj, null, 2) + "\n", { mode });
  fs.renameSync(tmp, file);
  try {
    fs.chmodSync(file, mode);
  } catch {
    /* ignore */
  }
}

/**
 * Pattern matching for policy rules. A pattern is either a plain substring
 * (case-insensitive) or "/regex/flags" form.
 */
export function matchPattern(text, pattern) {
  if (!pattern) return false;
  if (typeof pattern !== "string") return false;
  const m = /^\/(.*)\/([a-z]*)$/.exec(pattern);
  if (m) {
    try {
      return new RegExp(m[1], m[2] || "i").test(text);
    } catch {
      /* not a valid /regex/flags — fall through to a plain substring match */
    }
  }
  return text.toLowerCase().includes(pattern.toLowerCase());
}

export function matchesAny(text, patterns) {
  if (!Array.isArray(patterns) || patterns.length === 0) return false;
  for (const p of patterns) {
    if (matchPattern(text ?? "", p)) return true;
  }
  return false;
}

/** Deterministic JSON stringify (sorted keys) for hashing. */
export function stableStringify(v) {
  if (v === null || typeof v !== "object") return JSON.stringify(v);
  if (Array.isArray(v)) return "[" + v.map(stableStringify).join(",") + "]";
  const keys = Object.keys(v).sort();
  return "{" + keys.map((k) => JSON.stringify(k) + ":" + stableStringify(v[k])).join(",") + "}";
}
