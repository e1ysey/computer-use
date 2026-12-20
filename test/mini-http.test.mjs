/**
 * Unit tests for the daemon's node:net HTTP server (dashboard API).
 */
import test from "node:test";
import assert from "node:assert/strict";
import { createHttpServer } from "../src/daemon/mini-http.js";

function listen(handler) {
  return new Promise((resolve) => {
    const srv = createHttpServer(handler);
    srv.listen(0, "127.0.0.1", () => resolve({ srv, port: srv.address().port }));
  });
}

test("mini-http: GET json, POST body, 404, and an open SSE stream", async () => {
  const { srv, port } = await listen((req, res) => {
    const u = new URL(req.url, "http://127.0.0.1");
    if (req.method === "GET" && u.pathname === "/json") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ ok: true, q: u.searchParams.get("q"), auth: req.headers.authorization ?? null }));
      return;
    }
    if (req.method === "POST" && u.pathname === "/echo") {
      let body = "";
      req.on("data", (c) => (body += c));
      req.on("end", () => {
        res.writeHead(200, { "content-type": "application/json" });
        res.end(JSON.stringify({ got: JSON.parse(body || "{}") }));
      });
      return;
    }
    if (u.pathname === "/sse") {
      res.writeHead(200, { "content-type": "text/event-stream", connection: "keep-alive" });
      res.write("data: one\n\n");
      req.on("close", () => {
        try {
          res.end();
        } catch {
          /* ignore */
        }
      });
      return;
    }
    res.statusCode = 404;
    res.end("nope");
  });
  try {
    const r = await fetch(`http://127.0.0.1:${port}/json?q=hi`, { headers: { authorization: "Bearer t0k" } });
    assert.equal(r.status, 200);
    assert.deepEqual(await r.json(), { ok: true, q: "hi", auth: "Bearer t0k" });

    const p = await fetch(`http://127.0.0.1:${port}/echo`, { method: "POST", body: JSON.stringify({ a: 1 }) });
    assert.equal(p.status, 200);
    assert.deepEqual(await p.json(), { got: { a: 1 } });

    const n = await fetch(`http://127.0.0.1:${port}/missing`);
    assert.equal(n.status, 404);
    assert.equal(await n.text(), "nope");

    // SSE: headers arrive immediately and the first event is readable while the stream stays open.
    const ac = new AbortController();
    const s = await fetch(`http://127.0.0.1:${port}/sse`, { signal: ac.signal });
    assert.equal(s.status, 200);
    assert.match(s.headers.get("content-type"), /text\/event-stream/);
    const reader = s.body.getReader();
    const { value } = await reader.read();
    assert.match(Buffer.from(value).toString(), /data: one/);
    ac.abort();
  } finally {
    srv.close();
    srv.closeAllConnections?.();
  }
});
