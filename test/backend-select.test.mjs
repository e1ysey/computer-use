/**
 * Backend selection helpers: executable resolution (PATH + PATHEXT on Windows).
 */
import test from "node:test";
import assert from "node:assert/strict";
import path from "node:path";
import fs from "node:fs";
import { executableExists, helperArgvFrom } from "../src/daemon/backends/index.js";

test("executableExists resolves absolute paths and PATH lookups", () => {
  if (process.platform === "win32") {
    assert.equal(executableExists("cmd", { PATH: process.env.PATH }), true, "bare name resolves through PATHEXT (.exe/.cmd)");
    assert.equal(executableExists("cmd.exe", { PATH: process.env.PATH }), true);
    assert.equal(executableExists("C:\\Windows\\System32\\cmd.exe", {}), true);
    assert.equal(executableExists("definitely-not-a-real-exe-xyz", { PATH: process.env.PATH }), false);
  } else {
    assert.equal(executableExists("sh", { PATH: process.env.PATH }), true);
    assert.equal(executableExists("/bin/sh", {}), true);
    assert.equal(executableExists("definitely-not-a-real-exe-xyz", { PATH: process.env.PATH }), false);
    assert.equal(executableExists(path.join(process.cwd(), "package.json"), {}), true, "a file with a path separator resolves directly");
  }
});

test("executableExists does not treat a directory as an executable", () => {
  if (process.platform !== "win32") {
    assert.equal(executableExists("/bin", {}), false);
  }
});

test("helperArgvFrom splits a string command and keeps argv arrays intact", () => {
  assert.deepEqual(helperArgvFrom({ helperCmd: "powershell -NoProfile -File C:\\x\\h.ps1" }, {}), [
    "powershell",
    "-NoProfile",
    "-File",
    "C:\\x\\h.ps1",
  ]);
  assert.deepEqual(helperArgvFrom({}, { COMPUTER_USE_HELPER_CMD: "/opt/h --flag" }), ["/opt/h", "--flag"]);
  assert.deepEqual(helperArgvFrom({ helperCmd: ["a", "b"] }, {}), ["a", "b"]);
  assert.equal(helperArgvFrom({}, {}), null);
});

test("helperArgvFrom prefers COMPUTER_USE_HELPER_CMD over config", () => {
  assert.deepEqual(helperArgvFrom({ helperCmd: "config-cmd" }, { COMPUTER_USE_HELPER_CMD: "env-cmd arg" }), ["env-cmd", "arg"]);
  assert.ok(fs.existsSync(path.join(process.cwd(), "package.json")));
});
