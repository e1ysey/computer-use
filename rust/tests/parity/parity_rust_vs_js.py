#!/usr/bin/env python3
"""Wire-parity check: JS daemon vs Rust daemon (both mock backend, isolated dirs).

Replays an identical request script against both and compares normalized
responses. Also compares the produced WebP frame bytes (sha1) for equality.
"""
import json, os, re, shutil, socket, subprocess, sys, time, hashlib

REPO = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".."))
RUST_DIR = os.environ.get("COMPUTER_USE_RUST_DIR", os.path.join(REPO, "rust", "target", "release"))
JS_BIN = REPO + "/src/daemon/main.js"
RUST_BIN = RUST_DIR + "/computer-used"
BASE = "/tmp/cu-parity"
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
    cmd = ["node", JS_BIN] if kind == "js" else [RUST_BIN]
    p = subprocess.Popen(cmd, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    sock = root + "/runtime/computer-used.sock"
    for _ in range(300):
        if os.path.exists(sock):
            try:
                s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                s.settimeout(15)
                s.connect(sock)
                return p, s, root
            except OSError:
                pass
        time.sleep(0.05)
    raise RuntimeError("daemon did not start: " + kind)

def rpc(sock, id_, method, params=None):
    msg = {"jsonrpc": "2.0", "id": id_, "method": method}
    if params is not None:
        msg["params"] = params
    sock.sendall((json.dumps(msg) + "\n").encode())
    buf = b""
    while b"\n" not in buf:
        chunk = sock.recv(1 << 22)
        if not chunk:
            raise RuntimeError("socket closed on " + method)
        buf += chunk
    return json.loads(buf.split(b"\n")[0])

SCRIPT = [
    ("system.ping", {}),
    ("backend.info", {}),
    ("windows.list", {}),
    ("apps.list", {}),
    ("window.state", {"window_id": 1001}),
    ("window.state", {"window_id": 1002, "include_screenshot": False}),
    ("window.state", {"window_id": 1003, "include_screenshot": True}),
    ("window.state", {"window_id": 1001, "query": "Search"}),
    ("window.state", {}),
    ("act", {"actions": [{"type": "click", "element_id": "m:1001:search", "window_id": 1001}]}),
    ("act", {"actions": [{"type": "type_text", "text": "quarterly revenue", "window_id": 1001}]}),
    ("window.state", {"window_id": 1001, "include_screenshot": True}),
    ("act", {"actions": [{"type": "press_key", "key": "BackSpace", "window_id": 1001}]}),
    ("act", {"actions": [{"type": "click", "element_id": "m:1001:share", "window_id": 1001}]}),
    ("act", {"actions": [{"type": "activate_window", "window_id": 1002}]}),
    ("act", {"actions": [{"type": "click", "element_id": "m:1002:reply", "window_id": 1002}, {"type": "type_text", "text": "Looks good!", "window_id": 1002, "element_id": "m:1002:reply"}]}),
    ("window.state", {"window_id": 1002, "include_screenshot": False}),
    ("act", {"actions": [{"type": "scroll", "direction": "down", "pixels": 120}]}),
    ("act", {"actions": [{"type": "move", "x": 10, "y": 20}]}),
    ("act", {"actions": [{"type": "drag", "path": [{"x": 1, "y": 2}, {"x": 30, "y": 40}]}]}),
    ("act", {"actions": [{"type": "clipboard_read", "window_id": 1001}]}),
    ("act", {"actions": [{"type": "launch_app", "app": "computer-use-docs"}]}),
    ("apps.launch", {"app": "computer-use-docs"}),
    ("window.state", {"window_id": 1003, "include_screenshot": False}),
    ("screenshot", {"window_id": 1002}),
    ("screenshot", {}),
    ("act", {"actions": [{"type": "wait", "ms": 5}]}),
    ("observe.latest", {}),
    ("policy.get", {}),
    ("status.set", {"state": "watching", "label": "parity"}),
    ("input.cancel", {}),
    ("audit.tail", {"n": 50}),
    ("act", {"actions": [{"type": "bogus"}]}),
    ("act", {"actions": []}),
    ("act", {"actions": [{"type": "click", "x": 1}]}),
    ("act", {"actions": [{"type": "click", "element_id": "x"}]}),
    ("act", {"actions": [{"type": "press_key"}]}),
    ("act", {"actions": [{"type": "scroll", "direction": "sideways"}]}),
    ("act", {"actions": [{"type": "drag", "path": [{"x": 1, "y": 1}]}]}),
    ("window.state", {"window_id": 424242, "include_screenshot": False}),
    ("screenshot", {"window_id": 424242}),
    ("frame.get", {"seq": -1}),
    ("frame.get", {"seq": "abc"}),
    ("status.set", {"state": "zzz"}),
    ("apps.launch", {}),
    ("nope.nope", {}),
    ("page.read", {"window_id": 1001}),
    ("page.read", {"window_id": 1002}),
    ("page.read", {"window_id": 1001, "max_lines": 3}),
    ("page.read", {"window_id": 424242}),
    ("page.find", {"query": "Share", "window_id": 1001}),
    ("page.find", {"query": "e", "window_id": 1001}),
    ("page.find", {"query": ""}),
    ("flow.run", {"window_id": 1001, "steps": [{"type": "hello"}, {"wait": {"text": "hello", "timeout_ms": 1000, "poll_ms": 40}}, {"read": {}}, {"extract": {"regex": "h.llo"}}]}),
    ("flow.run", {"window_id": 1001, "steps": [{"click_text": "Share"}, {"read": {}}]}),
    ("flow.run", {"window_id": 1001, "steps": [{"wait": {"text": "zzz-nope", "timeout_ms": 120, "poll_ms": 30}}]}),
    ("flow.run", {"window_id": 1001, "steps": [{"bogus": 1}, {"read": {}}], "stop_on_error": False}),
    ("flow.run", {"window_id": 1001, "steps": []}),
    ("flow.run", {"window": {"app": "/inbox/i"}, "steps": [{"read": {}}]}),
    ("flow.run", {"window_id": 1001, "steps": [{"wait": {"ms": 5}}, {"sleep": 5}, {"op": "type", "text": "Z"}, {"read": {"max_lines": 2}}]}),
    ("flow.run", {"window_id": 1001, "steps": [{"if": {"exists": "Share"}, "then": [{"click_text": "Share"}], "else": [{"type": "nope"}]}, {"read": {}}]}),
    ("flow.run", {"window_id": 1001, "steps": [{"if": "absent text", "then": [{"read": {}}]}]}),
    ("flow.run", {"window_id": 1001, "steps": [{"if": "Quarterly Report", "then": [{"click_text": "NoSuchButton"}]}]}),
    ("flow.run", {"window_id": 1001, "steps": [{"if": 123, "then": [{"read": {}}]}]}),
    ("flow.run", {"window_id": 1001, "steps": [{"until": {"text": "zebra42"}, "steps": [{"type": "zebra42"}], "timeout_ms": 4000, "poll_ms": 30}]}),
    ("flow.run", {"window_id": 1001, "steps": [{"until": {"text": "never-omega"}, "steps": [{"wait": {"ms": 10}}], "timeout_ms": 150, "poll_ms": 30}]}),
    ("flow.run", {"window_id": 1001, "steps": [{"until": {"text": "x"}, "steps": []}]}),
    ("flow.run", {"window_id": 1001, "steps": [{"repeat": 3, "steps": [{"type": "b"}]}, {"read": {}}]}),
    ("flow.run", {"window_id": 1001, "steps": [{"repeat": 0, "steps": [{"type": "b"}]}]}),
    ("flow.run", {"window_id": 1001, "steps": [{"scroll": "down"}, {"scroll": {"direction": "up", "pixels": 120}}]}),
    ("flow.run", {"window_id": 1001, "steps": [{"scroll": "sideways"}]}),
    ("flow.run", {"window_id": 1002, "steps": [{"wait": {"gone": "nothing-like-this", "timeout_ms": 300}}]}),
    ("flow.run", {"window_id": 1002, "steps": [{"wait": {"gone": "Inbox", "timeout_ms": 120, "poll_ms": 30}}]}),
    ("flow.run", {"window_id": 1001, "steps": [{"bogusop": 1}]})
]

DROP_KEYS = {"ts", "ms", "uptime_ms", "pid", "startedAt", "uptime", "path", "seq", "data_b64", "started_at"}

# The `until` timeout message reports how many loop iterations ran before the
# timeout; that count depends on wall-clock scheduling (a 150 ms deadline can
# yield 4 or 5 iterations), so it is not part of the wire contract.
ITER_RE = re.compile(r"\(\d+ iteration\(s\)\)")

def norm(v, key=None):
    if isinstance(v, str):
        return ITER_RE.sub("(N iteration(s))", v)
    if isinstance(v, dict):
        out = {}
        for k, val in v.items():
            if k in DROP_KEYS and k not in ("seq",):
                continue
            if k == "seq" and key != "session":
                continue
            out[k] = norm(val, k)
        return out
    if isinstance(v, list):
        return [norm(x, key) for x in v]
    return v

def frame_bytes(root, meta):
    # rewrite the saved path to the right root
    rel = meta["path"].split("/runtime/", 1)[1]
    return open(os.path.join(root, "runtime", rel), "rb").read()

def main():
    pj, sj, rj = start("js")
    pr, sr, rr = start("rust")
    fails = []
    try:
        for i, (method, params) in enumerate(SCRIPT):
            a = rpc(sj, i + 1, method, params)
            b = rpc(sr, i + 1, method, params)
            # compare frames produced by window.state/screenshot
            shot_notes = []
            for side, resp, root in (("js", a, rj), ("rust", b, rr)):
                shots = []
                r = resp.get("result")
                if isinstance(r, dict):
                    if "screenshots" in r:
                        shots = r["screenshots"]
                    elif "mime" in r and "path" in r:
                        shots = [r]
                for sh in shots:
                    if "sha1" in sh:
                        shot_notes.append((side, sh["seq"] if "seq" in sh else None, sh["sha1"], sh["bytes"], sh["mime"], sh["width"], sh["height"]))
            views = []
            for side, resp, root in (("js", a, rj), ("rust", b, rr)):
                shots = []
                r = resp.get("result")
                if isinstance(r, dict):
                    if "screenshots" in r:
                        shots = r["screenshots"]
                    elif "mime" in r and "path" in r:
                        shots = [r]
                for sh in shots:
                    bts = frame_bytes(root, sh)
                    views.append((hashlib.sha1(bts).hexdigest(), sh["sha1"], len(bts), sh["mime"], sh["width"], sh["height"]))
            na, nb = norm(a), norm(b)
            ok = na == nb
            bytes_ok = True
            if views:
                js_v = [v for j, v in enumerate(views) if j % 2 == 0]
                rs_v = [v for j, v in enumerate(views) if j % 2 == 1]
                bytes_ok = js_v == rs_v and all(v[0] == v[1] for v in views)
            status = "OK " if (ok and bytes_ok) else "DIFF"
            print(f"{status} [{i:02d}] {method} {json.dumps(params)[:60]}")
            if not ok:
                fails.append((i, method, na, nb))
                print("   JS  :", json.dumps(na)[:900])
                print("   RUST:", json.dumps(nb)[:900])
            elif not bytes_ok:
                fails.append((i, method + " (frame bytes)", views))
                print("   frames:", views)
        # hello comparison on stable fields
        hj = rpc(sj, 900, "system.hello")["result"]
        hr = rpc(sr, 900, "system.hello")["result"]
        for k in ("name", "version", "protocol"):
            if hj[k] != hr[k]:
                fails.append((900, "hello " + k, hj[k], hr[k]))
        keys_j = set(hj.keys()); keys_r = set(hr.keys())
        if keys_j != keys_r:
            fails.append((900, "hello keys", sorted(keys_j - keys_r), sorted(keys_r - keys_j)))
        print("hello keys match:", keys_j == keys_r, sorted(keys_j ^ keys_r))
    finally:
        for p, s in ((pj, sj), (pr, sr)):
            try:
                rpc(s, 999, "system.shutdown")
            except Exception:
                pass
            try:
                p.wait(timeout=3)
            except Exception:
                p.kill()
        for p in (pj, pr):
            if p.poll() is None:
                p.kill()
    print()
    if fails:
        print(f"{len(fails)} DIFFERENCES")
        for f in fails:
            print(" -", f[0], f[1])
    else:
        print("JS ≈ RUST: all responses and frame bytes match")
    return 1 if fails else 0

sys.exit(main())
