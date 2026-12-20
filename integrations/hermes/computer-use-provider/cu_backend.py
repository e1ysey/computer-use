"""Local Computer Use daemon backend for Hermes' ``computer_use`` tool.

Drives the **computer-use** project (``~/Projects/computer-use`` by default,
``HERMES_COMPUTER_USE_DIR`` overrides) through its
unix-socket JSON-RPC daemon (protocol ``computer-use/1``):

  * ``windows.list`` / ``window.state`` — windows, AT-SPI accessibility tree
    (condensed text, ``id=`` per element) and JPEG/PNG screenshots
  * ``act`` — click / drag / scroll / press_key / key_down / key_up /
    type_text / activate_window, window-targeted (background) or desktop-wide
    (foreground)
  * ``screenshot`` — full-desktop grab for ``app='screen'``

Nothing is drawn on the screen: the daemon spawns its Linux helper with
``CUS_LINUX_WINDOW_CURSOR=disabled`` and this project has no overlay layer.

Element geometry: the computer-use AX tree carries no bounds, so ``UIElement``
bounds are ``(0, 0, 0, 0)`` ("geometry unknown") — Hermes then clicks by
element index, which this backend maps to the daemon's ``element_id`` clicks
(AT-SPI actions) instead of coordinates.

This module is self-contained (stdlib only): a small socket client, the AX text
parser and the backend class.
"""

from __future__ import annotations

import json
import logging
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from typing import Any, Dict, List, Optional

from tools.computer_use.backend import ActionResult, CaptureResult, ComputerUseBackend, UIElement

logger = logging.getLogger("plugins.computer_use.computer-use")

# --------------------------------------------------------------------------- project + daemon discovery

DEFAULT_PROJECT_DIR = os.path.expanduser("~/Projects/computer-use")
_ENV_PROJECT_DIR = "HERMES_COMPUTER_USE_DIR"
_ENV_NODE = "HERMES_COMPUTER_USE_NODE"


def project_dir() -> Path:
    """The computer-use project root (``HERMES_COMPUTER_USE_DIR`` overrides the default)."""
    return Path(os.environ.get(_ENV_PROJECT_DIR) or DEFAULT_PROJECT_DIR)


def node_bin() -> Optional[str]:
    """Node executable used to start the daemon (``HERMES_COMPUTER_USE_NODE`` overrides PATH lookup)."""
    override = os.environ.get(_ENV_NODE)
    if override:
        return override if os.path.isfile(override) and os.access(override, os.X_OK) else shutil.which(override)
    return shutil.which("node") or ("/usr/bin/node" if os.path.isfile("/usr/bin/node") else None)


def project_available() -> bool:
    """Cheap availability probe for the tool's ``check_fn``: no spawning, no I/O beyond stat."""
    try:
        main = project_dir() / "src" / "daemon" / "main.js"
        return main.is_file() and node_bin() is not None
    except Exception:  # pragma: no cover - defensive
        return False


def _runtime_dir() -> str:
    if os.environ.get("COMPUTER_USE_RUNTIME_DIR"):
        return os.environ["COMPUTER_USE_RUNTIME_DIR"]
    xdg = os.environ.get("XDG_RUNTIME_DIR")
    if xdg:
        return os.path.join(xdg, "computer-use")
    uid = os.getuid() if hasattr(os, "getuid") else 0
    return os.path.join(tempfile.gettempdir(), f"computer-use-{uid}")


def socket_path() -> str:
    return os.path.join(_runtime_dir(), "computer-used.sock")


# --------------------------------------------------------------------------- daemon client


class DaemonError(RuntimeError):
    """Transport or JSON-RPC failure from the computer-use daemon."""

    def __init__(self, message: str, code: Optional[str] = None):
        super().__init__(message)
        self.code = code


class DaemonClient:
    """Line-delimited JSON-RPC 2.0 over the daemon's unix socket (stdlib only)."""

    def __init__(self) -> None:
        self._sock: Optional[socket.socket] = None
        self._buf = b""
        self._id = 0
        self._lock = threading.RLock()

    # -- transport ---------------------------------------------------------
    def connect(self, timeout: float = 10.0) -> None:
        if sys.platform == "win32":  # pragma: no cover - non-Linux path
            raise DaemonError("the computer-use daemon socket client supports POSIX unix sockets only", code="daemon_unavailable")
        path = socket_path()
        s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        s.settimeout(timeout)
        try:
            s.connect(path)
        except OSError as exc:
            s.close()
            raise DaemonError(f"daemon not reachable at {path}: {exc}", code="daemon_unavailable") from exc
        self._sock = s
        self._buf = b""

    def close(self) -> None:
        s, self._sock = self._sock, None
        if s is not None:
            try:
                s.close()
            except OSError:
                pass

    def _readline(self, timeout: float) -> str:
        deadline = time.monotonic() + timeout
        while b"\n" not in self._buf:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise DaemonError("request timed out", code="timeout")
            if self._sock is None:
                raise DaemonError("not connected", code="daemon_unavailable")
            self._sock.settimeout(remaining)
            try:
                chunk = self._sock.recv(65536)
            except socket.timeout as exc:
                raise DaemonError("request timed out", code="timeout") from exc
            except OSError as exc:
                raise DaemonError(f"daemon connection failed: {exc}", code="daemon_unavailable") from exc
            if not chunk:
                raise DaemonError("daemon connection closed", code="daemon_unavailable")
            self._buf += chunk
        line, self._buf = self._buf.split(b"\n", 1)
        return line.decode("utf-8", "replace")

    def call(self, method: str, params: Optional[dict] = None, timeout: float = 120.0) -> Any:
        with self._lock:
            if self._sock is None:
                raise DaemonError("not connected", code="daemon_unavailable")
            self._id += 1
            rid = self._id
            payload = {"jsonrpc": "2.0", "id": rid, "method": method, "params": params or {}}
            try:
                self._sock.sendall((json.dumps(payload) + "\n").encode("utf-8"))
            except OSError as exc:
                raise DaemonError(f"daemon send failed: {exc}", code="daemon_unavailable") from exc
            deadline = time.monotonic() + timeout
            while True:
                line = self._readline(max(0.05, deadline - time.monotonic()))
                try:
                    msg = json.loads(line)
                except ValueError:
                    continue
                if msg.get("method") == "event":
                    continue  # server-pushed event; not for this call
                if msg.get("id") != rid:
                    continue
                if "error" in msg:
                    err = msg.get("error") or {}
                    data = err.get("data") if isinstance(err.get("data"), dict) else {}
                    raise DaemonError(str(err.get("message") or "request failed"), code=data.get("code"))
                return msg.get("result")

    def hello(self) -> dict:
        return self.call("system.hello", {}, timeout=10.0)

    def ensure_running(self, timeout: float = 25.0) -> dict:
        """Connect to the daemon, spawning it detached when it is not running. Returns ``system.hello``."""
        try:
            self.connect()
            return self.hello()
        except DaemonError:
            self.close()
        node, main = node_bin(), project_dir() / "src" / "daemon" / "main.js"
        if not node or not main.is_file():
            raise DaemonError(
                f"computer-use project not found at {project_dir()} (set {_ENV_PROJECT_DIR}); node={node!r}",
                code="daemon_unavailable",
            )
        env = dict(os.environ)
        env.setdefault("COMPUTER_USE_BACKEND", "auto")
        try:
            # --detach spawns a grandchild daemon and exits: our direct child is short-lived and reaped here
            # (no long-lived zombie under the Hermes process), and the daemon writes its log to the state dir.
            proc = subprocess.Popen(
                [node, str(main), "--detach"],
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                start_new_session=True,
                close_fds=True,
                env=env,
                cwd=str(project_dir()),
            )
            try:
                proc.wait(timeout=10.0)
            except subprocess.TimeoutExpired:  # pragma: no cover - defensive
                logger.debug("computer-use: --detach helper did not exit in 10s (pid %s)", proc.pid)
        except OSError as exc:
            raise DaemonError(f"failed to spawn computer-use daemon: {exc}", code="daemon_unavailable") from exc
        deadline, last = time.monotonic() + timeout, None
        while time.monotonic() < deadline:
            time.sleep(0.15)
            try:
                self.connect()
                return self.hello()
            except DaemonError as exc:
                last = exc
                self.close()
        raise DaemonError(f"computer-use daemon did not come up within {timeout:.0f}s ({last})", code="daemon_unavailable")


# --------------------------------------------------------------------------- AX text → UIElement list

_ID_RE = re.compile(r"\s+id=(\S+)\s*$")
_ACTIONS_RE = re.compile(r"\s+actions=\[([^\]]*)\]")
_STATES_RE = re.compile(r"\s+\[([^\]]*)\]\s*$")

# Roles (AT-SPI-style lowercase, plus the mock backend's compact spellings) that
# are worth surfacing as clickable elements.
_INTERACTABLE_ROLES = frozenset({
    "push button", "button", "toggle button", "togglebutton", "check box", "checkbox", "radio button", "radiobutton",
    "menu item", "menuitem", "check menu item", "checkmenuitem", "radio menu item", "radiomenuitem", "link",
    "entry", "text", "textfield", "text field", "password text", "passwordtext", "combo box", "combobox",
    "spin button", "spinbutton", "slider", "tab", "page tab", "pagetab", "list item", "listitem", "tree item",
    "treeitem", "table cell", "tablecell", "switch", "menu", "popup menu", "popupmenu", "list box", "listbox",
    "tool bar", "toolbar", "search box", "searchbox", "editable text", "editabletext", "option", "scroll bar",
    "scrollbar",
})
_ACTIONABLE = frozenset({
    "click", "press", "activate", "dodefault", "toggle", "open", "setfocus", "setvalue", "select", "check",
    "uncheck", "grabfocus",
})
_NON_CONTENT_ROLES = frozenset({"frame", "window", "panel", "filler", "container", "root pane", "rootpane", "document web"})


def _is_interactable(role: str, states: List[str], actions: List[str]) -> bool:
    if role in _INTERACTABLE_ROLES:
        return True
    if role in _NON_CONTENT_ROLES:
        return False
    if role.endswith((" button", " item", " cell", " tab", " box", " field")):
        return True
    if any(a.strip().lower() in _ACTIONABLE for a in actions):
        return True
    return any(s in ("editable", "focusable", "checkable", "clickable") for s in states)


def parse_ax_elements(text: str, window: Dict[str, Any], limit: int = 200) -> List[UIElement]:
    """Parse the daemon's condensed AX outline into 1-based :class:`UIElement`s.

    Each outline line is ``<role> "<name>" value=… desc=… [states] actions=[…] id=…``
    (see ``src/shared/ax.js`` ``nodeLine``). The ``id=`` is kept as the
    element token so element-index clicks go through the daemon's
    ``element_id`` path. Bounds are unknown (0,0,0,0): the AX tree has no geometry.
    """
    elements: List[UIElement] = []
    if not text:
        return elements
    decoder = json.JSONDecoder()
    app = str(window.get("app") or "")
    window_id = int(window.get("id") or 0)
    for raw_line in text.splitlines():
        line = raw_line.strip()
        if not line or line.startswith(("…", "(", "---")):
            continue
        rest = line
        node_id = None
        m = _ID_RE.search(rest)
        if m:
            node_id = m.group(1)
            rest = rest[: m.start()]
        actions: List[str] = []
        m = _ACTIONS_RE.search(rest)
        if m:
            actions = [a.strip() for a in m.group(1).split(",") if a.strip()]
            rest = rest[: m.start()]
        states: List[str] = []
        m = _STATES_RE.search(rest)
        if m and m.group(1):
            cand = [s.strip() for s in m.group(1).split(",") if s.strip()]
            if cand and all(re.fullmatch(r"[A-Za-z0-9_\- ]+", s) for s in cand):
                states = cand
                rest = rest[: m.start()]
        value = None
        desc = None
        for key in (" value=", " desc="):
            idx = rest.find(key)
            if idx != -1:
                try:
                    parsed, end = decoder.raw_decode(rest[idx + len(key):])
                except ValueError:
                    parsed, end = None, 0
                if isinstance(parsed, str):
                    if key.strip() == "value":
                        value = parsed
                    else:
                        desc = parsed
                    rest = rest[:idx] + rest[idx + len(key) + end:]
        rest = rest.strip()
        if ' "' in rest:
            role_part, _, tail = rest.partition(' "')
            name = tail[:-1] if tail.endswith('"') else tail
            name = name.strip('"')
        else:
            role_part, name = rest, ""
        role = " ".join(role_part.split()).lower() or "node"
        if not _is_interactable(role, states, actions):
            continue
        label = (name or value or desc or "").strip()
        if len(label) > 120:
            label = label[:120]
        elements.append(
            UIElement(
                index=len(elements) + 1,
                role=role,
                label=label,
                bounds=(0, 0, 0, 0),
                app=app,
                pid=0,
                window_id=window_id,
                attributes={"states": states, "actions": actions, "value": value, "node_id": node_id},
                element_token=node_id,
            )
        )
        if len(elements) >= limit:
            break
    return elements


# --------------------------------------------------------------------------- key combos

_MODIFIER_KEYSYMS = {
    "cmd": "Super_L", "command": "Super_L", "super": "Super_L", "super_l": "Super_L", "super_r": "Super_R",
    "win": "Super_L", "windows": "Super_L", "meta": "Super_L", "meta_l": "Super_L",
    "ctrl": "ctrl", "control": "ctrl", "ctrl_l": "ctrl", "control_l": "ctrl", "ctrl_r": "ctrl", "control_r": "ctrl",
    "alt": "alt", "option": "alt", "alt_l": "alt", "alt_r": "alt", "opt": "alt",
    "shift": "shift", "shift_l": "shift", "shift_r": "shift", "fn": "fn",
}
_NAMED_KEYSYMS = {
    "return": "Return", "enter": "Return", "escape": "Escape", "esc": "Escape", "tab": "Tab", "space": "space",
    "spacebar": "space", "backspace": "BackSpace", "delete": "Delete", "del": "Delete", "insert": "Insert",
    "ins": "Insert", "up": "Up", "down": "Down", "left": "Left", "right": "Right", "pageup": "Page_Up",
    "page_up": "Page_Up", "page-up": "Page_Up", "pagedown": "Page_Down", "page_down": "Page_Down",
    "page-down": "Page_Down", "home": "Home", "end": "End", "capslock": "Caps_Lock", "caps_lock": "Caps_Lock",
    "caps-lock": "Caps_Lock", "printscreen": "Print", "print": "Print", "menu": "Menu", "pause": "Pause",
    "numlock": "Num_Lock", "scrolllock": "Scroll_Lock",
    **{f"f{n}": f"F{n}" for n in range(1, 25)},
}
_EDITABLE_ROLES = frozenset({
    "text", "textfield", "text field", "entry", "password text", "passwordtext", "editable text", "editabletext",
    "spin button", "spinbutton", "search box", "searchbox",
})


def _to_chord(keys: str) -> Optional[str]:
    """Hermes key combo ('cmd+s', 'ctrl+alt+t', 'return', 'ctrl-alt-t') → keysym chord ('Super_L+s')."""
    if not isinstance(keys, str) or not keys.strip():
        return None
    raw = keys.strip().lower()
    if "+" in raw:
        parts = [p.strip() for p in raw.split("+") if p.strip()]
    elif raw in _NAMED_KEYSYMS:
        parts = [raw]
    else:
        parts = [p.strip() for p in raw.split("-") if p.strip()]
    mods: List[str] = []
    key: Optional[str] = None
    for part in parts:
        if part in _MODIFIER_KEYSYMS:
            mods.append(_MODIFIER_KEYSYMS[part])
        elif key is None:
            key = _NAMED_KEYSYMS.get(part, part)
    chord: List[str] = []
    for m in mods:
        if m not in chord:
            chord.append(m)
    if key:
        chord.append(key)
    return "+".join(chord) if chord else None


def _int_or(value: Any, default: int, lo: int, hi: int) -> int:
    """Coerce *value* to an int clamped to ``[lo, hi]`` (models sometimes pass strings/floats)."""
    try:
        n = int(float(value))
    except (TypeError, ValueError):
        return default
    return max(lo, min(hi, n))


# --------------------------------------------------------------------------- backend

_FULL_SCREEN_APPS = {"screen", "fullscreen", "full screen", "all"}
_SCROLL_PIXELS_PER_TICK = 120
_NO_TARGET_MSG = "No active window — call capture() first."
_FULL_SCREEN_NOTE = (
    "full-screen capture has no interactable elements; to act on what you see, call capture(app='<AppName>') "
    "for that app's clickable element list, or capture(app='desktop') for the desktop shell"
)


class LocalComputerUseBackend(ComputerUseBackend):
    """Hermes computer-use backend that drives the local computer-use daemon."""

    def __init__(self, permission_mode: str = "standard") -> None:
        self.permission_mode = permission_mode
        self._client: Optional[DaemonClient] = None
        self._lock = threading.RLock()
        self._last_app: Optional[str] = None
        self._last_target: Optional[Dict[str, Any]] = None
        self._elements: List[UIElement] = []
        self._elements_window_id: Optional[int] = None
        self._backend_id: Optional[str] = None

    # ------------------------------------------------------------ lifecycle
    def start(self) -> None:
        with self._lock:
            if self._client is not None:
                return
            client = DaemonClient()
            hello = client.ensure_running(timeout=25.0)
            self._note_backend(hello)
            self._client = client

    def stop(self) -> None:
        with self._lock:
            client, self._client = self._client, None
            if client is not None:
                client.close()

    def is_available(self) -> bool:
        return project_available()

    def _note_backend(self, hello: Any) -> None:
        """Record the daemon's backend id and warn once on a virtual (mock) desktop or a protocol mismatch."""
        if not isinstance(hello, dict):
            return
        proto = str(hello.get("protocol") or "")
        if proto and proto != "computer-use/1":
            logger.warning("computer_use: daemon speaks protocol %r (this plugin targets 'computer-use/1'); some calls may fail.", proto)
        b = hello.get("backend")
        bid = str((b or {}).get("id") or "") if isinstance(b, dict) else ""
        if not bid or bid == self._backend_id:
            return
        self._backend_id = bid
        if bid == "mock":
            logger.warning(
                "computer_use: the computer-use daemon is running the 'mock' backend (no native helper / no DISPLAY) — "
                "actions will not touch the real desktop; start the daemon inside the X session or set COMPUTER_USE_BACKEND.")

    # ------------------------------------------------------------ plumbing
    def _call(self, method: str, params: Optional[dict] = None, timeout: float = 120.0, retry: bool = True) -> Any:
        """One daemon RPC. On a dropped connection, reconnect once — but only retry idempotent reads:
        re-sending ``act`` could double-execute a click/keystroke the daemon already performed."""
        with self._lock:
            if self._client is None:
                self.start()
            try:
                return self._client.call(method, params, timeout=timeout)  # type: ignore[union-attr]
            except DaemonError as exc:
                if exc.code != "daemon_unavailable" or not retry:
                    raise
                # The daemon restarted or the socket dropped: reconnect (spawning it if needed) and retry once.
                self._client.close()  # type: ignore[union-attr]
                hello = self._client.ensure_running(timeout=25.0)  # type: ignore[union-attr]
                self._note_backend(hello)
                return self._client.call(method, params, timeout=timeout)  # type: ignore[union-attr]

    def _windows(self) -> List[Dict[str, Any]]:
        res = self._call("windows.list")
        return [w for w in (res or {}).get("windows", []) if isinstance(w, dict)]

    @staticmethod
    def _prefer_focused(wins: List[Dict[str, Any]]) -> Dict[str, Any]:
        return next((w for w in wins if w.get("focused")), wins[0])

    def _app_alias_window_ids(self, app_lower: str) -> List[int]:
        """Window ids of an app entry in ``apps.list`` whose id/name matches (exact, then substring)."""
        try:
            res = self._call("apps.list") or {}
        except DaemonError:
            return []
        exact: List[int] = []
        partial: List[int] = []
        for a in res.get("apps") or []:
            if not isinstance(a, dict):
                continue
            names = [str(a.get(k) or "").strip().lower() for k in ("id", "name")]
            names = [n for n in names if n]
            hit = "exact" if any(n == app_lower for n in names) else ("partial" if any(app_lower in n for n in names) else None)
            if not hit:
                continue
            ids = [int(w["id"]) for w in (a.get("windows") or []) if isinstance(w, dict) and w.get("id") is not None]
            (exact if hit == "exact" else partial).extend(ids)
        return exact or partial

    def _pick_window(self, app: Optional[str] = None, window_id: Optional[int] = None) -> Optional[Dict[str, Any]]:
        wins = self._windows()
        if window_id is not None:
            try:
                wid = int(window_id)
            except (TypeError, ValueError):
                return None
            hit = next((w for w in wins if int(w.get("id", -1)) == wid), None)
            if hit is not None:
                return hit
            return {"id": wid, "app": "", "title": "", "x": 0, "y": 0, "width": 0, "height": 0, "window_type": "normal"}
        if app:
            a = str(app).strip().lower()
            if a == "desktop":
                return next((w for w in wins if w.get("window_type") == "desktop"), None)
            normal = [w for w in wins if w.get("window_type") != "desktop"]
            exact = [w for w in normal if (w.get("app") or "").strip().lower() == a]
            if exact:
                return self._prefer_focused(exact)
            sub = [w for w in normal if a in (w.get("app") or "").lower() or a in (w.get("title") or "").lower()]
            if sub:
                return self._prefer_focused(sub)
            # App ids/names from apps.list (e.g. an app whose windows are titled differently).
            alias_ids = self._app_alias_window_ids(a)
            if alias_ids:
                hits = [w for w in wins if w.get("id") in alias_ids]
                if hits:
                    return self._prefer_focused(hits)
            return None
        focused = next((w for w in wins if w.get("focused")), None)
        if focused is not None:
            return focused
        return next((w for w in wins if w.get("window_type") == "normal"), None) or (wins[0] if wins else None)

    def _set_target(self, window: Dict[str, Any]) -> None:
        self._last_target = {
            "window_id": int(window.get("id") or 0),
            "pid": 0,  # the daemon exposes no pid; 0 keeps Hermes' exact-target follow-up captures on window_id
            "app": str(window.get("app") or ""),
            "title": str(window.get("title") or ""),
            "x": float(window.get("x") or 0),
            "y": float(window.get("y") or 0),
            "width": float(window.get("width") or 0),
            "height": float(window.get("height") or 0),
        }

    def _clear_target(self) -> None:
        self._last_target = None
        self._elements = []
        self._elements_window_id = None

    def _failed_capture(self, mode: str, message: str = "") -> CaptureResult:
        self._clear_target()
        return CaptureResult(mode=mode, width=0, height=0, window_title=message)

    def _element(self, index: Optional[int]) -> Optional[UIElement]:
        if index is None:
            return None
        try:
            idx = int(index)
        except (TypeError, ValueError):
            return None
        for el in self._elements:
            if el.index == idx:
                return el
        return None

    def _run_actions(self, action: str, actions: List[Dict[str, Any]], delivery_mode: Optional[str] = None,
                     stop_on_error: bool = True) -> ActionResult:
        """Send one action batch to the daemon and shape the Hermes ActionResult.

        ``retry=False`` on the RPC: if the connection drops mid-``act`` the batch may already have run, so the
        call fails with ``daemon_unavailable`` instead of risking a double click/keystroke.
        """
        meta: Dict[str, Any] = {"steps": len(actions)}
        if delivery_mode:
            meta["delivery_mode"] = delivery_mode
        try:
            res = self._call("act", {"actions": actions, "stop_on_error": stop_on_error}, timeout=120.0, retry=False)
        except DaemonError as exc:
            return ActionResult(ok=False, action=action, message=str(exc), code=exc.code or "action_failed",
                                delivery_mode=delivery_mode, meta=meta)
        results = (res or {}).get("results") or []
        meta["ms"] = (res or {}).get("ms")
        meta["executed"] = len(results)
        bad = next((r for r in results if not r.get("ok")), None)
        if bad is not None:
            err = bad.get("error") or {}
            return ActionResult(ok=False, action=action, message=f"{bad.get('type')}: {err.get('message')}",
                                code=str(err.get("code") or "action_failed"), delivery_mode=delivery_mode, meta=meta)
        return ActionResult(ok=True, action=action, message=f"{action} delivered ({len(results)} step(s), {meta['ms']} ms)",
                            effect="unverifiable", delivery_mode=delivery_mode, meta=meta)

    def _require_target(self, action: str) -> Optional[ActionResult]:
        if not self._last_target:
            return ActionResult(ok=False, action=action, message=_NO_TARGET_MSG)
        return None

    @staticmethod
    def _modifier_keys(modifiers: Optional[List[str]]) -> List[str]:
        out: List[str] = []
        for m in modifiers or []:
            sym = _MODIFIER_KEYSYMS.get(str(m).strip().lower())
            if sym and sym not in out:
                out.append(sym)
        return out

    def _run_with_modifiers(self, action: str, wid: int, mods: List[str], inner: List[Dict[str, Any]],
                            delivery_mode: Optional[str], fg: bool) -> ActionResult:
        """Run *inner* with modifier keys held around it.

        Modifiers are held with ``key_down``/``key_up``; the ``key_up`` batch always runs in ``finally`` so a
        failed click/drag/scroll can never leave Ctrl/Shift/Alt/Super stuck down. Background actions hold the
        modifiers on the target window (``window_id``); foreground actions hold them desktop-wide (no window_id)
        so they apply to the desktop-wide input the foreground action sends.
        """
        if not mods:
            return self._run_actions(action, inner, delivery_mode)
        windowed = {} if fg else {"window_id": wid}
        downs = [{"type": "key_down", "key": m, **windowed} for m in mods]
        ups = [{"type": "key_up", "key": m, **windowed} for m in reversed(mods)]
        try:
            return self._run_actions(action, downs + inner, delivery_mode)
        finally:
            try:
                self._run_actions(action, ups, delivery_mode)  # best-effort release; its result is not reported
            except Exception:  # pragma: no cover - never mask the action's own result
                logger.debug("computer_use: modifier release failed", exc_info=True)

    # ------------------------------------------------------------ capture
    def capture(self, mode: str = "som", app: Optional[str] = None, pid: Optional[int] = None,
                window_id: Optional[int] = None) -> CaptureResult:
        if mode not in ("som", "vision", "ax"):
            mode = "som"
        mock_note = " (daemon backend is 'mock' — a virtual desktop; actions do not touch the real screen)" if self._backend_id == "mock" else ""
        app_l = (app or "").strip().lower()
        if window_id is None and app_l in _FULL_SCREEN_APPS:
            self._clear_target()
            self._last_app = "screen"
            try:
                shot = self._call("screenshot", {"inline": True}, timeout=60.0) or {}
            except DaemonError as exc:
                return self._failed_capture(mode, f"<screenshot failed: {exc}>")
            b64 = shot.get("data_b64") or None
            return CaptureResult(mode="vision", width=int(shot.get("width") or 0), height=int(shot.get("height") or 0),
                                 png_b64=b64, app="screen", window_title="Full screen (desktop)",
                                 png_bytes_len=len(b64) * 3 // 4 if b64 else 0, image_mime_type=shot.get("mime"),
                                 note=_FULL_SCREEN_NOTE + mock_note)
        try:
            win = self._pick_window(app=app, window_id=window_id)
        except DaemonError as exc:
            return self._failed_capture(mode, f"<{exc}>")
        if win is None:
            return self._failed_capture(
                mode, f"<no on-screen window matched app={app!r}; call list_apps / list_windows to see available apps>")
        wid = int(win.get("id") or 0)
        elements: List[UIElement] = []
        shot: Dict[str, Any] = {}
        if mode == "vision":
            # Plain pixels: the `screenshot` RPC skips the AT-SPI walk (~121 ms vs ~165 ms for window.state+shot).
            try:
                shot = self._call("screenshot", {"window_id": wid, "inline": True}, timeout=60.0) or {}
            except DaemonError as exc:
                return self._failed_capture(mode, f"<screenshot failed: {exc}>")
        else:
            include_shot = mode == "som"
            try:
                st = self._call("window.state", {"window_id": wid, "include_screenshot": include_shot, "inline": True}, timeout=180.0) or {}
            except DaemonError as exc:
                return self._failed_capture(mode, f"<window.state failed: {exc}>")
            win = st.get("window") or win
            shots = st.get("screenshots") or []
            shot = shots[0] if shots and isinstance(shots[0], dict) else {}
            ax_text = ((st.get("ax") or {}).get("text") or "")
            elements = parse_ax_elements(ax_text, win)
        b64 = shot.get("data_b64") or None
        mime = shot.get("mime") or None
        self._set_target(win)
        # Keep the caller's app name when one was given: Hermes' input-target guard compares later `app=`
        # arguments against this value, so capture(app="X") → click(app="X") must match even when the window's
        # own app string differs (aliases like an apps.list id or a title match).
        self._last_app = str(app) if app else str(win.get("app") or "")
        self._elements = elements
        self._elements_window_id = wid if elements else None
        width = int(win.get("width") or shot.get("width") or 0)
        height = int(win.get("height") or shot.get("height") or 0)
        note = ""
        if mode != "vision" and not elements:
            note = ("no interactable accessibility elements were exposed by this window (its AT-SPI tree is empty); "
                    "act with coordinate= (pixel coordinates from a screenshot/vision capture), or click by element "
                    "after a capture that returns elements")
        return CaptureResult(mode=mode, width=width, height=height, png_b64=b64, elements=elements,
                             app=str(win.get("app") or ""), window_title=str(win.get("title") or ""),
                             png_bytes_len=len(b64) * 3 // 4 if b64 else 0, image_mime_type=mime,
                             ax_max_elements=0, note=note + mock_note)

    # ------------------------------------------------------------ input
    def click(self, *, element: Optional[int] = None, x: Optional[int] = None, y: Optional[int] = None,
              button: str = "left", click_count: int = 1, modifiers: Optional[List[str]] = None,
              delivery_mode: Optional[str] = None, bring_to_front: bool = False) -> ActionResult:
        refusal = self._require_target("click")
        if refusal is not None:
            return refusal
        t = self._last_target or {}
        wid = int(t["window_id"])
        fg = delivery_mode == "foreground"
        button = (button or "left").lower()
        if button not in ("left", "right", "middle"):
            return ActionResult(ok=False, action="click", message=f"unknown button {button!r} — expected left, right, middle.")
        if element is not None:
            el = self._element(element)
            if el is None:
                return ActionResult(ok=False, action="click", message=f"element #{element} is not in the last capture; re-capture.")
            if not el.element_token:
                return ActionResult(ok=False, action="click", message=f"element #{element} has no accessibility id to click; use coordinate=.")
            if self._elements_window_id not in (None, wid):
                return ActionResult(ok=False, action="click", message=f"element #{element} came from another window's capture; re-capture this window.")
            inner = [{"type": "click", "window_id": wid, "element_id": el.element_token, "button": button,
                      "count": _int_or(click_count, 1, 1, 5)}]
        elif x is not None and y is not None:
            if fg:
                inner = [{"type": "click", "x": float(t.get("x", 0)) + float(x), "y": float(t.get("y", 0)) + float(y),
                          "button": button, "count": _int_or(click_count, 1, 1, 5)}]
            else:
                inner = [{"type": "click", "window_id": wid, "x": float(x), "y": float(y), "button": button,
                          "count": _int_or(click_count, 1, 1, 5)}]
        else:
            return ActionResult(ok=False, action="click", message="click requires element= or coordinate=.")
        return self._do_input("click", wid, fg, inner, modifiers, delivery_mode)

    def _do_input(self, action: str, wid: int, fg: bool, inner: List[Dict[str, Any]],
                  modifiers: Optional[List[str]], delivery_mode: Optional[str]) -> ActionResult:
        """Foreground mode activates the target first; then the action runs with any modifiers held around it."""
        if fg:
            pre = self._run_actions(action, [{"type": "activate_window", "window_id": wid}], delivery_mode)
            if not pre.ok:
                return pre
        return self._run_with_modifiers(action, wid, self._modifier_keys(modifiers), inner, delivery_mode, fg)

    def drag(self, *, from_element: Optional[int] = None, to_element: Optional[int] = None,
             from_xy: Optional[tuple] = None, to_xy: Optional[tuple] = None, button: str = "left",
             modifiers: Optional[List[str]] = None, delivery_mode: Optional[str] = None,
             bring_to_front: bool = False) -> ActionResult:
        refusal = self._require_target("drag")
        if refusal is not None:
            return refusal
        t = self._last_target or {}
        wid = int(t["window_id"])
        fg = delivery_mode == "foreground"
        if (from_xy is None or to_xy is None) and (from_element is not None or to_element is not None):
            fe, te = self._element(from_element), self._element(to_element)
            if fe is None or te is None:
                return ActionResult(ok=False, action="drag", message="drag elements are not in the last capture; re-capture.")
            if not (any(fe.bounds) and any(te.bounds)):
                return ActionResult(ok=False, action="drag", code="unsupported_action", delivery_mode=delivery_mode,
                                    message="drag by element needs element bounds; this backend exposes no element geometry — "
                                            "use from_coordinate/to_coordinate.")
            from_xy = (fe.bounds[0] + fe.bounds[2] // 2, fe.bounds[1] + fe.bounds[3] // 2)
            to_xy = (te.bounds[0] + te.bounds[2] // 2, te.bounds[1] + te.bounds[3] // 2)
        if from_xy is None or to_xy is None:
            return ActionResult(ok=False, action="drag", message="drag requires from_coordinate/to_coordinate or from_element/to_element.")
        if fg:
            path = [{"x": float(t.get("x", 0)) + float(from_xy[0]), "y": float(t.get("y", 0)) + float(from_xy[1])},
                    {"x": float(t.get("x", 0)) + float(to_xy[0]), "y": float(t.get("y", 0)) + float(to_xy[1])}]
            inner = [{"type": "drag", "path": path}]
        else:
            path = [{"x": float(from_xy[0]), "y": float(from_xy[1])}, {"x": float(to_xy[0]), "y": float(to_xy[1])}]
            inner = [{"type": "drag", "window_id": wid, "path": path}]
        return self._do_input("drag", wid, fg, inner, modifiers, delivery_mode)

    def scroll(self, *, direction: str, amount: int = 3, element: Optional[int] = None,
               x: Optional[int] = None, y: Optional[int] = None, modifiers: Optional[List[str]] = None,
               delivery_mode: Optional[str] = None, bring_to_front: bool = False) -> ActionResult:
        refusal = self._require_target("scroll")
        if refusal is not None:
            return refusal
        t = self._last_target or {}
        wid = int(t["window_id"])
        fg = delivery_mode == "foreground"
        direction = (direction or "down").lower()
        if direction not in ("up", "down", "left", "right"):
            return ActionResult(ok=False, action="scroll", message=f"unknown scroll direction {direction!r} — use up|down|left|right.")
        try:
            ticks = max(1, int(amount))
        except (TypeError, ValueError):
            ticks = 3
        pixels = ticks * _SCROLL_PIXELS_PER_TICK
        act: Dict[str, Any] = {"type": "scroll", "direction": direction, "pixels": pixels}
        if element is not None:
            el = self._element(element)
            if el is None or not el.element_token:
                return ActionResult(ok=False, action="scroll", message=f"element #{element} is not in the last capture; re-capture.")
            act["element_id"] = el.element_token
            if not fg or (x is None and y is None):
                act["window_id"] = wid
        elif x is not None or y is not None:
            if fg:
                if x is not None:
                    act["x"] = float(t.get("x", 0)) + float(x)
                if y is not None:
                    act["y"] = float(t.get("y", 0)) + float(y)
            else:
                act["window_id"] = wid
                if x is not None:
                    act["x"] = float(x)
                if y is not None:
                    act["y"] = float(y)
        elif not fg:
            act["window_id"] = wid
        return self._do_input("scroll", wid, fg, [act], modifiers, delivery_mode)

    def type_text(self, text: str, *, delivery_mode: Optional[str] = None,
                  bring_to_front: bool = False) -> ActionResult:
        refusal = self._require_target("type")
        if refusal is not None:
            return refusal
        t = self._last_target or {}
        wid = int(t["window_id"])
        fg = delivery_mode == "foreground"
        act: Dict[str, Any] = {"type": "type_text", "text": "" if text is None else str(text)}
        if not fg:
            act["window_id"] = wid
        return self._do_input("type", wid, fg, [act], None, delivery_mode)

    def key(self, keys: str, *, delivery_mode: Optional[str] = None, bring_to_front: bool = False) -> ActionResult:
        refusal = self._require_target("key")
        if refusal is not None:
            return refusal
        t = self._last_target or {}
        wid = int(t["window_id"])
        chord = _to_chord(keys)
        if chord is None:
            return ActionResult(ok=False, action="key", message=f"cannot map key combo {keys!r} to a keysym chord.")
        fg = delivery_mode == "foreground"
        act: Dict[str, Any] = {"type": "press_key", "key": chord}
        if not fg:
            act["window_id"] = wid
        return self._do_input("key", wid, fg, [act], None, delivery_mode)

    def set_value(self, value: str, element: Optional[int] = None) -> ActionResult:
        refusal = self._require_target("set_value")
        if refusal is not None:
            return refusal
        if element is None:
            return ActionResult(ok=False, action="set_value", code="unsupported_action",
                                message="set_value needs an element index (this backend has no value setter without one).")
        el = self._element(element)
        if el is None:
            return ActionResult(ok=False, action="set_value", message=f"element #{element} is not in the last capture; re-capture.")
        if el.role not in _EDITABLE_ROLES:
            return ActionResult(ok=False, action="set_value", code="unsupported_action",
                                message=f"set_value is only supported for editable text elements (element #{element} is {el.role!r}).")
        if not el.element_token:
            return ActionResult(ok=False, action="set_value", code="unsupported_action",
                                message=f"element #{element} has no accessibility id to set a value on.")
        t = self._last_target or {}
        wid = int(t["window_id"])
        act = {"type": "type_text", "window_id": wid, "element_id": el.element_token, "text": str(value)}
        return self._run_actions("set_value", [act])

    # ------------------------------------------------------------ discovery / focus
    def list_windows(self) -> List[Dict[str, Any]]:
        try:
            wins = self._windows()
        except DaemonError as exc:
            logger.debug("computer_use list_windows failed: %s", exc)
            return []
        return [
            {
                "window_id": w.get("id"),
                "app_name": w.get("app") or "",
                "title": w.get("title") or "",
                "x": w.get("x"),
                "y": w.get("y"),
                "width": w.get("width"),
                "height": w.get("height"),
                "focused": bool(w.get("focused")),
                "modal": bool(w.get("modal")),
                "window_type": w.get("window_type") or "normal",
                "pid": None,  # the computer-use daemon exposes no pid for windows
                "off_screen": False,
            }
            for w in wins
        ]

    def list_apps(self) -> List[Dict[str, Any]]:
        apps: Dict[str, Dict[str, Any]] = {}
        for w in self.list_windows():
            app = w["app_name"] or "?"
            entry = apps.setdefault(app, {"name": app, "app_name": app, "bundle_id": app, "pid": 0,
                                          "windows": 0, "window_ids": [], "titles": []})
            entry["windows"] += 1
            entry["window_ids"].append(w["window_id"])
            if w["title"]:
                entry["titles"].append(w["title"][:80])
        return list(apps.values())

    def focus_app(self, app: str, raise_window: bool = False) -> ActionResult:
        try:
            win = self._pick_window(app=app)
        except DaemonError as exc:
            return ActionResult(ok=False, action="focus_app", message=str(exc), code=exc.code or "action_failed")
        if win is None:
            self._clear_target()
            return ActionResult(ok=False, action="focus_app", message=f"No on-screen window found for app '{app}'.")
        self._set_target(win)
        self._last_app = str(app)  # caller's name: capture(app="X") → click(app="X") must match the guard
        if not raise_window:
            return ActionResult(ok=True, action="focus_app",
                                message=f"Targeted {win.get('app')!r} (window {win.get('id')}) without raising it.")
        res = self._run_actions("focus_app", [{"type": "activate_window", "window_id": int(win.get("id") or 0)}])
        res.action = "focus_app"
        return res


# --------------------------------------------------------------------------- doctor


def run_doctor() -> int:
    """``hermes computer-use doctor`` for this provider: print findings, return an exit code."""
    ok = True
    project = project_dir()
    main = project / "src" / "daemon" / "main.js"
    print(f"computer-use provider: project {project}")
    if not main.is_file():
        print(f"  ✗ daemon entry missing: {main} (set {_ENV_PROJECT_DIR})")
        ok = False
    else:
        print(f"  ✓ daemon entry {main}")
    node = node_bin()
    if node:
        try:
            ver = subprocess.run([node, "--version"], capture_output=True, text=True, timeout=5).stdout.strip()
        except Exception as exc:  # pragma: no cover - defensive
            ver = f"<{exc}>"
        print(f"  ✓ node {node} ({ver})")
    else:
        print("  ✗ node not found on PATH")
        ok = False
    helper = project / "helpers" / "linux" / "computer-use-helper-linux"
    if helper.is_file():
        print(f"  ✓ Linux helper {helper} (spawned with CUS_LINUX_WINDOW_CURSOR=disabled — no fake cursor)")
    else:
        print(f"  • Linux helper not at {helper} (only needed on Linux/X11)")
    print(f"  • daemon socket {socket_path()}")
    if not os.environ.get("DISPLAY") and sys.platform == "linux":
        print("  ✗ DISPLAY is not set (the X11 helper needs an X session)")
        ok = False
    client = DaemonClient()
    try:
        client.connect(timeout=5.0)
        h = client.hello()
        b = h.get("backend") or {}
        print(f"  ✓ daemon running: pid {h.get('pid')} backend {b.get('id')} native={b.get('native')}")
        print(f"  ✓ no-overlay: nothing drawn on the desktop (no annotation layer, no virtual cursor)")
    except DaemonError as exc:
        print(f"  • daemon not running ({exc}); it is started on demand")
    finally:
        client.close()
    print("computer-use: " + ("ok" if ok else "problems found"))
    return 0 if ok else 1
