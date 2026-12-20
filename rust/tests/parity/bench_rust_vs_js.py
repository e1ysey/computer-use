#!/usr/bin/env python3
"""Rust vs Node performance comparison (isolated mock daemons, harmless actions only)."""
import json, os, shutil, socket, subprocess, sys, time, statistics

REPO = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".."))
RUST_DIR = os.environ.get("COMPUTER_USE_RUST_DIR", os.path.join(REPO, "rust", "target", "release"))
BASE = "/tmp/cu-rust-bench"
shutil.rmtree(BASE, ignore_errors=True)

def p50(xs):
    return statistics.median(xs)

def env_for(tag):
    root = f"{BASE}/{tag}"
    os.makedirs(root + "/runtime", exist_ok=True)
    e = dict(os.environ)
    e.update({
        "COMPUTER_USE_RUNTIME_DIR": root + "/runtime",
        "COMPUTER_USE_STATE_DIR": root + "/state",
        "COMPUTER_USE_CONFIG_DIR": root + "/config",
        "COMPUTER_USE_BACKEND": "mock",
        "COMPUTER_USE_LOG": "error",
        "COMPUTER_USE_DAEMON_BIN": RUST_DIR + "/computer-used",
    })
    return e, root

def start_daemon(kind):
    env, root = env_for(kind)
    cmd = ["node", REPO + "/src/daemon/main.js"] if kind == "js" else [RUST_DIR + "/computer-used"]
    p = subprocess.Popen(cmd, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    sock = root + "/runtime/computer-used.sock"
    for _ in range(400):
        if os.path.exists(sock):
            return p, env, root, sock
        time.sleep(0.01)
    raise RuntimeError("no daemon " + kind)

def connect(sock):
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.settimeout(30)
    s.connect(sock)
    return s

class Rpc:
    def __init__(self, sock):
        self.s = connect(sock)
        self.buf = b""
        self.id = 0
    def call(self, method, params=None):
        self.id += 1
        msg = {"jsonrpc": "2.0", "id": self.id, "method": method}
        if params is not None:
            msg["params"] = params
        self.s.sendall((json.dumps(msg) + "\n").encode())
        while b"\n" not in self.buf:
            c = self.s.recv(1 << 22)
            if not c:
                raise RuntimeError("closed")
            self.buf += c
        line, _, self.buf = self.buf.partition(b"\n")
        while True:
            v = json.loads(line)
            if v.get("id") == self.id:
                return v
            line, _, self.buf = self.buf.partition(b"\n")
            while b"\n" not in line and not line:
                c = self.s.recv(1 << 22)
                if not c: raise RuntimeError("closed")
                self.buf = c + self.buf
                line, _, self.buf = self.buf.partition(b"\n")

def cli_cmd(kind, args):
    cmd = ["node", REPO + "/src/cli/computer-use.js"] + args if kind == "js" else [RUST_DIR + "/computer-use"] + args
    return cmd

def time_cli(kind, env, args, n=15):
    xs = []
    for _ in range(n):
        t0 = time.perf_counter()
        r = subprocess.run(cli_cmd(kind, args), env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        xs.append((time.perf_counter() - t0) * 1000)
        assert r.returncode == 0
    return p50(xs)

def cold_start(kind, trials=7):
    xs = []
    for i in range(trials):
        root = f"{BASE}/cold-{kind}-{i}"
        os.makedirs(root + "/runtime", exist_ok=True)
        e = dict(os.environ)
        e.update({"COMPUTER_USE_RUNTIME_DIR": root + "/runtime", "COMPUTER_USE_STATE_DIR": root + "/state", "COMPUTER_USE_CONFIG_DIR": root + "/config", "COMPUTER_USE_BACKEND": "mock", "COMPUTER_USE_LOG": "error"})
        cmd = ["node", REPO + "/src/daemon/main.js"] if kind == "js" else [RUST_DIR + "/computer-used"]
        t0 = time.perf_counter()
        p = subprocess.Popen(cmd, env=e, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        sock = root + "/runtime/computer-used.sock"
        while True:
            if os.path.exists(sock):
                try:
                    r = Rpc(sock)
                    r.call("system.ping")
                    break
                except OSError:
                    pass
            if time.perf_counter() - t0 > 10: raise RuntimeError("cold start timeout")
            time.sleep(0.002)
        xs.append((time.perf_counter() - t0) * 1000)
        # shutdown
        try:
            r.call("system.shutdown")
        except Exception:
            pass
        try: p.wait(timeout=3)
        except Exception: p.kill()
    return p50(xs)

def mcp_session(kind, env, calls):
    cmd = ["node", REPO + "/src/mcp/main.js"] if kind == "js" else [RUST_DIR + "/computer-use-mcp"]
    p = subprocess.Popen(cmd, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    t0 = time.perf_counter()
    i = [0]
    def send(method, params=None):
        i[0] += 1
        m = {"jsonrpc": "2.0", "id": i[0], "method": method, "params": params or {}}
        p.stdin.write((json.dumps(m) + "\n").encode()); p.stdin.flush()
        while True:
            line = p.stdout.readline()
            v = json.loads(line)
            if v.get("id") == i[0]:
                return v
    send("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "b", "version": "0"}})
    p.stdin.write(b'{"jsonrpc":"2.0","method":"notifications/initialized","params":{}}\n'); p.stdin.flush()
    first = (time.perf_counter() - t0) * 1000
    send("tools/list", {})
    xs = []
    for name, args in calls:
        t1 = time.perf_counter()
        send("tools/call", {"name": name, "arguments": args})
        xs.append((time.perf_counter() - t1) * 1000)
    p.stdin.close()
    try: p.wait(timeout=3)
    except Exception: p.kill()
    return first, xs

def bench(kind):
    p, env, root, sock = start_daemon(kind)
    out = {}
    try:
        r = Rpc(sock)
        # warm
        for _ in range(20):
            r.call("system.ping")
        xs = []
        for _ in range(300):
            t0 = time.perf_counter(); r.call("system.ping"); xs.append((time.perf_counter() - t0) * 1000)
        out["rpc.ping p50"] = p50(xs)
        xs = []
        for _ in range(80):
            t0 = time.perf_counter(); r.call("window.state", {"window_id": 1001}); xs.append((time.perf_counter() - t0) * 1000)
        out["rpc.window.state(shot) p50"] = p50(xs)
        xs = []
        for _ in range(80):
            t0 = time.perf_counter(); r.call("act", {"actions": [{"type": "click", "element_id": "m:1001:search", "window_id": 1001}]}); xs.append((time.perf_counter() - t0) * 1000)
        out["rpc.act(click) p50"] = p50(xs)
        xs = []
        for _ in range(15):
            t0 = time.perf_counter(); r.call("act", {"actions": [{"type": "settle", "window_id": 1001, "quiet_ms": 150, "poll_ms": 60, "max_ms": 2000}]}); xs.append((time.perf_counter() - t0) * 1000)
        out["rpc.act(settle 150ms/60ms) p50"] = p50(xs)
        out["cli.status p50"] = time_cli(kind, env, ["status"])
        out["cli.windows p50"] = time_cli(kind, env, ["windows"])
        out["cli.state1001 p50"] = time_cli(kind, env, ["state", "1001"])
        out["cli.act(click) p50"] = time_cli(kind, env, ["click", "10", "20"])
        # MCP
        firsts, obs, acts = [], [], []
        for _ in range(5):
            f, xs2 = mcp_session(kind, env, [("computer_observe", {"window_id": 1001})] * 10 + [("computer_act", {"window_id": 1001, "actions": [{"type": "click", "element_id": "m:1001:search"}]})] * 10)
            firsts.append(f); obs += xs2[:10]; acts += xs2[10:]
        out["mcp.spawn→initialize p50"] = p50(firsts)
        out["mcp.computer_observe p50"] = p50(obs)
        out["mcp.computer_act(click) p50"] = p50(acts)
    finally:
        try:
            Rpc(sock).call("system.shutdown")
        except Exception:
            pass
        try: p.wait(timeout=3)
        except Exception: p.kill()
    return out

js = bench("js")
rs = bench("rust")
print(f"{'metric (ms)':34} {'node':>9} {'rust':>9} {'speedup':>8}")
for k in js:
    a, b = js[k], rs[k]
    print(f"{k:34} {a:9.2f} {b:9.2f} {a/b:7.1f}x")
print("\ndaemon cold start (spawn → ping OK) p50 ms")
for kind in ("js", "rust"):
    pass
cj = cold_start("js")
cr = cold_start("rust")
print(f"{'daemon.cold_start':34} {cj:9.1f} {cr:9.1f} {cj/cr:7.1f}x")
