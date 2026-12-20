#!/usr/bin/env python3
"""CLI parity for the reader/flow commands: Node `computer-use` vs Rust `computer-use` (mock daemons)."""
import json, os, re, shutil, subprocess, sys, time

REPO = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".."))
RUST_DIR = os.environ.get("COMPUTER_USE_RUST_DIR", os.path.join(REPO, "rust", "target", "release"))
BASE = "/tmp/cu-flow-parity"
shutil.rmtree(BASE, ignore_errors=True)
fails = []

def norm(s, tag):
    s = s.replace(f"{BASE}/{tag}", "RT")
    s = re.sub(r"\s*\d+ms", " Nms", s)
    s = re.sub(r"\b[0-9a-f]{40}\b", "HASH", s)
    s = re.sub(r"flow: invalid JSON: .*", "flow: invalid JSON: X", s)
    s = re.sub(r"extract: bad regex: .*", "extract: bad regex: X", s, flags=re.S)
    # `until` timeout messages include the loop iteration count, which depends
    # on wall-clock scheduling (not part of the wire contract).
    s = re.sub(r"\(\d+ iteration\(s\)\)", "(N iteration(s))", s)
    return s

def scrub(v):
    if isinstance(v, dict):
        return {k: (0 if k in ("ms", "uptime_ms", "ts") else scrub(x)) for k, x in v.items()}
    if isinstance(v, list):
        return [scrub(x) for x in v]
    if isinstance(v, str):
        s = re.sub(r"\d+ms", "Nms", re.sub(r"\b[0-9a-f]{40}\b", "HASH", v))
        return re.sub(r"\(\d+ iteration\(s\)\)", "(N iteration(s))", s)
    return v

def json_eq(a, b):
    try:
        return scrub(json.loads(a)) == scrub(json.loads(b))
    except Exception:
        return False

def start(tag, cmd):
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
    p = subprocess.Popen(cmd, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    sock = root + "/runtime/computer-used.sock"
    for _ in range(300):
        if os.path.exists(sock): break
        time.sleep(0.02)
    return p, env

pj, envj = start("js", ["node", REPO + "/src/daemon/main.js"])
pr, envr = start("rust", [RUST_DIR + "/computer-used"])

def run(kind, args, stdin=None):
    cmd = (["node", REPO + "/src/cli/computer-use.js"] if kind == "js" else [RUST_DIR + "/computer-use"]) + args
    env = envj if kind == "js" else envr
    p = subprocess.run(cmd, env=env, input=(stdin.encode() if isinstance(stdin, str) else stdin), capture_output=True, timeout=60)
    return p.returncode, p.stdout.decode(errors="replace"), p.stderr.decode(errors="replace")

CASES = [
    (["text", "1001"], None),
    (["text", "1001", "--json"], None),
    (["text", "1001", "--max", "3"], None),
    (["text", "1002"], None),
    (["read", "1001"], None),
    (["text", "424242"], None),
    (["text", "1003"], None),
    (["find", "Share"], None),
    (["find", "Share", "--json"], None),
    (["find", "e", "--window", "1001"], None),
    (["find", "zzzz"], None),
    (["find"], None),
    (["click-text", "Share", "--window", "1001"], None),
    (["click-text", "Share", "--window", "1001", "--json"], None),
    (["click-text", "Nothing like this", "--window", "1001"], None),
    (["click-text"], None),
    (["flow", '[{"read":{}}]', "--window", "1001"], None),
    (["flow", '[{"read":{}}]', "--window", "1001", "--json"], None),
    (["flow", '[{"type":"hello"},{"wait":{"text":"hello","timeout_ms":1000,"poll_ms":50}},{"read":{}},{"extract":{"regex":"h.llo"}}]', "--window", "1001"], None),
    (["flow", '[{"type":"World"},{"read":{}}]', "--window", "1002"], None),
    (["flow", '[{"wait":{"text":"no such text","timeout_ms":150,"poll_ms":40}},{"read":{}}]', "--window", "1001"], None),
    (["flow", '[{"wait":{"ms":10}}]', "--window", "1001"], None),
    (["flow", '[{"key":"ctrl+a"}]', "--window", "1001"], None),
    (["flow", '[{"op":"type","text":"xyz"},{"op":"read","max_lines":5}]', "--window", "1001"], None),
    (["flow", '[{"bogus":1}]', "--window", "1001"], None),
    (["flow", '[{"nosuchop":"x"}]', "--window", "1001"], None),
    (["flow", '[{"type":"a"},{"type":"b"}]', "--window", "1001", "--json"], None),
    (["flow", "-\"", ], None),
    (["flow", "-"], '[{"key":"ctrl+a"}]'),
    (["flow", '{"steps":[{"read":{}}],"window_id":1001}'], None),
    (["flow", '[{"read":{}}]'], None),
    (["flow", '[]'], None),
    (["flow", '[{"click_text":"Share"}]', "--window", "1001"], None),
    (["flow", '[{"click_text":"View"},{"read":{}}]', "--window", "1001"], None),
    (["flow", '[{"extract":{"regex":"Draft: ([^;]+)","group":1}}]', "--window", "1001"], None),
    (["flow", '[{"extract":{"regex":"["}}]', "--window", "1001"], None),
    (["flow", '[{"screenshot":true}]', "--window", "1001"], None),
    (["flow", '[{"if":{"exists":"Share"},"then":[{"click_text":"Share"}],"else":[{"type":"nope"}]},{"read":{}}]', "--window", "1001"], None),
    (["flow", '[{"if":"absent text","then":[{"read":{}}]}]', "--window", "1001"], None),
    (["flow", '[{"if":"Quarterly Report","then":[{"click_text":"NoSuchButton"}]}]', "--window", "1001"], None),
    (["flow", '[{"if":123,"then":[{"read":{}}]}]', "--window", "1001"], None),
    (["flow", '[{"until":{"text":"zebra42"},"steps":[{"type":"zebra42"}],"timeout_ms":4000,"poll_ms":30}]', "--window", "1001"], None),
    (["flow", '[{"until":{"text":"never-omega"},"steps":[{"wait":{"ms":10}}],"timeout_ms":150,"poll_ms":30}]', "--window", "1001"], None),
    (["flow", '[{"until":{"text":"x"},"steps":[]}]', "--window", "1001"], None),
    (["flow", '[{"repeat":3,"steps":[{"type":"b"}]},{"read":{}}]', "--window", "1001"], None),
    (["flow", '[{"repeat":0,"steps":[{"type":"b"}]}]', "--window", "1001"], None),
    (["flow", '[{"scroll":"down"},{"scroll":{"direction":"up","pixels":120}}]', "--window", "1001"], None),
    (["flow", '[{"scroll":"sideways"}]', "--window", "1001"], None),
    (["flow", '[{"wait":{"gone":"nothing-like-this","timeout_ms":300}}]', "--window", "1002"], None),
    (["flow", '[{"wait":{"gone":"Inbox","timeout_ms":120,"poll_ms":30}}]', "--window", "1002"], None),
    (["flow", '[{"bogusop":1}]', "--window", "1001"], None),
    (["flow", '[{"if":{"exists":"Share"},"then":[{"click_text":"Share"}]}]', "--window", "1001", "--json"], None),
]

for args, stdin in CASES:
    rj = run("js", args, stdin)
    rr = run("rust", args, stdin)
    a = norm(rj[1] + ("|" + rj[2] if rj[0] != 0 else ""), "js")
    b = norm(rr[1] + ("|" + rr[2] if rr[0] != 0 else ""), "rust")
    ok = rj[0] == rr[0] and (json_eq(rj[1], rr[1]) if "--json" in args and rj[0] == rr[0] and rj[1].lstrip().startswith(("{", "[")) else a == b)
    label = " ".join(args)[:70]
    print(("PASS " if ok else "FAIL ") + label)
    if not ok:
        fails.append(label)
        print("   JS  rc=%s: %r" % (rj[0], a[:500]))
        print("   RUST rc=%s: %r" % (rr[0], b[:500]))

for p in (pj, pr):
    try: p.terminate(); p.wait(timeout=3)
    except Exception: p.kill()
print("\n%d FAILED: %s" % (len(fails), fails) if fails else "\nFLOW CLI PARITY OK")
sys.exit(1 if fails else 0)
