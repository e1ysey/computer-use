/**
 * Session-scoped capture storage: frames live in the runtime dir only while a
 * daemon session runs and are removed when it ends (and at the next start).
 */
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { makeTempEnv, cleanupTemp, startDaemon, endpointFor } from "./helpers.mjs";
import { ensureDaemon } from "../src/sdk/client.mjs";

const frameFiles = (dir) => (fs.existsSync(dir) ? fs.readdirSync(dir).filter((f) => /^\d+\.(jpg|png|webp)$/.test(f)) : []);

test("captured frames are deleted when the session ends and never outlive it", async () => {
  const T = makeTempEnv();
  const framesDir = path.join(T.env.COMPUTER_USE_RUNTIME_DIR, "frames");
  let daemon = await startDaemon(T.env);
  try {
    const { client } = await ensureDaemon({
      socketPath: endpointFor(T.env),
      spawnIfMissing: false,
    });
    try {
      const shot = await client.screenshot({ window_id: 1001 });
      assert.ok(fs.existsSync(shot.path), "frame file exists during the session");
      assert.ok(shot.path.endsWith(".webp"), `frame is stored as ${path.basename(shot.path)}`);
      assert.ok(frameFiles(framesDir).length >= 1);
    } finally {
      client.close();
    }
    await daemon.stop();
    assert.deepEqual(frameFiles(framesDir), [], "frames are removed when the session ends");

    // A frame left behind by a crashed session is dropped at the next start too.
    fs.mkdirSync(framesDir, { recursive: true });
    fs.writeFileSync(path.join(framesDir, "000777.webp"), Buffer.from("stale"));
    daemon = await startDaemon(T.env);
    assert.deepEqual(frameFiles(framesDir), [], "stale frames cleared at daemon startup");
  } finally {
    await daemon.stop();
    cleanupTemp(T.dir);
  }
});
