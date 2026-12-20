/**
 * Small helpers for the daemon entry point (kept out of main.js so the entry
 * stays readable and testable).
 */
import fs from "node:fs";
import { daemonInfoPath } from "../shared/paths.js";

export { daemonInfoPath, ensureRuntimeLayout, logsDir, socketPath } from "../shared/paths.js";

export function readJsonFileSafe(file) {
  try {
    return JSON.parse(fs.readFileSync(file, "utf8"));
  } catch {
    return null;
  }
}
