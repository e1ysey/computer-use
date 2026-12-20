/**
 * Unit tests: accessibility-tree condenser.
 */
import test from "node:test";
import assert from "node:assert/strict";
import { condenseAxTree } from "../src/shared/ax.js";

const tree = {
  id: "root",
  role: "frame",
  name: "Demo Window",
  states: ["visible"],
  children: [
    { id: "b1", role: "button", name: "Save", actions: ["click"], states: ["enabled"] },
    {
      id: "panel",
      role: "panel",
      name: "Settings",
      children: [
        { id: "t1", role: "textfield", name: "Search", value: "hello", states: ["editable"] },
        { id: "b2", role: "button", name: "Cancel", actions: ["click"] },
      ],
    },
  ],
};

test("condenses a tree with indentation, fields and ids", () => {
  const out = condenseAxTree(tree);
  assert.match(out.text, /^frame "Demo Window" \[visible\] id=root$/m);
  assert.match(out.text, /^ {2}button "Save" \[enabled\] actions=\[click\] id=b1$/m);
  assert.match(out.text, /^ {4}textfield "Search" value="hello" \[editable\] id=t1$/m);
  assert.equal(out.truncated, false);
  assert.equal(out.nodes, 5);
  assert.equal(out.total, 5);
  assert.match(out.hash, /^[0-9a-f]{40}$/);
});

test("query keeps matches and ancestors only", () => {
  const out = condenseAxTree(tree, { query: "cancel" });
  assert.match(out.text, /frame "Demo Window"/);
  assert.match(out.text, /panel "Settings"/);
  assert.match(out.text, /button "Cancel"/);
  assert.doesNotMatch(out.text, /Search/);
  assert.doesNotMatch(out.text, /Save/);
});

test("query with no match returns a note and no crash", () => {
  const out = condenseAxTree(tree, { query: "zzz-not-there" });
  assert.match(out.text, /no accessibility nodes matched query/);
  assert.equal(out.nodes, 0);
});

test("maxNodes truncates and says so", () => {
  const out = condenseAxTree(tree, { maxNodes: 2 });
  assert.equal(out.truncated, true);
  assert.match(out.text, /truncated after 2 of 5 nodes/);
  assert.equal(out.nodes, 2);
});

test("maxChars truncates on budget", () => {
  const out = condenseAxTree(tree, { maxChars: 60 });
  assert.equal(out.truncated, true);
  assert.ok(out.text.length < 200);
});

test("handles empty / malformed input", () => {
  for (const bad of [null, undefined, 42, "x", {}]) {
    const out = condenseAxTree(bad);
    assert.equal(out.nodes, 0);
    assert.equal(typeof out.text, "string");
  }
});

test("hash changes when content changes", () => {
  const a = condenseAxTree(tree).hash;
  const b = condenseAxTree({ ...tree, name: "Other" }).hash;
  assert.notEqual(a, b);
});
