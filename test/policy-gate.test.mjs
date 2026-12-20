/**
 * Integration tests: the policy gate as the daemon actually enforces it
 * (window rules on a real daemon, flow steps, apps.launch + audit).
 */
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { makeTempEnv, cleanupTemp, startDaemon, endpointFor } from "./helpers.mjs";
import { ensureDaemon } from "../src/sdk/client.mjs";

/** Start a daemon with the given config.json and run fn(client). */
async function withDaemon(config, fn) {
  const T = makeTempEnv();
  fs.mkdirSync(T.env.COMPUTER_USE_CONFIG_DIR, { recursive: true });
  fs.writeFileSync(path.join(T.env.COMPUTER_USE_CONFIG_DIR, "config.json"), JSON.stringify(config));
  const daemon = await startDaemon(T.env);
  const { client } = await ensureDaemon({ socketPath: endpointFor(T.env), spawnIfMissing: false });
  try {
    return await fn(client);
  } finally {
    client.close();
    await daemon.stop();
    cleanupTemp(T.dir);
  }
}

test("denyWindows blocks window-targeted actions on the matching window (act + flow)", async () => {
  await withDaemon({ policy: { denyWindows: ["Quarterly Report"] } }, async (client) => {
    const denied = await client.act([{ type: "click", window_id: 1001, x: 5, y: 5 }]);
    assert.equal(denied.ok, false);
    assert.equal(denied.results[0].error.code, "policy_denied");
    assert.match(denied.results[0].error.message, /denyWindows/);

    const allowed = await client.act([{ type: "click", window_id: 1002, x: 5, y: 5 }]);
    assert.equal(allowed.ok, true);

    const flow = await client.flow({ window_id: 1001, steps: [{ click: { x: 5, y: 5 } }] });
    assert.equal(flow.ok, false);
    assert.equal(flow.steps[0].error.code, "policy_denied");
  });
});

test("allowWindows whitelists window-targeted actions (act + flow) and leaves desktop-wide input alone", async () => {
  await withDaemon({ policy: { allowWindows: ["Inbox"] } }, async (client) => {
    const denied = await client.act([{ type: "click", window_id: 1001, x: 5, y: 5 }]);
    assert.equal(denied.ok, false);
    assert.equal(denied.results[0].error.code, "policy_denied");
    assert.match(denied.results[0].error.message, /allowWindows/);

    const ok = await client.act([{ type: "click", window_id: 1002, x: 5, y: 5 }]);
    assert.equal(ok.ok, true);

    const flow = await client.flow({ window_id: 1001, steps: [{ click: { x: 5, y: 5 } }] });
    assert.equal(flow.steps[0].error.code, "policy_denied");

    const desktop = await client.act([{ type: "move", x: 20, y: 20 }]);
    assert.equal(desktop.ok, true);
  });
});

test("denyActions covers wait/settle and apps.launch is gated + audited", async () => {
  await withDaemon({ policy: { denyActions: ["launch_app", "wait"] } }, async (client) => {
    const wait = await client.act([{ type: "wait", ms: 1 }]);
    assert.equal(wait.ok, false);
    assert.equal(wait.results[0].error.code, "policy_denied");

    await assert.rejects(client.call("apps.launch", { app: "computer-use-docs" }), (e) => e.code === "policy_denied");

    // launch_app through `act` is denied too — and audited
    const viaAct = await client.act([{ type: "launch_app", app: "computer-use-docs" }]);
    assert.equal(viaAct.ok, false);
    const tail = await client.auditTail(20);
    assert.ok(tail.lines.some((l) => l.type === "launch_app" && l.ok === false), "denied launch_app is audited");
  });
});

test("apps.launch succeeds, is audited, and honours dryRun", async () => {
  await withDaemon({ policy: {} }, async (client) => {
    const res = await client.call("apps.launch", { app: "computer-use-docs" });
    assert.deepEqual(res, { ok: true });
    const tail = await client.auditTail(20);
    const entry = tail.lines.find((l) => l.type === "launch_app" && l.ok === true);
    assert.ok(entry, "apps.launch is audited");
    assert.equal(entry.action.app, "computer-use-docs");
  });

  await withDaemon({ policy: { dryRun: true } }, async (client) => {
    const res = await client.call("apps.launch", { app: "computer-use-docs" });
    assert.deepEqual(res, { ok: true, dry_run: true });
    const tail = await client.auditTail(20);
    assert.equal(tail.lines.filter((l) => l.type === "launch_app").length, 0, "dryRun does not audit a launch it skipped");
  });
});
