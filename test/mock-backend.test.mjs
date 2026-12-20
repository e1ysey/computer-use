/**
 * Unit tests: MockBackend rendered-image memo (sound invalidation by state.version).
 */
import test from "node:test";
import assert from "node:assert/strict";
import { MockBackend } from "../src/daemon/backends/mock.js";

test("mock screenshots are memoised until the state version changes", async () => {
  const b = new MockBackend({ log: console, timeoutMs: 5000 });

  const d1 = await b.getScreenshot({});
  const d2 = await b.getScreenshot({});
  assert.equal(d1, d2, "unchanged desktop reuses the memoised shot");
  assert.ok(d1.bytes.length > 0 && d1.width === 1440 && d1.height === 900);

  const w1 = await b.getScreenshot({ window_id: 1001 });
  const w2 = await b.getScreenshot({ window_id: 1001 });
  assert.equal(w1, w2, "unchanged window reuses the memoised shot");

  // Every act bumps state.version → both the desktop and window renders change.
  await b.act({ type: "move", x: 5, y: 5 });
  const d3 = await b.getScreenshot({});
  const w3 = await b.getScreenshot({ window_id: 1001 });
  assert.notEqual(d3, d1);
  assert.ok(!d3.bytes.equals(d1.bytes), "desktop render invalidated after act");
  assert.ok(!w3.bytes.equals(w1.bytes), "window render invalidated after act");

  // Window geometry/title/focus changes are part of the key too (direct mutation, no act).
  b.windows[2].focused = true; // 1002 was unfocused → accent bar moves
  const d4 = await b.getScreenshot({});
  assert.ok(!d4.bytes.equals(d3.bytes), "desktop render invalidated by window state change");
});
