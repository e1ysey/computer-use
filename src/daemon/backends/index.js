/**
 * Backend selection.
 *
 * Priority:
 *   1. COMPUTER_USE_BACKEND env ("mock" | "vendor-linux" | "helper" | "auto")
 *   2. config.backend
 *   3. auto: native backend when available and usable, else mock
 *
 * "helper" (macOS / Windows helpers, or any custom stdio helper) uses
 * config.helperCmd or COMPUTER_USE_HELPER_CMD (a string command or argv array).
 */
import fs from "node:fs";
import path from "node:path";
import { MockBackend } from "./mock.js";
import { HelperBackend, VendorLinuxBackend } from "./helper-backend.js";
import { ErrorCode, ComputerUseError } from "../../shared/errors.js";
import { packageRoot } from "../../shared/paths.js";

/**
 * Is `cmd` an executable we can spawn? On Windows a bare name such as
 * "powershell" resolves through PATHEXT (powershell.exe, .cmd, .bat …), which
 * fs.existsSync(path.join(dir, name)) alone misses.
 */
export function executableExists(cmd, env = process.env) {
  const isWin = process.platform === "win32";
  const exts = isWin ? String(env.PATHEXT || ".COM;.EXE;.BAT;.CMD").split(";").filter(Boolean) : [""];
  const isFile = (p) => {
    try {
      return fs.statSync(p).isFile();
    } catch {
      return false;
    }
  };
  const candidates = (p) => {
    if (!isWin) return [p];
    const lower = p.toLowerCase();
    if (exts.some((e) => lower.endsWith(e.toLowerCase()))) return [p];
    return [p, ...exts.map((e) => p + e)];
  };
  if (/[\\/]/.test(cmd)) return candidates(cmd).some(isFile);
  const dirs = String(env.PATH || "").split(path.delimiter).filter(Boolean);
  return dirs.some((d) => candidates(path.join(d, cmd)).some(isFile));
}

export function helperArgvFrom(config, env = process.env) {
  const raw = env.COMPUTER_USE_HELPER_CMD || config.helperCmd;
  if (!raw) return null;
  if (Array.isArray(raw)) return raw.map(String);
  // String form: allow simple "cmd arg arg" splitting (no shell quoting).
  const parts = String(raw).trim().split(/\s+/);
  return parts.length ? parts : null;
}

/**
 * @param {{config: any, log: any, runtimeDir: string, env?: NodeJS.ProcessEnv}} args
 * @returns {Promise<import("./base.js").Backend>}
 */
export async function createBackend({ config, log, runtimeDir, env = process.env }) {
  const tmpDir = path.join(runtimeDir, "tmp");
  const common = {
    log,
    tmpDir,
    timeoutMs: config.limits.actionTimeoutMs,
    axMaxNodes: config.limits.axMaxNodes,
    axMaxChars: config.limits.axMaxChars,
  };
  const pkgRoot = packageRoot();
  const choice = String(env.COMPUTER_USE_BACKEND || config.backend || "auto").toLowerCase();

  const makeMock = (reason) => {
    if (reason) log?.warn?.("using mock backend", { reason });
    return new MockBackend(common);
  };

  if (choice === "mock") return makeMock();

  if (choice === "vendor-linux") {
    const b = new VendorLinuxBackend({ ...common, binPath: config.vendorLinuxBin || undefined, pkgRoot });
    await b.init();
    return b;
  }

  if (choice === "helper" || choice === "macos" || choice === "windows") {
    const argv = helperArgvFrom(config, env);
    if (!argv) {
      throw new ComputerUseError(`backend "${choice}" requires config.helperCmd or COMPUTER_USE_HELPER_CMD`, {
        code: ErrorCode.BACKEND_UNAVAILABLE,
      });
    }
    if (!executableExists(argv[0], env)) {
      throw new ComputerUseError(`helper executable not found: ${argv[0]}`, { code: ErrorCode.BACKEND_UNAVAILABLE });
    }
    const b = new HelperBackend({ ...common, argv, id: choice === "helper" ? "helper" : choice, native: true });
    await b.init();
    return b;
  }

  if (choice !== "auto") {
    throw new ComputerUseError(`unknown backend "${choice}" (use auto|mock|vendor-linux|helper)`, {
      code: ErrorCode.INVALID_PARAMS,
    });
  }

  // ---- auto
  if (process.platform === "linux" && env.DISPLAY) {
    try {
      const b = new VendorLinuxBackend({ ...common, binPath: config.vendorLinuxBin || undefined, pkgRoot });
      await b.init();
      return b;
    } catch (err) {
      log?.warn?.("vendor-linux backend unavailable, falling back to mock", { error: err.message });
    }
  }
  if (helperArgvFrom(config, env)) {
    try {
      const b = new HelperBackend({ ...common, argv: helperArgvFrom(config, env), id: "helper", native: true });
      await b.init();
      return b;
    } catch (err) {
      log?.warn?.("helper backend unavailable, falling back to mock", { error: err.message });
    }
  }
  return makeMock(process.platform === "linux" && env.DISPLAY ? undefined : "no display / no native helper on this platform");
}
