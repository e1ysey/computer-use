/**
 * Native lossless WebP (VP8L) encoder: pixel-exact round-trips through the
 * independent test decoder, plus imageInfo + FrameStore integration.
 */
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { encodeWebp } from "../src/shared/webp.js";
import { imageInfo } from "../src/shared/image-meta.js";
import { FrameStore } from "../src/daemon/frames.js";
import { decodeWebp, rgbaToRgb } from "./helpers/webp-decode.mjs";

function rgbImage(w, h, fn) {
  const b = Buffer.alloc(w * h * 3);
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) {
    const [r, g, bl] = fn(x, y);
    const o = (y * w + x) * 3;
    b[o] = r; b[o + 1] = g; b[o + 2] = bl;
  }
  return b;
}

function roundTrip(w, h, buf, rgba = false) {
  const file = encodeWebp(w, h, buf);
  const dec = decodeWebp(file);
  assert.equal(dec.width, w);
  assert.equal(dec.height, h);
  const got = rgba ? dec.rgba : rgbaToRgb(dec.rgba);
  assert.equal(Buffer.compare(got, Buffer.from(buf)), 0, "decoded pixels must equal the input");
  return file;
}

test("webp: container header + imageInfo identify VP8L and its dimensions", () => {
  const rgb = rgbImage(37, 23, (x, y) => [x * 6, y * 9, 128]);
  const file = encodeWebp(37, 23, rgb);
  assert.equal(file.subarray(0, 4).toString("ascii"), "RIFF");
  assert.equal(file.readUInt32LE(4), file.length - 8);
  assert.equal(file.subarray(8, 16).toString("ascii"), "WEBPVP8L");
  assert.deepEqual(imageInfo(file), { mime: "image/webp", width: 37, height: 23 });
});

test("webp: lossless round-trip across image classes", () => {
  // tiny gradient
  roundTrip(16, 8, rgbImage(16, 8, (x, y) => [x * 16, y * 32, 100]));
  // runs, repeats, row copies, flat areas
  roundTrip(
    120,
    64,
    rgbImage(120, 64, (x, y) => {
      const v = y % 10 < 5 ? 40 : (x + y) % 3 === 0 ? 200 : 10;
      return [v, v, (v + y) & 255];
    })
  );
  // random noise: exercises full literal alphabets
  const noise = Buffer.alloc(64 * 64 * 3);
  let seed = 12345;
  for (let i = 0; i < noise.length; i++) {
    seed = (Math.imul(seed, 1103515245) + 12345) >>> 0;
    noise[i] = seed >>> 24;
  }
  roundTrip(64, 64, noise);
  // single pixel
  roundTrip(1, 1, Buffer.from([10, 200, 30]));
});

test("webp: RGBA input keeps alpha exactly", () => {
  const w = 48;
  const h = 32;
  const rgba = Buffer.alloc(w * h * 4);
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) {
    const o = (y * w + x) * 4;
    rgba[o] = x * 5;
    rgba[o + 1] = y * 7;
    rgba[o + 2] = 128;
    rgba[o + 3] = (x + y) % 4 === 0 ? 0 : 255;
  }
  roundTrip(w, h, rgba, true);
});

test("webp: compresses the mock desktop far below PNG", async () => {
  const { MockBackend } = await import("../src/daemon/backends/mock.js");
  const b = new MockBackend({ log: { info() {}, warn() {}, debug() {}, error() {} }, timeoutMs: 5000 });
  const shot = await b.getScreenshot({});
  assert.equal(shot.mime, "image/webp");
  const dec = decodeWebp(shot.bytes);
  assert.equal(dec.width, 1440);
  assert.equal(dec.height, 900);
  assert.ok(shot.bytes.length < 4096, `mock desktop webp ${shot.bytes.length} bytes should be < 4 KB (PNG was 10.5 KB)`);
});

test("frames: webp frames get a .webp extension, keep their mime, and clear() empties the store", async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "computer-use-frames-webp-"));
  try {
    const store = new FrameStore(dir);
    const file = encodeWebp(8, 8, rgbImage(8, 8, (x, y) => [x * 20, y * 20, 0]));
    const meta = await store.save(1, file);
    assert.equal(meta.mime, "image/webp");
    assert.ok(meta.path.endsWith("000001.webp"));
    const read = await store.read(1);
    assert.equal(read.mime, "image/webp");
    assert.equal(Buffer.compare(read.bytes, file), 0);
    assert.equal(store.clear(), 1);
    assert.deepEqual(fs.readdirSync(dir), []);
    assert.equal(await store.read(1), null);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
