/**
 * Minimal HTTP/1.1 server on node:net for the daemon's dashboard API.
 *
 * The daemon serves a handful of simple routes plus one SSE stream, and in
 * Node 24 ESM `import http from "node:http"` costs ~35 ms of process start-up
 * (node:net is ~free) — about a third of daemon cold start. This server covers
 * exactly what the daemon uses:
 *
 *   - GET/POST, request line + headers, Content-Length bodies (one request per
 *     connection; responses are sent with `connection: close` unless the
 *     handler set its own connection header, e.g. SSE `keep-alive`).
 *   - Streaming: a response written without Content-Length (res.write() before
 *     res.end()) is sent raw and stays open until res.end().
 *   - req/res follow the small node:http subset handleHttp() uses:
 *       req: method, url, headers (lower-case), on("data"|"end"|"close"|"error"), destroy()
 *       res: statusCode, setHeader(), getHeader(), writeHead(), write(), end(), headersSent
 */
import net from "node:net";
import { EventEmitter } from "node:events";

const STATUS_TEXT = {
  200: "OK",
  204: "No Content",
  400: "Bad Request",
  401: "Unauthorized",
  404: "Not Found",
  405: "Method Not Allowed",
  413: "Payload Too Large",
  500: "Internal Server Error",
};
const MAX_HEAD_BYTES = 16 * 1024;

/** @param {(req: any, res: any) => void} onRequest @returns {net.Server} */
export function createHttpServer(onRequest) {
  const sockets = new Set();
  const server = net.createServer((sock) => {
    sockets.add(sock);
    sock.on("close", () => sockets.delete(sock));
    serveConnection(sock, onRequest);
  });
  // Same surface as http.Server.closeAllConnections() — used on daemon stop.
  server.closeAllConnections = () => {
    for (const s of sockets) {
      try {
        s.destroy();
      } catch {
        /* ignore */
      }
    }
  };
  return server;
}

function serveConnection(sock, onRequest) {
  sock.on("error", () => {});
  let buf = Buffer.alloc(0);
  let req = null;
  let need = 0;
  let delivered = false;

  const reqObj = new EventEmitter();
  reqObj.method = "GET";
  reqObj.url = "/";
  reqObj.headers = Object.create(null);
  reqObj.socket = sock;
  reqObj.destroy = () => sock.destroy();
  sock.on("close", () => reqObj.emit("close"));

  let handlerRan = false;
  const maybeDeliver = () => {
    if (delivered || !req || !handlerRan) return;
    if (buf.length < need) return; // wait for the rest of the body
    delivered = true;
    if (need > 0) reqObj.emit("data", buf.subarray(0, need));
    setImmediate(() => reqObj.emit("end"));
  };

  sock.on("data", (chunk) => {
    if (delivered) return; // one request per connection
    buf = buf.length ? Buffer.concat([buf, chunk]) : chunk;
    if (!req) {
      const sep = buf.indexOf("\r\n\r\n");
      if (sep === -1) {
        if (buf.length > MAX_HEAD_BYTES) sock.destroy();
        return;
      }
      const head = buf.subarray(0, sep).toString("latin1");
      buf = buf.subarray(sep + 4);
      const lines = head.split("\r\n");
      const [method, target] = (lines.shift() ?? "").split(" ");
      reqObj.method = String(method ?? "GET").toUpperCase();
      reqObj.url = target || "/";
      for (const line of lines) {
        const i = line.indexOf(":");
        if (i <= 0) continue;
        const k = line.slice(0, i).trim().toLowerCase();
        const v = line.slice(i + 1).trim();
        reqObj.headers[k] = k in reqObj.headers ? `${reqObj.headers[k]}, ${v}` : v;
      }
      need = Math.max(0, Number(reqObj.headers["content-length"] ?? 0) || 0);
      req = reqObj;
      const res = makeRes(sock);
      // Let the handler attach its listeners first, then deliver the body.
      setImmediate(() => {
        handlerRan = true;
        try {
          onRequest(req, res);
        } catch {
          try {
            res.statusCode = 500;
            res.end(JSON.stringify({ error: "internal" }));
          } catch {
            /* ignore */
          }
        }
        maybeDeliver();
      });
    }
    maybeDeliver();
  });
}

function makeRes(sock) {
  const headers = Object.create(null);
  let sent = false;
  let ended = false;
  const res = new EventEmitter();
  res.statusCode = 200;
  res.headersSent = false;
  res.setHeader = (k, v) => {
    headers[String(k).toLowerCase()] = String(v);
  };
  res.getHeader = (k) => headers[String(k).toLowerCase()];
  res.writeHead = (code, a, b) => {
    res.statusCode = code;
    const h = a && typeof a === "object" ? a : b;
    if (h) for (const [k, v] of Object.entries(h)) headers[String(k).toLowerCase()] = String(v);
    return res;
  };
  const sendHead = (bodyLen) => {
    if (sent) return;
    sent = true;
    res.headersSent = true;
    if (bodyLen !== undefined && headers["content-length"] === undefined) headers["content-length"] = String(bodyLen);
    if (headers.connection === undefined) headers.connection = "close";
    let out = `HTTP/1.1 ${res.statusCode} ${STATUS_TEXT[res.statusCode] ?? "OK"}\r\n`;
    for (const [k, v] of Object.entries(headers)) out += `${k}: ${v}\r\n`;
    sock.write(out + "\r\n", "latin1");
  };
  res.write = (chunk, enc) => {
    if (!sent) sendHead(undefined); // streaming response (no Content-Length)
    sock.write(chunk, enc);
    return true;
  };
  res.end = (chunk, enc) => {
    if (ended) return res;
    ended = true;
    const hasBody = chunk !== undefined && chunk !== null;
    if (!sent) {
      sendHead(hasBody ? Buffer.byteLength(chunk, enc) : 0);
      if (hasBody) sock.write(chunk, enc);
    } else if (hasBody) {
      sock.write(chunk, enc);
    }
    sock.end();
    return res;
  };
  return res;
}
