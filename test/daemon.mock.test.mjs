/**
 * Integration tests: daemon + SDK against the mock backend.
 * (Unit-level behaviour of the transport, actions, observation, policy, audit.)
 */
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { makeTempEnv, cleanupTemp, startDaemon, waitFor, endpointFor } from "./helpers.mjs";
import { ensureDaemon } from "../src/sdk/client.mjs";

const T = makeTempEnv();
let daemon;
let client;

test.before(async () => {
  daemon = await startDaemon(T.env);
  ({ client } = await ensureDaemon({
    socketPath: endpointFor(T.env),
    spawnIfMissing: false,
  }));
});

test.after(async () => {
  try {
    client?.close();
  } catch {
    /* ignore */
  }
  await daemon?.stop();
  cleanupTemp(T.dir);
});

test("system.hello reports daemon + backend info", async () => {
  const h = await client.hello();
  assert.equal(h.name, "computer-used");
  assert.equal(h.protocol, "computer-use/1");
  assert.equal(h.backend.id, "mock");
  assert.equal(h.backend.native, false);
  assert.ok(h.pid > 0);
  assert.equal(h.session.status, "idle");
  assert.ok(h.runtime_dir.endsWith("rt"));
  assert.ok(h.http_port > 0);
  const ping = await client.ping();
  assert.equal(ping.pong, true);
});

test("windows.list exposes the mock desktop", async () => {
  const res = await client.listWindows();
  assert.equal(res.count, 3);
  const doc = res.windows.find((w) => w.id === 1001);
  assert.ok(doc);
  assert.equal(doc.focused, true);
  assert.match(doc.title, /Quarterly Report/);
  for (const w of res.windows) {
    for (const k of ["id", "app", "title", "x", "y", "width", "height", "window_type"]) assert.ok(k in w, `window field ${k}`);
  }
});

test("window.state returns a condensed AX tree, query filter and a real lossless WebP screenshot", async () => {
  const st = await client.windowState({ window_id: 1001, include_screenshot: true });
  assert.equal(st.window.id, 1001);
  assert.equal(st.ax_tree_source, "mock");
  assert.match(st.ax.text, /textfield "Search"/);
  assert.match(st.ax.text, /button "Share"/);
  assert.ok(st.ax.nodes >= 10);
  assert.equal(st.screenshots.length, 1);
  const shot = st.screenshots[0];
  assert.equal(shot.mime, "image/webp");
  assert.equal(shot.width, 760);
  assert.equal(shot.height, 580);
  assert.ok(fs.existsSync(shot.path), "screenshot file exists");
  const bytes = fs.readFileSync(shot.path);
  // Lossless WebP container: RIFF <size> WEBP VP8L ...
  assert.equal(bytes.subarray(0, 4).toString("ascii"), "RIFF");
  assert.equal(bytes.subarray(8, 16).toString("ascii"), "WEBPVP8L");

  const filtered = await client.windowState({ window_id: 1001, include_screenshot: false, query: "share" });
  assert.match(filtered.ax.text, /button "Share"/);
  assert.doesNotMatch(filtered.ax.text, /textfield/);
});

test("window.state with a bogus window id fails with window_not_found", async () => {
  await assert.rejects(client.windowState({ window_id: 999999 }), (err) => {
    assert.equal(err.code, "window_not_found");
    return true;
  });
});

test("window_id accepts a numeric string and rejects non-integers", async () => {
  const st = await client.windowState({ window_id: "1002", include_screenshot: false });
  assert.equal(st.window.id, 1002);
  await assert.rejects(client.windowState({ window_id: "nope" }), (err) => {
    assert.equal(err.code, "invalid_params");
    return true;
  });
  await assert.rejects(client.windowState({ window_id: 1002.5 }), (err) => {
    assert.equal(err.code, "invalid_params");
    return true;
  });
});

test("a null policy section in config.json does not break actions", async () => {
  const T2 = makeTempEnv();
  fs.mkdirSync(T2.env.COMPUTER_USE_CONFIG_DIR, { recursive: true });
  fs.writeFileSync(path.join(T2.env.COMPUTER_USE_CONFIG_DIR, "config.json"), JSON.stringify({ policy: null, limits: { maxActionsPerCall: 5 } }));
  const d2 = await startDaemon(T2.env);
  const { client: c2 } = await ensureDaemon({ socketPath: endpointFor(T2.env), spawnIfMissing: false });
  try {
    const res = await c2.act([{ type: "click", window_id: 1001, x: 5, y: 5 }]);
    assert.equal(res.ok, true, JSON.stringify(res));
    const pol = await c2.call("policy.get", {});
    assert.deepEqual(pol.policy, { allowWindows: [], denyWindows: [], denyActions: [], dryRun: false });
  } finally {
    c2.close();
    await d2.stop();
    cleanupTemp(T2.dir);
  }
});

test("act: click → type_text → settle changes observable state and is audited", async () => {
  const res = await client.act([
    { type: "click", window_id: 1001, element_id: "m:1001:search" },
    { type: "type_text", text: "hello computer-use", window_id: 1001 },
    { type: "settle", window_id: 1001, quiet_ms: 80, max_ms: 1000, poll_ms: 30 },
  ]);
  assert.equal(res.ok, true);
  assert.equal(res.results.length, 3);
  assert.ok(res.results.every((r) => r.ok));
  assert.equal(res.results[2].type, "settle");
  assert.equal(res.results[2].output.settled, true);

  const st = await client.windowState({ window_id: 1001, include_screenshot: false, query: "hello computer-use" });
  assert.match(st.ax.text, /value="hello computer-use"/);

  const audit = await client.auditTail(5);
  const types = audit.lines.map((l) => l.type).filter(Boolean);
  assert.ok(types.includes("click"));
  assert.ok(types.includes("type_text"));
  assert.ok(fs.existsSync(path.join(T.env.COMPUTER_USE_STATE_DIR, "audit.jsonl")));
});

test("act: settle waits at least quiet_ms but returns without a poll_ms tail", async () => {
  // Stable window, default settle settings (quiet_ms 250, poll_ms 120). The
  // quiet window must be honoured (>= 250 ms) and the wait must land on the
  // boundary instead of rounding up to the next poll slot (~360 ms).
  const t0 = Date.now();
  const res = await client.act([{ type: "settle", window_id: 1001 }]);
  const wall = Date.now() - t0;
  const r = res.results[0];
  assert.equal(res.ok, true);
  assert.equal(r.ok, true);
  assert.equal(r.output.settled, true);
  assert.ok(r.output.waited_ms >= 250, `waited_ms ${r.output.waited_ms} < quiet_ms 250`);
  assert.ok(r.output.waited_ms < 320, `waited_ms ${r.output.waited_ms} still has a poll tail`);
  assert.ok(wall < 400, `wall ${wall}ms — daemon adds no extra delay`);
  // A poll timer may fire a fraction of a ms early, adding one cheap re-check.
  assert.ok(r.output.polls <= 6, `polls ${r.output.polls}`);
});

test("act: invalid action is rejected with JSON-RPC invalid params", async () => {
  await assert.rejects(client.act([{ type: "teleport" }]), (err) => {
    assert.equal(err.rpcCode, -32602);
    assert.equal(err.code, "invalid_params");
    assert.match(err.message, /unknown action type/);
    return true;
  });
  await assert.rejects(client.act([]), /non-empty array/);
});

test("act: stop_on_error=false keeps going after a failure", async () => {
  const res = await client.act([{ type: "activate_window", window_id: 424242 }, { type: "wait", ms: 5 }], { stopOnError: false });
  assert.equal(res.ok, false);
  assert.equal(res.results.length, 2);
  assert.equal(res.results[0].ok, false);
  assert.equal(res.results[0].error.code, "window_not_found");
  assert.equal(res.results[1].ok, true);
});

test("unknown method returns -32601", async () => {
  await assert.rejects(client.call("does.not.exist"), (err) => {
    assert.equal(err.rpcCode, -32601);
    assert.equal(err.code, "method_not_found");
    return true;
  });
});

test("overlay RPC methods are gone (no-overlay build)", async () => {
  await assert.rejects(client.call("ui.draw", { ops: [{ type: "circle", x: 1, y: 1 }] }), /method not found/);
  await assert.rejects(client.call("ui.clear"), /method not found/);
});

test("status.set / input.cancel / policy.get", async () => {
  await client.setStatus("paused", "unit test");
  assert.equal((await client.hello()).session.status, "paused");
  await client.setStatus("idle");
  await client.cancel();
  const pol = await client.call("policy.get");
  assert.ok(pol.policy && Array.isArray(pol.policy.denyActions));
  await assert.rejects(client.setStatus("bogus"), /idle\|watching\|acting\|paused/);
});

test("observe loop emits frames + changed flag; frame.get returns bytes", async () => {
  const frames = [];
  const unsub = client.subscribe((ev) => {
    if (ev.type === "obs.frame") frames.push(ev);
  });
  const info = await client.observeStart({ fps: 10 });
  assert.ok(info.fps >= 9 && info.fps <= 10);
  await waitFor(() => frames.length >= 3, { what: "3 observation frames", timeoutMs: 4000 });
  await client.observeStop();
  unsub();
  assert.equal(frames[0].changed, true, "first frame is marked changed");
  const f = frames[frames.length - 1];
  assert.ok(f.path && fs.existsSync(f.path));
  assert.equal(f.mime, "image/webp");
  assert.ok(f.width > 0 && f.height > 0);
  const got = await client.frameGet(f.seq);
  assert.ok(got.data_b64.length > 100);
  const latest = await client.observeLatest();
  assert.ok(latest.frame && latest.frame.seq >= f.seq - 2);
  await assert.rejects(client.frameGet(99999999), /not found/);
});

test("concurrent requests are all answered on one connection", async () => {
  const [a, b, c] = await Promise.all([client.listWindows(), client.hello(), client.listWindows()]);
  assert.equal(a.count, 3);
  assert.equal(b.name, "computer-used");
  assert.equal(c.count, 3);
});

test("system.shutdown stops the daemon and cleans runtime files", async () => {
  const sock = endpointFor(T.env);
  const res = await client.shutdown();
  assert.deepEqual(res, { ok: true });
  if (process.platform !== "win32") {
    await waitFor(() => !fs.existsSync(sock), { what: "socket removal", timeoutMs: 4000 });
  }
  await new Promise((r) => setTimeout(r, 200));
  assert.equal(fs.existsSync(path.join(T.env.COMPUTER_USE_RUNTIME_DIR, "daemon.json")), false);
  assert.equal(daemon.proc.exitCode === 0 || daemon.proc.exitCode === null, true);
});

// ---------------------------------------------------------------- policy (separate daemon)
test("policy: dryRun + denyActions are enforced", async () => {
  const P = makeTempEnv();
  fs.mkdirSync(P.env.COMPUTER_USE_CONFIG_DIR, { recursive: true });
  fs.writeFileSync(
    path.join(P.env.COMPUTER_USE_CONFIG_DIR, "config.json"),
    JSON.stringify({ policy: { dryRun: true, denyActions: ["launch_app"] } })
  );
  const d2 = await startDaemon(P.env);
  const { client: c2 } = await ensureDaemon({
    socketPath: endpointFor(P.env),
    spawnIfMissing: false,
  });
  try {
    const r = await c2.act([{ type: "type_text", text: "should not be typed", window_id: 1001 }]);
    assert.equal(r.ok, true);
    assert.equal(r.results[0].output.dry_run, true);
    const st = await c2.windowState({ window_id: 1001, include_screenshot: false, query: "should not" });
    assert.equal(st.ax.nodes, 0, "dryRun did not modify state");

    const pol = await c2.call("policy.get");
    assert.equal(pol.policy.dryRun, true);

    const denied = await c2.act([{ type: "launch_app", app: "firefox" }]);
    assert.equal(denied.ok, false);
    assert.equal(denied.results[0].error.code, "policy_denied");
    assert.match(denied.results[0].error.message, /denyActions/);
  } finally {
    c2.close();
    await d2.stop();
    cleanupTemp(P.dir);
  }
});
