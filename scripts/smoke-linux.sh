#!/usr/bin/env bash
# Real-desktop smoke test for Computer Use (Linux X11 + the bundled Linux helper).
# Exercises: daemon start → windows → observe (AX+screenshot) → act (harmless
# pointer move + settle) → observe stream → status → audit → stop.
#
# Usage:  bash scripts/smoke-linux.sh            (needs DISPLAY, X11, AT-SPI)
#         COMPUTER_USE_SMOKE_DIR=/tmp/x bash scripts/smoke-linux.sh
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

SMOKE="${COMPUTER_USE_SMOKE_DIR:-$(mktemp -d -t computer-use-smoke.XXXXXX)}"
export COMPUTER_USE_RUNTIME_DIR="$SMOKE/rt"
export COMPUTER_USE_STATE_DIR="$SMOKE/state"
export COMPUTER_USE_CONFIG_DIR="$SMOKE/config"
export COMPUTER_USE_BACKEND="${COMPUTER_USE_BACKEND:-vendor-linux}"
mkdir -p "$COMPUTER_USE_RUNTIME_DIR" "$COMPUTER_USE_STATE_DIR" "$COMPUTER_USE_CONFIG_DIR"

CLI=(node "$ROOT/src/cli/computer-use.js")
PASS=0; FAIL=0

pass(){ PASS=$((PASS+1)); printf '  \033[32m✓\033[0m %s\n' "$1"; }
fail(){ FAIL=$((FAIL+1)); printf '  \033[31m✗\033[0m %s\n' "$1"; }
check(){ # check <description> <node-expr-on-stdin-json> [input-json]
  local desc="$1" expr="$2" data="${3:-}"
  if printf '%s' "$data" | node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>{try{const d=JSON.parse(s);if(eval(process.argv[1]))process.exit(0)}catch(e){}process.exit(1)})' "$expr"; then
    pass "$desc"
  else
    fail "$desc"
  fi
}

cleanup(){ "${CLI[@]}" daemon stop >/dev/null 2>&1 || true; }
trap cleanup EXIT

echo "Computer Use Linux smoke test"
echo "  smoke dir: $SMOKE"
echo "  display:   ${DISPLAY:-<unset>}"
echo "  backend:   $COMPUTER_USE_BACKEND"
echo

if [ -z "${DISPLAY:-}" ]; then echo "DISPLAY is not set — run inside an X11 session."; exit 2; fi

echo "1. daemon"
HELLO="$("${CLI[@]}" --json status 2>&1)"
check "status answers"                       'd.backend && d.protocol==="computer-use/1"' "$HELLO"
check "backend is vendor-linux & native"     'd.backend.id==="vendor-linux" && d.backend.native===true' "$HELLO"

echo "2. windows"
WINDOWS="$("${CLI[@]}" --json windows 2>&1)"
check "windows.list returns >= 1 window"     'Array.isArray(d.windows) && d.windows.length>0' "$WINDOWS"
CANDS="$(printf '%s' "$WINDOWS" | node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>{const d=JSON.parse(s);const ok=w=>(w.window_type==="normal"||w.window_type==="dialog")&&w.width>1&&w.height>1&&!/guard|screensaver/i.test(w.title||"")&&!/^x11:/.test(w.app||"");const notBrowser=w=>!/brave|chrome|chromium|firefox|electron/i.test(w.app||"");const area=(a,b)=>b.width*b.height-a.width*a.height;const all=(d.windows||[]).filter(ok);const cands=[...all.filter(notBrowser).sort(area),...all.sort(area),(d.windows||[]).filter(w=>w.window_type==="normal"||w.window_type==="dialog").sort(area)[0]].filter(Boolean);const seen=new Set();for(const w of cands){if(seen.has(w.id))continue;seen.add(w.id);console.log(w.id)}})')"
WIN_ID=""
for cand in $CANDS; do
  # AT-SPI registration can lag behind window creation (e.g. right after app
  # start or when the accessibility bus was still coming up): poll for it for
  # a few seconds before falling back to a non-AT-SPI tree.
  for attempt in 1 2 3 4 5 6 7 8 9 10; do
    ST="$( "${CLI[@]}" --json state "$cand" --no-shot 2>/dev/null )"
    SRC="$(printf '%s' "$ST" | node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>{try{const d=JSON.parse(s);console.log(d.ax_tree_source||"")}catch{console.log("")}})')"
    if [ "$SRC" = "at_spi" ]; then break; fi
    sleep 0.5
  done
  if [ "$SRC" = "at_spi" ]; then WIN_ID="$cand"; break; fi
  [ -z "$WIN_ID" ] && WIN_ID="$cand"
done
WIN_APP="$(printf '%s' "$WINDOWS" | node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>{const d=JSON.parse(s);const w=(d.windows||[]).find(w=>String(w.id)===process.argv[1]);console.log(w?w.app+" / "+w.title:"")})' "$WIN_ID")"
if [ -n "$WIN_ID" ]; then pass "picked window $WIN_ID ($WIN_APP)"; else fail "no testable window (normal or dialog)"; exit 1; fi

echo "3. observe"
STATE="$("${CLI[@]}" --json state "$WIN_ID" 2>&1)"
check "window.state returns an AX tree"      'd.ax && typeof d.ax.text==="string" && d.ax.nodes>0' "$STATE"
check "AX tree source is at_spi"             'd.ax_tree_source==="at_spi"' "$STATE"
check "screenshot frame was saved"           'Array.isArray(d.screenshots) && d.screenshots.length===1 && d.screenshots[0].bytes>1000' "$STATE"
SHOT_PATH="$(printf '%s' "$STATE" | node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>{const d=JSON.parse(s);console.log(d.screenshots?.[0]?.path||"")})')"
[ -f "$SHOT_PATH" ] && pass "screenshot file exists ($(stat -c%s "$SHOT_PATH") B)" || fail "screenshot file missing: $SHOT_PATH"

echo "4. act (harmless: pointer move + settle)"
ACT="$(printf '%s' '[{"type":"move","x":24,"y":24},{"type":"settle","window_id":'"$WIN_ID"',"max_ms":2000}]' | "${CLI[@]}" --json act - 2>&1)"
check "act batch ok (2 actions)"             'd.ok===true && d.results.length===2 && d.results.every(r=>r.ok)' "$ACT"

echo "5. observation stream"
OBS="$("${CLI[@]}" --json observe --fps 2 --seconds 2 2>&1)"
OBS_SUMMARY="$(printf '%s\n' "$OBS" | node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>{const ev=s.split("\n").filter(Boolean).map(l=>{try{return JSON.parse(l)}catch{return null}}).filter(Boolean);const fr=ev.filter(e=>e.type==="obs.frame");console.log(JSON.stringify({frames:fr.length,changedFlags:fr.every(e=>typeof e.changed==="boolean"),paths:fr.every(e=>e.path&&require("fs").existsSync(e.path))}))})')"
check "observe emitted >=2 obs.frame events" 'd.frames>=2' "$OBS_SUMMARY"
check "frames carry change flags + files"    'd.changedFlags===true && d.paths===true' "$OBS_SUMMARY"

echo "6. status"
STATUS_SET="$("${CLI[@]}" status-set acting "smoke test" 2>&1)"
[ $? -eq 0 ] && case "$STATUS_SET" in *"status set to acting"*) pass "status.set accepted";; *) fail "status.set: $STATUS_SET";; esac || fail "status-set exited non-zero"

echo "7. audit + dashboard"
AUDIT_LINES=$(wc -l < "$COMPUTER_USE_STATE_DIR/audit.jsonl" 2>/dev/null || echo 0)
[ "$AUDIT_LINES" -ge 2 ] && pass "audit log has $AUDIT_LINES entries" || fail "audit log missing/empty"
HTTP_PORT="$(printf '%s' "$HELLO" | node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>{console.log(JSON.parse(s).http_port||"")})')"
TOKEN="$(node -e 'const d=JSON.parse(require("fs").readFileSync(process.argv[1]+"/daemon.json","utf8"));console.log(d.httpToken)' "$COMPUTER_USE_RUNTIME_DIR" 2>/dev/null || true)"
if [ -n "$HTTP_PORT" ] && [ -n "$TOKEN" ]; then
  CODE=$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$HTTP_PORT/api/state?token=$TOKEN" || true)
  [ "$CODE" = "200" ] && pass "HTTP /api/state 200 with token" || fail "HTTP /api/state $CODE"
  CODE=$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$HTTP_PORT/api/state" || true)
  [ "$CODE" = "401" ] && pass "HTTP /api/state 401 without token" || fail "HTTP without token: $CODE"
  HTML=$(curl -s "http://127.0.0.1:$HTTP_PORT/?token=$TOKEN" | grep -c "Computer Use" || true)
  [ "$HTML" -ge 1 ] && pass "dashboard HTML served" || fail "dashboard HTML"
else
  fail "daemon.json token/port missing"
fi

echo "8. shutdown"
"${CLI[@]}" daemon stop >/dev/null 2>&1 || true
sleep 0.3
if [ ! -S "$COMPUTER_USE_RUNTIME_DIR/computer-used.sock" ]; then pass "daemon stopped, socket removed"; else fail "socket still present after stop"; fi

echo
echo "Result: $PASS passed, $FAIL failed  (smoke dir: $SMOKE)"
[ "$FAIL" -eq 0 ]
