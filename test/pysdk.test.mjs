/**
 * Integration: the Python SDK's mini-CLI against the mock daemon.
 * Skipped automatically when python3 is unavailable.
 */
import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync, spawn } from "node:child_process";
import path from "node:path";
import { makeTempEnv, cleanupTemp, startDaemon, ROOT } from "./helpers.mjs";

const T = makeTempEnv();
const PY = path.join(ROOT, "sdks", "python", "computer_use_client.py");
let daemon;
let pythonOk = false;

test.before(async () => {
  pythonOk = spawnSync("python3", ["--version"]).status === 0;
  if (!pythonOk) return;
  daemon = await startDaemon(T.env);
});

test.after(async () => {
  await daemon?.stop();
  cleanupTemp(T.dir);
});

function py(args, opts = {}) {
  return spawnSync("python3", [PY, ...args], { env: T.env, encoding: "utf8", timeout: opts.timeout ?? 20000 });
}

test("python sdk: status --json", (t) => {
  if (!pythonOk) return t.skip("python3 not available");
  const r = py(["status", "--json"]);
  assert.equal(r.status, 0, r.stderr);
  const h = JSON.parse(r.stdout);
  assert.equal(h.name, "computer-used");
  assert.equal(h.backend.id, "mock");
});

test("python sdk: windows --json + state + act flow", (t) => {
  if (!pythonOk) return t.skip("python3 not available");
  const w = JSON.parse(py(["windows", "--json"]).stdout);
  assert.equal(w["count"], 3);
  const st = JSON.parse(py(["state", "1001", "--json"]).stdout);
  assert.match(st["ax"]["text"], /textfield "Search"/);

  const actions = JSON.stringify([
    { type: "click", window_id: 1001, element_id: "m:1001:search" },
    { type: "type_text", text: "from python", window_id: 1001 },
  ]);
  const a = py(["act", actions, "--json"]);
  assert.equal(a.status, 0, a.stderr);
  assert.equal(JSON.parse(a.stdout)["ok"], true);
  const after = JSON.parse(py(["state", "1001", "--query", "from python", "--json", "--no-shot"]).stdout);
  assert.match(after["ax"]["text"], /from python/);
});

test("python sdk: error path exits 1 with a message", (t) => {
  if (!pythonOk) return t.skip("python3 not available");
  const r = py(["act", '[{"type":"teleport"}]', "--json"]);
  assert.equal(r.status, 1);
  assert.match(r.stderr, /invalid_params|unknown action type/);
});

// Async helper kept for parity with other suites.
export function spawnAsync(cmd, args, opts) {
  return new Promise((resolve) => {
    const c = spawn(cmd, args, opts);
    let out = "";
    c.stdout.on("data", (d) => (out += d));
    c.on("close", (code) => resolve({ code, out }));
  });
}
