#!/usr/bin/env python3
"""Smoke test for the Rust computer-used binary (isolated runtime dirs)."""
import json, os, shutil, socket, subprocess, sys, time, urllib.request, urllib.error

ROOT = "/tmp/cu-rust-smoke"
REPO = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".."))
BIN = os.environ.get("COMPUTER_USE_RUST_DIR", os.path.join(REPO, "rust", "target", "release")) + "/computer-used"
shutil.rmtree(ROOT, ignore_errors=True)
os.makedirs(ROOT + "/runtime", exist_ok=True)
env = dict(os.environ)
env.update({
    "COMPUTER_USE_RUNTIME_DIR": ROOT + "/runtime",
    "COMPUTER_USE_STATE_DIR": ROOT + "/state",
    "COMPUTER_USE_CONFIG_DIR": ROOT + "/config",
    "COMPUTER_USE_BACKEND": "mock",
    "COMPUTER_USE_LOG": "warn",
})

def rpc(sock, id_, method, params=None):
    msg = {"jsonrpc": "2.0", "id": id_, "method": method}
    if params is not None:
        msg["params"] = params
    sock.sendall((json.dumps(msg) + "\n").encode())
    buf = b""
    while b"\n" not in buf:
        chunk = sock.recv(1 << 20)
        if not chunk:
            raise RuntimeError("socket closed while waiting for %s" % method)
        buf += chunk
    line, _, rest = buf.partition(b"\n")
    return json.loads(line)

def connect(path):
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.settimeout(10)
    s.connect(path)
    return s

fails = []
def check(name, cond, extra=""):
    print(("PASS " if cond else "FAIL ") + name + ((" — " + str(extra)) if (extra and not cond) else ""))
    if not cond:
        fails.append(name)

proc = subprocess.Popen([BIN], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
try:
    sock_path = ROOT + "/runtime/computer-used.sock"
    for _ in range(200):
        if os.path.exists(sock_path):
            break
        time.sleep(0.05)
    check("socket created", os.path.exists(sock_path))
    mode = oct(os.stat(sock_path).st_mode & 0o777)
    check("socket mode 0600", mode == "0o600", mode)
    info = json.load(open(ROOT + "/runtime/daemon.json"))
    check("daemon.json fields", all(k in info for k in ["pid", "socket", "httpPort", "httpToken", "backend", "native", "startedAt"]), info)
    check("daemon.json mode 0600", oct(os.stat(ROOT + "/runtime/daemon.json").st_mode & 0o777) == "0o600")

    s = connect(sock_path)
    r = rpc(s, 1, "system.hello")
    hello = r["result"]
    check("hello name/protocol", hello["name"] == "computer-used" and hello["protocol"] == "computer-use/1", hello)
    check("hello backend mock", hello["backend"]["id"] == "mock" and hello["backend"]["native"] is False, hello["backend"])
    check("hello session fields", set(hello["session"].keys()) >= {"status", "statusLabel", "seq", "lastFrame", "observers", "subscribers", "observing"}, hello["session"])

    r = rpc(s, 2, "system.ping")
    check("ping", r["result"]["pong"] is True)

    r = rpc(s, 3, "windows.list")
    wins = r["result"]["windows"]
    check("windows.list 3 windows", r["result"]["count"] == 3 and len(wins) == 3, r)
    check("window shape", set(wins[0].keys()) == {"id", "app", "title", "x", "y", "width", "height", "focused", "modal", "window_type"}, wins[0])

    r = rpc(s, 4, "window.state", {"window_id": 1001})
    st = r["result"]
    check("window.state ax text", 'textfield "Search"' in st["ax"]["text"], st["ax"]["text"][:200])
    check("window.state ax hash", len(st["ax"]["hash"]) == 40)
    check("window.state screenshot saved", len(st["screenshots"]) == 1 and st["screenshots"][0]["mime"] == "image/webp", st["screenshots"])
    frame_path = st["screenshots"][0]["path"]
    check("frame file exists", os.path.exists(frame_path), frame_path)
    check("frame file mode 0600", oct(os.stat(frame_path).st_mode & 0o777) == "0o600")
    fbytes = open(frame_path, "rb").read()
    check("frame is webp RIFF", fbytes[:4] == b"RIFF" and fbytes[8:12] == b"WEBP", fbytes[:16])
    seq = st["screenshots"][0]["seq"]

    r = rpc(s, 5, "frame.get", {"seq": seq})
    check("frame.get returns b64", r["result"]["mime"] == "image/webp" and len(r["result"]["data_b64"]) > 100 and r["result"]["bytes"] == len(fbytes), {k: (v if k != "data_b64" else len(v)) for k, v in r["result"].items()})
    r = rpc(s, 6, "frame.get", {"seq": 9999})
    check("frame.get missing → invalid_params", r["error"]["data"]["code"] == "invalid_params" and r["error"]["code"] == -32602, r)

    r = rpc(s, 7, "screenshot", {"window_id": 1001})
    check("screenshot webp", r["result"]["mime"] == "image/webp" and r["result"]["width"] == 760 and r["result"]["height"] == 580, r["result"])

    r = rpc(s, 8, "act", {"actions": [{"type": "type_text", "text": "hello", "window_id": 1001, "element_id": "m:1001:search"}]})
    check("act ok", r["result"]["ok"] is True and r["result"]["results"][0]["ok"] is True, r)
    r = rpc(s, 9, "window.state", {"window_id": 1001, "include_screenshot": False})
    check("act mutated ax", '"hello"' in r["result"]["ax"]["text"], r["result"]["ax"]["text"][:400])

    r = rpc(s, 10, "act", {"actions": [{"type": "settle", "window_id": 1001, "max_ms": 2000, "quiet_ms": 100, "poll_ms": 40}]})
    out = r["result"]["results"][0]["output"]
    check("settle ok", r["result"]["ok"] and out["settled"] is True and out["polls"] >= 2, out)

    r = rpc(s, 11, "act", {"actions": [{"type": "wait", "ms": 30}]})
    check("wait action", r["result"]["results"][0]["output"]["waited_ms"] == 30, r)

    r = rpc(s, 12, "act", {"actions": [{"type": "nope"}]})
    check("invalid action → invalid_params", r["error"]["data"]["code"] == "invalid_params" and r["error"]["code"] == -32602 and r["error"]["message"].startswith("actions[0]:"), r)

    r = rpc(s, 13, "status.set", {"state": "watching", "label": "demo"})
    check("status.set", r["result"]["ok"] is True)
    r = rpc(s, 14, "status.set", {"state": "bogus"})
    check("status.set invalid", r["error"]["code"] == -32602, r)
    r = rpc(s, 15, "policy.get")
    check("policy.get", "policy" in r["result"] and "denyActions" in r["result"]["policy"], r)

    r = rpc(s, 16, "ui.draw", {"ops": [{"type": "circle", "x": 10, "y": 10}]})
    check("ui.draw gone (method not found)", r["error"]["code"] == -32601, r)

    r = rpc(s, 18, "audit.tail", {"n": 5})
    lines = r["result"]["lines"]
    check("audit has entries", len(lines) >= 3 and lines[-1]["kind"] == "action", lines[:2])

    r = rpc(s, 19, "no.such.method")
    check("method not found", r["error"]["code"] == -32601 and r["error"]["data"]["code"] == "method_not_found", r)

    # notifications + events
    s2 = connect(sock_path)
    s2.sendall(b'{"jsonrpc":"2.0","id":20,"method":"events.subscribe"}\n')
    buf = b""
    while b"\n" not in buf:
        buf += s2.recv(65536)
    check("events.subscribe", json.loads(buf.split(b"\n")[0])["result"] == {"ok": True})
    s2.sendall(b'{"jsonrpc":"2.0","method":"status.set","params":{"state":"idle"}}\n')  # notification (no id)
    s2.sendall(b'{"jsonrpc":"2.0","id":21,"method":"system.ping"}\n')
    time.sleep(0.2)
    s2.settimeout(1)
    data = b""
    try:
        while True:
            chunk = s2.recv(65536)
            if not chunk:
                break
            data += chunk
            if b'"id":21' in data:
                break
    except socket.timeout:
        pass
    lines = [json.loads(l) for l in data.decode().split("\n") if l.strip()]
    evs = [l for l in lines if l.get("method") == "event"]
    check("event delivered to subscriber", any(e["params"]["type"] == "status" for e in evs), lines[:3])
    check("notification produced no response", not any(l.get("id") is None for l in [x for x in lines if "id" in x]))
    s2.close()

    # malformed
    s3 = connect(sock_path)
    s3.sendall(b"{not json\n")
    m = json.loads(s3.recv(65536).split(b"\n")[0])
    check("parse error", m["error"]["code"] == -32700 and m["error"]["message"] == "Parse error", m)
    s3.sendall(b'{"jsonrpc":"1.0","id":5,"method":"x"}\n')
    m = json.loads(s3.recv(65536).split(b"\n")[0])
    check("invalid request", m["error"]["code"] == -32600 and m["id"] == 5, m)
    s3.close()

    # ---- HTTP
    port = info["httpPort"]
    token = info["httpToken"]
    def http_get(path, hdrs=None, timeout=3):
        req = urllib.request.Request("http://127.0.0.1:%d%s" % (port, path), headers=hdrs or {})
        try:
            with urllib.request.urlopen(req, timeout=timeout) as resp:
                return resp.status, resp.headers.get("content-type"), resp.read()
        except urllib.error.HTTPError as e:
            return e.code, e.headers.get("content-type"), e.read()

    st_code, ctype, body = http_get("/api/state?token=" + token)
    check("http /api/state 200", st_code == 200 and b'"backend":"mock"' in body, (st_code, body[:100]))
    st_code, ctype, body2 = http_get("/api/state", {"Authorization": "Bearer " + token})
    check("http bearer auth", st_code == 200, st_code)
    st_code, _, _ = http_get("/api/state?token=wrong")
    check("http bad token 401", st_code == 401, st_code)
    st_code, _, _ = http_get("/api/state")
    check("http no token 401", st_code == 401, st_code)
    st_code, ctype, body = http_get("/?token=" + token)
    check("dashboard 200 html", st_code == 200 and "text/html" in (ctype or "") and b"COMPUTER USE" in body and token.encode() in body, (st_code, ctype))
    st_code, _, body = http_get("/api/frame/latest?token=" + token)
    check("frame/latest 404 or 200", st_code in (200, 404), st_code)

    # SSE
    ss = socket.create_connection(("127.0.0.1", port), timeout=5)
    ss.sendall(("GET /events?token=%s HTTP/1.1\r\nHost: x\r\n\r\n" % token).encode())
    time.sleep(0.2)
    sse_data = ss.recv(65536).decode(errors="replace")
    check("sse status snapshot", "text/event-stream" in sse_data and '"type":"status"' in sse_data and "obs" not in sse_data.split("data:")[0], sse_data[:300])

    # observe loop via RPC → SSE frame event
    r = rpc(s, 30, "observe.start", {"fps": 5, "window_id": 1002})
    check("observe.start", r["result"]["interval_ms"] == 200 and r["result"]["sub_id"] == 1, r)
    time.sleep(0.6)
    ss.settimeout(2)
    try:
        sse_more = ss.recv(1 << 20).decode(errors="replace")
    except socket.timeout:
        sse_more = ""
    check("sse obs.frame chunk", "obs.frame" in sse_more or "chunked" in sse_data, (sse_data[-200:], sse_more[:200]))
    r = rpc(s, 31, "observe.latest")
    lf = r["result"]["frame"]
    check("observe.latest has frame", lf and lf["mime"] == "image/webp" and lf["changed"] in (True, False), lf if not lf else {k: lf[k] for k in ("seq", "mime", "changed", "width", "height")})
    r = rpc(s, 32, "observe.stop")
    check("observe.stop", r["result"]["ok"] is True)
    ss.close()

    # POST /status and /cancel
    def http_post(path, obj):
        req = urllib.request.Request("http://127.0.0.1:%d%s" % (port, path), data=json.dumps(obj).encode(), method="POST", headers={"content-type": "application/json", "Authorization": "Bearer " + token})
        try:
            with urllib.request.urlopen(req, timeout=3) as resp:
                return resp.status, json.loads(resp.read())
        except urllib.error.HTTPError as e:
            return e.code, json.loads(e.read())
    st_code, out = http_post("/status", {"state": "acting"})
    check("POST /status", st_code == 200 and out == {"ok": True}, (st_code, out))
    st_code, out = http_post("/status", {"state": "nope"})
    check("POST /status invalid 400", st_code == 400 and out["ok"] is False, (st_code, out))
    st_code, out = http_post("/draw?token=" + token, {"ops": [{"type": "arrow", "x1": 1, "y1": 2, "x2": 3, "y2": 4}]})
    check("POST /draw 404 (no-overlay build)", st_code == 404 and out == {"error": "not found"}, (st_code, out))
    st_code, out = http_post("/cancel", {})
    check("POST /cancel", st_code == 200 and out == {"ok": True}, (st_code, out))
    st_code, out = http_get("/nope?token=" + token)[0], None
    check("http 404", st_code == 404, st_code)

    # ---- shutdown via RPC → socket + daemon.json removed, frames cleared
    r = rpc(s, 40, "system.shutdown")
    check("shutdown ok", r["result"] == {"ok": True}, r)
    time.sleep(0.4)
    check("daemon exited", proc.poll() is not None, proc.poll())
    check("socket removed", not os.path.exists(sock_path))
    check("daemon.json removed", not os.path.exists(ROOT + "/runtime/daemon.json"))
    frames_left = [f for f in os.listdir(ROOT + "/runtime/frames")] if os.path.isdir(ROOT + "/runtime/frames") else []
    check("frames cleared after session", frames_left == [], frames_left)
finally:
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            proc.kill()
    err = proc.stderr.read().decode(errors="replace") if proc.stderr else ""
    if err.strip():
        print("--- daemon stderr ---\n" + err[-2000:])

print("\n%d FAILED: %s" % (len(fails), fails) if fails else "\nALL RUST DAEMON SMOKE CHECKS PASSED")
sys.exit(1 if fails else 0)
