#!/usr/bin/env python3
"""CLI parity: JS `node src/cli/computer-use.js` vs Rust `computer-use` (isolated mock daemons)."""
import json, os, re, shutil, subprocess, sys, time, socket

REPO = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".."))
RUST_DIR = os.environ.get("COMPUTER_USE_RUST_DIR", os.path.join(REPO, "rust", "target", "release"))
BASE = "/tmp/cu-cli-parity"
shutil.rmtree(BASE, ignore_errors=True)
fails = []

def check(name, cond, extra=""):
    print(("PASS " if cond else "FAIL ") + name + ((" — " + str(extra)[:500]) if (extra and not cond) else ""))
    if not cond:
        fails.append(name)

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
    return e

envj, envr = env_for("js"), env_for("rust")
pj = subprocess.Popen(["node", REPO + "/src/daemon/main.js"], env=envj, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
pr = subprocess.Popen([RUST_DIR + "/computer-used"], env=envr, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
for tag in ("js", "rust"):
    sock = f"{BASE}/{tag}/runtime/computer-used.sock"
    for _ in range(200):
        if os.path.exists(sock): break
        time.sleep(0.05)

def run(kind, args, stdin=None):
    if kind == "js":
        cmd = ["node", REPO + "/src/cli/computer-use.js"] + args
        env = envj
    else:
        cmd = [RUST_DIR + "/computer-use"] + args
        env = envr
    p = subprocess.run(cmd, env=env, input=(stdin.encode() if isinstance(stdin, str) else stdin), capture_output=True, timeout=30)
    return p.returncode, p.stdout.decode(errors="replace"), p.stderr.decode(errors="replace")

def norm(s):
    s = s.replace(f"{BASE}/js/runtime", "RT").replace(f"{BASE}/rust/runtime", "RT")
    s = s.replace(f"{BASE}/js/state", "STATE").replace(f"{BASE}/rust/state", "STATE")
    s = s.replace(f"{BASE}/js/config", "CONF").replace(f"{BASE}/rust/config", "CONF")
    s = re.sub(r"\s*\d+(\.\d+)?\s?ms\b", " Nms", s)
    s = re.sub(r"\b[0-9a-f]{40}\b", "HASH", s)
    s = re.sub(r"seq[= ]?\d+", "seq N", s)
    s = re.sub(r"\d{4}-\d\d-\d\dT[\d:.]+Z", "TS", s)
    s = re.sub(r"pid \d+", "pid N", s)
    s = re.sub(r":\d{4,5}\b", ":PORT", s)
    s = re.sub(r"\b(up|uptime) [0-9hms .]+", r"\1 T", s)
    s = re.sub(r"\d+ (KB|B|MB)\b", "N\\1", s)
    return s

CASES = [
    (["--version"], None),
    (["windows"], None),
    (["windows", "--json"], None),
    (["status"], None),
    (["status", "--json"], None),
    (["state", "1001", "--no-shot"], None),
    (["state", "1001", "--no-shot", "--json"], None),
    (["state", "1001", "--query", "Search", "--no-shot"], None),
    (["shot", "1001"], None),
    (["apps"], None),
    (["apps", "--json"], None),
    (["policy"], None),
    (["audit", "--n", "3"], None),
    (["click", "10", "20"], None),
    (["click", "10", "20", "--window", "1001"], None),
    (["type", "hello world", "--window", "1001"], None),
    (["key", "Return"], None),
    (["scroll", "down", "120"], None),
    (["drag", "1", "2", "30", "40"], None),
    (["act", '{"type":"move","x":5,"y":6}'], None),
    (["act", '[{"type":"move","x":5,"y":6},{"type":"wait","ms":5}]'], None),
    (["act", "-"], '{"type":"wait","ms":5}\n'),
    (["act", '{"type":"bogus"}'], None),
    (["act", "not-json"], None),
    (["type"], None),
    (["key"], None),
    (["scroll"], None),
    (["status-set", "watching", "labelx"], None),
    (["status-set", "bogus"], None),
    (["cancel"], None),
    (["doctor"], None),
    (["windows", "--nope"], None),
    (["nosuchcmd"], None),
    (["state", "424242", "--no-shot"], None),
    (["click", "abc", "10"], None),
    (["text", "1001"], None),
    (["text", "1002"], None),
    (["text", "1001", "--max", "2"], None),
    (["text", "1001", "--json"], None),
    (["text", "424242"], None),
    (["find", "Share"], None),
    (["find", "Share", "--json"], None),
    (["find", "zzzz"], None),
    (["find"], None),
    (["click-text", "Share", "--window", "1001"], None),
    (["click-text", "Share", "--window", "1001", "--json"], None),
    (["click-text", "Nope nothing", "--window", "1001"], None),
    (["flow", '[{"read":{}}]', "--window", "1001"], None),
    (["flow", '[{"read":{}}]', "--window", "1001", "--json"], None),
    (["flow", '[{"type":"hi"},{"wait":{"text":"hi","timeout_ms":1000,"poll_ms":40}},{"read":{}},{"extract":{"regex":"h."}}]', "--window", "1001"], None),
    (["flow", '[{"wait":{"text":"absent-text","timeout_ms":120,"poll_ms":30}}]', "--window", "1001"], None),
    (["flow", '[{"click_text":"View"},{"read":{}}]', "--window", "1001"], None),
    (["flow", '[{"nosuchop":1}]', "--window", "1001"], None),
    (["flow", '[]'], None),
    (["flow", "-"], '[{"read":{}}]'),
]

for args, stdin in CASES:
    rj = run("js", args, stdin)
    rr = run("rust", args, stdin)
    ok = rj[0] == rr[0]
    # Compare: for --json commands compare parsed JSON (normalized); else normalized text
    if ok:
        outj, outr = rj[1], rr[1]
        if "--json" in args:
            try:
                oj, orr = json.loads(outj), json.loads(outr)
                def scrub(v):
                    if isinstance(v, dict):
                        return {k: ("X" if k in ("ts", "ms", "uptime_ms", "path", "pid", "startedAt", "seq", "data_b64", "http_port", "runtime_dir", "state_dir", "config_path", "display") else scrub(x)) for k, x in v.items()}
                    if isinstance(v, list): return [scrub(x) for x in v]
                    if isinstance(v, str):
                        v2 = norm(v)
                        return v2
                    return v
                ok = scrub(oj) == scrub(orr)
                if not ok:
                    outj, outr = json.dumps(scrub(oj), sort_keys=True), json.dumps(scrub(orr), sort_keys=True)
            except Exception as e:
                ok = False
                outj, outr = "JSON-ERR " + str(e) + " " + outj[:200], outr[:200]
        else:
            outj, outr = norm(outj), norm(outr)
            ok = outj == outr
    else:
        outj, outr = rj[1] + "|" + rj[2], rr[1] + "|" + rr[2]
    label = " ".join(args)[:60]
    if not ok:
        fails.append(label)
        print("FAIL " + label)
        a, b = norm(outj), norm(outr)
        # first differing line
        la, lb = a.splitlines(), b.splitlines()
        for i in range(max(len(la), len(lb))):
            x = la[i] if i < len(la) else "<missing>"
            y = lb[i] if i < len(lb) else "<missing>"
            if x != y:
                print(f"   line {i}:\n     JS  : {x!r}\n     RUST: {y!r}")
                break
        print(f"   rc JS={rj[0]} RUST={rr[0]}")
        print("   JS stderr :", rj[2][:200].strip())
        print("   RUST stderr:", rr[2][:200].strip())
    else:
        print("PASS " + label)
    if not ok:
        print("    JS stderr :", rj[2][:200].strip())
        print("    RUST stderr:", rr[2][:200].strip())

for p in (pj, pr):
    try: p.terminate(); p.wait(timeout=3)
    except Exception: p.kill()

print("\n%d FAILED: %s" % (len(fails), fails) if fails else "\nCLI PARITY OK")
sys.exit(1 if fails else 0)
