/**
 * MockBackend — a deterministic, dependency-free virtual desktop that speaks
 * the full Computer Use backend interface. Used by the test-suite, by `computer-use
 * demo`, and as a reference implementation for new platform backends.
 *
 * It renders real lossless-WebP screenshots (via src/shared/webp.js), exposes a small
 * accessibility tree per window, and mutates state in response to actions.
 */
import { Backend } from "./base.js";
import { encodeWebp } from "../../shared/webp.js";
import { condenseAxTree } from "../../shared/ax.js";
import { ErrorCode, ComputerUseError } from "../../shared/errors.js";

const DESKTOP = { width: 1440, height: 900 };

export class MockBackend extends Backend {
  constructor(opts = {}) {
    super(opts);
    this.id = "mock";
    this.native = false;
    this.axMaxNodes = opts.axMaxNodes ?? 800;
    this.axMaxChars = opts.axMaxChars ?? 24000;
    this.seq = 0;
    this.state = {
      version: 0,
      search: "",
      reply: "",
      docText: "Draft: Q4 revenue grew 18% quarter over quarter; churn is flat.",
      focusedField: "search",
      lastAction: null,
      launched: null,
      clicks: 0,
    };
    this.windows = [
      { id: 1003, app: "computer-use-demo", title: "Desktop", x: 0, y: 0, width: DESKTOP.width, height: DESKTOP.height, focused: false, modal: false, window_type: "desktop" },
      { id: 1001, app: "computer-use-demo", title: "Quarterly Report — Docs", x: 60, y: 48, width: 760, height: 580, focused: true, modal: false, window_type: "normal" },
      { id: 1002, app: "computer-use-demo", title: "Inbox (3) — Mail", x: 860, y: 90, width: 520, height: 460, focused: false, modal: false, window_type: "normal" },
    ];
    // Rendered-image memo: the fake desktop is a pure function of the window
    // geometry/flags and state.version (which every act() bumps via beep()), so
    // repeated captures with no change in between are served without re-encoding.
    this.shotMemo = new Map();
    this.apps = [
      { id: "computer-use-docs", name: "Computer Use Docs" },
      { id: "computer-use-mail", name: "Computer Use Mail" },
      { id: "computer-use-terminal", name: "Terminal" },
    ];
  }

  async init() {}

  beep() {
    this.state.version++;
  }

  async listWindows() {
    return this.windows.map((w) => ({ ...w }));
  }

  /** Window record for the policy gate (mirrors HelperBackend.cachedWindow). */
  cachedWindow(windowId) {
    return this.windows.find((w) => w.id === windowId) ?? null;
  }

  async getWindow(id) {
    return this.windows.find((w) => w.id === id) ?? null;
  }

  requireWindow(id) {
    const w = this.windows.find((x) => x.id === id);
    if (!w) throw new ComputerUseError(`window ${id} not found`, { code: ErrorCode.WINDOW_NOT_FOUND, data: { window_id: id } });
    return w;
  }

  findFocusedWindow() {
    return this.windows.find((w) => w.focused) ?? this.windows.find((w) => w.window_type === "normal") ?? this.windows[0];
  }

  /** Build the mock accessibility tree for a window. */
  buildTree(win) {
    const s = this.state;
    const tag = `m:${win.id}`;
    if (win.id === 1001) {
      return {
        id: `${tag}:root`,
        role: "frame",
        name: win.title,
        states: ["enabled", "visible", "focused"],
        children: [
          { id: `${tag}:menubar`, role: "menubar", name: "Main menu", children: [
            { id: `${tag}:menu-file`, role: "menuitem", name: "File", actions: ["click"] },
            { id: `${tag}:menu-edit`, role: "menuitem", name: "Edit", actions: ["click"] },
            { id: `${tag}:menu-view`, role: "menuitem", name: "View", actions: ["click"] },
          ] },
          { id: `${tag}:heading`, role: "heading", name: "Quarterly Report" },
          { id: `${tag}:doc-text`, role: "paragraph", name: s.docText, states: ["visible"] },
          { id: `${tag}:search`, role: "textfield", name: "Search", value: s.search, states: ["editable", "focusable", "sensitive"], actions: ["click", "setValue"] },
          { id: `${tag}:share`, role: "button", name: "Share", states: ["enabled", "sensitive"], actions: ["click"] },
          { id: `${tag}:export`, role: "button", name: "Export PDF", states: ["enabled", "sensitive"], actions: ["click"] },
          { id: `${tag}:sections`, role: "list", name: "Sections", children: [
            { id: `${tag}:sec-1`, role: "listitem", name: "Summary", states: ["selectable"] },
            { id: `${tag}:sec-2`, role: "listitem", name: "Revenue", states: ["selectable"] },
            { id: `${tag}:sec-3`, role: "listitem", name: "Risks", states: ["selectable"] },
          ] },
          { id: `${tag}:track`, role: "checkbox", name: "Track changes", states: ["checkable", "checked"], actions: ["click"] },
        ],
      };
    }
    if (win.id === 1002) {
      return {
        id: `${tag}:root`,
        role: "frame",
        name: win.title,
        states: ["enabled", "visible"],
        children: [
          { id: `${tag}:heading`, role: "heading", name: "Inbox" },
          { id: `${tag}:messages`, role: "list", name: "Messages", children: [
            { id: `${tag}:msg-1`, role: "listitem", name: "Ana — Q4 numbers", states: ["selected"], actions: ["click"] },
            { id: `${tag}:msg-2`, role: "listitem", name: "Ops — Deployment notice", actions: ["click"] },
            { id: `${tag}:msg-3`, role: "listitem", name: "Finance — Invoice #20481", actions: ["click"] },
          ] },
          { id: `${tag}:reply`, role: "textfield", name: "Reply", value: s.reply, states: ["editable", "focusable"], actions: ["click", "setValue"] },
          { id: `${tag}:send`, role: "button", name: "Send", states: ["enabled"], actions: ["click"] },
          { id: `${tag}:archive`, role: "button", name: "Archive", states: ["enabled"], actions: ["click"] },
        ],
      };
    }
    return {
      id: `${tag}:root`,
      role: "frame",
      name: win.title,
      states: ["visible"],
      children: [
        { id: `${tag}:note`, role: "paragraph", name: `Computer Use mock desktop ${DESKTOP.width}×${DESKTOP.height}. Status: ${s.lastAction ?? "idle"}` },
      ],
    };
  }

  async getWindowState({ window_id, include_screenshot = true, query, follow_focused_modal = false } = {}) {
    const win = window_id === undefined || window_id === null ? this.findFocusedWindow() : this.requireWindow(window_id);
    if (!win) throw new ComputerUseError("no windows on the desktop", { code: ErrorCode.WINDOW_NOT_FOUND });
    const tree = this.buildTree(win);
    const ax = condenseAxTree(tree, { maxNodes: this.axMaxNodes, maxChars: this.axMaxChars, query });
    const shots = include_screenshot && win.window_type !== "desktop" ? [this.renderWindow(win)] : [];
    return {
      window: { ...win },
      ax: { text: ax.text, nodes: ax.nodes, total: ax.total, truncated: ax.truncated, hash: ax.hash },
      ax_tree_source: "mock",
      ax_tree: tree,
      screenshots: shots,
    };
  }

  async getScreenshot({ window_id } = {}) {
    if (window_id !== undefined && window_id !== null) {
      return this.renderWindow(this.requireWindow(window_id));
    }
    return this.renderDesktop();
  }

  async listApps() {
    return this.apps.map((a) => ({
      id: a.id,
      name: a.name,
      windows: this.windows.filter((w) => w.window_type === "normal" && (a.id === "computer-use-docs" ? w.id === 1001 : a.id === "computer-use-mail" ? w.id === 1002 : false)),
    }));
  }

  async launchApp(app) {
    if (!app) throw new ComputerUseError("launch_app: app is required", { code: ErrorCode.INVALID_PARAMS });
    this.state.launched = String(app);
    this.state.lastAction = `launch_app(${app})`;
    this.beep();
    return {};
  }

  async act(action) {
    const s = this.state;
    switch (action.type) {
      case "click": {
        s.clicks++;
        s.lastAction = `click(${action.element_id ?? `${action.x},${action.y}`})`;
        if (action.element_id) {
          if (action.element_id.endsWith(":reply")) s.focusedField = "reply";
          else if (action.element_id.endsWith(":search")) s.focusedField = "search";
          if (action.element_id.endsWith(":share")) s.docText = "Shared! " + s.docText;
        }
        break;
      }
      case "type_text":
      case "type_characters": {
        const key = action.element_id?.endsWith(":reply") || s.focusedField === "reply" ? "reply" : "search";
        s[key] = (s[key] + action.text).slice(-2000);
        s.lastAction = `type_text(${action.text.slice(0, 24)})`;
        break;
      }
      case "press_key": {
        s.lastAction = `press_key(${action.key})`;
        if (/backspace/i.test(action.key)) {
          const k = s.focusedField === "reply" ? "reply" : "search";
          s[k] = s[k].slice(0, -1);
        }
        break;
      }
      case "key_down":
      case "key_up":
        s.lastAction = `${action.type}(${action.key})`;
        break;
      case "move":
      case "move_relative":
      case "drag":
      case "scroll":
        s.lastAction = `${action.type}()`;
        break;
      case "activate_window": {
        this.requireWindow(action.window_id);
        for (const w of this.windows) w.focused = w.id === action.window_id;
        s.lastAction = `activate_window(${action.window_id})`;
        break;
      }
      case "launch_app":
        return this.launchApp(action.app);
      case "clipboard_read":
        return { handle: `clip-${this.seq++}` };
      case "clipboard_write":
      case "clipboard_release":
        s.lastAction = `${action.type}()`;
        break;
      case "perform_secondary_action":
        s.lastAction = `perform_secondary_action(${action.action})`;
        break;
      default:
        throw new ComputerUseError(`mock backend does not support action "${action.type}"`, { code: ErrorCode.UNSUPPORTED });
    }
    this.beep();
    return {};
  }

  // ---------------------------------------------------------------- rendering
  /** Draw a small deterministic "window" bitmap (returns {bytes,mime,width,height}). */
  renderWindow(win) {
    const W = Math.max(64, Math.min(2000, Math.round(win.width) || 640));
    const H = Math.max(64, Math.min(2000, Math.round(win.height) || 420));
    // Inputs the renderer reads: id, title (seed), size (W×H), state.version (seed).
    return this.memoShot(`w:${win.id}:${win.title}:${W}x${H}:v${this.state.version}`, () => this.paintWindow(win, W, H));
  }

  paintWindow(win, W, H) {
    const img = makeCanvas(W, H);
    img.vgradient(0, 0, W, H, [18, 20, 27], [28, 31, 41]);
    img.rect(0, 0, W, 36, [33, 37, 48]);
    for (let i = 0; i < 3; i++) img.circle(18 + i * 20, 18, 6, i === 0 ? [255, 95, 86] : i === 1 ? [255, 189, 46] : [39, 201, 63]);
    const seed = hashStr(win.title + this.state.version);
    // fake text lines
    let y = 64;
    let i = 0;
    while (y < H - 70 && i < 26) {
      const w = Math.max(120, Math.floor(W * (0.35 + ((seed >> (i % 24)) & 7) * 0.07)));
      img.rect(40, y, Math.min(w, W - 80), 10, [92, 100, 122]);
      y += 24;
      i++;
    }
    // accent pill + search box
    img.rect(W - 150, 50, 110, 30, [25, 195, 125]);
    img.rect(40, H - 56, Math.min(360, W - 80), 30, [44, 50, 66]);
    img.rect(40, H - 56, Math.min(360, W - 80), 30, [70, 80, 104]); // border-ish overlay
    img.rect(42, H - 54, Math.min(356, W - 84), 26, [24, 27, 36]);
    return this.imageResult(img, W, H);
  }

  renderDesktop() {
    // Inputs the renderer reads: every window's geometry + focus + title, and state.version.
    const sig = this.windows.map((w) => `${w.id}:${w.title}:${w.x},${w.y},${w.width},${w.height},${w.focused ? 1 : 0}`).join("|");
    return this.memoShot(`d:v${this.state.version}:${sig}`, () => this.paintDesktop());
  }

  paintDesktop() {
    const W = DESKTOP.width;
    const H = DESKTOP.height;
    const img = makeCanvas(W, H);
    img.vgradient(0, 0, W, H, [12, 14, 20], [26, 30, 42]);
    for (const w of this.windows) {
      if (w.window_type === "desktop") continue;
      img.rect(w.x - 1, w.y - 1, w.width + 2, w.height + 2, [64, 74, 96]);
      img.rect(w.x, w.y, w.width, w.height, [22, 25, 33]);
      img.rect(w.x, w.y, w.width, 34, [38, 43, 56]);
      for (let i = 0; i < 3; i++) img.circle(w.x + 16 + i * 18, w.y + 17, 5, [70, 80, 98]);
      const seed = hashStr(w.title + this.state.version);
      let y = w.y + 58;
      let i = 0;
      while (y < w.y + w.height - 30 && i < 18) {
        const lw = Math.floor(w.width * (0.35 + ((seed >> (i % 20)) & 7) * 0.06));
        img.rect(w.x + 28, y, Math.min(lw, w.width - 56), 9, [80, 88, 110]);
        y += 22;
        i++;
      }
      if (w.focused) img.rect(w.x - 1, w.y - 1, w.width + 2, 3, [25, 195, 125]);
    }
    return this.imageResult(img, W, H);
  }

  /** Return the memoised shot for `key`, painting it on a miss (small LRU, 8 entries). */
  memoShot(key, make) {
    const m = this.shotMemo;
    const hit = m.get(key);
    if (hit) return hit;
    const shot = make();
    m.set(key, shot);
    if (m.size > 8) m.delete(m.keys().next().value);
    return shot;
  }

  /** Native lossless WebP (VP8L) — ~5x smaller than PNG on the mock desktop. */
  imageResult(img, W, H) {
    const bytes = encodeWebp(W, H, img.buf);
    return { bytes, mime: "image/webp", width: W, height: H };
  }

  async close() {}
}

function hashStr(s) {
  let h = 2166136261;
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return h >>> 0;
}

/** Minimal RGB canvas: a flat buffer with a few primitives. */
function makeCanvas(W, H) {
  const buf = Buffer.alloc(W * H * 3);
  const px = (x, y) => (y * W + x) * 3;
  const pat = Buffer.alloc(3); // reusable fill pattern (one pixel)
  const fillRow = (y, xs, xe, c) => {
    pat[0] = c[0];
    pat[1] = c[1];
    pat[2] = c[2];
    const start = (y * W + xs) * 3;
    buf.fill(pat, start, start + (xe - xs) * 3);
  };
  const img = {
    buf, // flat RGB buffer — encodeWebp() takes this directly
    rect(x0, y0, w, h, c) {
      const xs = Math.max(0, Math.round(x0));
      const xe = Math.min(W, Math.round(x0 + w));
      const ys = Math.max(0, Math.round(y0));
      const ye = Math.min(H, Math.round(y0 + h));
      if (xe <= xs) return;
      // One template row for the whole rect, then a memcpy per row — a
      // per-pixel fill loop (or a 3-byte Buffer.fill pattern) is ~5x slower.
      const rowLen = (xe - xs) * 3;
      const row = Buffer.allocUnsafe(rowLen);
      for (let i = 0; i < rowLen; i += 3) {
        row[i] = c[0];
        row[i + 1] = c[1];
        row[i + 2] = c[2];
      }
      for (let y = ys; y < ye; y++) row.copy(buf, (y * W + xs) * 3);
    },
    circle(cx, cy, r, c) {
      for (let y = Math.round(cy - r); y <= cy + r; y++) {
        for (let x = Math.round(cx - r); x <= cx + r; x++) {
          if (x < 0 || y < 0 || x >= W || y >= H) continue;
          const dx = x - cx;
          const dy = y - cy;
          if (dx * dx + dy * dy <= r * r) {
            const i = px(x, y);
            buf[i] = c[0];
            buf[i + 1] = c[1];
            buf[i + 2] = c[2];
          }
        }
      }
    },
    vgradient(x0, y0, w, h, cTop, cBottom) {
      const xs = Math.max(0, x0);
      const xe = Math.min(W, x0 + w);
      const ys = Math.max(0, y0);
      const ye = Math.min(H, y0 + h);
      if (xe <= xs) return;
      const span = Math.max(1, h - 1);
      for (let y = ys; y < ye; y++) {
        const t = (y - y0) / span;
        fillRow(y, xs, xe, [
          Math.round(cTop[0] + (cBottom[0] - cTop[0]) * t),
          Math.round(cTop[1] + (cBottom[1] - cTop[1]) * t),
          Math.round(cTop[2] + (cBottom[2] - cTop[2]) * t),
        ]);
      }
    },
    pixel(x, y) {
      const i = px(x, y);
      return [buf[i], buf[i + 1], buf[i + 2]];
    },
  };
  return img;
}
