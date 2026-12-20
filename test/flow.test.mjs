/**
 * Tests: reader-mode page text, text-addressable lookup and the flow runner
 * (page.read / page.find / flow.run) against the mock backend.
 */
import test from "node:test";
import assert from "node:assert/strict";
import path from "node:path";
import { makeTempEnv, cleanupTemp, startDaemon, endpointFor } from "./helpers.mjs";
import { ensureDaemon } from "../src/sdk/client.mjs";
import { contentText, findContentRoot, findNodes, pickClickable, pageUrl } from "../src/daemon/content.js";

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

// ---------------------------------------------------------------- unit: content.js

test("contentText reads only the document subtree and formats roles", () => {
  const tree = {
    id: "root:frame",
    role: "frame",
    name: "Browser chrome",
    children: [
      { id: "chrome:btn", role: "push button", name: "Reload" },
      {
        id: "doc:1",
        role: "document web",
        name: "Example — News",
        children: [
          { id: "h1", role: "heading", name: "Act II becomes law" },
          { id: "a1", role: "link", name: "Act II becomes law" }, // same text as the heading → deduped
          { id: "a2", role: "link", name: "https://news.example.com/story" },
          { id: "p1", role: "paragraph", name: "", children: [{ id: "t0", role: "static", name: "The Act passed" }, { id: "t1", role: "static", name: "with a veto override." }] },
          { id: "b1", role: "push button", name: "Read more" },
          { id: "f1", role: "entry", name: "Address and search bar", value: "https://news.example.com/" },
        ],
      },
    ],
  };
  const ct = contentText(tree);
  const lines = ct.text.split("\n");
  assert.equal(lines[0], "# Act II becomes law");
  assert.equal(lines[1], "link: https://news.example.com/story");
  assert.equal(lines[2], "The Act passed with a veto override.");
  assert.equal(lines[3], "button: Read more");
  assert.equal(lines[4], "input: Address and search bar = https://news.example.com/");
  assert.ok(!ct.text.includes("Reload"), "browser chrome must not appear");
  assert.ok(!ct.text.includes("Browser chrome"));
  assert.equal(ct.lines, 5);
  assert.equal(ct.truncated, false);
  // url comes from the address-bar entry
  assert.equal(pageUrl(tree), "https://news.example.com/");
  // content root is the document, not the root frame
  assert.equal(findContentRoot(tree).id, "doc:1");
});

test("contentText reads a document node's Value pattern text (WinUI Notepad shape)", () => {
  // Windows 11's new Notepad exposes the editor as role "document" whose text is
  // the Value pattern, not child text nodes.
  const tree = {
    id: "ax:1",
    role: "window",
    name: "*hello-windows-11 - Notepad",
    children: [
      { id: "ax:2", role: "pane", children: [{ id: "ax:3", role: "document", name: "Text editor", value: "hello-windows-11\r\nsecond-line", states: ["enabled", "focused", "editable"], actions: ["setValue"] }] },
      { id: "ax:4", role: "pane", children: [{ id: "ax:5", role: "text", name: "Line 2, Column 12" }] },
    ],
  };
  const ct = contentText(tree);
  assert.equal(ct.text, "hello-windows-11\nsecond-line");
  assert.equal(ct.lines, 2);
  assert.equal(ct.truncated, false);
});

test("contentText reads text-role nodes that carry their text in value (macOS AXTextArea shape)", () => {
  // macOS TextEdit exposes the document as role "text" with the content in the
  // value (no name) — the reader must fall back to value for texty roles.
  const tree = {
    id: "ax:1",
    role: "window",
    name: "Untitled 2",
    children: [
      { id: "ax:2", role: "scroll pane", children: [{ id: "ax:3", role: "text", name: "", value: "hello-macos-15\nsecond-line", states: ["editable", "focused"], actions: ["AXShowMenu"] }] },
    ],
  };
  const ct = contentText(tree);
  assert.equal(ct.text, "hello-macos-15 second-line");
  assert.equal(ct.lines, 1);
});

test("contentText truncates at maxLines and dedupes repeats", () => {
  const kids = [];
  for (let i = 0; i < 10; i++) kids.push({ id: `n${i}`, role: "paragraph", name: `line ${i}` });
  const tree = { id: "d", role: "document", children: kids };
  const ct = contentText(tree, { maxLines: 3 });
  assert.equal(ct.lines, 3);
  assert.equal(ct.truncated, true);
  assert.match(ct.text, /line 0\nline 1\nline 2$/);
  const dup = { id: "d", role: "document", children: [1, 1, 1, 2].map((n, i) => ({ id: `x${i}`, role: "paragraph", name: `same ${n}` })) };
  const ct2 = contentText(dup);
  assert.equal(ct2.text, "same 1\nsame 2");
});

test("findNodes + pickClickable pick the shortest clickable match with an element id", () => {
  const tree = {
    id: "doc",
    role: "document web",
    children: [
      { id: "n1", role: "static", name: "Share this page" },
      { id: "n2", role: "link", name: "Share this page with friends" },
      { id: "n3", role: "push button", name: "Share", actions: ["press"] },
      { id: "n4", role: "heading", name: "Share" },
    ],
  };
  const hits = findNodes(tree, "share", { max: 10 });
  assert.equal(hits.length, 4);
  const best = pickClickable(hits);
  assert.equal(best.role, "push button");
  assert.equal(best.element_id, "n3");
  assert.equal(pickClickable([]), null);
  assert.equal(pickClickable(findNodes(tree, "nothing-here")), null);
});

// ---------------------------------------------------------------- rpc: page.read / page.find

test("page.read returns readable text of the focused window (no screenshot)", async () => {
  const res = await client.pageRead({});
  assert.equal(res.window_id, 1001);
  assert.match(res.title, /Quarterly Report/);
  assert.equal(res.app, "computer-use-demo");
  assert.equal(res.url, null);
  assert.match(res.text, /^button: File\n/);
  assert.match(res.text, /# Quarterly Report/);
  assert.match(res.text, /Draft: Q4 revenue grew/);
  assert.match(res.text, /input: Search/);
  assert.match(res.text, /button: Share/);
  assert.match(res.text, /checkbox: Track changes \(checked\)/);
  assert.ok(res.lines >= 10);
  assert.equal(res.truncated, false);
  // the inbox window has its own content
  const inbox = await client.pageRead({ window_id: 1002 });
  assert.match(inbox.text, /# Inbox/);
  assert.match(inbox.text, /Ana — Q4 numbers/);
  assert.match(inbox.text, /button: Send/);
  // max_lines is honoured
  const small = await client.pageRead({ window_id: 1001, max_lines: 2 });
  assert.equal(small.lines, 2);
  assert.equal(small.truncated, true);
});

test("page.find locates elements by text with element ids; query is required", async () => {
  const res = await client.pageFind({ query: "Share", window_id: 1001 });
  assert.equal(res.count, 1);
  assert.equal(res.matches[0].role, "button");
  assert.equal(res.matches[0].name, "Share");
  assert.equal(res.matches[0].element_id, "m:1001:share");
  assert.deepEqual(res.matches[0].actions, ["click"]);
  const none = await client.pageFind({ query: "no-such-word", window_id: 1001 });
  assert.equal(none.count, 0);
  await assert.rejects(() => client.pageFind({}), (e) => e.code === "invalid_params" && /query is required/.test(e.message));
});

// ---------------------------------------------------------------- rpc: flow.run

test("flow.run: type → wait(text) → read → extract in one call", async () => {
  const res = await client.flow({
    window_id: 1001,
    steps: [
      { type: "hello" },
      { wait: { text: "hello", timeout_ms: 1000, poll_ms: 40 } },
      { read: {} },
      { extract: { regex: "h.llo" } },
    ],
  });
  assert.equal(res.ok, true);
  assert.equal(res.window_id, 1001);
  assert.deepEqual(res.steps.map((s) => s.op), ["type", "wait", "read", "extract"]);
  assert.ok(res.steps.every((s) => s.ok));
  assert.equal(res.steps[0].output.typed, 5);
  assert.match(res.data.text, /input: Search = hell[o]/);
  assert.deepEqual(res.data.matches.length, 1);
});

test("flow.run: click_text clicks the matching element and click_text on a missing label fails", async () => {
  const res = await client.flow({ window_id: 1001, steps: [{ click_text: "Archive" }, { read: {} }] });
  assert.equal(res.ok, false, "Archive is in window 1002, not 1001 → miss");
  assert.equal(res.steps[0].error.code, "action_failed");

  const ok = await client.flow({ window_id: 1001, steps: [{ click_text: "Share" }, { read: {} }] });
  assert.equal(ok.ok, true);
  assert.equal(ok.steps[0].output.clicked, "Share");
  assert.equal(ok.steps[0].output.element_id, "m:1001:share");
  assert.match(ok.data.text, /Shared! /);
});

test("flow.run: wait for change, timeout and continue-on-error semantics", async () => {
  const changed = await client.flow({
    window_id: 1001,
    steps: [{ type: "abc" }, { wait: { changed: true, timeout_ms: 800, poll_ms: 30 } }],
  });
  assert.equal(changed.ok, true);
  assert.equal(changed.steps[1].output.changed, true);

  const timeout = await client.flow({
    window_id: 1001,
    steps: [{ wait: { text: "nothing-like-this", timeout_ms: 120, poll_ms: 30 } }],
  });
  assert.equal(timeout.ok, false);
  assert.equal(timeout.steps[0].error.code, "timeout");
  assert.match(timeout.steps[0].error.message, /wait: text "nothing-like-this" not found within 120 ms/);

  const cont = await client.flow({
    window_id: 1001,
    stop_on_error: false,
    steps: [{ nosuchop: 1 }, { read: {} }],
  });
  assert.equal(cont.ok, false);
  assert.equal(cont.steps.length, 2);
  assert.equal(cont.steps[0].ok, false);
  assert.equal(cont.steps[1].ok, true);
  assert.match(cont.data.text, /# Quarterly Report/);
});

test("flow.run: window selection by app/title pattern, validation errors and screenshot capture", async () => {
  const byTitle = await client.flow({ window: { app: "/inbox/i" }, steps: [{ read: {} }] });
  assert.equal(byTitle.ok, true);
  assert.equal(byTitle.window_id, 1002);
  assert.match(byTitle.data.text, /# Inbox/);

  await assert.rejects(
    () => client.flow({ window: { app: "/no-such-app-xyz/" }, steps: [{ read: {} }] }),
    (e) => e.code === "window_not_found" && /no window matching/.test(e.message)
  );

  await assert.rejects(() => client.flow({ window_id: 1001, steps: [] }), (e) => e.code === "invalid_params" && /steps must be a non-empty array/.test(e.message));
  const badStep = await client.flow({ window_id: 1001, steps: [{ a: 1, b: 2 }] });
  assert.equal(badStep.ok, false);
  assert.equal(badStep.steps[0].error.code, "invalid_params");

  const shot = await client.flow({ window_id: 1001, steps: [{ screenshot: true }] });
  assert.equal(shot.ok, true);
  assert.equal(shot.data.screenshots.length, 1);
  assert.equal(shot.data.screenshots[0].mime, "image/webp");
  assert.ok(shot.data.screenshots[0].bytes > 100);
});

test("flow.run: wait/sleep/goto/key steps validate their inputs", async () => {
  const missingUrl = await client.flow({ window_id: 1001, steps: [{ goto: "" }] });
  assert.equal(missingUrl.ok, false);
  assert.equal(missingUrl.steps[0].error.code, "invalid_params");
  const missingKey = await client.flow({ window_id: 1001, steps: [{ key: "" }] });
  assert.equal(missingKey.ok, false);
  const slept = await client.flow({ window_id: 1001, steps: [{ wait: { ms: 5 } }, { sleep: 5 }] });
  assert.equal(slept.ok, true);
  assert.equal(slept.steps[0].output.slept_ms, 5);
  assert.equal(slept.steps[1].output.slept_ms, 5);
  // goto on the mock types the URL into the focused field and presses Return
  const goto = await client.flow({ window_id: 1001, steps: [{ goto: "https://example.com/act" }] });
  assert.equal(goto.ok, true);
  assert.equal(goto.steps[0].output.url, "https://example.com/act");
  const after = await client.pageRead({ window_id: 1001 });
  assert.match(after.text, /input: Search = .*https:\/\/example\.com\/act/);
  // op form is accepted too
  const op = await client.flow({ window_id: 1001, steps: [{ op: "read", max_lines: 1 }] });
  assert.equal(op.ok, true);
  assert.equal(op.steps[0].output.lines, 1);
});

test("flow.run actions are policy-gated and audited", async () => {
  const before = (await client.auditTail(200)).lines.length;
  const res = await client.flow({ window_id: 1001, steps: [{ type: "Q" }] });
  assert.equal(res.ok, true);
  const tail = (await client.auditTail(200)).lines;
  assert.ok(tail.length >= before);
  const flowEntries = tail.filter((l) => l.kind === "flow");
  assert.ok(flowEntries.length >= 1, "flow actions must be audited");
  assert.equal(flowEntries[flowEntries.length - 1].op, "type");
  assert.equal(flowEntries[flowEntries.length - 1].ok, true);
});

// ---------------------------------------------------------------- control flow: if / until / repeat / scroll / wait gone

test("flow.run: if picks the then/else branch by exists/text condition", async () => {
  const res = await client.flow({ window_id: 1001, steps: [{ if: { exists: "Share" }, then: [{ click_text: "Share" }], else: [{ type: "nope" }] }, { read: {} }] });
  assert.equal(res.ok, true);
  assert.equal(res.steps[0].op, "if");
  assert.equal(res.steps[0].output.branch, "then");
  assert.match(res.steps[0].output.cond, /exists "Share"/);
  assert.match(res.data.text, /Shared!/);

  const other = await client.flow({ window_id: 1001, steps: [{ if: { exists: "No such control" }, then: [{ type: "x" }], else: [{ read: {} }] }] });
  assert.equal(other.ok, true);
  assert.equal(other.steps[0].output.branch, "else");
  assert.match(other.data.text, /Quarterly Report/);

  // text condition / no-branch behaviour
  const txt = await client.flow({ window_id: 1001, steps: [{ if: "Quarterly Report", then: [{ read: {} }] }] });
  assert.equal(txt.ok, true);
  assert.equal(txt.steps[0].output.branch, "then");
  const noElse = await client.flow({ window_id: 1001, steps: [{ if: "definitely absent text", then: [{ read: {} }] }] });
  assert.equal(noElse.ok, true);
  assert.equal(noElse.steps[0].output.branch, "else");
  assert.equal(noElse.steps[0].output.steps, 0);

  // a failing child step fails the if with a labelled message
  const bad = await client.flow({ window_id: 1001, steps: [{ if: "Quarterly Report", then: [{ click_text: "NoSuchButton" }] }] });
  assert.equal(bad.ok, false);
  assert.equal(bad.steps[0].error.code, "action_failed");
  assert.match(bad.steps[0].error.message, /^if\/then step 0 \(click_text\): click_text: no clickable element matches/);
});

test("flow.run: until loops steps until the condition holds (or times out)", async () => {
  const res = await client.flow({
    window_id: 1001,
    steps: [{ until: { text: "zebra42" }, steps: [{ type: "zebra42" }], timeout_ms: 4000, poll_ms: 30 }],
  });
  assert.equal(res.ok, true);
  assert.equal(res.steps[0].op, "until");
  assert.equal(res.steps[0].output.matched, true);
  assert.ok(res.steps[0].output.iterations >= 1);
  const after = await client.pageRead({ window_id: 1001 });
  assert.match(after.text, /zebra42/);

  const timeout = await client.flow({
    window_id: 1001,
    steps: [{ until: { text: "never-appears-omega" }, steps: [{ wait: { ms: 10 } }], timeout_ms: 200, poll_ms: 30 }],
  });
  assert.equal(timeout.ok, false);
  assert.equal(timeout.steps[0].error.code, "timeout");
  assert.match(timeout.steps[0].error.message, /until: text "never-appears-omega" not met within 200 ms/);

  const gone = await client.flow({ window_id: 1001, steps: [{ until: { gone: "not in the page at all" }, steps: [{ wait: { ms: 10 } }], timeout_ms: 500 }] });
  assert.equal(gone.ok, true);
  assert.equal(gone.steps[0].output.iterations, 0);
});

test("flow.run: repeat runs steps N times and validates its input", async () => {
  const res = await client.flow({ window_id: 1001, steps: [{ repeat: 3, steps: [{ type: "b" }] }, { read: {} }] });
  assert.equal(res.ok, true);
  assert.equal(res.steps[0].op, "repeat");
  assert.equal(res.steps[0].output.repeated, 3);
  assert.match(res.data.text, /bbb/);
  const bad = await client.flow({ window_id: 1001, steps: [{ repeat: 0, steps: [{ type: "b" }] }] });
  assert.equal(bad.ok, false);
  assert.equal(bad.steps[0].error.code, "invalid_params");
  const badSteps = await client.flow({ window_id: 1001, steps: [{ repeat: 2, steps: [] }] });
  assert.equal(badSteps.ok, false);
  assert.equal(badSteps.steps[0].error.code, "invalid_params");
});

test("flow.run: scroll step and wait-gone", async () => {
  const s = await client.flow({ window_id: 1001, steps: [{ scroll: "down" }, { scroll: { direction: "up", pixels: 120 } }] });
  assert.equal(s.ok, true);
  assert.deepEqual(s.steps[0].output, { direction: "down", pixels: 240 });
  assert.deepEqual(s.steps[1].output, { direction: "up", pixels: 120 });
  const badScroll = await client.flow({ window_id: 1001, steps: [{ scroll: "sideways" }] });
  assert.equal(badScroll.ok, false);
  assert.equal(badScroll.steps[0].error.code, "invalid_params");

  const g = await client.flow({ window_id: 1002, steps: [{ wait: { gone: "nothing-like-this", timeout_ms: 500 } }] });
  assert.equal(g.ok, true);
  assert.deepEqual(g.steps[0].output, { gone: "nothing-like-this" });
  const gl = await client.flow({ window_id: 1002, steps: [{ wait: { gone: "Inbox", timeout_ms: 150, poll_ms: 30 } }] });
  assert.equal(gl.ok, false);
  assert.equal(gl.steps[0].error.code, "timeout");
  assert.match(gl.steps[0].error.message, /wait: text "Inbox" still present within 150 ms/);
});

test("flow.run: extract after a mutating step reads the live tree", async () => {
  const res = await client.flow({ window_id: 1001, steps: [{ read: {} }, { type: "zzz-audit" }, { extract: { regex: "zzz-audit" } }] });
  assert.equal(res.ok, true);
  assert.deepEqual(res.data.matches, ["zzz-audit"]);
  // control: a read after the mutation sees the same text
  const ctl = await client.flow({ window_id: 1001, steps: [{ type: "qqq-audit" }, { read: {} }, { extract: { regex: "qqq-audit" } }] });
  assert.deepEqual(ctl.data.matches, ["qqq-audit"]);
});

test("flow.run: {changed:true} in if/until tracks the flow baseline", async () => {
  // nothing changed since the flow started → else
  const same = await client.flow({ window_id: 1001, steps: [{ if: { changed: true }, then: [{ sleep: 1 }], else: [{ sleep: 2 }] }] });
  assert.equal(same.ok, true);
  assert.equal(same.steps[0].output.branch, "else");
  // a state-changing click → then
  const changed = await client.flow({ window_id: 1001, steps: [{ click_text: "Share" }, { if: { changed: true }, then: [{ sleep: 1 }], else: [{ sleep: 2 }] }] });
  assert.equal(changed.ok, true);
  assert.equal(changed.steps[1].output.branch, "then");
  // until {changed:true} loops until the click changes the tree
  const loop = await client.flow({ window_id: 1001, steps: [{ until: { changed: true }, steps: [{ click_text: "Share" }], timeout_ms: 600, poll_ms: 30 }] });
  assert.equal(loop.ok, true);
  assert.equal(loop.steps[0].output.matched, true);
});

test("flow.run: window (string) selects the target window; bad shapes are rejected", async () => {
  const byString = await client.call("flow.run", { window: "Inbox", steps: [{ read: {} }] });
  assert.equal(byString.window_id, 1002);
  assert.match(byString.data.title, /Inbox/);
  const byObj = await client.call("flow.run", { window: { app: "Inbox" }, steps: [{ read: {} }] });
  assert.equal(byObj.window_id, 1002);
  await assert.rejects(client.call("flow.run", { window: 42, steps: [{ read: {} }] }), (e) => e.code === "invalid_params");
  await assert.rejects(client.call("flow.run", { window: "NoSuchWindow", steps: [{ read: {} }] }), (e) => e.code === "window_not_found");
});

test("flow.run: a whole task in one call — goto-less navigate + branch + loop + extract", async () => {
  const res = await client.flow({
    window_id: 1002,
    steps: [
      { if: { exists: "Send" }, then: [{ click_text: "Send" }] },
      { until: { text: "Sent" }, steps: [{ wait: { ms: 20 } }], timeout_ms: 600 },
      { read: {} },
      { extract: { regex: "Inbox", max: 3 } },
    ],
  });
  assert.equal(res.ok, false); // mock inbox has no "Sent" text: the until times out — and the flow reports it cleanly
  assert.equal(res.steps[1].error.code, "timeout");
  assert.equal(res.steps[0].ok, true);
});
