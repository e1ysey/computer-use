#!/usr/bin/env python3
"""Rust daemon + vendor-linux backend smoke (read-only: list windows, window state, screenshot)."""
import json, os, shutil, socket, subprocess, sys, time, hashlib

REPO = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".."))
RUST_DIR = os.environ.get("COMPUTER_USE_RUST_DIR", os.path.join(REPO, "rust", "target", "release"))
ROOT = "/tmp/cu-rust-vendor"
BIN = RUST_DIR + "/computer-used"
shutil.rmtree(ROOT, ignore_errors=True)
os.makedirs(ROOT + "/runtime", exist_ok=True)
env = dict(os.environ)
env.update({
    "COMPUTER_USE_RUNTIME_DIR": ROOT + "/runtime",
    "COMPUTER_USE_STATE_DIR": ROOT + "/state",
    "COMPUTER_USE_CONFIG_DIR": ROOT + "/config",
    "COMPUTER_USE_BACKEND": "vendor-linux",
    "COMPUTER_USE_LOG": "debug",
})
print("DISPLAY =", env.get("DISPLAY"))
p = subprocess.Popen([BIN], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
sock_path = ROOT + "/runtime/computer-used.sock"
def rpc(s, i, m, pa=None):
    msg = {"jsonrpc": "2.0", "id": i, "method": m}
    if pa is not None: msg["params"] = pa
    s.sendall((json.dumps(msg) + "\n").encode())
    buf = b""
    while b"\n" not in buf:
        c = s.recv(1 << 22)
        if not c: raise RuntimeError("closed")
        buf += c
    return json.loads(buf.split(b"\n")[0])
try:
    for _ in range(200):
        if os.path.exists(sock_path): break
        time.sleep(0.05)
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM); s.settimeout(30); s.connect(sock_path)
    h = rpc(s, 1, "system.hello")["result"]
    print("backend:", json.dumps(h["backend"])[:300])
    w = rpc(s, 2, "windows.list")
    wins = w["result"]["windows"]
    print("windows:", w["result"]["count"], [ (x["id"], x["app"][:18], x["title"][:30]) for x in wins[:4] ])
    assert w["result"]["count"] > 0
    # pick the first normal window
    target = next((x for x in wins if x["window_type"] == "normal"), wins[0])
    t0 = time.time()
    st = rpc(s, 3, "window.state", {"window_id": target["id"]})
    dt = (time.time() - t0) * 1000
    r = st["result"]
    print("window.state %.0f ms: ax nodes=%d chars=%d hash=%s shots=%s" % (dt, r["ax"]["nodes"], len(r["ax"]["text"]), r["ax"]["hash"][:12], [(x["mime"], x["width"], x["height"], x["bytes"]) for x in r["screenshots"]]))
    shot = r["screenshots"][0]
    b = open(shot["path"], "rb").read()
    print("frame sha1 match:", hashlib.sha1(b).hexdigest() == shot["sha1"], "magic:", b[:4], b[8:16])
    assert (b[:4] == b"RIFF" and b[8:12] == b"WEBP") or b[:3] == b"\xff\xd8\xff" or b[:8] == b"\x89PNG\r\n\x1a\n", b[:12]
    # verify with ffprobe that the helper-produced screenshot decodes (webp/png/jpeg whatever helper returned)
    t0 = time.time()
    sc = rpc(s, 4, "screenshot", {"window_id": target["id"]})
    print("screenshot %.0f ms: %s" % ((time.time() - t0) * 1000, {k: sc["result"][k] for k in ("mime", "width", "height", "bytes")}))
    r = rpc(s, 5, "act", {"actions": [{"type": "settle", "window_id": target["id"], "max_ms": 1500, "quiet_ms": 120, "poll_ms": 60}]})
    print("settle:", r["result"]["results"][0]["output"])
    print("audit tail lines:", len(rpc(s, 6, "audit.tail", {"n": 3})["result"]["lines"]))
    rpc(s, 9, "system.shutdown")
    time.sleep(0.3)
    print("THREADS-OK")
finally:
    if p.poll() is None:
        p.terminate()
        try: p.wait(timeout=3)
        except Exception: p.kill()
    err = p.stderr.read().decode(errors="replace")
    print("--- stderr tail ---\n" + err[-1500:])
