/**
 * Integration tests: MCP server over stdio (lazy daemon start, tools, prompts, resources).
 */
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { makeTempEnv, cleanupTemp, startMcp } from "./helpers.mjs";

const T = makeTempEnv();
let mcp;

test.before(() => {
  mcp = startMcp(T.env);
});

test.after(async () => {
  await mcp?.close();
  // stop the daemon the MCP server lazily spawned
  try {
    const info = JSON.parse(fs.readFileSync(path.join(T.env.COMPUTER_USE_RUNTIME_DIR, "daemon.json"), "utf8"));
    process.kill(info.pid, "SIGTERM");
  } catch {
    /* ignore */
  }
  cleanupTemp(T.dir);
});

test("initialize negotiates protocol and advertises capabilities", async () => {
  const r = await mcp.request("initialize", {
    protocolVersion: "2025-06-18",
    capabilities: {},
    clientInfo: { name: "test", version: "0" },
  });
  assert.equal(r.result.protocolVersion, "2025-06-18");
  assert.equal(r.result.serverInfo.name, "computer-use");
  assert.ok(r.result.capabilities.tools);
  assert.ok(r.result.capabilities.resources);
  assert.ok(r.result.capabilities.prompts);
  assert.match(r.result.instructions, /computer_/);
  mcp.notify("notifications/initialized");
});

test("initialize falls back to latest for unknown protocol versions", async () => {
  const r = await mcp.request("initialize", { protocolVersion: "1999-01-01", capabilities: {}, clientInfo: { name: "t", version: "0" } });
  assert.equal(r.result.protocolVersion, "2025-06-18");
});

test("ping works", async () => {
  const r = await mcp.request("ping");
  assert.deepEqual(r.result, {});
});

test("tools/list exposes the 7 computer_* tools with annotations", async () => {
  const r = await mcp.request("tools/list");
  const names = r.result.tools.map((t) => t.name);
  assert.deepEqual(names, [
    "computer_windows",
    "computer_observe",
    "computer_act",
    "computer_screenshot",
    "computer_wait",
    "computer_cancel",
    "computer_flow",
  ]);
  const flowTool = r.result.tools.find((t) => t.name === "computer_flow");
  assert.equal(flowTool.inputSchema.required[0], "steps");
  assert.equal(flowTool.inputSchema.additionalProperties, false);
  assert.equal(flowTool.annotations.readOnlyHint, false);
  const observe = r.result.tools.find((t) => t.name === "computer_observe");
  assert.equal(observe.annotations.readOnlyHint, true);
  assert.equal(observe.inputSchema.properties.window_id.type, "integer");
  const act = r.result.tools.find((t) => t.name === "computer_act");
  assert.equal(act.inputSchema.required[0], "actions");
  assert.ok(act.inputSchema.properties.actions.items.properties.type.enum.includes("click"));
});

test("computer_windows lazily starts the daemon and returns the mock desktop", async () => {
  const r = await mcp.request("tools/call", { name: "computer_windows", arguments: {} });
  assert.equal(r.result.isError, undefined);
  const text = r.result.content[0].text;
  assert.match(text, /3 window\(s\)/);
  assert.match(text, /id=1001/);
  assert.ok(fs.existsSync(path.join(T.env.COMPUTER_USE_RUNTIME_DIR, "daemon.json")), "daemon auto-started");
});

test("computer_observe: overview without window_id, AX tree with window_id", async () => {
  const overview = await mcp.request("tools/call", { name: "computer_observe", arguments: {} });
  assert.match(overview.result.content[0].text, /Call computer_observe with a window_id/);

  const obs = await mcp.request("tools/call", { name: "computer_observe", arguments: { window_id: 1001 } });
  const text = obs.result.content[0].text;
  assert.match(text, /window id=1001/);
  assert.match(text, /textfield "Search"/);
  assert.equal(obs.result.content.length, 1, "no image unless requested");

  const withImg = await mcp.request("tools/call", {
    name: "computer_observe",
    arguments: { window_id: 1001, include_screenshot: true, query: "Search" },
  });
  assert.equal(withImg.result.content.length, 2);
  assert.equal(withImg.result.content[1].type, "image");
  assert.equal(withImg.result.content[1].mimeType, "image/webp");
  assert.ok(withImg.result.content[1].data.length > 500);
  assert.doesNotMatch(withImg.result.content[0].text, /Share/);
});

test("computer_act runs actions and reports per-action results", async () => {
  const r = await mcp.request("tools/call", {
    name: "computer_act",
    arguments: {
      actions: [
        { type: "click", window_id: 1001, element_id: "m:1001:search" },
        { type: "type_text", text: "typed through mcp", window_id: 1001 },
      ],
    },
  });
  const text = r.result.content[0].text;
  assert.match(text, /ok\s+\[0\] click/);
  assert.match(text, /ok\s+\[1\] type_text/);
  assert.match(text, /All actions succeeded/);

  const after = await mcp.request("tools/call", {
    name: "computer_observe",
    arguments: { window_id: 1001, query: "typed through mcp" },
  });
  assert.match(after.result.content[0].text, /typed through mcp/);
});

test("computer_act settle:true + observe:true verifies in one call (opt-in)", async () => {
  // Default (flags absent): exactly one text block — no extra verify work.
  const plain = await mcp.request("tools/call", { name: "computer_act", arguments: { actions: [{ type: "move", window_id: 1001, x: 140, y: 90 }] } });
  assert.equal(plain.result.content.length, 1);
  assert.match(plain.result.content[0].text, /All actions succeeded/);

  // Opt-in: same call returns act summary + settle result + fresh observation.
  const r = await mcp.request("tools/call", {
    name: "computer_act",
    arguments: { actions: [{ type: "move", window_id: 1001, x: 160, y: 110 }], settle: true, observe: true },
  });
  assert.equal(r.result.isError, undefined);
  const blocks = r.result.content;
  assert.equal(blocks.length, 3);
  assert.match(blocks[0].text, /All actions succeeded/);
  assert.match(blocks[1].text, /Settle: UI is stable after \d+ms/);
  assert.match(blocks[2].text, /window id=1001/);
  assert.match(blocks[2].text, /textfield "Search"/);

  // No window_id in the actions → the focused window is the verify target.
  const auto = await mcp.request("tools/call", { name: "computer_act", arguments: { actions: [{ type: "wait", ms: 0 }], observe: true } });
  assert.equal(auto.result.isError, undefined);
  assert.match(auto.result.content[1].text, /window id=1001/);
});

test("computer_act validation errors become isError results, not protocol errors", async () => {
  const r = await mcp.request("tools/call", { name: "computer_act", arguments: { actions: [{ type: "teleport" }] } });
  assert.equal(r.result.isError, true);
  assert.match(r.result.content[0].text, /invalid_params/);
  assert.match(r.result.content[0].text, /unknown action type/);
});

test("unknown tool name returns isError result", async () => {
  const r = await mcp.request("tools/call", { name: "computer_nope", arguments: {} });
  assert.equal(r.result.isError, true);
  assert.match(r.result.content[0].text, /Unknown tool/);
});

test("computer_screenshot returns inline image", async () => {
  const r = await mcp.request("tools/call", { name: "computer_screenshot", arguments: { window_id: 1001 } });
  assert.equal(r.result.content[0].type, "text");
  assert.match(r.result.content[0].text, /screenshot seq=/);
  assert.equal(r.result.content[1].type, "image");
  assert.equal(r.result.content[1].mimeType, "image/webp");
});

test("computer_wait (settle) + computer_cancel", async () => {
  const w = await mcp.request("tools/call", { name: "computer_wait", arguments: { window_id: 1001, quiet_ms: 60, max_ms: 800 } });
  assert.match(w.result.content[0].text, /Settle:/);
  const w2 = await mcp.request("tools/call", { name: "computer_wait", arguments: { settle: false, ms: 30 } });
  assert.match(w2.result.content[0].text, /Waited 30ms/);

  const c = await mcp.request("tools/call", { name: "computer_cancel", arguments: {} });
  assert.match(c.result.content[0].text, /Cancel signalled/);
});

test("computer_flow runs a text-first recipe and returns page text, not a screenshot", async () => {
  const r = await mcp.request("tools/call", {
    name: "computer_flow",
    arguments: {
      window_id: 1001,
      steps: [{ type: "hello" }, { wait: { text: "hello", timeout_ms: 1000, poll_ms: 40 } }, { read: {} }, { extract: { regex: "hel+o" } }],
    },
  });
  const text = r.result.content[0].text;
  assert.match(text, /^flow ok — 4 step\(s\), \d+ms, window 1001/);
  assert.match(text, /ok   \[0\] type \(\d+ms\) \{"typed":5\}/);
  assert.match(text, /--- text ---/);
  assert.match(text, /input: Search = .*hello/);
  assert.match(text, /matches: \["hello"\]/);
  assert.equal(r.result.isError, undefined);

  // a failing step reports FAIL with the error code and stops by default
  const bad = await mcp.request("tools/call", {
    name: "computer_flow",
    arguments: { window_id: 1001, steps: [{ wait: { text: "definitely-not-here", timeout_ms: 100, poll_ms: 25 } }, { read: {} }] },
  });
  assert.match(bad.result.content[0].text, /^flow FAILED — 1 step\(s\)/);
  assert.match(bad.result.content[0].text, /FAIL \[0\] wait \(\d+ms\) — timeout:/);

  const empty = await mcp.request("tools/call", { name: "computer_flow", arguments: { steps: [] } });
  assert.equal(empty.result.isError, true);
  assert.match(empty.result.content[0].text, /steps must be a non-empty array/);
});

test("prompts: computer-use playbook", async () => {
  const list = await mcp.request("prompts/list");
  assert.equal(list.result.prompts[0].name, "computer-use");
  const get = await mcp.request("prompts/get", { name: "computer-use" });
  const text = get.result.messages[0].content.text;
  assert.match(text, /computer_observe/);
  assert.match(text, /element_id/);
  const missing = await mcp.request("prompts/get", { name: "nope" });
  assert.equal(missing.error.code, -32602);
});

test("resources: windows / state / protocol", async () => {
  const list = await mcp.request("resources/list");
  assert.deepEqual(
    list.result.resources.map((r) => r.uri),
    ["computer-use://windows", "computer-use://state", "computer-use://protocol"]
  );
  const w = await mcp.request("resources/read", { uri: "computer-use://windows" });
  assert.match(w.result.contents[0].text, /window\(s\)/);
  const s = await mcp.request("resources/read", { uri: "computer-use://state" });
  const json = JSON.parse(s.result.contents[0].text);
  assert.equal(json.backend.id, "mock");
  const p = await mcp.request("resources/read", { uri: "computer-use://protocol" });
  assert.match(p.result.contents[0].text, /computer_act/);
  const bad = await mcp.request("resources/read", { uri: "computer-use://nope" });
  assert.equal(bad.error.code, -32002);
});

test("computer_cancel interrupts a running computer_act (requests are not serialized)", async () => {
  const t0 = Date.now();
  const actP = mcp.request("tools/call", {
    name: "computer_act",
    arguments: { actions: [{ type: "wait", ms: 900 }, { type: "wait", ms: 900 }] },
  });
  await new Promise((r) => setTimeout(r, 150));
  const cancelR = await mcp.request("tools/call", { name: "computer_cancel", arguments: {} });
  assert.match(cancelR.result.content[0].text, /Cancel signalled/);
  const actR = await actP;
  const elapsed = Date.now() - t0;
  assert.ok(elapsed < 1500, `act should stop early, took ${elapsed}ms`);
  assert.match(actR.result.content[0].text, /cancelled/);
});

test("unknown methods return -32601; parse errors return -32700", async () => {
  const r = await mcp.request("does/not/exist", {});
  assert.equal(r.error.code, -32601);

  // raw garbage line -> parse error notification (id null)
  mcp.proc.stdin.write("{not json\n");
  await new Promise((r) => setTimeout(r, 150));
  const pe = mcp.notifications.find((n) => n.error && n.error.code === -32700);
  assert.ok(pe, "parse error emitted");
});

test("tools/call reconnects after the daemon is killed (no per-call liveness ping)", async () => {
  const infoPath = path.join(T.env.COMPUTER_USE_RUNTIME_DIR, "daemon.json");
  const before = JSON.parse(fs.readFileSync(infoPath, "utf8"));
  process.kill(before.pid, "SIGKILL");
  await new Promise((r) => setTimeout(r, 200));
  const r = await mcp.request("tools/call", { name: "computer_windows", arguments: {} });
  assert.equal(r.result.isError, undefined, r.result.content?.[0]?.text);
  assert.match(r.result.content[0].text, /window\(s\)/);
  const after = JSON.parse(fs.readFileSync(infoPath, "utf8"));
  assert.notEqual(after.pid, before.pid, "a fresh daemon was started and connected");
});

test("closing stdin makes the MCP server exit 0", async () => {
  mcp.proc.stdin.end();
  await new Promise((resolve) => {
    if (mcp.proc.exitCode !== null) return resolve();
    mcp.proc.once("exit", resolve);
    setTimeout(() => {
      try {
        mcp.proc.kill("SIGKILL");
      } catch {
        /* ignore */
      }
      resolve();
    }, 2000);
  });
  assert.equal(mcp.proc.exitCode, 0);
});
