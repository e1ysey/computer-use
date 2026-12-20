/**
 * Integration tests: the `computer-use` CLI (spawned as a subprocess, JSON mode).
 */
import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { makeTempEnv, cleanupTemp, CLI_MAIN } from "./helpers.mjs";

const T = makeTempEnv();

function cli(args, opts = {}) {
  return spawnSync(process.execPath, [CLI_MAIN, ...args], {
    env: T.env,
    encoding: "utf8",
    timeout: opts.timeout ?? 30000,
  });
}

test.after(() => {
  try {
    cli(["daemon", "stop"], { timeout: 6000 });
  } catch {
    /* ignore */
  }
  cleanupTemp(T.dir);
});

test("status --json auto-spawns a daemon and reports it", () => {
  const r = cli(["status", "--json"]);
  assert.equal(r.status, 0, r.stderr);
  const h = JSON.parse(r.stdout);
  assert.equal(h.name, "computer-used");
  assert.equal(h.backend.id, "mock");
  assert.ok(h.pid > 0);
});

test("windows --json lists the mock desktop", () => {
  const r = cli(["windows", "--json"]);
  assert.equal(r.status, 0, r.stderr);
  const res = JSON.parse(r.stdout);
  assert.equal(res.count, 3);
  assert.ok(res.windows.some((w) => w.id === 1001 && w.focused));
});

test("windows (human table) prints a table", () => {
  const r = cli(["windows"]);
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /1001\s+computer-use-demo/);
  assert.match(r.stdout, /Quarterly Report/);
});

test("state 1001 --json returns AX text and screenshot path; --query filters", () => {
  const r = cli(["state", "1001", "--json"]);
  assert.equal(r.status, 0, r.stderr);
  const res = JSON.parse(r.stdout);
  assert.match(res.ax.text, /textfield "Search"/);
  assert.equal(res.screenshots.length, 1);
  const r2 = cli(["state", "1001", "--json", "--query", "Share", "--no-shot"]);
  const res2 = JSON.parse(r2.stdout);
  assert.match(res2.ax.text, /"Share"/);
  assert.equal(res2.screenshots.length, 0);
});

test("state --json for unknown window exits 1 with a clean error", () => {
  const r = cli(["state", "999999", "--json"]);
  assert.equal(r.status, 1);
  assert.match(r.stderr, /window_not_found|not found/);
});

test("act via CLI changes state (click element + type_text)", () => {
  const actions = JSON.stringify([
    { type: "click", window_id: 1001, element_id: "m:1001:search" },
    { type: "type_text", text: "cli text", window_id: 1001 },
  ]);
  const r = cli(["act", actions]);
  assert.equal(r.status, 0, r.stderr + r.stdout);
  assert.match(r.stdout, /action\(s\)/);
  const st = JSON.parse(cli(["state", "1001", "--json", "--query", "cli text", "--no-shot"]).stdout);
  assert.match(st.ax.text, /value="cli text"/);
});

test("act with invalid JSON exits 1 and explains", () => {
  const r = cli(["act", "{oops"]);
  assert.equal(r.status, 1);
  assert.match(r.stderr, /invalid JSON/);
});

test("click x y and key commands run", () => {
  assert.equal(cli(["click", "100", "120"]).status, 0);
  assert.equal(cli(["key", "ctrl+l"]).status, 0);
  const r = cli(["move", "150", "160"]);
  assert.equal(r.status, 0, r.stderr);
});

test("status-set / cancel work", () => {
  assert.equal(cli(["status-set", "watching", "test"]).status, 0);
  assert.equal(cli(["cancel"]).status, 0);
  assert.equal(cli(["status-set", "idle"]).status, 0);
});

test("audit shows recent actions", () => {
  const r = cli(["audit", "--json", "--n", "5"]);
  assert.equal(r.status, 0, r.stderr);
  const res = JSON.parse(r.stdout);
  assert.ok(Array.isArray(res.lines));
});

test("doctor --json reports checks", () => {
  const r = cli(["doctor", "--json"]);
  assert.equal(r.status, 0, r.stderr);
  const res = JSON.parse(r.stdout);
  const daemonCheck = res.checks.find((c) => c.name === "daemon");
  assert.ok(daemonCheck.ok);
  assert.ok(res.checks.find((c) => c.name === "node version").ok);
});

test("observe --json --seconds 1 --fps 5 emits obs.frame events", () => {
  const r = cli(["observe", "--json", "--seconds", "1", "--fps", "5"], { timeout: 20000 });
  assert.equal(r.status, 0, r.stderr);
  const lines = r.stdout.trim().split("\n").map((l) => JSON.parse(l));
  const frames = lines.filter((l) => l.type === "obs.frame");
  assert.ok(frames.length >= 2, `expected >=2 frames, got ${frames.length}`);
  assert.ok(frames[0].seq > 0 && frames[0].path);
});

test("daemon stop then status re-spawns", () => {
  const stop = cli(["daemon", "stop"]);
  assert.equal(stop.status, 0, stop.stderr);
  const again = cli(["status", "--json"]);
  assert.equal(again.status, 0, again.stderr);
  assert.equal(JSON.parse(again.stdout).backend.id, "mock");
});

test("--json errors go to stderr and exit code 1", () => {
  const r = cli(["state", "--json", "notanumber"]);
  assert.equal(r.status, 1);
  assert.ok(r.stderr.length > 0);
});
