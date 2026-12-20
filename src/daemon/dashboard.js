/**
 * Loopback dashboard served by the daemon at GET /?token=…
 * A single self-contained HTML page (no external assets) that shows daemon
 * status, the window list, and the latest observation frame via SSE.
 *
 * Surface: Monitor — a dense, glanceable instrument panel. One identity:
 * ink field, bone text, vermilion signal, mono for anything machine-named.
 */
import { VERSION } from "../shared/version.js";

export function renderDashboard(token) {
  return `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Computer Use — live console</title>
<style>
:root{
  --ink:#0a0c10; --raise:#0f131a; --well:#0c0f15;
  --line:#1b2130; --line2:#2a3347;
  --bone:#f2eee4; --mute:#8791a5; --dim:#5d6678;
  --accent:#ff5a36; --amber:#ffc15e; --sky:#66c9f2; --rose:#ff8aa3;
  --mono:"DejaVu Sans Mono","Liberation Mono","Noto Mono",ui-monospace,Menlo,Consolas,monospace;
  --sans:"Noto Sans","DejaVu Sans","Liberation Sans",system-ui,-apple-system,"Segoe UI",sans-serif;
}
*{box-sizing:border-box}
html{background:var(--ink)}
body{margin:0;min-height:100vh;color:var(--bone);font:14px/1.5 var(--sans);
  background:
    radial-gradient(1200px 600px at 85% -10%, rgba(255,90,54,.07), transparent 60%),
    var(--ink);
  display:flex;flex-direction:column}
.shell{width:100%;max-width:1560px;margin:0 auto;padding:0 28px 28px;flex:1;display:flex;flex-direction:column}
header{display:flex;align-items:center;gap:14px;padding:26px 0 16px}
.reticle{width:24px;height:24px;color:var(--accent);flex:none}
.brand{font:700 13px/1 var(--mono);letter-spacing:.28em;color:var(--bone)}
.ver{font:500 11px/1 var(--mono);letter-spacing:.08em;color:var(--dim);padding:4px 6px;border:1px solid var(--line);border-radius:3px}
.sep{width:1px;height:20px;background:var(--line2);flex:none}
.tag{display:inline-flex;align-items:center;gap:8px;font:500 11.5px/1 var(--mono);color:var(--mute);border:1px solid var(--line);border-radius:3px;padding:6px 9px;letter-spacing:.03em}
.tag b{font-weight:600;color:var(--bone)}
.grow{flex:1}
.state{display:inline-flex;align-items:center;gap:9px;font:500 12px/1 var(--mono);color:var(--mute);letter-spacing:.02em;max-width:460px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.led{width:8px;height:8px;background:var(--dim);flex:none;transform:rotate(45deg)}
body[data-state="acting"] .led{background:var(--accent)}
body[data-state="watching"] .led{background:var(--sky)}
body[data-state="paused"] .led{background:var(--amber)}
body[data-state="acting"] #status{color:var(--accent)}
body[data-state="watching"] #status{color:var(--sky)}
body[data-state="paused"] #status{color:var(--amber)}
.uptime{font:500 11px/1 var(--mono);color:var(--dim);letter-spacing:.04em}
.ruler{height:9px;flex:none;border-bottom:1px solid var(--line);
  background:repeating-linear-gradient(90deg, var(--line2) 0 1px, transparent 1px 12px);
  -webkit-mask-image:linear-gradient(90deg,#000 0 40%,transparent 100%);mask-image:linear-gradient(90deg,#000 0 40%,transparent 100%)}
main{display:grid;grid-template-columns:minmax(0,1.45fr) minmax(0,.95fr);gap:22px;padding-top:22px;flex:1;min-height:0}
@media(max-width:980px){main{grid-template-columns:1fr}}
.pane{display:flex;flex-direction:column;min-width:0}
.pane-head{display:flex;align-items:baseline;gap:12px;margin-bottom:10px;min-width:0}
.ptitle{font:700 11px/1 var(--mono);letter-spacing:.2em;color:var(--mute);text-transform:uppercase}
.count{font:500 11px/1 var(--mono);color:var(--dim)}
.pane-head .meta{margin-left:auto;font:500 11px/1 var(--mono);color:var(--dim);white-space:nowrap;overflow:hidden;text-overflow:ellipsis;max-width:70%}
.well{position:relative;border:1px solid var(--line);background:var(--well);border-radius:4px;padding:10px;min-height:280px;display:flex;align-items:center;justify-content:center}
.well .corner{position:absolute;width:14px;height:14px;border:2px solid var(--accent);pointer-events:none}
.well .c1{left:-1px;top:-1px;border-right:none;border-bottom:none}
.well .c2{right:-1px;top:-1px;border-left:none;border-bottom:none}
.well .c3{left:-1px;bottom:-1px;border-right:none;border-top:none}
.well .c4{right:-1px;bottom:-1px;border-left:none;border-top:none}
#frame{display:none;width:100%;height:auto;max-height:calc(100vh - 250px);object-fit:contain;border-radius:2px}
.empty{color:var(--dim);font:500 12px/1.7 var(--mono);letter-spacing:.02em;text-align:center;padding:40px 20px}
.empty code{color:var(--mute)}
#windows{list-style:none;margin:0;padding:0;border-top:1px solid var(--line);overflow:auto;min-height:0}
.win{display:grid;grid-template-columns:94px minmax(0,1fr) 136px 44px;align-items:baseline;gap:10px;padding:9px 4px;border-bottom:1px solid var(--line);cursor:default}
.win:hover{background:rgba(255,255,255,.025)}
.wid{font:600 11.5px/1.5 var(--mono);color:var(--accent);letter-spacing:.02em}
.wtxt{min-width:0;display:flex;flex-direction:column;gap:1px}
.wapp{font:600 12px/1.35 var(--sans);color:var(--bone)}
.wtitle{font:400 12px/1.4 var(--sans);color:var(--mute);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.wgeo{font:500 10.5px/1.6 var(--mono);color:var(--dim);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.wbadge{font:700 9.5px/1 var(--mono);letter-spacing:.14em;color:var(--accent);text-transform:uppercase;text-align:right}
.win:not(.focused) .wbadge{visibility:hidden}
.win.focused{background:rgba(255,90,54,.06)}
.win.focused .wtitle{color:#c9cdd8}
#windows .empty{border-bottom:1px solid var(--line);padding:22px 4px}
footer{margin-top:22px;display:flex;align-items:center;gap:14px;flex-wrap:wrap;color:var(--dim);font:500 11px/1.6 var(--mono);letter-spacing:.02em}
kbd{font:600 10.5px/1 var(--mono);color:var(--mute);border:1px solid var(--line2);border-radius:3px;padding:3px 6px;background:var(--raise)}
</style></head>
<body data-state="idle">
<div class="shell">
<header>
  <svg class="reticle" viewBox="0 0 24 24" aria-hidden="true">
    <circle cx="12" cy="12" r="6.4" fill="none" stroke="currentColor" stroke-width="1.7"/>
    <path d="M12 1.6v5.1M12 17.3v5.1M1.6 12h5.1M17.3 12h5.1" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/>
    <circle cx="12" cy="12" r="1.7" fill="currentColor"/>
  </svg>
  <span class="brand">COMPUTER USE</span>
  <span class="ver">v${VERSION}</span>
  <span class="sep"></span>
  <span class="tag">backend <b id="backend">…</b></span>
  <span class="grow"></span>
  <span class="uptime" id="uptime"></span>
  <span class="state"><span class="led"></span><span id="status">idle</span></span>
</header>
<div class="ruler" aria-hidden="true"></div>
<main>
  <section class="pane">
    <div class="pane-head">
      <span class="ptitle">Live frame</span>
      <span class="meta" id="framemeta">no observation frames yet</span>
    </div>
    <div class="well">
      <span class="corner c1"></span><span class="corner c2"></span><span class="corner c3"></span><span class="corner c4"></span>
      <img id="frame" alt="latest frame">
      <div class="empty" id="frameempty">nothing observed yet<br><code>computer-use observe --fps 2 --seconds 5</code></div>
    </div>
  </section>
  <section class="pane">
    <div class="pane-head">
      <span class="ptitle">Windows</span>
      <span class="count" id="wincount">…</span>
    </div>
    <ul id="windows"><li class="empty">loading…</li></ul>
  </section>
</main>
<footer>
  <span>loopback only · token required</span>
  <span><kbd>computer-use windows</kbd> <kbd>computer-use state &lt;id&gt;</kbd> <kbd>computer-use act '&lt;json&gt;'</kbd></span>
</footer>
</div>
<script>
const TOKEN = ${JSON.stringify(token)};
const $ = (id) => document.getElementById(id);
function fmtUptime(ms) {
  if (!ms || ms < 0) return "";
  const s = Math.floor(ms / 1000);
  if (s < 60) return "up " + s + "s";
  if (s < 3600) return "up " + Math.floor(s / 60) + "m " + (s % 60) + "s";
  return "up " + Math.floor(s / 3600) + "h " + Math.floor((s % 3600) / 60) + "m";
}
function setStatus(st, label) {
  st = st || "idle";
  document.body.dataset.state = st;
  $("status").textContent = st + (label ? " · " + label : "");
}
function setFrame(f) {
  if (!f) return;
  $("frame").style.display = "block";
  $("frame").src = "/api/frame/latest?token=" + encodeURIComponent(TOKEN) + "&s=" + f.seq;
  $("frameempty").style.display = "none";
  $("framemeta").textContent = "seq " + f.seq + " · " + (f.width || "?") + "×" + (f.height || "?") + " · " + Math.round((f.bytes || 0) / 1024) + " KB · " + f.mime;
}
async function refresh() {
  try {
    const r = await fetch("/api/state?token=" + encodeURIComponent(TOKEN));
    const s = await r.json();
    $("backend").textContent = s.backend;
    $("uptime").textContent = fmtUptime(s.uptime_ms);
    setStatus(s.status, s.statusLabel);
    const wins = s.windows || [];
    $("wincount").textContent = wins.length + (wins.length === 1 ? " window" : " windows");
    $("windows").innerHTML = wins.map(w =>
      '<li class="win' + (w.focused ? " focused" : "") + '">' +
      '<span class="wid">' + w.id + '</span>' +
      '<span class="wtxt"><span class="wapp">' + esc(w.app) + '</span><span class="wtitle">' + esc(w.title) + '</span></span>' +
      '<span class="wgeo">' + w.width + "×" + w.height + " · " + w.x + "," + w.y + '</span>' +
      '<span class="wbadge">focus</span></li>').join("") || '<li class="empty">no windows</li>';
    if (s.lastFrame) setFrame(s.lastFrame);
  } catch (e) { /* daemon restarting */ }
}
function esc(s) { return String(s == null ? "" : s).replace(/[&<>"']/g, c => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c])); }
try {
  const es = new EventSource("/events?token=" + encodeURIComponent(TOKEN));
  es.onmessage = (e) => {
    try {
      const ev = JSON.parse(e.data);
      if (ev.type === "status") setStatus(ev.state, ev.label);
      if (ev.type === "obs.frame") setFrame(ev);
    } catch (err) {}
  };
} catch (e) {}
refresh();
setInterval(refresh, 3000);
</script>
</body></html>`;
}
