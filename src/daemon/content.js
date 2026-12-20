/**
 * Reader-mode content extraction from a window's raw accessibility tree, plus
 * text-addressable element lookup (no screenshots, no coordinates).
 *
 * Powers the `page.read` / `page.find` RPCs and the `flow.run` runner:
 * an agent can ask "what does this page say?" and get plain text back
 * instead of a screenshot it has to look at.
 *
 * `contentText()` starts at the web-content document node (role
 * "document web" / "document"), so browser chrome (tabs, toolbars, window
 * buttons) never pollutes the reading view. If there is no document node
 * (mock backend, native apps) the whole window tree is read.
 */
import { oneLine } from "../shared/util.js";

const CONTENT_ROOT_ROLES = new Set(["document web", "document", "document frame", "web document"]);
const CONTAINER_ROLES = new Set([
  "frame", "panel", "section", "group", "list", "list box", "tree", "table", "grid", "row", "row group",
  "document web", "document", "document frame", "web document", "article", "landmark", "region",
  "navigation", "banner", "contentinfo", "complementary", "main", "form", "dialog", "filler", "viewport",
  "scroll pane", "split pane", "tab list", "page tab list", "menu bar", "menubar", "menu", "tool bar",
  "toolbar", "status bar", "separator", "page tab", "tab", "heading", "application", "alert", "window",
  "root pane", "scroll bar", "column header", "row header",
]);
const TEXTY_ROLES = new Set(["static", "text", "label", "paragraph", "description", "listitem", "list item", "cell", "table cell", "caption", "content"]);
export const CLICKABLE_ROLES = new Set([
  "link", "push button", "button", "toggle button", "menu item", "menuitem", "check box", "checkbox", "radio button",
  "radiobutton", "list item", "listitem", "tab", "page tab", "tree item", "combo box", "check menu item", "radio menu item",
  // Raw UIA spellings (Windows helpers that do not normalise ControlType names)
  "hyperlink", "tabitem", "combobox", "treeitem",
]);

function str(v) {
  if (v === undefined || v === null) return "";
  return typeof v === "string" ? v : String(v);
}

function roleOf(n) {
  return str(n && n.role).toLowerCase().replace(/^ax(?=[a-z])/, "");
}

/** First document node (breadth-first); falls back to the whole tree. */
export function findContentRoot(root) {
  if (!root || typeof root !== "object") return null;
  const queue = [root];
  for (let i = 0; i < queue.length; i++) {
    const n = queue[i];
    if (!n || typeof n !== "object") continue;
    if (CONTENT_ROOT_ROLES.has(roleOf(n))) return n;
    const kids = Array.isArray(n.children) ? n.children : [];
    for (const k of kids) queue.push(k);
  }
  return root;
}

/**
 * Readable text of a window.
 * @returns {{text: string, lines: number, chars: number, truncated: boolean}}
 */
export function contentText(root, { maxLines = 300, maxChars = 24000 } = {}) {
  const top = findContentRoot(root);
  if (!top) return { text: "", lines: 0, chars: 0, truncated: false };
  const lines = [];
  let chars = 0;
  let truncated = false;
  const recent = [];
  const emit = (s) => {
    s = oneLine(s, 400);
    if (!s) return;
    if (/^[\s·•|,.\-–—:;()]+$/.test(s)) return;
    if (recent.includes(s)) return;
    if (lines.length >= maxLines || chars + s.length + 1 > maxChars) {
      truncated = true;
      return;
    }
    lines.push(s);
    chars += s.length + 1;
    recent.push(s);
    if (recent.length > 3) recent.shift();
  };
  let buf = "";
  const flush = () => {
    if (buf.trim()) emit(buf);
    buf = "";
  };
  const walk = (n, depth) => {
    if (!n || typeof n !== "object" || depth > 80 || truncated) return;
    const role = roleOf(n);
    const name = str(n.name);
    const value = str(n.value);
    const desc = str(n.description);
    // A document node can carry its text in the Value pattern instead of child
    // text nodes (Windows 11's WinUI Notepad "document" node does exactly this).
    if (CONTENT_ROOT_ROLES.has(role) && value.trim()) {
      flush();
      for (const ln of value.split(/\r?\n/)) emit(ln);
    }
    switch (role) {
      case "heading": {
        flush();
        const t = oneLine(name || desc, 180);
        if (t) emit("# " + t);
        break;
      }
      case "link": {
        flush();
        const t = oneLine(name || desc, 180);
        if (t && !recent.includes("# " + t)) emit("link: " + t);
        break;
      }
      case "image": {
        const t = oneLine(name || desc, 120);
        if (t && t.length > 1) {
          flush();
          emit("image: " + t);
        }
        break;
      }
      case "push button":
      case "button":
      case "toggle button":
      case "menu item":
      case "menuitem":
      case "check menu item":
      case "radio menu item": {
        const t = oneLine(name || desc, 120);
        if (t) {
          flush();
          emit("button: " + t);
        }
        break;
      }
      case "check box":
      case "checkbox":
      case "radio button": {
        const t = oneLine(name || desc, 120);
        const states = Array.isArray(n.states) ? n.states : [];
        if (t) {
          flush();
          emit((role === "radio button" ? "radio: " : "checkbox: ") + t + (states.includes("checked") ? " (checked)" : ""));
        }
        break;
      }
      case "entry":
      case "text field":
      case "textfield":
      case "password text":
      case "combo box":
      case "edit": {
        flush();
        const label = oneLine(name, 80);
        const val = oneLine(value, 160);
        emit("input:" + (label ? " " + label : "") + (val ? " = " + val : ""));
        break;
      }
      default:
        if (TEXTY_ROLES.has(role)) {
          // Text nodes carry their text in `name` on the web, but in `value` on
          // native toolkits (macOS AXTextArea → role "text" with value only).
          const t = name.trim() || value.trim();
          if (t) buf += (buf ? " " : "") + t;
        } else if (!CONTAINER_ROLES.has(role) && name.trim()) {
          buf += (buf ? " " : "") + name;
        }
    }
    const kids = Array.isArray(n.children) ? n.children : [];
    for (const k of kids) walk(k, depth + 1);
    if (role === "paragraph" || role === "listitem" || role === "list item" || role === "cell" || role === "table cell") flush();
  };
  walk(top, 0);
  flush();
  return { text: lines.join("\n"), lines: lines.length, chars: lines.join("\n").length, truncated };
}

/**
 * Text-addressable search over the whole window tree.
 * @returns {Array<{role: string, name: string, value: string, element_id: string|null, actions: string[], states: string[]}>}
 */
export function findNodes(root, query, { max = 20 } = {}) {
  const q = str(query).trim().toLowerCase();
  if (!q || !root) return [];
  const out = [];
  const queue = [root];
  for (let i = 0; i < queue.length && out.length < max; i++) {
    const n = queue[i];
    if (!n || typeof n !== "object") continue;
    const name = str(n.name);
    const value = str(n.value);
    const desc = str(n.description);
    const hay = (name + " " + value + " " + desc).toLowerCase();
    if (hay.includes(q)) {
      out.push({
        role: roleOf(n) || "node",
        name: oneLine(name || desc, 160),
        value: oneLine(value, 160),
        element_id: n.id === undefined || n.id === null ? null : String(n.id),
        actions: Array.isArray(n.actions) ? n.actions.map(str) : [],
        states: Array.isArray(n.states) ? n.states.map(str) : [],
      });
    }
    const kids = Array.isArray(n.children) ? n.children : [];
    for (const k of kids) queue.push(k);
  }
  return out;
}

/**
 * Choose the best click target for a text needle among search hits:
 * clickable roles only, exact match first, then shortest name.
 */
export function pickClickable(hits) {
  const cl = hits.filter((h) => CLICKABLE_ROLES.has(String(h.role).toLowerCase()));
  if (!cl.length) return null;
  const score = (h) => {
    const n = String(h.name).trim().toLowerCase();
    return [h.element_id ? 0 : 1, h.actions && h.actions.length ? 0 : 1, n.length];
  };
  cl.sort((a, b) => {
    const sa = score(a);
    const sb = score(b);
    for (let i = 0; i < sa.length; i++) if (sa[i] !== sb[i]) return sa[i] - sb[i];
    return 0;
  });
  return cl[0];
}

/** Best-effort page URL from the browser chrome (address bar entry value). */
export function pageUrl(root) {
  if (!root || typeof root !== "object") return null;
  const queue = [root];
  for (let i = 0; i < queue.length; i++) {
    const n = queue[i];
    if (!n || typeof n !== "object") continue;
    const role = roleOf(n);
    if (role === "entry") {
      const name = str(n.name).toLowerCase();
      const val = str(n.value);
      if (val && (name.includes("address") || /^https?:\/\//.test(val) || val.includes("://") || /^[\w.-]+\.[a-z]{2,}\b/i.test(val))) return val;
    }
    const kids = Array.isArray(n.children) ? n.children : [];
    for (const k of kids) queue.push(k);
  }
  return null;
}
