/**
 * Unit tests: policy gate + small shared helpers (png/image meta).
 */
import test from "node:test";
import assert from "node:assert/strict";
import { evaluatePolicy } from "../src/daemon/policy.js";
import { encodePng } from "../src/shared/png.js";
import { imageInfo } from "../src/shared/image-meta.js";
import { matchPattern, deepMerge, truncate, stableStringify, sha1Hex, sha256Hex, randomToken } from "../src/shared/util.js";
import { socketPath, winPipeName, runtimeDir } from "../src/shared/paths.js";
import path from "node:path";

const win = { id: 1, app: "firefox", title: "GitHub - Pull requests" };
const act = (type = "click") => ({ type });

test("empty policy allows everything", () => {
  assert.deepEqual(evaluatePolicy({}, act(), win), { allowed: true });
  assert.deepEqual(evaluatePolicy(null, act(), win), { allowed: true });
});

test("denyActions blocks by type (even without a window)", () => {
  const pol = { denyActions: ["launch_app"] };
  const r = evaluatePolicy(pol, act("launch_app"), undefined);
  assert.equal(r.allowed, false);
  assert.match(r.reason, /denyActions/);
  assert.equal(evaluatePolicy(pol, act("click"), win).allowed, true);
});

test("denyWindows matches substring and regex against app + title", () => {
  assert.equal(evaluatePolicy({ denyWindows: ["github"] }, act(), win).allowed, false);
  assert.equal(evaluatePolicy({ denyWindows: ["/pull\\s+requests$/i"] }, act(), win).allowed, false);
  assert.equal(evaluatePolicy({ denyWindows: ["slack"] }, act(), win).allowed, true);
});

test("allowWindows whitelists window-targeted actions only", () => {
  const pol = { allowWindows: ["github"] };
  assert.equal(evaluatePolicy(pol, act(), win).allowed, true);
  assert.equal(evaluatePolicy(pol, act(), { id: 2, app: "x", title: "terminal" }).allowed, false);
  // desktop-wide action (no window) is unaffected
  assert.equal(evaluatePolicy(pol, act(), undefined).allowed, true);
});

test("png encoder emits a valid PNG that imageInfo can read", () => {
  const png = encodePng(32, 16, (x, y) => [x * 8, y * 16, 128]);
  assert.equal(png.subarray(0, 8).toString("hex"), "89504e470d0a1a0a");
  const info = imageInfo(png);
  assert.deepEqual(info, { mime: "image/png", width: 32, height: 16 });
});

test("png encoder accepts a flat RGB buffer (fast path) and matches pixelFn output", () => {
  const w = 4;
  const h = 3;
  const buf = Buffer.alloc(w * h * 3);
  for (let i = 0; i < buf.length; i++) buf[i] = (i * 37) & 0xff;
  const fast = encodePng(w, h, buf);
  assert.equal(fast.subarray(0, 8).toString("hex"), "89504e470d0a1a0a");
  assert.deepEqual(imageInfo(fast), { mime: "image/png", width: w, height: h });
  const viaFn = encodePng(w, h, (x, y) => {
    const i = (y * w + x) * 3;
    return [buf[i], buf[i + 1], buf[i + 2]];
  });
  assert.ok(fast.equals(viaFn), "buffer path and pixelFn path must encode identically");
  assert.throws(() => encodePng(w, h, Buffer.alloc(5)), /buffer must be 36 bytes/);
});

test("utility helpers behave", () => {
  assert.equal(matchPattern("Hello World", "world"), true);
  assert.equal(matchPattern("Hello World", "/^hello/i"), true);
  assert.equal(matchPattern("Hello", "/[bad/"), false);
  // a substring pattern that starts with "/" is not mistaken for /regex/flags
  assert.equal(matchPattern("the /usr/bin dir", "/usr/bin"), true);
  assert.equal(matchPattern("saved to /Foo/Bar now", "/Foo/Bar"), true);
  assert.equal(matchPattern("open Foo Bar now", "/Foo/Bar"), false);
  assert.deepEqual(deepMerge({ a: { b: 1, c: [1, 2] } }, { a: { c: [3], d: 4 } }), { a: { b: 1, c: [3], d: 4 } });
  assert.equal(truncate("abcdef", 4), "abc…");
  assert.equal(stableStringify({ b: 1, a: 2 }), stableStringify({ a: 2, b: 1 }));
});

test("hashing + token helpers (lazy-loaded node:crypto) match known answers", () => {
  assert.equal(sha1Hex("abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
  assert.equal(sha256Hex("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
  const a = randomToken(16);
  const b = randomToken(16);
  assert.match(a, /^[A-Za-z0-9_-]{22}$/); // 16 bytes -> 22 base64url chars
  assert.notEqual(a, b);
});

test("socketPath: unix socket on POSIX, per-user named pipe on win32", () => {
  assert.match(winPipeName(), /^\\\\\.\\pipe\\computer-use-[A-Za-z0-9_.-]+$/);
  const orig = Object.getOwnPropertyDescriptor(process, "platform");
  try {
    if (process.platform !== "win32") {
      assert.equal(socketPath(), path.join(runtimeDir(), "computer-used.sock"));
    }
    Object.defineProperty(process, "platform", { value: "win32", configurable: true });
    assert.equal(socketPath(), winPipeName());
  } finally {
    Object.defineProperty(process, "platform", orig);
  }
});
