/**
 * Accessibility-tree condenser.
 *
 * Turns a raw AX tree (the shape produced by the Linux helper / macOS /
 * Windows helpers: {id, role, name?, value?, description?, states[],
 * actions[], children[]}) into a compact, LLM-readable outline with a hard
 * node/char budget, plus a `query` filter that keeps matching nodes and their
 * ancestors (mirrors the helper's get_window_state(query=...) semantics).
 */
import { oneLine, sha1Hex } from "./util.js";

const MAX_SCAN_NODES = 20000;

function clip(v, n) {
  return oneLine(v, n);
}

function nodeLine(n) {
  let s = n.role || "node";
  if (n.name !== undefined && n.name !== null && String(n.name).length) s += ` "${clip(n.name, 110)}"`;
  if (n.value !== undefined && n.value !== null && String(n.value).length) {
    s += ` value=${JSON.stringify(clip(String(n.value), 110))}`;
  }
  if (n.description && n.description !== n.name) s += ` desc=${JSON.stringify(clip(String(n.description), 80))}`;
  if (Array.isArray(n.states) && n.states.length) s += ` [${n.states.slice(0, 8).join(",")}]`;
  if (Array.isArray(n.actions) && n.actions.length) s += ` actions=[${n.actions.slice(0, 8).join(",")}]`;
  if (n.id !== undefined && n.id !== null && n.id !== "") s += ` id=${n.id}`;
  return s;
}

/** Flatten a tree (iterative DFS), keeping parent links. */
function flatten(root) {
  const flat = [];
  const stack = [{ node: root, depth: 0, parent: -1 }];
  while (stack.length && flat.length < MAX_SCAN_NODES) {
    const { node, depth, parent } = stack.pop();
    if (!node || typeof node !== "object") continue;
    const idx = flat.length;
    flat.push({ node, depth, parent });
    const kids = Array.isArray(node.children) ? node.children : [];
    for (let i = kids.length - 1; i >= 0; i--) {
      stack.push({ node: kids[i], depth: depth + 1, parent: idx });
    }
  }
  return flat;
}

function nodeMatches(n, q) {
  if (!q) return false;
  for (const f of [n.name, n.value, n.description, n.role]) {
    if (f !== undefined && f !== null && String(f).toLowerCase().includes(q)) return true;
  }
  return false;
}

/**
 * @param {any} root raw accessibility tree
 * @param {{maxNodes?: number, maxChars?: number, query?: string}} [opts]
 * @returns {{text: string, nodes: number, total: number, truncated: boolean, hash: string}}
 */
export function condenseAxTree(root, opts = {}) {
  const maxNodes = opts.maxNodes ?? 800;
  const maxChars = opts.maxChars ?? 24000;
  const query = (opts.query ?? "").toString().trim().toLowerCase();
  if (!root || typeof root !== "object" || (!root.role && !Array.isArray(root.children))) {
    return { text: "", nodes: 0, total: 0, truncated: false, hash: sha1Hex("") };
  }
  const flat = flatten(root);
  const total = flat.length;

  let marked = null;
  if (query) {
    marked = new Uint8Array(flat.length);
    for (let i = 0; i < flat.length; i++) {
      if (nodeMatches(flat[i].node, query)) {
        let p = i;
        while (p >= 0 && !marked[p]) {
          marked[p] = 1;
          p = flat[p].parent;
        }
      }
    }
  }

  const lines = [];
  let chars = 0;
  let rendered = 0;
  let truncated = false;
  for (let i = 0; i < flat.length; i++) {
    if (marked && !marked[i]) continue;
    if (rendered >= maxNodes) {
      truncated = true;
      break;
    }
    const { node, depth } = flat[i];
    const line = "  ".repeat(Math.min(depth, 40)) + nodeLine(node);
    if (chars + line.length + 1 > maxChars) {
      truncated = true;
      break;
    }
    lines.push(line);
    chars += line.length + 1;
    rendered++;
  }
  let text = lines.join("\n");
  if (truncated) {
    const more = marked ? "" : ` of ${total}`;
    text += `\n… (truncated after ${rendered}${more} nodes)`;
  }
  if (query && rendered === 0) text = `(no accessibility nodes matched query "${query}")`;
  return { text, nodes: rendered, total, truncated, hash: sha1Hex(text) };
}
