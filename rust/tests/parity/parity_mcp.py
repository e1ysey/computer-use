#!/usr/bin/env python3
"""MCP parity/smoke: Rust computer-use-mcp vs JS src/mcp/main.js (isolated mock daemon)."""
import json, os, shutil, socket, subprocess, sys, time

REPO = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".."))
RUST_DIR = os.environ.get("COMPUTER_USE_RUST_DIR", os.path.join(REPO, "rust", "target", "release"))
BASE = "/tmp/cu-mcp-parity"
shutil.rmtree(BASE, ignore_errors=True)
fails = []

def check(name, cond, extra=""):
    print(("PASS " if cond else "FAIL ") + name + ((" — " + str(extra)[:400]) if (extra and not cond) else ""))
    if not cond:
        fails.append(name)

def spawn_daemon(tag, bin_path):
    root = f"{BASE}/{tag}"
    os.makedirs(root + "/runtime", exist_ok=True)
    env = dict(os.environ)
    env.update({
        "COMPUTER_USE_RUNTIME_DIR": root + "/runtime",
        "COMPUTER_USE_STATE_DIR": root + "/state",
        "COMPUTER_USE_CONFIG_DIR": root + "/config",
        "COMPUTER_USE_BACKEND": "mock",
        "COMPUTER_USE_LOG": "error",
    })
    p = subprocess.Popen([bin_path], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    sock = root + "/runtime/computer-used.sock"
    for _ in range(200):
        if os.path.exists(sock):
            return p, root, env
        time.sleep(0.05)
    raise RuntimeError("daemon didn't start")

class Mcp:
    def __init__(self, cmd, env):
        self.p = subprocess.Popen(cmd, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        self.id = 0
    def send(self, method, params=None, notify=False):
        msg = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            msg["params"] = params
        if not notify:
            self.id += 1
            msg["id"] = self.id
        self.p.stdin.write((json.dumps(msg) + "\n").encode())
        self.p.stdin.flush()
        if notify:
            return None
        while True:
            line = self.p.stdout.readline()
            if not line:
                raise RuntimeError("mcp closed; stderr=" + self.p.stderr.read(2000).decode(errors="replace"))
            line = line.strip()
            if not line:
                continue
            try:
                resp = json.loads(line)
            except Exception:
                continue
            if resp.get("id") == self.id:
                return resp
    def close(self):
        try:
            self.p.stdin.close()
        except Exception:
            pass
        try:
            self.p.wait(timeout=3)
        except Exception:
            self.p.kill()

os.makedirs(f"{BASE}/jsdaemon/runtime", exist_ok=True)
envj = dict(os.environ)
envj.update({"COMPUTER_USE_RUNTIME_DIR": f"{BASE}/jsdaemon/runtime", "COMPUTER_USE_STATE_DIR": f"{BASE}/jsdaemon/state", "COMPUTER_USE_CONFIG_DIR": f"{BASE}/jsdaemon/config", "COMPUTER_USE_BACKEND": "mock", "COMPUTER_USE_LOG": "error"})
pj = subprocess.Popen(["node", REPO + "/src/daemon/main.js"], env=envj, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
for _ in range(200):
    if os.path.exists(f"{BASE}/jsdaemon/runtime/computer-used.sock"): break
    time.sleep(0.05)
pr, rootr, envr = spawn_daemon("rustdaemon", RUST_DIR + "/computer-used")

mj = Mcp(["node", REPO + "/src/mcp/main.js"], envj)
mr = Mcp([RUST_DIR + "/computer-use-mcp"], envr)

def init(m):
    r = m.send("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "parity", "version": "0"}})
    m.send("notifications/initialized", {}, notify=True)
    return r

try:
    ij, ir = init(mj), init(mr)
    check("initialize result keys match", set(ij["result"].keys()) == set(ir["result"].keys()), (ij, ir))
    for k in ("protocolVersion",):
        pass
    check("serverInfo name", ij["result"]["serverInfo"]["name"] == ir["result"]["serverInfo"]["name"], (ij["result"]["serverInfo"], ir["result"]["serverInfo"]))
    check("instructions match", ij["result"].get("instructions") == ir["result"].get("instructions"), (str(ij["result"].get("instructions"))[:200], str(ir["result"].get("instructions"))[:200]))

    tj = mj.send("tools/list", {})
    tr = mr.send("tools/list", {})
    names_j = [t["name"] for t in tj["result"]["tools"]]
    names_r = [t["name"] for t in tr["result"]["tools"]]
    check("tools names equal", names_j == names_r, (names_j, names_r))
    # Compare each tool's description + inputSchema exactly
    def by_name(tools): return {t["name"]: t for t in tools}
    bj, br = by_name(tj["result"]["tools"]), by_name(tr["result"]["tools"])
    diffs = []
    for n in names_j:
        if n not in br:
            continue
        for field in ("description", "inputSchema", "annotations", "title"):
            if bj[n].get(field) != br[n].get(field):
                diffs.append((n, field))
    check("tool definitions identical", not diffs, diffs[:12])
    if diffs:
        for n, field in diffs[:6]:
            print("  ", n, field, "\n    JS  :", json.dumps(bj[n].get(field))[:500], "\n    RUST:", json.dumps(br[n].get(field))[:500])

    def call(m, name, args):
        return m.send("tools/call", {"name": name, "arguments": args})

    for name, args in [
        ("computer_windows", {}),
        ("computer_observe", {"window_id": 1001}),
        ("computer_observe", {"window_id": 1002, "include_screenshot": False}),
        ("computer_observe", {"window_id": 1001, "query": "Search"}),
        ("computer_act", {"window_id": 1001, "actions": [{"type": "click", "element_id": "m:1001:search"}]}),
        ("computer_act", {"window_id": 1001, "actions": [{"type": "type_text", "text": "abc", "element_id": "m:1001:search"}], "settle": True, "observe": True}),
        ("computer_screenshot", {"window_id": 1002}),
        ("computer_act", {"window_id": 1001, "actions": [{"type": "settle", "quiet_ms": 80, "poll_ms": 30, "max_ms": 800}]}),
        ("computer_act", {"actions": [{"type": "bogus"}]}),
    ]:
        rj = call(mj, name, args)
        rr = call(mr, name, args)
        cj = rj.get("result", rj)
        cr = rr.get("result", rr)
        # Compare isError, structure of content blocks; text content needs normalizing seq numbers/paths/timing
        ok = (cj.get("isError") == cr.get("isError")) and (len(cj.get("content", [])) == len(cr.get("content", [])))
        kinds_j = [c.get("type") for c in cj.get("content", [])]
        kinds_r = [c.get("type") for c in cr.get("content", [])]
        ok = ok and kinds_j == kinds_r
        text_note = ""
        if ok and kinds_j and kinds_j[0] == "text":
            tjx, trx = cj["content"][0]["text"], cr["content"][0]["text"]
            # structural comparison: compare keys mentioned in JSON-ish/text payload by regex-free heuristic: compare after stripping digits
            import re
            def strip(s):
                s = s.replace(f"{BASE}/jsdaemon/runtime", "RT").replace(f"{BASE}/rustdaemon/runtime", "RT")
                return re.sub(r"\d+", "N", s)
            same = strip(tjx) == strip(trx)
            if not same:
                ok = False
                text_note = "\n    JS  : %r\n    RUST: %r" % (tjx[:500], trx[:500])
        check(f"call {name} {json.dumps(args)[:50]}", ok, "(isError %s/%s kinds %s/%s)%s" % (cj.get("isError"), cr.get("isError"), kinds_j, kinds_r, text_note))
    check("__END__", True)
finally:
    mj.close(); mr.close()
    for p, root in ((pj, None), (pr, None)):
        try: p.terminate(); p.wait(timeout=3)
        except Exception: p.kill()

print("\n%d FAILED: %s" % (len(fails), fails) if fails else "\nMCP PARITY OK")
sys.exit(1 if fails else 0)
