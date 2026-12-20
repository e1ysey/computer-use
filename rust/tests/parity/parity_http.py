#!/usr/bin/env python3
"""HTTP parity: JS daemon vs Rust daemon (dashboard, /api/state, SSE, /status, /cancel)."""
import json, os, shutil, socket, subprocess, sys, time, urllib.request, urllib.error, urllib.parse

REPO = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".."))
RUST_DIR = os.environ.get("COMPUTER_USE_RUST_DIR", os.path.join(REPO, "rust", "target", "release"))
BASE = "/tmp/cu-http-parity"
shutil.rmtree(BASE, ignore_errors=True)

def start(kind):
    root = f"{BASE}/{kind}"
    os.makedirs(root + "/runtime", exist_ok=True)
    env = dict(os.environ)
    env.update({
        "COMPUTER_USE_RUNTIME_DIR": root + "/runtime",
        "COMPUTER_USE_STATE_DIR": root + "/state",
        "COMPUTER_USE_CONFIG_DIR": root + "/config",
        "COMPUTER_USE_BACKEND": "mock",
        "COMPUTER_USE_LOG": "error",
    })
    cmd = ["node", REPO + "/src/daemon/main.js"] if kind == "js" else [RUST_DIR + "/computer-used"]
    p = subprocess.Popen(cmd, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    sock = root + "/runtime/computer-used.sock"
    for _ in range(300):
        if os.path.exists(sock):
            try:
                s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM); s.settimeout(15); s.connect(sock)
                info = json.load(open(root + "/runtime/daemon.json"))
                return p, s, root, info
            except OSError:
                pass
        time.sleep(0.05)
    raise RuntimeError("no start " + kind)

def rpc(sock, i, m, p=None):
    msg = {"jsonrpc": "2.0", "id": i, "method": m}
    if p is not None: msg["params"] = p
    sock.sendall((json.dumps(msg) + "\n").encode())
    buf = b""
    while b"\n" not in buf:
        buf += sock.recv(1 << 20)
    return json.loads(buf.split(b"\n")[0])

def http(port, path, token, method="GET", body=None, hdr=None, timeout=3):
    headers = dict(hdr or {})
    if token is not None and "Authorization" not in headers:
        headers["Authorization"] = "Bearer " + token
    data = json.dumps(body).encode() if body is not None else None
    if data is not None:
        headers["content-type"] = "application/json"
    req = urllib.request.Request("http://127.0.0.1:%d%s" % (port, path), data=data, method=method, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return r.status, r.headers.get("content-type"), r.read()
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("content-type"), e.read()

fails = []
def check(name, cond, extra=""):
    print(("PASS " if cond else "FAIL ") + name + ((" — " + str(extra)[:300]) if (extra and not cond) else ""))
    if not cond: fails.append(name)

pj, sj, rj, ij = start("js")
pr, sr, rr, ir = start("rust")
try:
    for kind, info in (("js", ij), ("rust", ir)):
        port, tok = info["httpPort"], info["httpToken"]
        code, ct, body = http(port, "/?token=" + tok, None)
        check(f"{kind} dashboard 200", code == 200 and "text/html" in ct, (code, ct))
        exec(f"dash_{kind} = body.replace(tok.encode(), b'TOKEN')")
        code, ct, body = http(port, "/api/state?token=" + tok, None)
        st = json.loads(body)
        check(f"{kind} api/state shape", code == 200 and set(st.keys()) == {"version", "backend", "status", "statusLabel", "seq", "lastFrame", "observers", "subscribers", "observing", "windows", "uptime_ms"} and len(st["windows"]) == 3, sorted(st.keys()))
        code, _, body = http(port, "/api/state", "wrong")
        check(f"{kind} 401", code == 401 and json.loads(body) == {"error": "unauthorized"}, (code, body))
        code, _, body = http(port, "/api/state?token=" + tok, None)
        code, ct, body = http(port, "/api/frame/latest?token=" + tok, None)
        check(f"{kind} frame/latest 404", code == 404 and json.loads(body) == {"error": "no frame yet"}, (code, body))
        code, ct, body = http(port, "/nope?token=" + tok, None)
        check(f"{kind} 404", code == 404 and json.loads(body) == {"error": "not found"}, (code, body))
        code, ct, body = http(port, "/draw", tok, "POST", {"ops": [{"type": "rect", "x": 1, "y": 2, "w": 3, "h": 4}]})
        check(f"{kind} draw 404 (no-overlay build)", code == 404 and json.loads(body) == {"error": "not found"}, (code, body))
        code, ct, body = http(port, "/status", tok, "POST", {"state": "watching", "label": "x"})
        check(f"{kind} status 200", code == 200 and json.loads(body) == {"ok": True}, (code, body))
        code, ct, body = http(port, "/status", tok, "POST", {"state": "nope"})
        check(f"{kind} status 400", code == 400 and json.loads(body) == {"ok": False, "error": "state must be idle|watching|acting|paused"}, (code, body))
        code, ct, body = http(port, "/cancel", tok, "POST", {})
        check(f"{kind} cancel", code == 200 and json.loads(body) == {"ok": True}, (code, body))
        # SSE
        ss = socket.create_connection(("127.0.0.1", port), timeout=5)
        ss.sendall(("GET /events?token=%s HTTP/1.1\r\nHost: x\r\n\r\n" % tok).encode())
        time.sleep(0.25)
        raw = ss.recv(65536).decode(errors="replace")
        ss.close()
        check(f"{kind} sse has status snapshot", "text/event-stream" in raw and '"type":"status"' in raw and '"state":"idle"' in raw, raw[:200])
        if kind == "js": sse_js = raw
        else: sse_rust = raw
    check("dashboard html identical (mod token)", dash_js == dash_rust, (len(dash_js), len(dash_rust)))
    # /api/state after identical actions
    rpc(sj, 1, "status.set", {"state": "watching", "label": "L"})
    rpc(sr, 1, "status.set", {"state": "watching", "label": "L"})
    rpc(sj, 2, "act", {"actions": [{"type": "click", "element_id": "m:1001:share", "window_id": 1001}]})
    rpc(sr, 2, "act", {"actions": [{"type": "click", "element_id": "m:1001:share", "window_id": 1001}]})
    rpc(sj, 3, "observe.latest")
    rpc(sr, 3, "observe.latest")
    sj_s = json.loads(http(ij["httpPort"], "/api/state?token=" + ij["httpToken"], None)[2])
    sr_s = json.loads(http(ir["httpPort"], "/api/state?token=" + ir["httpToken"], None)[2])
    for d in (sj_s, sr_s):
        d.pop("uptime_ms", None)
    check("/api/state identical after actions", sj_s == sr_s, (sj_s, sr_s))
finally:
    for s, p in ((sj, pj), (sr, pr)):
        try: rpc(s, 99, "system.shutdown")
        except Exception: pass
        try: p.wait(timeout=3)
        except Exception: p.kill()

print("\n%d FAILED: %s" % (len(fails), fails) if fails else "\nHTTP PARITY OK")
sys.exit(1 if fails else 0)
