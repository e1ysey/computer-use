/**
 * Tests: HelperBackend child lifecycle — a timed-out helper must not fail the
 * next request, and screenshots must resolve inside the daemon's tmp dir.
 */
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { HelperBackend } from "../src/daemon/backends/helper-backend.js";

// A tiny newline-JSON helper: answers list_windows / get_window_state, never
// answers "hang" (so the daemon times out and kills it).
const FAKE_HELPER = `
let buf = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (chunk) => {
  buf += chunk;
  let nl;
  while ((nl = buf.indexOf("\\n")) >= 0) {
    const line = buf.slice(0, nl).trim();
    buf = buf.slice(nl + 1);
    if (!line) continue;
    const msg = JSON.parse(line);
    const reply = (output) => process.stdout.write(JSON.stringify({ id: msg.id, ok: true, output }) + "\\n");
    if (msg.command === "hang") continue;
    if (msg.command === "list_windows") {
      reply([{ id: 1, app: "fake", title: "Fake Window", x: 0, y: 0, width: 100, height: 100, focused: true, modal: false, window_type: "normal" }]);
    } else if (msg.command === "get_window_state") {
      reply({ window: msg.input.window, ax_tree: { id: "r", role: "frame", children: [] }, ax_tree_source: "fake",
              screenshots: process.env.CU_TEST_SHOT ? [{ filepath: process.env.CU_TEST_SHOT }] : [] });
    } else {
      reply(null);
    }
  }
});
`;

function makeBackend(tmp, extraEnv = {}) {
  return new HelperBackend({
    argv: [process.execPath, "-e", FAKE_HELPER],
    id: "fake",
    native: true,
    timeoutMs: 400,
    tmpDir: path.join(tmp, "tmp"),
    axMaxNodes: 800,
    axMaxChars: 24000,
    extraEnv,
  });
}

test("helper backend: a timed-out child does not fail the next request", async () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "cu-helper-race-"));
  const b = makeBackend(tmp);
  try {
    assert.equal((await b.request("list_windows", {})).length, 1);
    await assert.rejects(b.request("hang", {}, { timeoutMs: 150 }), (e) => e.code === "timeout");
    // The replacement child must answer the very next request (the killed child's
    // late exit must not reject it).
    const wins = await b.request("list_windows", {});
    assert.equal(wins.length, 1);
  } finally {
    await b.close();
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test("helper backend: screenshots must resolve inside the tmp dir", async () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "cu-helper-shot-"));
  const tmpDir = path.join(tmp, "tmp");
  fs.mkdirSync(tmpDir, { recursive: true });
  const inside = path.join(tmpDir, "shot.jpg");
  const outside = path.join(tmp, "outside.jpg");
  const bytes = Buffer.from([0xff, 0xd8, 0xff, 0xe0, 0, 0, 0, 0, 0, 0]);
  fs.writeFileSync(inside, bytes);
  fs.writeFileSync(outside, bytes);

  const ok = makeBackend(tmp, { CU_TEST_SHOT: inside });
  try {
    const st = await ok.getWindowState({ window_id: 1, include_screenshot: true });
    assert.equal(st.screenshots.length, 1);
    assert.ok(st.screenshots[0].bytes.equals(bytes));
    assert.equal(fs.existsSync(inside), false, "the screenshot file is consumed (deleted)");
  } finally {
    await ok.close();
  }

  const bad = makeBackend(tmp, { CU_TEST_SHOT: outside });
  try {
    await assert.rejects(bad.getWindowState({ window_id: 1, include_screenshot: true }), (e) => e.code === "action_failed");
    assert.equal(fs.existsSync(outside), true, "a file outside the tmp dir is not read or deleted");
  } finally {
    await bad.close();
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});
