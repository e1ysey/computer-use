#!/usr/bin/env python3
"""
Computer Use Python client — stdlib only (no dependencies).

Talks JSON-RPC 2.0 over the daemon's socket (unix socket on POSIX, per-user
named pipe on Windows). Usable as a library or as a tiny CLI:

    from computer_use_client import ComputerUseClient
    with ComputerUseClient() as sf:
        wins = sf.list_windows()
        state = sf.window_state(wins["windows"][0]["id"])
        print(state["ax"]["text"])
        sf.act([{"type": "click", "x": 100, "y": 80}])

    python3 computer_use_client.py status
    python3 computer_use_client.py windows
    python3 computer_use_client.py state 1001 --query Search
    python3 computer_use_client.py act '[{"type":"press_key","key":"Return"}]'
    python3 computer_use_client.py click 40 60

The daemon must be running (`computer-use` CLI auto-starts it, or run
`node src/daemon/main.js`).
"""
from __future__ import annotations

import argparse
import json
import os
import socket
import sys
import tempfile
import threading
import time


class ComputerUseError(RuntimeError):
    """Raised for transport failures and JSON-RPC error responses."""

    def __init__(self, message, code=None, rpc_code=None, data=None):
        super().__init__(message)
        self.code = code
        self.rpc_code = rpc_code
        self.data = data


def _uid() -> int:
    return os.getuid() if hasattr(os, "getuid") else 0


def runtime_dir() -> str:
    if os.environ.get("COMPUTER_USE_RUNTIME_DIR"):
        return os.environ["COMPUTER_USE_RUNTIME_DIR"]
    xdg = os.environ.get("XDG_RUNTIME_DIR")
    if xdg:
        return os.path.join(xdg, "computer-use")
    return os.path.join(tempfile.gettempdir(), f"computer-use-{_uid()}")


def _fnv1a32(data: bytes) -> int:
    h = 0x811C9DC5
    for b in data:
        h ^= b
        h = (h * 0x01000193) & 0xFFFFFFFF
    return h


def _pipe_name() -> str:
    """Per-user Windows named pipe (must match src/shared/paths.js winPipeName)."""
    user = os.environ.get("USERNAME") or os.environ.get("USER") or "default"
    user = "".join(c if (c.isalnum() or c in "_.-") else "_" for c in user) or "default"
    name = "computer-use-" + user
    rt = os.environ.get("COMPUTER_USE_RUNTIME_DIR")
    if rt:
        norm = rt.rstrip("\\/") or "/"
        name += "-%08x" % _fnv1a32(norm.encode("utf-8"))
    return r"\\.\pipe" + "\\" + name


def default_socket_path() -> str:
    if sys.platform == "win32":
        return _pipe_name()
    return os.path.join(runtime_dir(), "computer-used.sock")


class _PipeTransport:
    """Line-oriented JSON-RPC over a Windows named pipe (stdlib only).

    Uses PeekNamedPipe + os.read on the main thread instead of a blocking
    reader thread: a synchronous pipe handle serializes pending I/O, so a
    background ReadFile would block WriteFile on the same handle.
    """

    def __init__(self, path: str):
        self._f = open(path, "r+b", buffering=0)
        self._fd = self._f.fileno()
        self._buf = bytearray()
        self._handle = None
        try:
            import msvcrt

            self._handle = msvcrt.get_osfhandle(self._fd)
        except Exception:
            self._handle = None

    def sendall(self, data: bytes) -> None:
        view = memoryview(data)
        while view:
            n = os.write(self._fd, view)
            view = view[n:]

    def _available(self) -> int:
        import ctypes
        from ctypes import wintypes

        avail = wintypes.DWORD(0)
        ok = ctypes.windll.kernel32.PeekNamedPipe(
            wintypes.HANDLE(self._handle), None, 0, None, ctypes.byref(avail), None
        )
        if not ok:
            raise ComputerUseError("daemon connection closed", code="daemon_unavailable")
        return int(avail.value)

    def readline(self, timeout: float) -> str:
        deadline = time.monotonic() + timeout
        while b"\n" not in self._buf:
            if self._handle is not None:
                avail = self._available()
                if avail > 0:
                    chunk = os.read(self._fd, min(avail, 65536))
                    if not chunk:
                        raise ComputerUseError("daemon connection closed", code="daemon_unavailable")
                    self._buf += chunk
                    continue
                if time.monotonic() >= deadline:
                    raise ComputerUseError("request timed out", code="timeout")
                time.sleep(0.005)
            else:
                chunk = os.read(self._fd, 65536)
                if not chunk:
                    raise ComputerUseError("daemon connection closed", code="daemon_unavailable")
                self._buf += chunk
        line, _, rest = bytes(self._buf).partition(b"\n")
        self._buf = bytearray(rest)
        return line.decode("utf-8", "replace")

    def close(self) -> None:
        try:
            self._f.close()
        except OSError:
            pass


class ComputerUseClient:
    def __init__(self, socket_path: str | None = None, timeout: float = 120.0):
        self.socket_path = socket_path or default_socket_path()
        self.timeout = timeout
        self._sock: socket.socket | None = None
        self._pipe: _PipeTransport | None = None
        self._buf = b""
        self._id = 0

    # ------------------------------------------------------------ transport
    def connect(self) -> "ComputerUseClient":
        if sys.platform == "win32" or self.socket_path.startswith("\\\\.\\pipe\\"):
            try:
                self._pipe = _PipeTransport(self.socket_path)
            except OSError as exc:
                raise ComputerUseError(f"daemon not reachable at {self.socket_path}", code="daemon_unavailable") from exc
            return self
        s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        s.settimeout(self.timeout)
        try:
            s.connect(self.socket_path)
        except OSError as exc:
            s.close()
            raise ComputerUseError(f"daemon not reachable at {self.socket_path}", code="daemon_unavailable") from exc
        self._sock = s
        return self

    def close(self) -> None:
        if self._pipe is not None:
            try:
                self._pipe.close()
            finally:
                self._pipe = None
        if self._sock is not None:
            try:
                self._sock.close()
            finally:
                self._sock = None
                self._buf = b""

    def __enter__(self) -> "ComputerUseClient":
        return self.connect()

    def __exit__(self, *_exc) -> None:
        self.close()

    def _send(self, data: bytes) -> None:
        if self._pipe is not None:
            self._pipe.sendall(data)
        else:
            assert self._sock is not None
            self._sock.sendall(data)

    def _readline(self, timeout: float | None = None) -> str:
        if self._pipe is not None:
            return self._pipe.readline(self.timeout if timeout is None else timeout)
        assert self._sock is not None
        old_timeout = self._sock.gettimeout()
        if timeout is not None:
            self._sock.settimeout(timeout)
        try:
            while b"\n" not in self._buf:
                try:
                    chunk = self._sock.recv(65536)
                except socket.timeout as exc:
                    raise ComputerUseError("request timed out", code="timeout") from exc
                if not chunk:
                    raise ComputerUseError("daemon connection closed", code="daemon_unavailable")
                self._buf += chunk
            line, self._buf = self._buf.split(b"\n", 1)
            return line.decode("utf-8", "replace")
        finally:
            if timeout is not None and self._sock is not None:
                self._sock.settimeout(old_timeout)

    def call(self, method: str, params: dict | None = None, timeout: float | None = None):
        if self._sock is None and self._pipe is None:
            raise ComputerUseError("not connected", code="daemon_unavailable")
        self._id += 1
        req_id = self._id
        payload = {"jsonrpc": "2.0", "id": req_id, "method": method, "params": params or {}}
        self._send((json.dumps(payload) + "\n").encode("utf-8"))
        while True:
            msg = json.loads(self._readline(timeout))
            if msg.get("method") == "event":
                continue  # server-pushed event; this call is not subscribed to it
            if msg.get("id") != req_id:
                continue
            if "error" in msg:
                err = msg["error"]
                data = err.get("data") or {}
                raise ComputerUseError(
                    err.get("message", "request failed"),
                    code=data.get("code"),
                    rpc_code=err.get("code"),
                    data=data,
                )
            return msg.get("result")

    # ------------------------------------------------------------ typed helpers
    def hello(self):
        return self.call("system.hello")

    def ping(self):
        return self.call("system.ping")

    def list_windows(self):
        return self.call("windows.list")

    def window_state(self, window_id=None, include_screenshot=True, query=None, inline=False):
        params = {"include_screenshot": include_screenshot, "inline": inline}
        if window_id is not None:
            params["window_id"] = int(window_id)
        if query:
            params["query"] = query
        return self.call("window.state", params, timeout=180.0)

    def screenshot(self, window_id=None, inline=False):
        params = {"inline": inline}
        if window_id is not None:
            params["window_id"] = int(window_id)
        return self.call("screenshot", params)

    def page_read(self, window_id=None, max_lines=None):
        """Readable page text (accessibility tree, browser chrome stripped) — no screenshot."""
        params = {}
        if window_id is not None:
            params["window_id"] = int(window_id)
        if max_lines is not None:
            params["max_lines"] = int(max_lines)
        return self.call("page.read", params, timeout=120.0)

    def page_find(self, query, window_id=None, max_matches=None):
        """Find elements by text; returns [{role, name, value, element_id, actions, states}]."""
        params = {"query": query}
        if window_id is not None:
            params["window_id"] = int(window_id)
        if max_matches is not None:
            params["max"] = int(max_matches)
        return self.call("page.find", params, timeout=120.0)

    def flow(self, steps, window_id=None, window=None, stop_on_error=True):
        """Run a recipe (goto/wait/read/extract/click_text/...) inside the daemon."""
        if isinstance(steps, dict):
            steps = [steps]
        params = {"steps": list(steps), "stop_on_error": stop_on_error}
        if window_id is not None:
            params["window_id"] = int(window_id)
        if window is not None:
            params["window"] = {"app": window} if isinstance(window, str) else window
        return self.call("flow.run", params, timeout=300.0)

    def act(self, actions, stop_on_error=True):
        if isinstance(actions, dict):
            actions = [actions]
        return self.call("act", {"actions": list(actions), "stop_on_error": stop_on_error}, timeout=600.0)

    def cancel(self):
        return self.call("input.cancel")

    def set_status(self, state, label=None):
        params = {"state": state}
        if label:
            params["label"] = label
        return self.call("status.set", params)

    def audit_tail(self, n=20):
        return self.call("audit.tail", {"n": n})

    def shutdown(self):
        return self.call("system.shutdown")


# ------------------------------------------------------------------ mini CLI
def main(argv=None) -> int:
    p = argparse.ArgumentParser(prog="computer_use_client.py", description="Computer Use Python client")
    p.add_argument("--socket", default=None)
    p.add_argument("--json", action="store_true", help="raw JSON output")
    sub = p.add_subparsers(dest="cmd", required=True)
    # allow --json after the subcommand too (default=SUPPRESS keeps the top-level value)
    common = argparse.ArgumentParser(add_help=False)
    common.add_argument("--json", action="store_true", default=argparse.SUPPRESS)

    sub.add_parser("status", parents=[common])
    sub.add_parser("windows", parents=[common])
    st = sub.add_parser("state", parents=[common])
    st.add_argument("window_id", nargs="?", type=int)
    st.add_argument("--query")
    st.add_argument("--no-shot", action="store_true")
    ac = sub.add_parser("act", parents=[common])
    ac.add_argument("actions_json", help="JSON array of actions, or - for stdin")
    ck = sub.add_parser("click", parents=[common])
    ck.add_argument("x", type=float)
    ck.add_argument("y", type=float)
    ck.add_argument("--window", type=int)
    sub.add_parser("cancel", parents=[common])

    args = p.parse_args(argv)
    out = lambda *a: print(*a)

    with ComputerUseClient(args.socket) as sf:
        if args.cmd == "status":
            h = sf.hello()
            if args.json:
                out(json.dumps(h, indent=2))
            else:
                out(f"computer-use {h['version']} pid {h['pid']} backend {h['backend']['id']} status {h['session']['status']}")
        elif args.cmd == "windows":
            r = sf.list_windows()
            if args.json:
                out(json.dumps(r, indent=2))
            else:
                for w in r["windows"]:
                    mark = "*" if w.get("focused") else " "
                    out(f"{mark}{w['id']:>8}  {w['app'][:20]:<20} {w['width']}x{w['height']}@{w['x']},{w['y']}  {w['title'][:60]}")
        elif args.cmd == "state":
            r = sf.window_state(args.window_id, include_screenshot=not args.no_shot, query=args.query)
            if args.json:
                out(json.dumps(r, indent=2))
            else:
                for s in r.get("screenshots", []):
                    out(f"screenshot {s['path']} {s.get('width')}x{s.get('height')}")
                out(r["ax"]["text"])
        elif args.cmd == "act":
            text = sys.stdin.read() if args.actions_json == "-" else args.actions_json
            actions = json.loads(text)
            r = sf.act(actions)
            if args.json:
                out(json.dumps(r, indent=2))
            else:
                for res in r["results"]:
                    out(("ok   " if res["ok"] else "FAIL ") + f"[{res['index']}] {res['type']} {res['ms']}ms " + (json.dumps(res.get("error", "")) if not res["ok"] else ""))
            return 0 if r["ok"] else 1
        elif args.cmd == "click":
            action = {"type": "click", "x": args.x, "y": args.y}
            if args.window is not None:
                action["window_id"] = args.window
            r = sf.act([action])
            out(json.dumps(r) if args.json else ("ok" if r["ok"] else "failed"))
            return 0 if r["ok"] else 1
        elif args.cmd == "cancel":
            out(json.dumps(sf.cancel()))
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except ComputerUseError as exc:
        sys.stderr.write(f"error: {exc}" + (f" [{exc.code}]" if exc.code else "") + "\n")
        sys.exit(1)
