/**
 * Unit tests: action schema validation.
 */
import test from "node:test";
import assert from "node:assert/strict";
import { normalizeAction, normalizeActions, ACTION_JSON_SCHEMA, ACTION_TYPES } from "../src/shared/protocol.js";
import { ComputerUseError } from "../src/shared/errors.js";

function bad(action, re) {
  assert.throws(() => normalizeAction(action), (err) => {
    assert.ok(err instanceof ComputerUseError);
    assert.equal(err.code, "invalid_params");
    assert.equal(err.rpcCode, -32602);
    if (re) assert.match(err.message, re);
    return true;
  });
}

test("click accepts desktop coordinates and normalizes defaults", () => {
  const a = normalizeAction({ type: "click", x: 10, y: 20 });
  assert.deepEqual(a, { type: "click", x: 10, y: 20, button: "left", count: 1 });
});

test("click accepts element_id with window_id, and aliases mouse_button/click_count", () => {
  const a = normalizeAction({ type: "click", element_id: "e1", window_id: 7, mouse_button: "right", click_count: 2 });
  assert.equal(a.element_id, "e1");
  assert.equal(a.button, "right");
  assert.equal(a.count, 2);
  assert.equal(a.x, undefined);
});

test("click rejections", () => {
  bad({ type: "click", x: 10 }, /x and y must be given together/);
  bad({ type: "click", x: 1, y: 2, element_id: "e", window_id: 1 }, /either x\/y or element_id/);
  bad({ type: "click", element_id: "e" }, /element_id requires window_id/);
  bad({ type: "click", window_id: 3 }, /needs x\/y or element_id/);
  bad({ type: "click", x: 1, y: 2, button: "side" }, /button/);
  bad({ type: "click", x: 1, y: 2, count: 9 }, /count/);
  bad({ type: "click", x: "1", y: 2 }, /must be numbers/);
});

test("scroll / drag / keys / text validation", () => {
  assert.equal(normalizeAction({ type: "scroll", direction: "down" }).pixels, 240);
  bad({ type: "scroll", direction: "sideways" }, /direction/);
  bad({ type: "scroll", direction: "up", pixels: 0 }, /pixels/);
  bad({ type: "drag", path: [{ x: 1, y: 2 }] }, /at least two points/);
  ok({ type: "drag", path: [{ x: 1, y: 2 }, { x: 3, y: 4 }] });
  ok({ type: "press_key", key: "ctrl+a" });
  bad({ type: "press_key", key: "" }, /key/);
  bad({ type: "type_text", text: "" }, /text/);
  bad({ type: "type_text", text: "x", element_id: "e" }, /element_id requires window_id/);
  bad({ type: "type_characters", text: "x" }, /window_id is required/);
  ok({ type: "type_characters", text: "x", window_id: 1 });
  bad({ type: "wait", ms: 999999 }, /ms/);
  assert.equal(normalizeAction({ type: "wait" }).ms, 300);
});

test("settle defaults and bounds", () => {
  const s = normalizeAction({ type: "settle" });
  assert.equal(s.max_ms, 4000);
  assert.equal(s.quiet_ms, 250);
  assert.equal(s.poll_ms, 120);
  bad({ type: "settle", max_ms: 10 }, /max_ms/);
  bad({ type: "settle", quiet_ms: 5 }, /quiet_ms/);
});

test("unknown type and non-objects fail cleanly", () => {
  bad({ type: "teleport" }, /unknown action type/);
  bad(null, /must be an object/);
  bad({}, /action.type is required/);
  bad("click", /must be an object/);
});

test("normalizeActions enforces array + limits and prefixes index", () => {
  assert.throws(() => normalizeActions([]), /non-empty array/);
  assert.throws(() => normalizeActions("x"), /non-empty array/);
  assert.throws(
    () => normalizeActions([{ type: "wait", ms: 1 }, { type: "nope" }]),
    /actions\[1\]: invalid action: unknown action type/
  );
  const many = Array.from({ length: 3 }, () => ({ type: "wait", ms: 1 }));
  assert.throws(() => normalizeActions(many, { max: 2 }), /too many actions/);
});

test("ACTION_TYPES and JSON schema stay in sync", () => {
  assert.deepEqual([...ACTION_JSON_SCHEMA.properties.type.enum].sort(), [...ACTION_TYPES].sort());
  assert.equal(ACTION_JSON_SCHEMA.required[0], "type");
});

function ok(a) {
  const out = normalizeAction(a);
  assert.equal(out.type, a.type);
  return out;
}
