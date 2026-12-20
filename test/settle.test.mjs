/**
 * Unit tests: waitForSettle (deterministic virtual clock + one real-timer smoke).
 */
import test from "node:test";
import assert from "node:assert/strict";
import { waitForSettle } from "../src/daemon/settle.js";

/** Virtual clock: every getWindowState costs `cost` ms; sleep advances time. */
function virtualBackend(cost, hashFor = () => "h-stable") {
  let t = 0;
  let calls = 0;
  const backend = {
    async getWindowState() {
      calls++;
      t += cost;
      return { ax: { hash: hashFor(calls) } };
    },
  };
  return {
    backend,
    now: () => t,
    sleepFn: async (ms) => {
      t += ms;
    },
    calls: () => calls,
  };
}

test("waitForSettle: slow polls overlap the confirming poll with the quiet window", async () => {
  // quiet 100 ms, each poll 50 ms. Starting the confirming poll at the
  // boundary would cost 50 + 100 + 50 = 200 ms; overlapping it costs 150 ms.
  const v = virtualBackend(50);
  const r = await waitForSettle({ backend: v.backend, window_id: 1, quiet_ms: 100, max_ms: 2000, poll_ms: 120, now: v.now, sleepFn: v.sleepFn });
  assert.equal(r.settled, true);
  assert.equal(r.waited_ms, 150);
  assert.equal(r.polls, 2);
  assert.equal(r.hash, "h-stable");
});

test("waitForSettle: a hash change restarts the quiet window", async () => {
  // Poll 1: "a"; poll 2: "b" (changed -> timer restarts); polls 3+: "b" stable.
  const hashes = ["a", "b", "b", "b"];
  const v = virtualBackend(10, (n) => hashes[Math.min(n - 1, hashes.length - 1)]);
  const r = await waitForSettle({ backend: v.backend, window_id: 1, quiet_ms: 100, max_ms: 5000, poll_ms: 120, now: v.now, sleepFn: v.sleepFn });
  assert.equal(r.settled, true);
  // 10 (poll1) + 90 (sleep) + 10 (poll2, hash change -> lastChange=110) + 90 (sleep) + 10 (poll3) = 210
  assert.equal(r.waited_ms, 210);
  assert.equal(r.polls, 3);
});

test("waitForSettle: fast polls still honour quiet_ms, bounded polls", async () => {
  const v = virtualBackend(1);
  const r = await waitForSettle({ backend: v.backend, window_id: 1, quiet_ms: 80, max_ms: 1000, poll_ms: 30, now: v.now, sleepFn: v.sleepFn });
  assert.equal(r.settled, true);
  assert.ok(r.waited_ms >= 80, `waited_ms ${r.waited_ms} < quiet_ms`);
  assert.ok(r.waited_ms <= 80 + 30 + 2, `waited_ms ${r.waited_ms} should stop at the boundary`);
  assert.ok(r.polls >= 2 && r.polls <= 5, `polls ${r.polls}`);
});

test("waitForSettle: gives up at max_ms when the tree never settles", async () => {
  let n = 0;
  const v = virtualBackend(10, () => `h${++n}`); // every poll differs
  const r = await waitForSettle({ backend: v.backend, window_id: 1, quiet_ms: 500, max_ms: 50, poll_ms: 20, now: v.now, sleepFn: v.sleepFn });
  assert.equal(r.settled, false);
  assert.ok(r.polls >= 1 && r.polls <= 3, `polls ${r.polls}`);
});

test("waitForSettle: real timers — settles on a stable tree no earlier than quiet_ms", async () => {
  const backend = {
    async getWindowState() {
      return { ax: { hash: "h" } };
    },
  };
  const r = await waitForSettle({ backend, window_id: 1, quiet_ms: 60, max_ms: 1000, poll_ms: 30 });
  assert.equal(r.settled, true);
  assert.ok(r.waited_ms >= 60, `waited_ms ${r.waited_ms} < quiet_ms`);
  assert.ok(r.waited_ms < 400, `waited_ms ${r.waited_ms} too slow`);
});
