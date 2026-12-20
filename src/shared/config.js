/**
 * Configuration: defaults + ~/.config/computer-use/config.json (deep-merged).
 * Every field is optional; a missing or malformed file yields defaults.
 */
import fs from "node:fs";
import { configPath } from "./paths.js";
import { deepMerge, isPlainObject, writeJsonFile } from "./util.js";

export const DEFAULT_CONFIG = Object.freeze({
  /** "auto" | "mock" | "vendor-linux" | "macos" | "windows" */
  backend: "auto",
  /** Explicit path to the Linux helper binary (else auto-detected). */
  vendorLinuxBin: null,
  /** Explicit path to a macOS / Windows helper executable, if used. */
  helperCmd: null,
  observe: {
    fps: 2,
    jpegQuality: 70,
    maxWidth: 1280,
  },
  policy: {
    /** If non-empty, window-targeted actions are only allowed on matching windows. */
    allowWindows: [],
    /** Any matching window is off-limits for window-targeted actions. */
    denyWindows: [],
    /** Action types that are denied outright, e.g. ["launch_app"]. */
    denyActions: [],
    /** If true, actions are validated and logged but never executed. */
    dryRun: false,
  },
  limits: {
    maxActionsPerCall: 50,
    maxTextLength: 100000,
    actionTimeoutMs: 30000,
    axMaxNodes: 800,
    axMaxChars: 24000,
  },
});

export function loadConfig() {
  let raw = {};
  try {
    raw = JSON.parse(fs.readFileSync(configPath(), "utf8"));
  } catch {
    raw = {};
  }
  if (!isPlainObject(raw)) raw = {};
  const cfg = deepMerge(DEFAULT_CONFIG, raw);
  // A section set to null (or a non-object) must not crash every action: restore the defaults.
  for (const section of ["observe", "policy", "limits"]) {
    if (!isPlainObject(cfg[section])) cfg[section] = { ...DEFAULT_CONFIG[section] };
  }
  // Sanitize numbers that could hang the daemon.
  cfg.observe.fps = clampNum(cfg.observe.fps, 0.2, 10, 2);
  cfg.observe.jpegQuality = clampNum(cfg.observe.jpegQuality, 20, 95, 70);
  cfg.limits.maxActionsPerCall = clampNum(cfg.limits.maxActionsPerCall, 1, 200, 50);
  cfg.limits.maxTextLength = clampNum(cfg.limits.maxTextLength, 1, 10000000, 100000);
  cfg.limits.actionTimeoutMs = clampNum(cfg.limits.actionTimeoutMs, 100, 600000, 30000);
  cfg.limits.axMaxNodes = clampNum(cfg.limits.axMaxNodes, 50, 5000, 800);
  cfg.limits.axMaxChars = clampNum(cfg.limits.axMaxChars, 1000, 200000, 24000);
  return cfg;
}

export function saveConfig(cfg) {
  writeJsonFile(configPath(), cfg, { mode: 0o600 });
}

export function clampNum(v, min, max, dflt) {
  const n = Number(v);
  if (!Number.isFinite(n)) return dflt;
  return Math.min(max, Math.max(min, n));
}
