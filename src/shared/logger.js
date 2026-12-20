/**
 * Minimal structured logger. Never writes to stdout (that belongs to the
 * transport in MCP/daemon contexts).
 */
import fs from "node:fs";
import path from "node:path";

const LEVELS = { debug: 10, info: 20, warn: 30, error: 40, silent: 99 };

export function createLogger(name, opts = {}) {
  const levelName = String(opts.level ?? process.env.COMPUTER_USE_LOG ?? "info").toLowerCase();
  const level = LEVELS[levelName] ?? LEVELS.info;
  let stream = null;
  if (opts.file) {
    try {
      fs.mkdirSync(path.dirname(opts.file), { recursive: true, mode: 0o700 });
      stream = fs.createWriteStream(opts.file, { flags: "a", mode: 0o600 });
      stream.on("error", () => {
        stream = null;
      });
    } catch {
      stream = null;
    }
  }
  // stderr when there is no log file, or when the caller explicitly asks for it (a TTY).
  const toStderr = opts.stderr !== false && (opts.file === undefined || opts.stderr === true);

  function emit(lvl, msg, fields) {
    if (LEVELS[lvl] < level) return;
    let line = `${new Date().toISOString()} ${lvl.toUpperCase().padEnd(5)} ${name} ${msg}`;
    if (fields !== undefined) {
      try {
        line += " " + JSON.stringify(fields, replacer);
      } catch {
        line += " [unserializable]";
      }
    }
    line += "\n";
    if (toStderr || !stream) {
      try {
        process.stderr.write(line);
      } catch {
        /* ignore */
      }
    }
    if (stream) stream.write(line);
  }

  return {
    debug: (msg, fields) => emit("debug", msg, fields),
    info: (msg, fields) => emit("info", msg, fields),
    warn: (msg, fields) => emit("warn", msg, fields),
    error: (msg, fields) => emit("error", msg, fields),
    child: (sub) => createLogger(`${name}:${sub}`, opts),
    close: () =>
      new Promise((res) => {
        if (!stream) return res();
        stream.end(() => res());
      }),
  };
}

function replacer(_key, value) {
  if (value instanceof Error) return { name: value.name, message: value.message, stack: value.stack };
  if (typeof value === "bigint") return value.toString();
  return value;
}
